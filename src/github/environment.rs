//! The `production` deployment environment: a required human reviewer
//! plus a main-only branch policy, holding the deploy secrets so a
//! workflow on any other branch cannot read them.

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};

use super::client::GithubClient;

/// What `ghscaff apply` guarantees about the `production` environment.
pub struct ProductionState {
    pub exists: bool,
    pub has_reviewer: bool,
    pub main_only: bool,
}

#[derive(Deserialize, Default)]
struct EnvironmentResponse {
    #[serde(default)]
    reviewers: Vec<serde_json::Value>,
}

#[derive(Deserialize, Default)]
struct PolicyList {
    #[serde(default)]
    branch_policies: Vec<PolicyEntry>,
}

#[derive(Deserialize)]
struct PolicyEntry {
    name: String,
}

#[derive(Serialize)]
struct EnvironmentBody {
    reviewers: Vec<ReviewerBody>,
    deployment_branch_policy: BranchPolicyBody,
}

#[derive(Serialize)]
struct ReviewerBody {
    #[serde(rename = "type")]
    kind: String,
    id: u64,
}

#[derive(Serialize)]
struct BranchPolicyBody {
    protected_branches: bool,
    custom_branch_policies: bool,
}

fn policies_path(owner: &str, repo: &str) -> String {
    format!("/repos/{owner}/{repo}/environments/production/deployment-branch-policies")
}

/// Create (or update) the `production` environment with the given user as
/// required reviewer and a main-only branch policy. A `main` policy that
/// already exists is left alone — no POST is sent for it.
pub fn ensure_production(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    reviewer_id: u64,
) -> Result<()> {
    let body = EnvironmentBody {
        reviewers: vec![ReviewerBody {
            kind: "User".to_string(),
            id: reviewer_id,
        }],
        deployment_branch_policy: BranchPolicyBody {
            protected_branches: false,
            custom_branch_policies: true,
        },
    };
    client.put_no_response(
        &format!("/repos/{owner}/{repo}/environments/production"),
        &body,
    )?;

    let path = policies_path(owner, repo);
    let policies: PolicyList = client.get(&path)?;
    if policies.branch_policies.iter().any(|p| p.name == "main") {
        return Ok(());
    }
    let _: serde_json::Value = client.post(
        &path,
        &serde_json::json!({"name": "main", "type": "branch"}),
    )?;
    Ok(())
}

/// Whether the repo's workflows deploy from `production`: at least one
/// `.github/workflows/*.yml|yaml` file carries a `production` environment.
/// An unreadable workflow directory reads as not using production.
pub(crate) fn repo_uses_production(client: &GithubClient, owner: &str, repo: &str) -> bool {
    let paths = super::contents::list_workflow_paths(client, owner, repo);
    if paths.is_empty() {
        return false;
    }
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let fetched = super::contents::fetch_workflow_sources(client, owner, repo, &refs);
    let sources: Vec<crate::checks::WorkflowSource> = fetched
        .iter()
        .map(|(path, content)| crate::checks::WorkflowSource { path, content })
        .collect();
    crate::checks::workflows_use_production(&sources)
}

/// Read the current `production` state. Any failure reads as absent: a 404
/// (or any other error) on the environment means `exists` is false, and an
/// unreadable policy list means the branch scope is not main-only.
pub fn production_state(client: &GithubClient, owner: &str, repo: &str) -> ProductionState {
    let absent = ProductionState {
        exists: false,
        has_reviewer: false,
        main_only: false,
    };
    let env: EnvironmentResponse =
        match client.get(&format!("/repos/{owner}/{repo}/environments/production")) {
            Ok(env) => env,
            Err(_) => return absent,
        };
    let policies: PolicyList = client.get(&policies_path(owner, repo)).unwrap_or_default();
    ProductionState {
        exists: true,
        has_reviewer: !env.reviewers.is_empty(),
        main_only: policies.branch_policies.len() == 1
            && policies.branch_policies[0].name == "main",
    }
}

#[derive(Deserialize)]
struct PublicKeyResponse {
    key_id: String,
    key: String,
}

#[derive(Deserialize)]
struct SecretsListResponse {
    #[serde(default)]
    secrets: Vec<SecretEntry>,
}

#[derive(Deserialize)]
struct SecretEntry {
    name: String,
}

