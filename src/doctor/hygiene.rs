use crate::github::client::GithubClient;

/// `Ok` is reserved for later specs' checks; only `Warn` is constructed
/// today, hence the allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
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
    public: bool,
    languages: &[String],
) -> Vec<Finding> {
    crate::github::security::pending_features(state, public, languages)
        .into_iter()
        .filter(|f| f.skip_reason.is_none() && !f.enabled)
        .map(|f| Finding {
            level: Level::Warn,
            message: format!("{} is off (ghscaff apply enables it)", f.name),
        })
        .collect()
}

/// First hygiene checks: one `Warn` per applicable-but-off security
/// feature. Never fails: unreadable state yields no findings so hygiene
/// can never change the exit code.
pub(crate) fn run_hygiene_checks(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    _branch: &str,
) -> Vec<Finding> {
    let state = match crate::github::security::security_state(client, owner, repo) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let public = match crate::github::security::repo_is_public(client, owner, repo) {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    let languages = match crate::github::security::repo_languages(client, owner, repo) {
        Ok(l) => l,
        Err(_) => return Vec::new(),
    };
    off_findings(&state, public, &languages)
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
        assert_eq!(findings.len(), 5);
        for f in &findings {
            assert_eq!(f.level, Level::Warn);
            assert!(f.message.ends_with(" is off (ghscaff apply enables it)"));
        }
    }

    #[test]
    fn hygiene_stays_quiet_when_everything_is_on() {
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
        assert!(findings.is_empty());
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
}
