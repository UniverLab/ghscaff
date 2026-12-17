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

/// A security feature that answered 403 or 422 when read: the command
/// goes on without it, warning once with its name, status and reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadFeature {
    pub name: &'static str,
    pub status: u16,
    pub reason: String,
}

/// The result of reading every feature on its own: `state` holds what
/// was read, `unread` holds the features that answered 403/422.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecurityRead {
    pub state: SecurityState,
    pub unread: Vec<UnreadFeature>,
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
        &serde_json::json!({}),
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

/// The human reason GitHub gave, parsed from a `check_status` error of
/// the form `"{status} — {message}\n  API: {path}"`. Falls back to the
/// error's first line when it does not have that shape.
fn github_reason(err: &anyhow::Error) -> String {
    let text = format!("{err:#}");
    let after = text.split_once('—').map_or(text.as_str(), |(_, rest)| rest);
    let reason = after.lines().next().unwrap_or("").trim();
    if reason.is_empty() {
        text
    } else {
        reason.to_string()
    }
}

/// How a read error classifies: 404 means the feature is off, 403/422
/// means it could not be read, anything else (no network, bad token)
/// still stops the command.
enum FeatureRead {
    Off,
    Unread { status: u16, reason: String },
}

fn classify(err: anyhow::Error) -> Result<FeatureRead> {
    if is_not_found(&err) {
        Ok(FeatureRead::Off)
    } else if let Some(status) = status_in(&err) {
        Ok(FeatureRead::Unread {
            status,
            reason: github_reason(&err),
        })
    } else {
        Err(err)
    }
}

fn read_vuln(
    client: &GithubClient,
    owner: &str,
    repo: &str,
) -> Result<(bool, Option<UnreadFeature>)> {
    match client.get_status(&format!("/repos/{owner}/{repo}/vulnerability-alerts")) {
        Ok(204) => Ok((true, None)),
        Ok(404) => Ok((false, None)),
        // get_status carries no body, so no GitHub message is available;
        // the canonical `HTTP {status}` text stands in for the reason.
        Ok(status @ (403 | 422)) => Ok((
            false,
            Some(UnreadFeature {
                name: FEATURE_VULN_ALERTS,
                status,
                reason: format!("HTTP {status}"),
            }),
        )),
        // Any other status (401, 500, ...) is not "off": it stops the
        // command like every other non-403/404/422 error (req 5).
        Ok(other) => Err(anyhow::anyhow!(
            "{other} — unexpected response\n  API: repos/{owner}/{repo}/vulnerability-alerts"
        )),
        Err(e) => Err(e),
    }
}

fn read_fixes(
    client: &GithubClient,
    owner: &str,
    repo: &str,
) -> Result<(bool, Option<UnreadFeature>)> {
    match client.get::<FixesResponse>(&format!("/repos/{owner}/{repo}/automated-security-fixes")) {
        Ok(r) => Ok((r.enabled, None)),
        Err(e) => match classify(e)? {
            FeatureRead::Off => Ok((false, None)),
            FeatureRead::Unread { status, reason } => Ok((
                false,
                Some(UnreadFeature {
                    name: FEATURE_SECURITY_FIXES,
                    status,
                    reason,
                }),
            )),
        },
    }
}

fn read_repo(
    client: &GithubClient,
    owner: &str,
    repo: &str,
) -> Result<((bool, bool), Vec<UnreadFeature>)> {
    match client.get::<RepoSecurityResponse>(&format!("/repos/{owner}/{repo}")) {
        Ok(r) => match r.security_and_analysis {
            Some(a) => Ok((
                (
                    a.secret_scanning.status == "enabled",
                    a.secret_scanning_push_protection.status == "enabled",
                ),
                Vec::new(),
            )),
            None => Ok(((false, false), Vec::new())),
        },
        Err(e) => match classify(e)? {
            FeatureRead::Off => Ok(((false, false), Vec::new())),
            // One shared GET serves both features, so one refusal marks both.
            FeatureRead::Unread { status, reason } => Ok((
                (false, false),
                vec![
                    UnreadFeature {
                        name: FEATURE_SECRET_SCANNING,
                        status,
                        reason: reason.clone(),
                    },
                    UnreadFeature {
                        name: FEATURE_PUSH_PROTECTION,
                        status,
                        reason,
                    },
                ],
            )),
        },
    }
}

fn read_code(
    client: &GithubClient,
    owner: &str,
    repo: &str,
) -> Result<(bool, Option<UnreadFeature>)> {
    match client.get::<CodeScanningResponse>(&format!(
        "/repos/{owner}/{repo}/code-scanning/default-setup"
    )) {
        Ok(r) => Ok((r.state == "configured", None)),
        Err(e) => match classify(e)? {
            FeatureRead::Off => Ok((false, None)),
            FeatureRead::Unread { status, reason } => Ok((
                false,
                Some(UnreadFeature {
                    name: FEATURE_CODE_SCANNING,
                    status,
                    reason,
                }),
            )),
        },
    }
}

