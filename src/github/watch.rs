//! Repository watch subscriptions.
//!
//! GitHub does not subscribe a user to a repository created inside an
//! organisation, so issues and pull requests opened there go unseen.
//! ghscaff subscribes the authenticated user to every repository it
//! creates or configures; `doctor` reports a repository that is not
//! watched.

use anyhow::Result;
use serde::Deserialize;

use super::client::GithubClient;

#[derive(Deserialize, Default)]
struct Subscription {
    #[serde(default)]
    subscribed: bool,
    #[serde(default)]
    ignored: bool,
}

/// The `PUT /repos/{owner}/{repo}/subscription` body: watch everything,
/// ignore nothing.
pub fn subscription_body() -> serde_json::Value {
    serde_json::json!({"subscribed": true, "ignored": false})
}

fn subscription_path(owner: &str, repo: &str) -> String {
    format!("/repos/{owner}/{repo}/subscription")
}

/// Subscribe the authenticated user to `owner/repo`.
pub fn subscribe(client: &GithubClient, owner: &str, repo: &str) -> Result<()> {
    client.put_no_response(&subscription_path(owner, repo), &subscription_body())
}

/// Whether the authenticated user watches `owner/repo`: `subscribed` with
/// `ignored` off. A 404 (no subscription at all) counts as not watched;
/// any other error is returned.
pub fn is_watched(client: &GithubClient, owner: &str, repo: &str) -> Result<bool> {
    match client.get::<Subscription>(&subscription_path(owner, repo)) {
        Ok(s) => Ok(s.subscribed && !s.ignored),
        Err(e) if super::security::is_not_found(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The HTTP status carried by a `GithubClient` error, if any. It scans
/// digit-runs for an exact 3-digit code instead of a substring search so
/// a repository or message that merely contains those digits (for example
/// a repo named `issue-403-notes`) is never mistaken for a status.
fn status_code(err: &anyhow::Error) -> Option<u16> {
    format!("{err:#}")
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| tok.len() == 3)
        .filter_map(|tok| tok.parse::<u16>().ok())
        .find(|n| matches!(n, 400 | 401 | 403 | 404 | 422))
}

/// Short status text for warnings: the 3-digit code when the error carries
/// one, otherwise the full message.
pub(crate) fn status_text(err: &anyhow::Error) -> String {
    match status_code(err) {
        Some(n) => n.to_string(),
        None => format!("{err:#}"),
    }
}

/// Subscribe to `owner/repo` unless already watched or `--no-watch` was
/// given. Never fails: a failed check or subscription prints
/// `⚠ Watch skipped (<status>)` and the run continues. Returns whether
/// the repository is watched afterwards.
pub fn ensure_watched(client: &GithubClient, owner: &str, repo: &str, no_watch: bool) -> bool {
    if no_watch {
        return false;
    }
    match is_watched(client, owner, repo) {
        Ok(true) => {
            println!("  ✓ Already watching");
            true
        }
        Ok(false) => match subscribe(client, owner, repo) {
            Ok(()) => {
                println!("  ✓ Watching {owner}/{repo}");
                true
            }
            Err(e) => {
                println!("  ⚠ Watch skipped ({})", status_text(&e));
                false
            }
        },
        Err(e) => {
            println!("  ⚠ Watch skipped ({})", status_text(&e));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_recording_mock_server};

    fn watched_body() -> String {
        r#"{"subscribed":true,"ignored":false}"#.to_string()
    }

    #[test]
    fn subscription_body_watches_everything_and_ignores_nothing() {
        assert_eq!(
            subscription_body(),
            serde_json::json!({"subscribed": true, "ignored": false})
        );
    }

    #[test]
    fn subscribe_puts_to_the_exact_subscription_path() {
        let (url, log) = start_recording_mock_server(|_, _| (200, watched_body()));
        let client = mock_client(&url);
        subscribe(&client, "o", "r").unwrap();
        let calls = log.lock().unwrap().clone();
        assert!(calls.contains(&("PUT".to_string(), "/repos/o/r/subscription".to_string())));
    }

    #[test]
    fn is_watched_is_true_when_subscribed_and_not_ignored() {
        let (url, _) = start_recording_mock_server(|_, _| (200, watched_body()));
        let client = mock_client(&url);
        assert!(is_watched(&client, "o", "r").unwrap());
    }

    #[test]
    fn is_watched_is_false_on_404() {
        let (url, _) =
            start_recording_mock_server(|_, _| (404, r#"{"message":"Not Found"}"#.to_string()));
        let client = mock_client(&url);
        assert!(!is_watched(&client, "o", "r").unwrap());
    }

    #[test]
    fn is_watched_is_false_when_ignored() {
        let (url, _) = start_recording_mock_server(|_, _| {
            (200, r#"{"subscribed":true,"ignored":true}"#.to_string())
        });
        let client = mock_client(&url);
        assert!(!is_watched(&client, "o", "r").unwrap());
    }

    #[test]
    fn is_watched_is_false_when_not_subscribed() {
        let (url, _) = start_recording_mock_server(|_, _| {
            (200, r#"{"subscribed":false,"ignored":false}"#.to_string())
        });
        let client = mock_client(&url);
        assert!(!is_watched(&client, "o", "r").unwrap());
    }

    #[test]
    fn ensure_watched_sends_no_put_when_already_watched() {
        let (url, log) = start_recording_mock_server(|_, _| (200, watched_body()));
        let client = mock_client(&url);
        assert!(ensure_watched(&client, "o", "r", false));
        let calls = log.lock().unwrap().clone();
        assert!(calls
            .iter()
            .any(|(m, p)| m == "GET" && p == "/repos/o/r/subscription"));
        assert!(!calls.iter().any(|(m, _)| m == "PUT"));
    }

    #[test]
    fn ensure_watched_replaces_an_ignored_subscription() {
        let (url, log) = start_recording_mock_server(|method, _| {
            if method == "GET" {
                return (200, r#"{"subscribed":true,"ignored":true}"#.to_string());
            }
            (200, watched_body())
        });
        let client = mock_client(&url);
        assert!(ensure_watched(&client, "o", "r", false));
        let calls = log.lock().unwrap().clone();
        assert!(calls.contains(&("PUT".to_string(), "/repos/o/r/subscription".to_string())));
    }

    #[test]
    fn ensure_watched_warns_and_returns_false_on_403() {
        let (url, log) = start_recording_mock_server(|method, _| {
            if method == "GET" {
                return (200, r#"{"subscribed":false,"ignored":false}"#.to_string());
            }
            (403, r#"{"message":"Forbidden"}"#.to_string())
        });
        let client = mock_client(&url);
        assert!(!ensure_watched(&client, "o", "r", false));
        let calls = log.lock().unwrap().clone();
        assert!(calls.iter().any(|(m, _)| m == "PUT"));
    }

    #[test]
    fn ensure_watched_sends_nothing_with_no_watch() {
        let (url, log) = start_recording_mock_server(|_, _| (200, watched_body()));
        let client = mock_client(&url);
        assert!(!ensure_watched(&client, "o", "r", true));
        assert!(log.lock().unwrap().is_empty());
    }
}
