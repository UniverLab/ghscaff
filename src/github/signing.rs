//! Signed-commit enforcement for long-lived branches.
//!
//! UniverLab repositories require verified signed commits on `main` (and on
//! `develop` under gitflow). GitHub squash merges are signed by GitHub, so a
//! PR flow costs nothing; headless loop committers on feature branches may
//! have no usable signing key, so enforcement stays on the long-lived
//! branches only.

use anyhow::Result;
use serde::Deserialize;

use super::client::GithubClient;

#[derive(Deserialize, Default)]
struct RequiredSignatures {
    #[serde(default)]
    enabled: bool,
}

/// Require verified signed commits on `branch` via the
/// `required_signatures` protection endpoint.
pub fn require_signed_commits(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
) -> Result<()> {
    let _: serde_json::Value = client.post(
        &format!("/repos/{owner}/{repo}/branches/{branch}/protection/required_signatures"),
        &serde_json::json!({}),
    )?;
    Ok(())
}

/// Whether `branch` currently requires signed commits. A 404 means the
/// branch (or its protection) does not exist, so signatures are not
/// required; any other error is returned.
pub fn signed_commits_required(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
) -> Result<bool> {
    match client.get::<RequiredSignatures>(&format!(
        "/repos/{owner}/{repo}/branches/{branch}/protection/required_signatures"
    )) {
        Ok(r) => Ok(r.enabled),
        Err(e) if super::security::is_not_found(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Enforce signed commits on `branch` unless the `--no-signed-commits` flag
/// was given. Never fails: a 403 prints the plan-refusal warning and any
/// other error prints its message, then the run continues with the branch
/// protection result unchanged. Returns whether enforcement was applied.
pub fn ensure_signed_commits(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
    no_signed_commits: bool,
) -> bool {
    if no_signed_commits {
        return false;
    }
    match require_signed_commits(client, owner, repo, branch) {
        Ok(()) => {
            println!("  ✓ Signed commits required on {branch}");
            true
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("403") {
                println!("  ⚠ Signed commits requirement skipped (403 Forbidden)");
            } else {
                println!("  ⚠ Signed commits requirement skipped: {msg}");
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_recording_mock_server};

    #[test]
    fn require_signed_commits_posts_to_the_exact_path_for_main() {
        let (url, log) = start_recording_mock_server(|_, _| (200, r#"{}"#.to_string()));
        let client = mock_client(&url);
        require_signed_commits(&client, "o", "r", "main").unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(calls.contains(&(
            "POST".to_string(),
            "/repos/o/r/branches/main/protection/required_signatures".to_string()
        )));
    }

    #[test]
    fn signed_commits_required_reads_the_enabled_flag() {
        let (url, _) = start_recording_mock_server(|_, _| (200, r#"{"enabled":true}"#.to_string()));
        let client = mock_client(&url);
        assert!(signed_commits_required(&client, "o", "r", "main").unwrap());
    }

    #[test]
    fn signed_commits_required_is_false_when_disabled() {
        let (url, _) =
            start_recording_mock_server(|_, _| (200, r#"{"enabled":false}"#.to_string()));
        let client = mock_client(&url);
        assert!(!signed_commits_required(&client, "o", "r", "main").unwrap());
    }

    #[test]
    fn signed_commits_required_is_false_on_404() {
        let (url, _) =
            start_recording_mock_server(|_, _| (404, r#"{"message":"Not Found"}"#.to_string()));
        let client = mock_client(&url);
        assert!(!signed_commits_required(&client, "o", "r", "main").unwrap());
    }
}