pub fn security_state(client: &GithubClient, owner: &str, repo: &str) -> Result<SecurityRead> {
    let (vulnerability_alerts, vuln_unread) = read_vuln(client, owner, repo)?;
    let (security_fixes, fixes_unread) = read_fixes(client, owner, repo)?;
    let ((secret_scanning, push_protection), mut repo_unread) = read_repo(client, owner, repo)?;
    let (code_scanning, code_unread) = read_code(client, owner, repo)?;
    let mut unread = Vec::new();
    unread.extend(vuln_unread);
    unread.extend(fixes_unread);
    unread.append(&mut repo_unread);
    unread.extend(code_unread);
    Ok(SecurityRead {
        state: SecurityState {
            vulnerability_alerts,
            security_fixes,
            secret_scanning,
            push_protection,
            code_scanning,
        },
        unread,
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
                println!("  ⚠ {name} skipped ({status}: {})", github_reason(&e));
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
                let reason = github_reason(&e);
                for n in names {
                    println!("  ⚠ {n} skipped ({status}: {reason})");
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
    let Ok(read) = security_state(client, owner, repo) else {
        println!("  ◆ Security: would enable as applicable");
        return;
    };
    let state = &read.state;
    let Ok(public) = repo_is_public(client, owner, repo) else {
        println!("  ◆ Security: would enable as applicable");
        return;
    };
    let Ok(languages) = repo_languages(client, owner, repo) else {
        println!("  ◆ Security: would enable as applicable");
        return;
    };
    let pending = pending_features(state, public, &languages);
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
/// One warning for a feature that could not be read: its name, the
/// status GitHub answered, and the reason GitHub gave.
fn unread_warning(unread: &UnreadFeature, dry_run: bool) {
    if dry_run {
        println!(
            "  [dry-run] ⚠ {} skipped ({}: {})",
            unread.name, unread.status, unread.reason
        );
    } else {
        println!(
            "  ⚠ {} skipped ({}: {})",
            unread.name, unread.status, unread.reason
        );
    }
}

fn is_read(unread: &[UnreadFeature], name: &str) -> bool {
    !unread.iter().any(|u| u.name == name)
}

pub fn ensure_all(client: &GithubClient, owner: &str, repo: &str, dry_run: bool) -> Result<()> {
    if dry_run {
        let read = security_state(client, owner, repo).unwrap_or_default();
        let public = repo_is_public(client, owner, repo).unwrap_or(true);
        let languages = repo_languages(client, owner, repo).unwrap_or_else(|_| {
            SUPPORTED_LANGUAGES
                .iter()
                .map(ToString::to_string)
                .collect()
        });
        for u in &read.unread {
            unread_warning(u, true);
        }
        for f in pending_features(&read.state, public, &languages) {
            if !is_read(&read.unread, f.name) {
                continue;
            }
            if let Some(reason) = f.skip_reason {
                print_skip(f.name, reason, true);
            } else if !f.enabled {
                println!("  [dry-run] would enable {}", f.name);
            }
        }
        return Ok(());
    }
    let read = security_state(client, owner, repo)?;
    let public = repo_is_public(client, owner, repo)?;
    let languages = repo_languages(client, owner, repo)?;
    for u in &read.unread {
        unread_warning(u, false);
    }
    let pending = pending_features(&read.state, public, &languages);
    let find = |name: &str| pending.iter().find(|f| f.name == name).unwrap();
    for f in pending.iter().filter(|f| is_read(&read.unread, f.name)) {
        if let Some(reason) = f.skip_reason {
            print_skip(f.name, reason, false);
        }
    }
    if is_read(&read.unread, FEATURE_VULN_ALERTS)
        && find(FEATURE_VULN_ALERTS).skip_reason.is_none()
        && !find(FEATURE_VULN_ALERTS).enabled
    {
        enable_one(FEATURE_VULN_ALERTS, || {
            enable_vulnerability_alerts(client, owner, repo)
        })?;
    }
    if is_read(&read.unread, FEATURE_SECURITY_FIXES)
        && find(FEATURE_SECURITY_FIXES).skip_reason.is_none()
        && !find(FEATURE_SECURITY_FIXES).enabled
    {
        enable_one(FEATURE_SECURITY_FIXES, || {
            enable_automated_security_fixes(client, owner, repo)
        })?;
    }
    let need_secret = is_read(&read.unread, FEATURE_SECRET_SCANNING)
        && find(FEATURE_SECRET_SCANNING).skip_reason.is_none()
        && !find(FEATURE_SECRET_SCANNING).enabled;
    let need_push = is_read(&read.unread, FEATURE_PUSH_PROTECTION)
        && find(FEATURE_PUSH_PROTECTION).skip_reason.is_none()
        && !find(FEATURE_PUSH_PROTECTION).enabled;
    live_secret_push(client, owner, repo, need_secret, need_push)?;
    if is_read(&read.unread, FEATURE_CODE_SCANNING)
        && find(FEATURE_CODE_SCANNING).skip_reason.is_none()
        && !find(FEATURE_CODE_SCANNING).enabled
    {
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
    fn automated_security_fixes_sends_no_keys() {
        let (url, log) = crate::github::test_utils::start_body_recording_mock_server(|_, _, _| {
            (200, "{}".to_string())
        });
        enable_automated_security_fixes(&mock_client(&url), "o", "r").unwrap();
        let calls = log.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![(
                "PUT".to_string(),
                "/repos/o/r/automated-security-fixes".to_string(),
                "{}".to_string()
            )]
        );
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
        let read = security_state(&client, "o", "r").unwrap();
        assert!(read.unread.is_empty());
        let state = &read.state;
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
        let read = security_state(&client, "o", "r").unwrap();
        assert!(read.unread.is_empty());
        let state = &read.state;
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

    /// A private repository whose code scanning read answers 403: every
    /// other feature reads normally, only code scanning is unread.
    fn code_scanning_forbidden_handler(method: &str, path: &str) -> (u16, String) {
        if method == "GET" && path.ends_with("/vulnerability-alerts") {
            return (404, String::new());
        }
        if method == "GET" && path.ends_with("/automated-security-fixes") {
            return (200, r#"{"enabled":false}"#.to_string());
        }
        if method == "GET" && path.ends_with("/languages") {
            return (200, r#"{"Rust":5}"#.to_string());
        }
        if method == "GET" && path.ends_with("/code-scanning/default-setup") {
            return (
                403,
                r#"{"message":"Code scanning is not enabled for this repository"}"#.to_string(),
            );
        }
        if method == "GET" {
            return (
                200,
                r#"{"full_name":"o/r","html_url":"https://example.com/o/r","default_branch":"main","private":true,"security_and_analysis":{"secret_scanning":{"status":"disabled"},"secret_scanning_push_protection":{"status":"disabled"}}}"#
                    .to_string(),
            );
        }
        (200, r#"{}"#.to_string())
    }

    #[test]
    fn forbidden_code_scanning_read_marks_only_it_unread() {
        let (url, _) = start_recording_mock_server(code_scanning_forbidden_handler);
        let client = mock_client(&url);
        let read = security_state(&client, "o", "r").unwrap();
        assert!(!read.state.vulnerability_alerts);
        assert!(!read.state.security_fixes);
        assert!(!read.state.code_scanning);
        assert_eq!(read.unread.len(), 1);
        let unread = &read.unread[0];
        assert_eq!(unread.name, FEATURE_CODE_SCANNING);
        assert_eq!(unread.status, 403);
        assert!(
            unread.reason.contains("Code scanning is not enabled"),
            "unexpected reason: {}",
            unread.reason
        );
    }

    #[test]
    fn ensure_all_with_forbidden_code_scanning_enables_the_rest() {
        let (url, log) = start_recording_mock_server(code_scanning_forbidden_handler);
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
        assert!(
            !calls
                .iter()
                .any(|(m, p)| m == "PATCH" && p == "/repos/o/r/code-scanning/default-setup"),
            "a refused feature must never be enabled: {calls:?}"
        );
    }

    #[test]
    fn unexpected_vuln_status_stops_instead_of_reading_off() {
        let (url, _) = start_recording_mock_server(|method, path| {
            if method == "GET" && path.ends_with("/vulnerability-alerts") {
                return (500, r#"{"message":"Internal Server Error"}"#.to_string());
            }
            code_scanning_forbidden_handler(method, path)
        });
        let client = mock_client(&url);
        let result = security_state(&client, "o", "r");
        assert!(
            result.is_err(),
            "a 500 read must stop the command, got {result:?}"
        );
    }

    #[test]
    fn server_error_on_enable_stops_instead_of_warning() {
        let (url, _) = start_recording_mock_server(|method, path| {
            if method == "PUT" && path.ends_with("/vulnerability-alerts") {
                return (500, r#"{"message":"Internal Server Error"}"#.to_string());
            }
            code_scanning_forbidden_handler(method, path)
        });
        let client = mock_client(&url);
        let result = ensure_all(&client, "o", "r", false);
        assert!(
            result.is_err(),
            "a 500 enable must stop the command, got {result:?}"
        );
    }
}
