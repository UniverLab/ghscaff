use crate::github::client::GithubClient;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    Ok,
    Warn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    pub level: Level,
    pub message: String,
}

fn off_findings(
    state: &crate::github::security::SecurityState,
    unread: &[crate::github::security::UnreadFeature],
    public: bool,
    languages: &[String],
) -> Vec<Finding> {
    crate::github::security::pending_features(state, public, languages)
        .into_iter()
        .filter(|f| {
            f.skip_reason.is_none() && !f.enabled && !unread.iter().any(|u| u.name == f.name)
        })
        .map(|f| Finding {
            level: Level::Warn,
            message: format!("{} is off (ghscaff apply enables it)", f.name),
        })
        .collect()
}

/// One `Warn` per feature that could not be checked: its name, the
/// status GitHub answered, and the reason GitHub gave.
fn unread_findings(unread: &[crate::github::security::UnreadFeature]) -> Vec<Finding> {
    unread
        .iter()
        .map(|u| Finding {
            level: Level::Warn,
            message: format!("could not check {} ({}: {})", u.name, u.status, u.reason),
        })
        .collect()
}

/// Warn when the default branch does not require signed commits. A 404
/// (no protection at all) counts as not required; any other error is
/// swallowed so hygiene never changes the exit code.
fn signed_commits_finding(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
) -> Option<Finding> {
    match crate::github::signing::signed_commits_required(client, owner, repo, branch) {
        Ok(false) => Some(Finding {
            level: Level::Warn,
            message: format!(
                "signed commits are not required on {branch} (ghscaff apply enables it)"
            ),
        }),
        Ok(true) | Err(_) => None,
    }
}

/// Warn when the account cannot satisfy a signed-commit rule: no SSH
/// signing key is registered, or the token cannot even list them (a 403
/// or 404 means the `admin:ssh_signing_key` scope is missing). A
/// registered key is an `Ok` finding. Anything else is swallowed so
/// hygiene never changes the exit code.
fn signing_key_finding(client: &GithubClient) -> Option<Finding> {
    match client.get::<Vec<serde_json::Value>>("/user/ssh_signing_keys") {
        Ok(keys) if !keys.is_empty() => Some(Finding {
            level: Level::Ok,
            message: "SSH signing key registered on your GitHub account".to_string(),
        }),
        Ok(_) => Some(Finding {
            level: Level::Warn,
            message: "no SSH signing key is registered on your GitHub account, so signed-commit rules will reject your commits; register one with gitkit sign setup".to_string(),
        }),
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("403") || msg.contains("404") {
                Some(Finding {
                    level: Level::Warn,
                    message: "cannot list your signing keys (token lacks the admin:ssh_signing_key scope)".to_string(),
                })
            } else {
                None
            }
        }
    }
}

/// Warn when the user does not watch the repository: issues and pull
/// requests opened there go unseen. A request error is a `Warn` naming
/// the status; a watched repository yields no finding.
fn watch_finding(client: &GithubClient, owner: &str, repo: &str) -> Option<Finding> {
    match crate::github::watch::is_watched(client, owner, repo) {
        Ok(true) => None,
        Ok(false) => Some(Finding {
            level: Level::Warn,
            message: format!("you are not watching {owner}/{repo} (ghscaff apply subscribes you)"),
        }),
        Err(e) => {
            let status = crate::github::watch::status_text(&e);
            Some(Finding {
                level: Level::Warn,
                message: format!("cannot read the watch state ({status})"),
            })
        }
    }
}

/// Deploy secrets that must live in the `production` environment, never at
/// repository level, so workflows on any other branch cannot read them.
const DEPLOY_SECRETS: &[&str] = &[
    "CLOUDFLARE_API_TOKEN",
    "CLOUDFLARE_ACCOUNT_ID",
    "CARGO_REGISTRY_TOKEN",
    "CRATES_IO_TOKEN",
    "PYPI_API_TOKEN",
];

/// Repository-level deploy secrets that belong in the `production`
/// environment. Independent of whether the environment exists yet, so the
/// missing-environment case reports them too.
fn deploy_secret_findings(client: &GithubClient, owner: &str, repo: &str) -> Vec<Finding> {
    let repo_secrets =
        crate::github::secrets::list_secret_names(client, owner, repo).unwrap_or_default();
    DEPLOY_SECRETS
        .iter()
        .filter(|name| repo_secrets.iter().any(|s| s == *name))
        .map(|name| Finding {
            level: Level::Warn,
            message: format!(
                "deploy secret {name} is repository-level; move it into the production environment"
            ),
        })
        .collect()
}