#[derive(Serialize)]
struct SetSecretBody {
    encrypted_value: String,
    key_id: String,
}

/// Encrypt `value` with the environment's public key and store it as a
/// secret of that environment. The value is never logged.
pub fn set_environment_secret(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    env: &str,
    name: &str,
    value: &str,
) -> Result<()> {
    let pk: PublicKeyResponse = client
        .get(&format!(
            "/repos/{owner}/{repo}/environments/{env}/secrets/public-key"
        ))
        .context("Failed to fetch environment public key")?;

    let key_bytes = STANDARD
        .decode(&pk.key)
        .context("Failed to base64-decode environment public key")?;
    let key_arr: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Environment public key must be 32 bytes"))?;

    let recipient_pk = crypto_box::PublicKey::from(key_arr);
    let ciphertext = super::secrets::sealed_box_encrypt(&recipient_pk, value.as_bytes());

    let body = SetSecretBody {
        encrypted_value: STANDARD.encode(ciphertext),
        key_id: pk.key_id,
    };
    client.put_no_response(
        &format!("/repos/{owner}/{repo}/environments/{env}/secrets/{name}"),
        &body,
    )?;
    Ok(())
}

/// Names of the secrets stored in the given environment. Any failure reads
/// as none, so callers fall back to asking for the value.
pub fn list_environment_secret_names(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    env: &str,
) -> Vec<String> {
    let path = format!("/repos/{owner}/{repo}/environments/{env}/secrets?per_page=100");
    client
        .get::<SecretsListResponse>(&path)
        .map(|resp| resp.secrets.into_iter().map(|s| s.name).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_body_recording_mock_server, BodyLog};
    use blake2::{
        digest::{Update, VariableOutput},
        Blake2bVar,
    };

    fn bodies(log: &BodyLog) -> Vec<(String, String, String)> {
        log.lock().unwrap().clone()
    }

    #[test]
    fn ensure_production_sends_exact_put_and_post_bodies() {
        let (url, log) = start_body_recording_mock_server(|method, path, _| {
            if method == "GET" && path.ends_with("/deployment-branch-policies") {
                return (200, r#"{"total_count":0,"branch_policies":[]}"#.to_string());
            }
            (200, r#"{}"#.to_string())
        });
        let client = mock_client(&url);
        ensure_production(&client, "o", "r", 42).unwrap();

        let calls = bodies(&log);
        let put_env = calls
            .iter()
            .find(|(m, p, _)| m == "PUT" && p.ends_with("/environments/production"))
            .expect("missing PUT environment call");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&put_env.2).unwrap(),
            serde_json::json!({
                "reviewers": [{"type": "User", "id": 42}],
                "deployment_branch_policy": {
                    "protected_branches": false,
                    "custom_branch_policies": true
                }
            })
        );
        let post = calls
            .iter()
            .find(|(m, p, _)| m == "POST" && p.ends_with("/deployment-branch-policies"))
            .expect("missing POST policy call");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&post.2).unwrap(),
            serde_json::json!({"name": "main", "type": "branch"})
        );
    }

    #[test]
    fn ensure_production_skips_post_when_main_policy_exists() {
        let (url, log) = start_body_recording_mock_server(|method, path, _| {
            if method == "GET" && path.ends_with("/deployment-branch-policies") {
                return (
                    200,
                    r#"{"total_count":1,"branch_policies":[{"name":"main"}]}"#.to_string(),
                );
            }
            (200, r#"{}"#.to_string())
        });
        let client = mock_client(&url);
        ensure_production(&client, "o", "r", 7).unwrap();
        assert!(
            bodies(&log).iter().all(|(m, _, _)| m != "POST"),
            "no POST when main policy exists: {:?}",
            bodies(&log)
        );
    }

    #[test]
    fn environment_secret_is_encrypted_to_the_environment_path() {
        use crypto_box::{
            aead::{generic_array::GenericArray, Aead as _},
            SalsaBox, SecretKey,
        };

        let recipient_sk = SecretKey::generate(&mut crypto_box::aead::OsRng);
        let recipient_pk = recipient_sk.public_key();
        let pk_b64 = STANDARD.encode(recipient_pk.as_bytes());
        let (url, log) = start_body_recording_mock_server(move |method, path, _| {
            if method == "GET" && path.ends_with("/secrets/public-key") {
                return (200, format!(r#"{{"key_id":"kid9","key":"{pk_b64}"}}"#));
            }
            (200, r#"{}"#.to_string())
        });
        let client = mock_client(&url);
        set_environment_secret(&client, "o", "r", "production", "TOKEN", "s3cr3t").unwrap();

        let calls = bodies(&log);
        assert!(
            calls
                .iter()
                .all(|(_, p, _)| !p.contains("/actions/secrets")),
            "must not touch the repository secret path: {calls:?}"
        );
        let put = calls
            .iter()
            .find(|(m, p, _)| m == "PUT" && p.contains("/environments/production/secrets/TOKEN"))
            .expect("missing PUT environment secret call");
        let body: serde_json::Value = serde_json::from_str(&put.2).unwrap();
        assert_eq!(body["key_id"], "kid9");
        assert_ne!(body["encrypted_value"].as_str().unwrap(), "s3cr3t");

        // Decrypt with the recipient key: proves the value was sealed to it.
        let sealed = STANDARD
            .decode(body["encrypted_value"].as_str().unwrap())
            .unwrap();
        let mut nonce_bytes = [0u8; 24];
        let mut hasher = Blake2bVar::new(24).unwrap();
        Update::update(&mut hasher, &sealed[..32]);
        Update::update(&mut hasher, recipient_pk.as_bytes());
        hasher.finalize_variable(&mut nonce_bytes).unwrap();
        let nonce = GenericArray::from_slice(&nonce_bytes);
        let eph = crypto_box::PublicKey::from(<[u8; 32]>::try_from(&sealed[..32]).unwrap());
        let plain = SalsaBox::new(&eph, &recipient_sk)
            .decrypt(nonce, &sealed[32..])
            .unwrap();
        assert_eq!(plain, b"s3cr3t");
    }

    #[test]
    fn production_state_reports_missing_reviewer_and_scope() {
        let (url, _log) = start_body_recording_mock_server(|method, path, _| {
            if method == "GET" && path.ends_with("/environments/production") {
                return (200, r#"{"reviewers":[{"type":"User","id":1}]}"#.to_string());
            }
            if method == "GET" && path.ends_with("/deployment-branch-policies") {
                return (
                    200,
                    r#"{"total_count":2,"branch_policies":[{"name":"main"},{"name":"dev"}]}"#
                        .to_string(),
                );
            }
            (404, r#"{"message":"Not Found"}"#.to_string())
        });
        let client = mock_client(&url);
        let state = production_state(&client, "o", "r");
        assert!(state.exists);
        assert!(state.has_reviewer);
        assert!(!state.main_only);
    }

    #[test]
    fn production_state_missing_environment_reads_as_absent() {
        let (url, _log) = start_body_recording_mock_server(|_, _, _| {
            (404, r#"{"message":"Not Found"}"#.to_string())
        });
        let client = mock_client(&url);
        let state = production_state(&client, "o", "r");
        assert!(!state.exists);
        assert!(!state.has_reviewer);
        assert!(!state.main_only);
    }

    #[test]
    fn production_state_main_only_when_single_main_policy() {
        let (url, _log) = start_body_recording_mock_server(|method, path, _| {
            if method == "GET" && path.ends_with("/environments/production") {
                return (200, r#"{"reviewers":[]}"#.to_string());
            }
            (
                200,
                r#"{"total_count":1,"branch_policies":[{"name":"main"}]}"#.to_string(),
            )
        });
        let client = mock_client(&url);
        let state = production_state(&client, "o", "r");
        assert!(state.exists);
        assert!(!state.has_reviewer);
        assert!(state.main_only);
    }

    #[test]
    fn list_environment_secret_names_reads_names() {
        let (url, _log) = start_body_recording_mock_server(|method, path, _| {
            if method == "GET" && path.contains("/environments/production/secrets") {
                return (
                    200,
                    r#"{"total_count":1,"secrets":[{"name":"TOKEN"}]}"#.to_string(),
                );
            }
            (404, r#"{"message":"Not Found"}"#.to_string())
        });
        let client = mock_client(&url);
        assert_eq!(
            list_environment_secret_names(&client, "o", "r", "production"),
            vec!["TOKEN".to_string()]
        );
    }
}
