use anyhow::Result;
use serde::Deserialize;
use std::collections::HashMap;

use super::client::GithubClient;

pub const FEATURE_VULN_ALERTS: &str = "vulnerability alerts";
pub const FEATURE_SECURITY_FIXES: &str = "automated security fixes";
pub const FEATURE_SECRET_SCANNING: &str = "secret scanning";
pub const FEATURE_PUSH_PROTECTION: &str = "push protection";
pub const FEATURE_CODE_SCANNING: &str = "code scanning";

const REASON_PRIVATE: &str = "private repository";
const REASON_LANGUAGE: &str = "no supported language";

const SUPPORTED_LANGUAGES: &[&str] = &[
    "C",
    "C++",
    "C#",
    "Go",
    "Java",
    "Kotlin",
    "JavaScript",
    "TypeScript",
    "Python",
    "Ruby",
    "Swift",
    "Rust",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecurityState {
    pub vulnerability_alerts: bool,
    pub security_fixes: bool,
    pub secret_scanning: bool,
    pub push_protection: bool,
    pub code_scanning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFeature {
    pub name: &'static str,
    pub enabled: bool,
    pub skip_reason: Option<&'static str>,
}

#[derive(Deserialize, Default)]
struct FixesResponse {
    #[serde(default)]
    enabled: bool,
}

#[derive(Deserialize, Default)]
struct StatusBlock {
    #[serde(default)]
    status: String,
}

#[derive(Deserialize, Default)]
struct SecurityAnalysis {
    #[serde(default)]
    secret_scanning: StatusBlock,
    #[serde(default)]
    secret_scanning_push_protection: StatusBlock,
}

#[derive(Deserialize, Default)]
struct RepoSecurityResponse {
    #[serde(default)]
    security_and_analysis: Option<SecurityAnalysis>,
}

#[derive(Deserialize, Default)]
struct CodeScanningResponse {
    #[serde(default)]
    state: String,
}

/// The HTTP status carried by a `GithubClient` error, if any. It scans
/// digit-runs for an exact 3-digit code instead of a substring search so
/// a repository or message that merely contains those digits (for example
/// a repo named `issue-404-notes`) is never mistaken for a status.
fn http_status(err: &anyhow::Error) -> Option<u16> {
    format!("{err:#}")
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| tok.len() == 3)
        .filter_map(|tok| tok.parse::<u16>().ok())
        .find(|n| matches!(n, 403 | 404 | 422))
}

pub(crate) fn is_not_found(err: &anyhow::Error) -> bool {
    http_status(err) == Some(404)
}

fn status_in(err: &anyhow::Error) -> Option<u16> {
    match http_status(err) {
        Some(s @ (403 | 422)) => Some(s),
        _ => None,
    }
}

pub fn enable_vulnerability_alerts(client: &GithubClient, owner: &str, repo: &str) -> Result<()> {
    client.put_no_response(
        &format!("/repos/{owner}/{repo}/vulnerability-alerts"),
        &serde_json::json!({}),
    )
}

pub fn enable_automated_security_fixes(
    client: &GithubClient,
    owner: &str,
    repo: &str,
) -> Result<()> {
    client.put_no_response(
        &format!("/repos/{owner}/{repo}/automated-security-fixes"),
        &serde_json::json!({"enabled": true}),
    )
}

pub fn enable_secret_scanning(client: &GithubClient, owner: &str, repo: &str) -> Result<()> {
    let body = serde_json::json!({
        "security_and_analysis": {
            "secret_scanning": {"status": "enabled"},
            "secret_scanning_push_protection": {"status": "enabled"},
        }
    });
    let _: serde_json::Value = client.patch(&format!("/repos/{owner}/{repo}"), &body)?;
    Ok(())
}

pub fn enable_code_scanning(client: &GithubClient, owner: &str, repo: &str) -> Result<()> {
    let body = serde_json::json!({"state": "configured", "query_suite": "default"});
    let _: serde_json::Value = client.patch(
        &format!("/repos/{owner}/{repo}/code-scanning/default-setup"),
        &body,
    )?;
    Ok(())
}

pub fn repo_is_public(client: &GithubClient, owner: &str, repo: &str) -> Result<bool> {
    let r: super::repo::Repo = client.get(&format!("/repos/{owner}/{repo}"))?;
    Ok(!r.private)
}

pub fn repo_languages(client: &GithubClient, owner: &str, repo: &str) -> Result<Vec<String>> {
    let langs: HashMap<String, u64> = client.get(&format!("/repos/{owner}/{repo}/languages"))?;
    Ok(langs.into_keys().collect())
}

fn has_supported_language(languages: &[String]) -> bool {
    languages
        .iter()
        .any(|l| SUPPORTED_LANGUAGES.contains(&l.as_str()))
}

pub fn pending_features(
    state: &SecurityState,
    public: bool,
    languages: &[String],
) -> Vec<PendingFeature> {
    let code_applies = has_supported_language(languages);
    vec![
        PendingFeature {
            name: FEATURE_VULN_ALERTS,
            enabled: state.vulnerability_alerts,
            skip_reason: None,
        },
        PendingFeature {
            name: FEATURE_SECURITY_FIXES,
            enabled: state.security_fixes,
            skip_reason: None,
        },
        PendingFeature {
            name: FEATURE_SECRET_SCANNING,
            enabled: state.secret_scanning,
            skip_reason: (!public).then_some(REASON_PRIVATE),
        },
        PendingFeature {
            name: FEATURE_PUSH_PROTECTION,
            enabled: state.push_protection,
            skip_reason: (!public).then_some(REASON_PRIVATE),
        },
        PendingFeature {
            name: FEATURE_CODE_SCANNING,
            enabled: state.code_scanning,
            skip_reason: (!code_applies).then_some(REASON_LANGUAGE),
        },
    ]
}

pub fn security_state(client: &GithubClient, owner: &str, repo: &str) -> Result<SecurityState> {
    let vulnerability_alerts = client
        .get_status(&format!("/repos/{owner}/{repo}/vulnerability-alerts"))
        .map(|s| s == 204)?;

    let security_fixes = match client
        .get::<FixesResponse>(&format!("/repos/{owner}/{repo}/automated-security-fixes"))
    {
        Ok(r) => r.enabled,
        Err(e) if is_not_found(&e) => false,
        Err(e) => return Err(e),
    };

    let (secret_scanning, push_protection) =
        match client.get::<RepoSecurityResponse>(&format!("/repos/{owner}/{repo}")) {
            Ok(r) => match r.security_and_analysis {
                Some(a) => (
                    a.secret_scanning.status == "enabled",
                    a.secret_scanning_push_protection.status == "enabled",
                ),
                None => (false, false),
            },
            Err(e) if is_not_found(&e) => (false, false),
            Err(e) => return Err(e),
        };

    let code_scanning = match client.get::<CodeScanningResponse>(&format!(
        "/repos/{owner}/{repo}/code-scanning/default-setup"
    )) {
        Ok(r) => r.state == "configured",
        Err(e) if is_not_found(&e) => false,
        Err(e) => return Err(e),
    };

    Ok(SecurityState {
        vulnerability_alerts,
        security_fixes,
        secret_scanning,
        push_protection,
        code_scanning,
    })
}

fn print_skip(name: &str, reason: &str, dry_run: bool) {
    if dry_run {
        println!("  [dry-run] ℹ {name} skipped ({reason})");
    } else {
        println!("  ℹ {name} skipped ({reason})");
    }
}

fn enable_one(name: &'static str, run: impl FnOnce() -> Result<()>) -> Result<()> {
    match run() {
        Ok(()) => {
            println!("  ✓ {name} enabled");
            Ok(())
        }
        Err(e) => {
            if let Some(status) = status_in(&e) {
                println!("  ⚠ {name} skipped ({status})");
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

fn live_secret_push(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    need_secret: bool,
    need_push: bool,
) -> Result<()> {
    if !need_secret && !need_push {
        return Ok(());
    }
    let names: Vec<&str> = [
        need_secret.then_some(FEATURE_SECRET_SCANNING),
        need_push.then_some(FEATURE_PUSH_PROTECTION),
    ]
    .into_iter()
    .flatten()
    .collect();
    match enable_secret_scanning(client, owner, repo) {
        Ok(()) => {
            for n in names {
                println!("  ✓ {n} enabled");
            }
            Ok(())
        }
        Err(e) => {
            if let Some(status) = status_in(&e) {
                for n in names {
                    println!("  ⚠ {n} skipped ({status})");
                }
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

/// One-line Security summary for the `apply` preview. Best-effort:
/// unreadable state prints the generic line so the preview never fails.
pub fn preview_line(client: &GithubClient, owner: &str, repo: &str) {
    let Ok(state) = security_state(client, owner, repo) else {
        println!("  ◆ Security: would enable as applicable");
        return;
    };
    let Ok(public) = repo_is_public(client, owner, repo) else {
        println!("  ◆ Security: would enable as applicable");
        return;
    };
    let Ok(languages) = repo_languages(client, owner, repo) else {
        println!("  ◆ Security: would enable as applicable");
        return;
    };
    let pending = pending_features(&state, public, &languages);
    let off: Vec<&str> = pending
        .iter()
        .filter(|f| f.skip_reason.is_none() && !f.enabled)
        .map(|f| f.name)
        .collect();
    if off.is_empty() {
        println!("  ◆ Security: all enabled");
    } else {
        println!("  ◆ Security: would enable {}", off.join(", "));
    }
}

/// Enable every applicable-but-off feature. Shared by `apply` and the
/// wizard so both behave identically. In dry-run no PUT/PATCH runs; the
/// plan lists what would be enabled.
pub fn ensure_all(client: &GithubClient, owner: &str, repo: &str, dry_run: bool) -> Result<()> {
    if dry_run {
        let state = security_state(client, owner, repo).unwrap_or_default();
        let public = repo_is_public(client, owner, repo).unwrap_or(true);
        let languages = repo_languages(client, owner, repo).unwrap_or_else(|_| {
            SUPPORTED_LANGUAGES
                .iter()
                .map(ToString::to_string)
                .collect()
        });
        for f in pending_features(&state, public, &languages) {
            if let Some(reason) = f.skip_reason {
                print_skip(f.name, reason, true);
            } else if !f.enabled {
                println!("  [dry-run] would enable {}", f.name);
            }
        }
        return Ok(());
    }
    let state = security_state(client, owner, repo)?;
    let public = repo_is_public(client, owner, repo)?;
    let languages = repo_languages(client, owner, repo)?;
    let pending = pending_features(&state, public, &languages);
    let find = |name: &str| pending.iter().find(|f| f.name == name).unwrap();
    for f in &pending {
        if let Some(reason) = f.skip_reason {
            print_skip(f.name, reason, false);
        }
    }
    if find(FEATURE_VULN_ALERTS).skip_reason.is_none() && !find(FEATURE_VULN_ALERTS).enabled {
        enable_one(FEATURE_VULN_ALERTS, || {
            enable_vulnerability_alerts(client, owner, repo)
        })?;
    }
    if find(FEATURE_SECURITY_FIXES).skip_reason.is_none() && !find(FEATURE_SECURITY_FIXES).enabled {
        enable_one(FEATURE_SECURITY_FIXES, || {
            enable_automated_security_fixes(client, owner, repo)
        })?;
    }
    let need_secret = find(FEATURE_SECRET_SCANNING).skip_reason.is_none()
        && !find(FEATURE_SECRET_SCANNING).enabled;
    let need_push = find(FEATURE_PUSH_PROTECTION).skip_reason.is_none()
        && !find(FEATURE_PUSH_PROTECTION).enabled;
    live_secret_push(client, owner, repo, need_secret, need_push)?;
    if find(FEATURE_CODE_SCANNING).skip_reason.is_none() && !find(FEATURE_CODE_SCANNING).enabled {
        enable_one(FEATURE_CODE_SCANNING, || {
            enable_code_scanning(client, owner, repo)
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_recording_mock_server};

    fn full_on_handler(method: &str, path: &str) -> (u16, String) {
        match (method, path) {
            ("GET", p) if p.ends_with("/vulnerability-alerts") => (204, String::new()),
            ("GET", p) if p.ends_with("/automated-security-fixes") => {
                (200, r#"{"enabled":true}"#.to_string())
            }
            ("GET", p) if p.ends_with("/languages") => (200, r#"{"Rust":10}"#.to_string()),
            ("GET", p) if p.ends_with("/code-scanning/default-setup") => {
                (200, r#"{"state":"configured"}"#.to_string())
            }
            ("GET", _) => (
                200,
                r#"{"full_name":"o/r","html_url":"https://example.com/o/r","default_branch":"main","security_and_analysis":{"secret_scanning":{"status":"enabled"},"secret_scanning_push_protection":{"status":"enabled"}},"private":false}"#
                    .to_string(),
            ),
            _ => (200, r#"{}"#.to_string()),
        }
    }

    #[test]
    fn enable_calls_hit_exact_methods_and_paths() {
        let (url, log) = start_recording_mock_server(|_, _| (200, r#"{}"#.to_string()));
        let client = mock_client(&url);
        enable_vulnerability_alerts(&client, "o", "r").unwrap();
        enable_automated_security_fixes(&client, "o", "r").unwrap();
        enable_secret_scanning(&client, "o", "r").unwrap();
        enable_code_scanning(&client, "o", "r").unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(calls.contains(&(
            "PUT".to_string(),
            "/repos/o/r/vulnerability-alerts".to_string()
        )));
        assert!(calls.contains(&(
            "PUT".to_string(),
            "/repos/o/r/automated-security-fixes".to_string()
        )));
        assert!(calls.contains(&("PATCH".to_string(), "/repos/o/r".to_string())));
        assert!(calls.contains(&(
            "PATCH".to_string(),
            "/repos/o/r/code-scanning/default-setup".to_string()
        )));
    }

    #[test]
    fn security_state_parses_every_field() {
        let (url, _) = start_recording_mock_server(full_on_handler);
        let client = mock_client(&url);
        let state = security_state(&client, "o", "r").unwrap();
        assert!(state.vulnerability_alerts);
        assert!(state.security_fixes);
        assert!(state.secret_scanning);
        assert!(state.push_protection);
        assert!(state.code_scanning);
    }

    #[test]
    fn private_repo_skips_secret_scanning_and_push_protection() {
        let state = SecurityState::default();
        let pending = pending_features(&state, false, &["Rust".to_string()]);
        let secret = pending
            .iter()
            .find(|f| f.name == FEATURE_SECRET_SCANNING)
            .unwrap();
        let push = pending
            .iter()
            .find(|f| f.name == FEATURE_PUSH_PROTECTION)
            .unwrap();
        assert_eq!(secret.skip_reason, Some("private repository"));
        assert_eq!(push.skip_reason, Some("private repository"));
        let alerts = pending
            .iter()
            .find(|f| f.name == FEATURE_VULN_ALERTS)
            .unwrap();
        assert_eq!(alerts.skip_reason, None);
    }

    #[test]
    fn shell_only_repo_skips_code_scanning() {
        let state = SecurityState::default();
        let pending = pending_features(&state, true, &["Shell".to_string()]);
        let code = pending
            .iter()
            .find(|f| f.name == FEATURE_CODE_SCANNING)
            .unwrap();
        assert_eq!(code.skip_reason, Some("no supported language"));
        let secret = pending
            .iter()
            .find(|f| f.name == FEATURE_SECRET_SCANNING)
            .unwrap();
        assert_eq!(secret.skip_reason, None);
    }

    #[test]
    fn forbidden_on_one_feature_warns_and_next_still_runs() {
        let (url, log) = start_recording_mock_server(|method, path| {
            if method == "PUT" && path.ends_with("/vulnerability-alerts") {
                return (403, r#"{"message":"Forbidden"}"#.to_string());
            }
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
        });
        let client = mock_client(&url);
        ensure_all(&client, "o", "r", false).unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(calls.contains(&(
            "PUT".to_string(),
            "/repos/o/r/vulnerability-alerts".to_string()
        )));
        assert!(calls.contains(&(
            "PUT".to_string(),
            "/repos/o/r/automated-security-fixes".to_string()
        )));
        // The 403 on the first feature must not stop the rest of the step.
        assert!(calls.contains(&("PATCH".to_string(), "/repos/o/r".to_string())));
        assert!(calls.contains(&(
            "PATCH".to_string(),
            "/repos/o/r/code-scanning/default-setup".to_string()
        )));
    }

    #[test]
    fn security_state_parses_mixed_fields_independently() {
        let (url, _) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/vulnerability-alerts") {
                return (404, String::new());
            }
            if method == "GET" && path.ends_with("/automated-security-fixes") {
                return (200, r#"{"enabled":true}"#.to_string());
            }
            if method == "GET" && path.ends_with("/languages") {
                return (200, r#"{"Rust":5}"#.to_string());
            }
            if method == "GET" && path.ends_with("/code-scanning/default-setup") {
                return (200, r#"{"state":"disabled"}"#.to_string());
            }
            if method == "GET" {
                return (
                    200,
                    r#"{"full_name":"o/r","html_url":"https://example.com/o/r","default_branch":"main","private":false,"security_and_analysis":{"secret_scanning":{"status":"enabled"},"secret_scanning_push_protection":{"status":"disabled"}}}"#
                        .to_string(),
                );
            }
            (200, r#"{}"#.to_string())
        });
        let client = mock_client(&url);
        let state = security_state(&client, "o", "r").unwrap();
        assert!(!state.vulnerability_alerts);
        assert!(state.security_fixes);
        assert!(state.secret_scanning);
        assert!(!state.push_protection);
        assert!(!state.code_scanning);
    }

    #[test]
    fn private_repo_ensure_all_skips_secret_push_writes() {
        let (url, log) = start_recording_mock_server(|method, path| {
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
                    r#"{"full_name":"o/r","html_url":"https://example.com/o/r","default_branch":"main","private":true,"security_and_analysis":{"secret_scanning":{"status":"disabled"},"secret_scanning_push_protection":{"status":"disabled"}}}"#
                        .to_string(),
                );
            }
            (200, r#"{}"#.to_string())
        });
        let client = mock_client(&url);
        ensure_all(&client, "o", "r", false).unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(
            !calls.iter().any(|(m, p)| m == "PATCH" && p == "/repos/o/r"),
            "private repos must not PATCH secret scanning: {calls:?}"
        );
        assert!(calls.contains(&(
            "PUT".to_string(),
            "/repos/o/r/vulnerability-alerts".to_string()
        )));
        assert!(calls.contains(&(
            "PATCH".to_string(),
            "/repos/o/r/code-scanning/default-setup".to_string()
        )));
    }

    #[test]
    fn shell_only_repo_ensure_all_skips_code_scanning_write() {
        let (url, log) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/vulnerability-alerts") {
                return (404, String::new());
            }
            if method == "GET" && path.ends_with("/automated-security-fixes") {
                return (404, r#"{"message":"Not Found"}"#.to_string());
            }
            if method == "GET" && path.ends_with("/languages") {
                return (200, r#"{"Shell":5}"#.to_string());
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
        });
        let client = mock_client(&url);
        ensure_all(&client, "o", "r", false).unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(
            !calls
                .iter()
                .any(|(m, p)| m == "PATCH" && p == "/repos/o/r/code-scanning/default-setup"),
            "Shell-only repos must not PATCH code scanning: {calls:?}"
        );
        assert!(calls.contains(&("PATCH".to_string(), "/repos/o/r".to_string())));
    }

    #[test]
    fn dry_run_makes_no_writes() {
        let (url, log) = start_recording_mock_server(|method, path| {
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
        });
        let client = mock_client(&url);
        ensure_all(&client, "o", "r", true).unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(!calls.iter().any(|(m, _)| m == "PUT" || m == "PATCH"));
    }
}