/// Production-environment findings, only when the repo's workflows deploy
/// from `production`. Never fails: unreadable state yields no findings.
fn production_findings(client: &GithubClient, owner: &str, repo: &str) -> Vec<Finding> {
    if !crate::github::environment::repo_uses_production(client, owner, repo) {
        return Vec::new();
    }
    let state = crate::github::environment::production_state(client, owner, repo);
    if !state.exists {
        let mut findings = vec![Finding {
            level: Level::Warn,
            message: "production environment is missing (ghscaff apply creates it)".to_string(),
        }];
        findings.extend(deploy_secret_findings(client, owner, repo));
        return findings;
    }
    let mut findings = Vec::new();
    if !state.has_reviewer {
        findings.push(Finding {
            level: Level::Warn,
            message: "production environment has no required reviewer".to_string(),
        });
    }
    if !state.main_only {
        findings.push(Finding {
            level: Level::Warn,
            message: "production environment accepts branches other than main".to_string(),
        });
    }
    findings.extend(deploy_secret_findings(client, owner, repo));
    findings
}

/// First hygiene checks: one `Warn` per applicable-but-off security
/// feature, one `Warn` per feature that could not be checked, plus the
/// signed-commit checks. Never fails: unreadable state yields a `Warn`
/// naming it instead of silence, so hygiene can never change the exit
/// code yet "No hygiene issues found" only prints when every check ran
/// and passed.
pub(crate) fn run_hygiene_checks(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
) -> Vec<Finding> {
    let read = match crate::github::security::security_state(client, owner, repo) {
        Ok(r) => r,
        Err(e) => {
            return vec![Finding {
                level: Level::Warn,
                message: format!("could not check security features ({e:#})"),
            }];
        }
    };
    let public = match crate::github::security::repo_is_public(client, owner, repo) {
        Ok(p) => p,
        Err(e) => {
            return vec![Finding {
                level: Level::Warn,
                message: format!("could not check repository visibility ({e:#})"),
            }];
        }
    };
    let languages = match crate::github::security::repo_languages(client, owner, repo) {
        Ok(l) => l,
        Err(e) => {
            return vec![Finding {
                level: Level::Warn,
                message: format!("could not check repository languages ({e:#})"),
            }];
        }
    };
    let mut findings = off_findings(&read.state, &read.unread, public, &languages);
    findings.extend(unread_findings(&read.unread));
    findings.extend(signed_commits_finding(client, owner, repo, branch));
    findings.extend(signing_key_finding(client));
    findings.extend(watch_finding(client, owner, repo));
    findings.extend(production_findings(client, owner, repo));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_recording_mock_server};

    fn all_off_handler(method: &str, path: &str) -> (u16, String) {
        if method == "GET" && path.ends_with("/vulnerability-alerts") {
            return (404, String::new());
        }
        if method == "GET" && path.ends_with("/automated-security-fixes") {
            return (404, r#"{"message":"Not Found"}"#.to_string());
        }
        if method == "GET" && path.ends_with("/languages") {
            return (200, r#"{"Rust":5}"#.to_string());
        }
        if method == "GET" && path.ends_with("/subscription") {
            return (200, r#"{"subscribed":false,"ignored":false}"#.to_string());
        }
        if method == "GET" && path.ends_with("/code-scanning/default-setup") {
            return (404, r#"{"message":"Not Found"}"#.to_string());
        }
        if method == "GET" {
            return (
                200,
                r#"{"full_name":"o/r","html_url":"https://example.com/o/r","default_branch":"main","private":false,"security_and_analysis":{"secret_scanning":{"status":"disabled"},"secret_scanning_push_protection":{"status":"disabled"}}}"#
                    .to_string(),
            );
        }
        (200, r#"{}"#.to_string())
    }

    #[test]
    fn hygiene_warns_once_per_applicable_off_feature() {
        let (url, _log) = start_recording_mock_server(all_off_handler);
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert_eq!(findings.len(), 7);
        for f in &findings {
            assert_eq!(f.level, Level::Warn);
        }
        assert!(
            findings.iter().any(|f| f.message
                == "signed commits are not required on main (ghscaff apply enables it)"),
            "missing signed-commits warning: {findings:?}"
        );
        assert!(
            findings
                .iter()
                .any(|f| f.message == "you are not watching o/r (ghscaff apply subscribes you)"),
            "missing watch warning: {findings:?}"
        );
    }

    #[test]
    fn hygiene_reports_key_ok_when_everything_is_on() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/vulnerability-alerts") {
                return (204, String::new());
            }
            if method == "GET" && path.ends_with("/automated-security-fixes") {
                return (200, r#"{"enabled":true}"#.to_string());
            }
            if method == "GET" && path.ends_with("/languages") {
                return (200, r#"{"Rust":5}"#.to_string());
            }
            if method == "GET" && path.ends_with("/code-scanning/default-setup") {
                return (200, r#"{"state":"configured"}"#.to_string());
            }
            if method == "GET" && path.ends_with("/protection/required_signatures") {
                return (200, r#"{"enabled":true}"#.to_string());
            }
            if method == "GET" && path.ends_with("/user/ssh_signing_keys") {
                return (200, r#"[{"id":1}]"#.to_string());
            }
            if method == "GET" && path.ends_with("/subscription") {
                return (200, r#"{"subscribed":true,"ignored":false}"#.to_string());
            }
            if method == "GET" {
                return (
                    200,
                    r#"{"full_name":"o/r","html_url":"https://example.com/o/r","default_branch":"main","private":false,"security_and_analysis":{"secret_scanning":{"status":"enabled"},"secret_scanning_push_protection":{"status":"enabled"}}}"#
                        .to_string(),
                );
            }
            (200, r#"{}"#.to_string())
        });
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].level, Level::Ok);
        assert_eq!(
            findings[0].message,
            "SSH signing key registered on your GitHub account"
        );
    }

    #[test]
    fn hygiene_never_fails_the_run_on_warnings() {
        let (url, _log) = start_recording_mock_server(all_off_handler);
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(!findings.is_empty());
        assert!(
            findings.iter().all(|f| f.level == Level::Warn),
            "off features must report Warn (never Ok): {findings:?}"
        );
    }

    fn keys_handler(keys_status: u16, keys_body: &str) -> impl Fn(&str, &str) -> (u16, String) {
        let keys_body = keys_body.to_string();
        move |method, path| {
            if method == "GET" && path.ends_with("/user/ssh_signing_keys") {
                return (keys_status, keys_body.clone());
            }
            all_off_handler(method, path)
        }
    }

    #[test]
    fn hygiene_warns_when_no_signing_key_is_registered() {
        let (url, _log) = start_recording_mock_server(keys_handler(200, "[]"));
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        let key_finding = findings
            .iter()
            .find(|f| f.message.contains("no SSH signing key"))
            .expect("missing empty-keys warning: {findings:?}");
        assert_eq!(key_finding.level, Level::Warn);
        assert_eq!(
            key_finding.message,
            "no SSH signing key is registered on your GitHub account, so signed-commit rules will reject your commits; register one with gitkit sign setup"
        );
    }

    #[test]
    fn hygiene_warns_when_signing_keys_are_unlistable() {
        for status in [403, 404] {
            let (url, _log) =
                start_recording_mock_server(keys_handler(status, r#"{"message":"x"}"#));
            let client = mock_client(&url);
            let findings = run_hygiene_checks(&client, "o", "r", "main");
            let key_finding = findings
                .iter()
                .find(|f| f.message.contains("cannot list your signing keys"))
                .expect("missing scope warning for {status}: {findings:?}");
            assert_eq!(key_finding.level, Level::Warn);
            assert_eq!(
                key_finding.message,
                "cannot list your signing keys (token lacks the admin:ssh_signing_key scope)"
            );
        }
    }

    #[test]
    fn hygiene_stays_silent_on_signing_when_required() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/protection/required_signatures") {
                return (200, r#"{"enabled":true}"#.to_string());
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings
                .iter()
                .all(|f| !f.message.contains("signed commits are not required")),
            "no signed-commits warning when required: {findings:?}"
        );
    }

    #[test]
    fn hygiene_warns_when_repo_is_not_watched() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/subscription") {
                return (200, r#"{"subscribed":false,"ignored":false}"#.to_string());
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let finding = watch_finding(&client, "o", "r").expect("missing watch finding");
        assert_eq!(finding.level, Level::Warn);
        assert_eq!(
            finding.message,
            "you are not watching o/r (ghscaff apply subscribes you)"
        );
    }

    #[test]
    fn hygiene_stays_silent_on_watch_when_watched() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/subscription") {
                return (200, r#"{"subscribed":true,"ignored":false}"#.to_string());
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        assert!(
            watch_finding(&client, "o", "r").is_none(),
            "no watch finding when watched"
        );
    }

    #[test]
    fn hygiene_warns_when_watch_state_is_unreadable() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/subscription") {
                return (403, r#"{"message":"Forbidden"}"#.to_string());
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let finding = watch_finding(&client, "o", "r").expect("missing watch finding");
        assert_eq!(finding.level, Level::Warn);
        assert_eq!(finding.message, "cannot read the watch state (403)");
    }

    fn production_deploy_workflow_b64() -> String {
        use base64::{engine::general_purpose::STANDARD, Engine};
        STANDARD.encode(
            b"jobs:\n  deploy:\n    runs-on: ubuntu-latest\n    environment: production\n    steps: []\n",
        )
    }

    /// Mock layering production endpoints over [`all_off_handler`]:
    /// a deploy workflow, a healthy environment, and the given
    /// repo-level secret list.
    fn production_hygiene_handler(
        env_body: &'static str,
        policies_body: &'static str,
        repo_secrets: &'static str,
    ) -> impl Fn(&str, &str) -> (u16, String) {
        let workflow_encoded = production_deploy_workflow_b64();
        move |method, path| {
            if method == "GET" && path.ends_with("/contents/.github/workflows") {
                return (
                    200,
                    r#"[{"name":"deploy.yml","path":".github/workflows/deploy.yml","type":"file"}]"#
                        .to_string(),
                );
            }
            if method == "GET" && path.contains("/contents/") && path.contains("workflows") {
                return (
                    200,
                    format!(r#"{{"content":"{workflow_encoded}","encoding":"base64"}}"#),
                );
            }
            if method == "GET" && path.ends_with("/environments/production") {
                return (200, env_body.to_string());
            }
            if method == "GET" && path.ends_with("/deployment-branch-policies") {
                return (200, policies_body.to_string());
            }
            if method == "GET" && path.contains("/actions/secrets?per_page=100") {
                return (200, repo_secrets.to_string());
            }
            all_off_handler(method, path)
        }
    }

    fn production_messages(findings: &[Finding]) -> Vec<&str> {
        findings
            .iter()
            .filter(|f| f.message.contains("production") || f.message.contains("deploy secret"))
            .map(|f| f.message.as_str())
            .collect()
    }

    #[test]
    fn hygiene_warns_when_production_environment_is_missing() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/contents/.github/workflows") {
                return (
                    200,
                    r#"[{"name":"deploy.yml","path":".github/workflows/deploy.yml","type":"file"}]"#
                        .to_string(),
                );
            }
            if method == "GET" && path.contains("/contents/") && path.contains("workflows") {
                let encoded = production_deploy_workflow_b64();
                return (
                    200,
                    format!(r#"{{"content":"{encoded}","encoding":"base64"}}"#),
                );
            }
            if method == "GET" && path.contains("/environments/") {
                return (404, r#"{"message":"Not Found"}"#.to_string());
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message == "production environment is missing (ghscaff apply creates it)"),
            "missing-environment warning: {findings:?}"
        );
    }

    #[test]
    fn hygiene_warns_for_deploy_secrets_even_when_environment_is_missing() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/contents/.github/workflows") {
                return (
                    200,
                    r#"[{"name":"deploy.yml","path":".github/workflows/deploy.yml","type":"file"}]"#
                        .to_string(),
                );
            }
            if method == "GET" && path.contains("/contents/") && path.contains("workflows") {
                let encoded = production_deploy_workflow_b64();
                return (
                    200,
                    format!(r#"{{"content":"{encoded}","encoding":"base64"}}"#),
                );
            }
            if method == "GET" && path.contains("/environments/") {
                return (404, r#"{"message":"Not Found"}"#.to_string());
            }
            if method == "GET" && path.contains("/actions/secrets?per_page=100") {
                return (
                    200,
                    r#"{"secrets":[{"name":"PYPI_API_TOKEN"}]}"#.to_string(),
                );
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message == "production environment is missing (ghscaff apply creates it)"),
            "missing-environment warning: {findings:?}"
        );
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message
                    == "deploy secret PYPI_API_TOKEN is repository-level; move it into the production environment"),
            "deploy-secret warning alongside missing environment: {findings:?}"
        );
    }

    #[test]
    fn hygiene_warns_when_production_has_no_reviewer() {
        let (url, _log) = start_recording_mock_server(production_hygiene_handler(
            r#"{"reviewers":[]}"#,
            r#"{"total_count":1,"branch_policies":[{"name":"main"}]}"#,
            r#"{"secrets":[]}"#,
        ));
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message == "production environment has no required reviewer"),
            "no-reviewer warning: {findings:?}"
        );
        assert!(
            !production_messages(&findings)
                .contains(&"production environment accepts branches other than main"),
            "healthy scope must not warn: {findings:?}"
        );
    }

    #[test]
    fn hygiene_warns_when_production_accepts_other_branches() {
        let (url, _log) = start_recording_mock_server(production_hygiene_handler(
            r#"{"reviewers":[{"type":"User","id":1}]}"#,
            r#"{"total_count":2,"branch_policies":[{"name":"main"},{"name":"dev"}]}"#,
            r#"{"secrets":[]}"#,
        ));
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message == "production environment accepts branches other than main"),
            "scope warning: {findings:?}"
        );
        assert!(
            !production_messages(&findings)
                .contains(&"production environment has no required reviewer"),
            "present reviewer must not warn: {findings:?}"
        );
    }

    #[test]
    fn hygiene_warns_for_repository_level_deploy_secrets() {
        let (url, _log) = start_recording_mock_server(production_hygiene_handler(
            r#"{"reviewers":[{"type":"User","id":1}]}"#,
            r#"{"total_count":1,"branch_policies":[{"name":"main"}]}"#,
            r#"{"secrets":[{"name":"CARGO_REGISTRY_TOKEN"},{"name":"UNRELATED"}]}"#,
        ));
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message
                    == "deploy secret CARGO_REGISTRY_TOKEN is repository-level; move it into the production environment"),
            "deploy-secret warning: {findings:?}"
        );
        assert!(
            !findings.iter().any(|f| f.message.contains("UNRELATED")),
            "non-deploy secrets must not warn: {findings:?}"
        );
    }

    fn staging_deploy_workflow_b64() -> String {
        use base64::{engine::general_purpose::STANDARD, Engine};
        STANDARD.encode(
            b"jobs:\n  deploy:\n    runs-on: ubuntu-latest\n    environment: staging\n    steps: []\n",
        )
    }

    #[test]
    fn hygiene_reports_unreadable_code_scanning_instead_of_silence() {
        let (url, _log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/code-scanning/default-setup") {
                return (
                    403,
                    r#"{"message":"Code scanning is not enabled for this repository"}"#.to_string(),
                );
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            findings.iter().any(|f| f.level == Level::Warn
                && f.message.contains("could not check code scanning")
                && f.message.contains("403")),
            "missing could-not-check warning: {findings:?}"
        );
        assert!(
            !findings
                .iter()
                .any(|f| f.message.contains("No hygiene issues found")),
            "unreadable state must not report silence: {findings:?}"
        );
    }

    #[test]
    fn hygiene_stays_silent_on_production_without_production_workflows() {
        let staging_encoded = staging_deploy_workflow_b64();
        let (url, _log) = start_recording_mock_server(move |method, path| {
            if method == "GET" && path.contains("/environments/") {
                panic!("no environment request without a production workflow: {path}");
            }
            if method == "GET" && path.ends_with("/contents/.github/workflows") {
                return (
                    200,
                    r#"[{"name":"deploy.yml","path":".github/workflows/deploy.yml","type":"file"}]"#
                        .to_string(),
                );
            }
            if method == "GET" && path.contains("/contents/") && path.contains("workflows") {
                return (
                    200,
                    format!(r#"{{"content":"{staging_encoded}","encoding":"base64"}}"#),
                );
            }
            all_off_handler(method, path)
        });
        let client = mock_client(&url);
        let findings = run_hygiene_checks(&client, "o", "r", "main");
        assert!(
            production_messages(&findings).is_empty(),
            "no production findings without a production workflow: {findings:?}"
        );
    }
}
