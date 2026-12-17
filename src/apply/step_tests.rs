//! Step-function tests for `super` (see `src/apply.rs`).
//!
//! Every `*_step` helper is driven against the recording mock server and
//! asserts the exact `(method, path)` pairs it issues on the success path,
//! plus the error/guard branches. Prompt-touching wrappers are covered
//! through their prompt-free cores (`collect_team_access_after`,
//! `select_team_access`, `apply_changes`, `apply_confirmed`): under a
//! non-TTY stdin every `inquire` prompt returns `Err`, so run the suite as
//! `cargo test </dev/null`.

use super::*;
use crate::github::test_utils::{
    env_lock, mock_client, start_body_recording_mock_server, start_recording_mock_server,
};
use std::sync::{Arc, Mutex};

type CallLog = Arc<Mutex<Vec<(String, String)>>>;

fn target_for(url: &str) -> ApplyTarget {
    ApplyTarget {
        client: mock_client(url),
        owner: "owner".into(),
        repo_name: "repo".into(),
        passphrase: String::new(),
        no_watch: false,
    }
}

fn ctx_without_develop() -> ApplyContext {
    ApplyContext {
        owner: "owner".into(),
        repo: "repo".into(),
        current_labels: vec![],
        has_develop: false,
        branch_protection_enabled: false,
        has_ci_workflow: false,
        current_topics: vec![],
    }
}

fn snapshot(log: &CallLog) -> Vec<(String, String)> {
    log.lock().unwrap().clone()
}

fn has_call(log: &CallLog, method: &str, path_part: &str) -> bool {
    snapshot(log)
        .iter()
        .any(|(m, p)| m == method && p.contains(path_part))
}

fn count_calls(log: &CallLog, method: &str, path_part: &str) -> usize {
    snapshot(log)
        .iter()
        .filter(|(m, p)| m == method && p.contains(path_part))
        .count()
}

fn has_put(log: &CallLog) -> bool {
    snapshot(log).iter().any(|(m, _)| m == "PUT")
}

fn not_found() -> (u16, String) {
    (404, r#"{"message":"Not Found"}"#.to_string())
}

// ── apply_labels_step ─────────────────────────────────────────────

#[test]
fn apply_labels_step_creates_standard_labels() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path.contains("/labels?per_page=100") {
            (200, "[]".to_string())
        } else if method == "POST" && path.ends_with("/labels") {
            (
                201,
                r#"{"name":"x","color":"000000","description":"x"}"#.to_string(),
            )
        } else {
            not_found()
        }
    });
    let target = target_for(&url);
    apply_labels_step(&target).unwrap();
    assert!(has_call(
        &log,
        "GET",
        "/repos/owner/repo/labels?per_page=100"
    ));
    assert_eq!(count_calls(&log, "POST", "/repos/owner/repo/labels"), 7);
}

#[test]
fn apply_labels_step_propagates_list_error() {
    let (url, log) =
        start_recording_mock_server(|_, _| (500, r#"{"message":"Server Error"}"#.to_string()));
    let target = target_for(&url);
    assert!(apply_labels_step(&target).is_err());
    assert!(has_call(&log, "GET", "/repos/owner/repo/labels"));
}

// ── protect_one_branch ────────────────────────────────────────────

fn branch_protection_handler(put_status: u16) -> impl Fn(&str, &str) -> (u16, String) {
    move |method, path| {
        if method == "GET" && path.contains("/git/ref/heads/main") {
            (
                200,
                r#"{"ref":"refs/heads/main","object":{"sha":"abc123"}}"#.to_string(),
            )
        } else if method == "PUT" && path.contains("/branches/main/protection") {
            (put_status, "{}".to_string())
        } else {
            not_found()
        }
    }
}

#[test]
fn protect_one_branch_puts_protection() {
    let (url, log) = start_recording_mock_server(branch_protection_handler(200));
    let target = target_for(&url);
    protection::protect_one_branch(&target, "main", &required_contexts_for(&target), false)
        .unwrap();
    assert!(has_call(
        &log,
        "GET",
        "/repos/owner/repo/git/ref/heads/main"
    ));
    assert!(has_call(
        &log,
        "PUT",
        "/repos/owner/repo/branches/main/protection"
    ));
}

#[test]
fn protect_one_branch_survives_error() {
    let (url, log) = start_recording_mock_server(branch_protection_handler(500));
    let target = target_for(&url);
    protection::protect_one_branch(&target, "main", &required_contexts_for(&target), false)
        .unwrap();
    assert!(has_call(
        &log,
        "PUT",
        "/repos/owner/repo/branches/main/protection"
    ));
}

fn signing_handler(signing_status: u16) -> impl Fn(&str, &str) -> (u16, String) {
    move |method, path| {
        if method == "GET" && path.contains("/git/ref/heads/main") {
            (
                200,
                r#"{"ref":"refs/heads/main","object":{"sha":"abc123"}}"#.to_string(),
            )
        } else if method == "PUT" && path.contains("/branches/main/protection") {
            (200, "{}".to_string())
        } else if method == "POST" && path.contains("/required_signatures") {
            (signing_status, "{}".to_string())
        } else if method == "GET" && path == "/repos/owner/repo" {
            (
                200,
                r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":[]}"#.to_string(),
            )
        } else if method == "PUT" && path.contains("/topics") {
            (200, r#"{"names":["github","scaffold"]}"#.to_string())
        } else {
            not_found()
        }
    }
}

#[test]
fn protect_one_branch_posts_required_signatures_for_main() {
    let (url, log) = start_recording_mock_server(signing_handler(200));
    let target = target_for(&url);
    protection::protect_one_branch(&target, "main", &required_contexts_for(&target), false)
        .unwrap();
    assert!(has_call(
        &log,
        "POST",
        "/repos/owner/repo/branches/main/protection/required_signatures"
    ));
}

#[test]
fn protect_one_branch_flag_sends_nothing() {
    let (url, log) = start_recording_mock_server(signing_handler(200));
    let target = target_for(&url);
    protection::protect_one_branch(&target, "main", &required_contexts_for(&target), true).unwrap();
    assert!(
        !snapshot(&log)
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("required_signatures")),
        "no signing request with --no-signed-commits: {:?}",
        snapshot(&log)
    );
    assert!(
        has_call(&log, "PUT", "/repos/owner/repo/branches/main/protection"),
        "branch protection still applies with --no-signed-commits: {:?}",
        snapshot(&log)
    );
}

#[test]
fn protect_one_branch_skipped_protection_sends_no_signing() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path.contains("/git/ref/heads/main") {
            (
                200,
                r#"{"ref":"refs/heads/main","object":{"sha":"abc123"}}"#.to_string(),
            )
        } else if method == "PUT" && path.contains("/branches/main/protection") {
            (403, r#"{"message":"Forbidden"}"#.to_string())
        } else {
            not_found()
        }
    });
    let target = target_for(&url);
    protection::protect_one_branch(&target, "main", &required_contexts_for(&target), false)
        .unwrap();
    assert!(
        !snapshot(&log)
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("required_signatures")),
        "no signing request when protection was skipped: {:?}",
        snapshot(&log)
    );
}

#[test]
fn protect_one_branch_signing_forbidden_continues_to_later_steps() {
    let (url, log) = start_recording_mock_server(signing_handler(403));
    let target = target_for(&url);
    protection::protect_one_branch(&target, "main", &required_contexts_for(&target), false)
        .unwrap();
    apply_topics_step(&target).unwrap();
    assert!(has_call(
        &log,
        "POST",
        "/repos/owner/repo/branches/main/protection/required_signatures"
    ));
    assert!(has_call(&log, "PUT", "/repos/owner/repo/topics"));
}

// ── gitflow develop protection (apply_confirmed) ────────────────────

const GITFLOW_CI_YML: &str =
    "name: CI\non: push\njobs:\n  build:\n    uses: ./.github/workflows/reusable.yml\n";
const GITFLOW_REUSABLE_YML: &str =
    "name: reusable\non: workflow_call\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n";

/// File response for a workflow source, mirroring `secrets_handler`.
fn workflow_file_response(content: &str) -> (u16, String) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let encoded = STANDARD.encode(content.as_bytes());
    (
        200,
        format!(r#"{{"content":"{encoded}","encoding":"base64"}}"#),
    )
}

/// Full-flow responses for gitflow `apply_confirmed` tests: everything
/// `full_apply_handler` serves plus the `develop` branch endpoints, with a
/// CI workflow whose local reusable call yields one required check.
fn gitflow_response(method: &str, path: &str, develop_protection: u16) -> (u16, String) {
    if method == "GET" && path.contains("/git/ref/heads/develop") {
        (
            200,
            r#"{"ref":"refs/heads/develop","object":{"sha":"def456"}}"#.to_string(),
        )
    } else if method == "POST" && path.contains("/git/refs") {
        (201, r#"{"ref":"refs/heads/develop"}"#.to_string())
    } else if method == "PUT" && path.contains("/branches/develop/protection") {
        (develop_protection, "{}".to_string())
    } else if method == "POST" && path.contains("/required_signatures") {
        (200, "{}".to_string())
    } else if method == "GET" && path.ends_with("/contents/.github/workflows") {
        (
            200,
            r#"[{"name":"ci.yml","path":".github/workflows/ci.yml","type":"file"},{"name":"reusable.yml","path":".github/workflows/reusable.yml","type":"file"}]"#.to_string(),
        )
    } else if method == "GET" && path.contains("/contents/") && path.contains("workflows") {
        if path.contains("reusable") {
            workflow_file_response(GITFLOW_REUSABLE_YML)
        } else {
            workflow_file_response(GITFLOW_CI_YML)
        }
    } else {
        full_apply_handler(method, path)
    }
}

#[test]
fn apply_confirmed_gitflow_protects_newly_created_develop() {
    let (url, log) = start_recording_mock_server(|m, p| gitflow_response(m, p, 200));
    let target = target_for(&url);
    apply_confirmed(
        &target,
        &ctx_without_develop(),
        &[],
        true,
        Flow::Gitflow,
        false,
        false,
    )
    .unwrap();
    let calls = snapshot(&log);
    assert!(
        has_call(&log, "POST", "/repos/owner/repo/git/refs"),
        "develop must be created: {calls:?}"
    );
    assert!(
        has_call(&log, "PUT", "/repos/owner/repo/branches/develop/protection"),
        "develop must be protected: {calls:?}"
    );
    assert!(
        has_call(
            &log,
            "POST",
            "/repos/owner/repo/branches/develop/protection/required_signatures"
        ),
        "develop must require signed commits: {calls:?}"
    );
    assert!(
        has_call(&log, "PUT", "/repos/owner/repo/branches/main/protection"),
        "main must still be protected: {calls:?}"
    );
    let created = calls
        .iter()
        .position(|(m, p)| m == "POST" && p.contains("/git/refs"))
        .unwrap();
    let protected = calls
        .iter()
        .position(|(m, p)| m == "PUT" && p.contains("/branches/develop/protection"))
        .unwrap();
    assert!(
        created < protected,
        "develop must exist before it is protected: {calls:?}"
    );
}

#[test]
fn apply_confirmed_gitflow_protects_preexisting_develop() {
    let (url, log) = start_recording_mock_server(|m, p| gitflow_response(m, p, 200));
    let target = target_for(&url);
    let ctx = ApplyContext {
        has_develop: true,
        ..ctx_without_develop()
    };
    apply_confirmed(&target, &ctx, &[], true, Flow::Gitflow, false, false).unwrap();
    let calls = snapshot(&log);
    assert!(
        !calls
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("/git/refs")),
        "an existing develop must not be recreated: {calls:?}"
    );
    assert!(
        has_call(&log, "PUT", "/repos/owner/repo/branches/develop/protection"),
        "an existing develop must still be protected: {calls:?}"
    );
    assert!(
        has_call(
            &log,
            "POST",
            "/repos/owner/repo/branches/develop/protection/required_signatures"
        ),
        "an existing develop must require signed commits: {calls:?}"
    );
}

#[test]
fn apply_confirmed_gitflow_develop_protection_refused_warns_and_continues() {
    for status in [403u16, 500] {
        let (url, log) = start_recording_mock_server(move |m, p| gitflow_response(m, p, status));
        let target = target_for(&url);
        apply_confirmed(
            &target,
            &ctx_without_develop(),
            &[],
            true,
            Flow::Gitflow,
            false,
            false,
        )
        .unwrap();
        let calls = snapshot(&log);
        assert!(
            has_call(&log, "PUT", "/repos/owner/repo/branches/develop/protection"),
            "refused ({status}) protection must still be attempted: {calls:?}"
        );
        assert!(
            !calls.iter().any(|(m, p)| m == "POST"
                && p.contains("/branches/develop/protection/required_signatures")),
            "a refused branch gets no signing requirement ({status}): {calls:?}"
        );
        assert!(
            has_call(&log, "PUT", "/repos/owner/repo/topics"),
            "remaining steps must still run ({status}): {calls:?}"
        );
    }
}

#[test]
fn apply_confirmed_gitflow_no_signed_commits_skips_develop_signing() {
    let (url, log) = start_recording_mock_server(|m, p| gitflow_response(m, p, 200));
    let target = target_for(&url);
    apply_confirmed(
        &target,
        &ctx_without_develop(),
        &[],
        true,
        Flow::Gitflow,
        false,
        true,
    )
    .unwrap();
    let calls = snapshot(&log);
    assert!(
        has_call(&log, "PUT", "/repos/owner/repo/branches/develop/protection"),
        "protection still applies with --no-signed-commits: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("required_signatures")),
        "no signing request with --no-signed-commits: {calls:?}"
    );
}

#[test]
fn apply_confirmed_trunk_never_touches_develop() {
    let (url, log) = start_recording_mock_server(|m, p| gitflow_response(m, p, 200));
    let target = target_for(&url);
    let ctx = ApplyContext {
        has_develop: true,
        ..ctx_without_develop()
    };
    apply_confirmed(&target, &ctx, &[], true, Flow::Trunk, false, false).unwrap();
    let calls = snapshot(&log);
    assert!(
        has_call(&log, "PUT", "/repos/owner/repo/branches/main/protection"),
        "main must still be protected: {calls:?}"
    );
    assert!(
        !calls.iter().any(|(_, p)| p.contains("develop")),
        "trunk flow must not touch develop: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(m, p)| m == "POST" && p.contains("/git/refs")),
        "trunk flow must not create branches: {calls:?}"
    );
}

#[test]
fn apply_confirmed_gitflow_develop_shares_mains_required_checks() {
    let (url, log) = start_body_recording_mock_server(|m, p, _| gitflow_response(m, p, 200));
    let target = target_for(&url);
    apply_confirmed(
        &target,
        &ctx_without_develop(),
        &[],
        true,
        Flow::Gitflow,
        false,
        false,
    )
    .unwrap();
    let calls = log.lock().unwrap().clone();
    let contexts = |branch: &str| {
        let want = format!("/branches/{branch}/protection");
        let (_, _, body) = calls
            .iter()
            .find(|(m, p, _)| m == "PUT" && p.contains(want.as_str()))
            .unwrap_or_else(|| panic!("missing PUT {branch} protection: {calls:?}"));
        let json: serde_json::Value = serde_json::from_str(body).unwrap();
        json["required_status_checks"]["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        contexts("main"),
        vec!["build / test".to_string()],
        "unexpected main contexts: {calls:?}"
    );
    assert_eq!(
        contexts("develop"),
        contexts("main"),
        "develop must carry main's required checks: {calls:?}"
    );
}

// ── apply_develop_branch_step ─────────────────────────────────────

#[test]
fn apply_develop_branch_step_skips_when_present() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected when develop exists, got: {path}")
    });
    let target = target_for(&url);
    let ctx = ApplyContext {
        has_develop: true,
        ..ctx_without_develop()
    };
    apply_develop_branch_step(&target, &ctx, Flow::Gitflow).unwrap();
    assert!(snapshot(&log).is_empty());
}

#[test]
fn apply_develop_branch_step_creates_when_missing() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path.contains("/git/ref/heads/main") {
            (
                200,
                r#"{"ref":"refs/heads/main","object":{"sha":"abc123"}}"#.to_string(),
            )
        } else if method == "POST" && path.contains("/git/refs") {
            (201, r#"{"ref":"refs/heads/develop"}"#.to_string())
        } else {
            not_found()
        }
    });
    let target = target_for(&url);
    apply_develop_branch_step(&target, &ctx_without_develop(), Flow::Gitflow).unwrap();
    assert!(has_call(
        &log,
        "GET",
        "/repos/owner/repo/git/ref/heads/main"
    ));
    assert!(has_call(&log, "POST", "/repos/owner/repo/git/refs"));
}

#[test]
fn apply_develop_branch_step_propagates_error() {
    let (url, _) =
        start_recording_mock_server(|_, _| (500, r#"{"message":"Server Error"}"#.to_string()));
    let target = target_for(&url);
    assert!(apply_develop_branch_step(&target, &ctx_without_develop(), Flow::Gitflow).is_err());
}

#[test]
fn apply_develop_branch_step_trunk_creates_nothing_when_missing() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected under trunk-based flow, got: {path}")
    });
    let target = target_for(&url);
    apply_develop_branch_step(&target, &ctx_without_develop(), Flow::Trunk).unwrap();
    assert!(snapshot(&log).is_empty());
}

#[test]
fn apply_develop_branch_step_trunk_leaves_existing_develop_untouched() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected under trunk-based flow, got: {path}")
    });
    let target = target_for(&url);
    let ctx = ApplyContext {
        has_develop: true,
        ..ctx_without_develop()
    };
    apply_develop_branch_step(&target, &ctx, Flow::Trunk).unwrap();
    assert!(snapshot(&log).is_empty());
}

// ── apply_topics_step ─────────────────────────────────────────────

#[test]
fn apply_topics_step_updates_topics() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path == "/repos/owner/repo" {
            (
                200,
                r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":[]}"#.to_string(),
            )
        } else if method == "PUT" && path.contains("/topics") {
            (200, r#"{"names":["github","scaffold"]}"#.to_string())
        } else {
            not_found()
        }
    });
    let target = target_for(&url);
    apply_topics_step(&target).unwrap();
    assert!(has_call(&log, "GET", "/repos/owner/repo"));
    assert!(has_call(&log, "PUT", "/repos/owner/repo/topics"));
}

#[test]
fn apply_topics_step_survives_error() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path == "/repos/owner/repo" {
            (
                200,
                r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":[]}"#.to_string(),
            )
        } else {
            (500, r#"{"message":"Server Error"}"#.to_string())
        }
    });
    let target = target_for(&url);
    apply_topics_step(&target).unwrap();
    assert!(has_call(&log, "PUT", "/repos/owner/repo/topics"));
}

// ── apply_team_access_step ────────────────────────────────────────

fn team_access(teams: &[(&str, &str)]) -> Vec<teams::TeamAccess> {
    teams
        .iter()
        .map(|(slug, permission)| teams::TeamAccess {
            team_slug: slug.to_string(),
            permission: permission.to_string(),
        })
        .collect()
}

#[test]
fn apply_team_access_step_adds_each_team() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "PUT" && path.contains("/teams/") {
            (204, String::new())
        } else {
            not_found()
        }
    });
    let target = target_for(&url);
    apply_team_access_step(
        &target,
        &team_access(&[("backend", "push"), ("devops", "pull")]),
    )
    .unwrap();
    assert!(has_call(
        &log,
        "PUT",
        "/orgs/owner/teams/backend/repos/owner/repo"
    ));
    assert!(has_call(
        &log,
        "PUT",
        "/orgs/owner/teams/devops/repos/owner/repo"
    ));
}

#[test]
fn apply_team_access_step_survives_error() {
    let (url, log) =
        start_recording_mock_server(|_, _| (500, r#"{"message":"Server Error"}"#.to_string()));
    let target = target_for(&url);
    apply_team_access_step(&target, &team_access(&[("backend", "push")])).unwrap();
    assert!(has_call(
        &log,
        "PUT",
        "/orgs/owner/teams/backend/repos/owner/repo"
    ));
}

#[test]
fn apply_team_access_step_no_teams_no_requests() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected without teams, got: {path}")
    });
    let target = target_for(&url);
    apply_team_access_step(&target, &[]).unwrap();
    assert!(snapshot(&log).is_empty());
}

// ── apply_missing_secrets_step ────────────────────────────────────

const STEP_SECRET: &str = "GHSCAFF_STEP_TEST_SECRET";

fn rust_secrets_toml() -> String {
    format!(
        "[[secrets]]\nname = \"{STEP_SECRET}\"\ndescription = \"step test secret\"\nrequired = false\n"
    )
}

/// Point HOME at a temp dir holding `boilerplate/rust/secrets.toml`.
/// Returns the tempdir (keep alive for the test) and the previous HOME.
fn isolate_home_with_rust_secrets() -> (tempfile::TempDir, Option<std::ffi::OsString>) {
    let home = tempfile::tempdir().unwrap();
    let dir = home
        .path()
        .join(".ghscaff")
        .join("boilerplate")
        .join("rust");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secrets.toml"), rust_secrets_toml()).unwrap();
    let prev = std::env::var_os("HOME");
    std::env::set_var("HOME", home.path());
    (home, prev)
}

fn restore_home(prev: Option<std::ffi::OsString>) {
    match prev {
        Some(value) => std::env::set_var("HOME", value),
        None => std::env::remove_var("HOME"),
    }
}

fn set_step_secret_env() -> Option<std::ffi::OsString> {
    let prev = std::env::var_os(STEP_SECRET);
    std::env::set_var(STEP_SECRET, "step-test-value");
    prev
}

fn restore_step_secret_env(prev: Option<std::ffi::OsString>) {
    match prev {
        Some(value) => std::env::set_var(STEP_SECRET, value),
        None => std::env::remove_var(STEP_SECRET),
    }
}

fn public_key_json() -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let key = STANDARD.encode([9u8; 32]);
    format!(r#"{{"key_id":"step-test-key","key":"{key}"}}"#)
}

fn secrets_handler(secrets_list: String) -> impl Fn(&str, &str) -> (u16, String) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let cargo_encoded = STANDARD.encode(b"[package]\nname = \"test\"");
    let workflow_encoded =
        STANDARD.encode(format!("run: echo ${{{{ secrets.{STEP_SECRET} }}}}").as_bytes());
    let public_key = public_key_json();
    move |method, path| {
        if path.contains("/contents/Cargo.toml") {
            (
                200,
                format!(r#"{{"content":"{cargo_encoded}","encoding":"base64"}}"#),
            )
        } else if path.ends_with("/contents/.github/workflows") {
            (
                200,
                r#"[{"name":"ci.yml","path":".github/workflows/ci.yml","type":"file"}]"#
                    .to_string(),
            )
        } else if path.contains("/contents/") && path.contains("workflows") {
            (
                200,
                format!(r#"{{"content":"{workflow_encoded}","encoding":"base64"}}"#),
            )
        } else if method == "GET" && path.contains("/actions/secrets?per_page=100") {
            (200, secrets_list.clone())
        } else if method == "GET" && path.contains("/actions/secrets/public-key") {
            (200, public_key.clone())
        } else if method == "PUT" && path.contains("/actions/secrets/") {
            (204, String::new())
        } else {
            not_found()
        }
    }
}

#[test]
fn apply_missing_secrets_step_sets_missing_secret() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = set_step_secret_env();

    let (url, log) = start_recording_mock_server(secrets_handler(r#"{"secrets":[]}"#.to_string()));
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, false);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    result.unwrap();
    assert!(has_call(
        &log,
        "PUT",
        &format!("/repos/owner/repo/actions/secrets/{STEP_SECRET}")
    ));
}

#[test]
fn apply_missing_secrets_step_skips_secret_already_present() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = set_step_secret_env();

    let list = format!(r#"{{"secrets":[{{"name":"{STEP_SECRET}"}}]}}"#);
    let (url, log) = start_recording_mock_server(secrets_handler(list));
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, false);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    result.unwrap();
    assert!(
        !has_put(&log),
        "a present secret must not be written again: {:?}",
        snapshot(&log)
    );
}

#[test]
fn apply_missing_secrets_step_no_markers_no_writes() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = set_step_secret_env();

    let (url, log) = start_recording_mock_server(|_, _| not_found());
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, false);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    result.unwrap();
    assert!(
        !has_put(&log),
        "without marker files nothing may be written: {:?}",
        snapshot(&log)
    );
}

// ── collect_apply_team_access / cores ─────────────────────────────

#[test]
fn collect_apply_team_access_errors_without_tty() {
    let url = start_mock_server_for_path();
    let client = mock_client(&url);
    assert!(collect_apply_team_access(&client, "owner").is_err());
}

fn start_mock_server_for_path() -> String {
    crate::github::test_utils::start_mock_server(|_| not_found())
}

#[test]
fn collect_team_access_after_false_wants_nothing() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected when teams declined, got: {path}")
    });
    let client = mock_client(&url);
    let result = collect_team_access_after(&client, "owner", false, |_| {
        panic!("must not prompt when teams declined")
    })
    .unwrap();
    assert!(result.is_empty());
    assert!(snapshot(&log).is_empty());
}

fn one_backend_team() -> String {
    r#"[{"name":"Backend","slug":"backend","description":null}]"#.to_string()
}

#[test]
fn collect_team_access_after_true_empty_org_wants_nothing() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path == "/user/teams" {
            (200, "[]".to_string())
        } else {
            not_found()
        }
    });
    let client = mock_client(&url);
    let result = collect_team_access_after(&client, "owner", true, |_| {
        panic!("must not prompt without org teams")
    })
    .unwrap();
    assert!(result.is_empty());
    assert!(has_call(&log, "GET", "/user/teams"));
}

#[test]
fn collect_team_access_after_true_skipped_selection_wants_nothing() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path == "/user/teams" {
            (200, one_backend_team())
        } else {
            not_found()
        }
    });
    let client = mock_client(&url);
    let result = collect_team_access_after(&client, "owner", true, |names| {
        assert_eq!(names, vec!["Backend".to_string()]);
        Ok(None)
    })
    .unwrap();
    assert!(result.is_empty());
    assert!(has_call(&log, "GET", "/user/teams"));
}

#[test]
fn collect_team_access_after_true_selection_propagates_permission_error() {
    // The selection is injected; the per-team permission prompt has no TTY
    // here, so resolving it fails — which is exactly the observable
    // difference from the `Ok(vec![])` whole-function mutant.
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path == "/user/teams" {
            (200, one_backend_team())
        } else {
            not_found()
        }
    });
    let client = mock_client(&url);
    let result = collect_team_access_after(&client, "owner", true, |_| {
        Ok(Some(vec!["Backend".to_string()]))
    });
    assert!(result.is_err());
    assert!(has_call(&log, "GET", "/user/teams"));
}

#[test]
fn collect_team_access_after_true_propagates_prompt_error() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path == "/user/teams" {
            (200, one_backend_team())
        } else {
            not_found()
        }
    });
    let client = mock_client(&url);
    let result = collect_team_access_after(&client, "owner", true, |_| {
        Err::<Option<Vec<String>>, _>(anyhow::anyhow!("prompt unavailable"))
    });
    assert!(result.is_err());
    assert!(has_call(&log, "GET", "/user/teams"));
}

#[test]
fn select_team_access_matches_by_exact_name() {
    let org_teams = vec![teams::Team {
        name: "backend".to_string(),
        slug: "backend".to_string(),
        description: None,
    }];
    let selections = vec!["backend".to_string()];
    let result = select_team_access(&org_teams, &selections, |team| {
        Ok(teams::TeamAccess {
            team_slug: team.slug.clone(),
            permission: "push".to_string(),
        })
    })
    .unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].team_slug, "backend");
    assert_eq!(result[0].permission, "push");
}

#[test]
fn select_team_access_skips_unknown_name() {
    let org_teams = vec![teams::Team {
        name: "backend".to_string(),
        slug: "backend".to_string(),
        description: None,
    }];
    let selections = vec!["no-such-team".to_string()];
    let result = select_team_access(&org_teams, &selections, |_| {
        panic!("permission must not be asked for unknown teams")
    })
    .unwrap();
    assert!(result.is_empty());
}

#[test]
fn select_team_access_propagates_permission_error() {
    let org_teams = vec![teams::Team {
        name: "backend".to_string(),
        slug: "backend".to_string(),
        description: None,
    }];
    let selections = vec!["backend".to_string()];
    let result = select_team_access(&org_teams, &selections, |_| {
        Err(anyhow::anyhow!("permission prompt unavailable"))
    });
    assert!(result.is_err());
}

// ── run_apply / cores ─────────────────────────────────────────────

#[test]
fn run_apply_errors_without_token() {
    let _guard = env_lock();
    let prev_token = std::env::var_os("GITHUB_TOKEN");
    std::env::remove_var("GITHUB_TOKEN");
    let home = tempfile::tempdir().unwrap();
    let prev_home = std::env::var_os("HOME");
    std::env::set_var("HOME", home.path());

    let result = run_apply(Some("owner/repo"), false, None, vec![], false, false, false);

    match prev_token {
        Some(value) => std::env::set_var("GITHUB_TOKEN", value),
        None => std::env::remove_var("GITHUB_TOKEN"),
    }
    restore_home(prev_home);
    assert!(result.is_err());
}

#[test]
fn apply_changes_errors_when_prompt_unavailable() {
    let (url, _) = start_recording_mock_server(|_, _| not_found());
    let target = target_for(&url);
    assert!(apply_changes(
        &target,
        &ctx_without_develop(),
        false,
        Flow::Gitflow,
        &[],
        false,
        false
    )
    .is_err());
}

#[test]
fn apply_changes_dry_run_makes_no_requests() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected for a dry run, got: {path}")
    });
    let target = target_for(&url);
    apply_changes(
        &target,
        &ctx_without_develop(),
        true,
        Flow::Trunk,
        &[],
        false,
        false,
    )
    .unwrap();
    assert!(snapshot(&log).is_empty());
}

#[test]
fn apply_confirmed_aborts_when_declined() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected after declining, got: {path}")
    });
    let target = target_for(&url);
    apply_confirmed(
        &target,
        &ctx_without_develop(),
        &[],
        false,
        Flow::Gitflow,
        false,
        false,
    )
    .unwrap();
    assert!(snapshot(&log).is_empty());
}

#[test]
fn apply_confirmed_with_forbidden_code_scanning_still_creates_develop() {
    let (url, log) = start_recording_mock_server(|method, path| {
        if method == "GET" && path.ends_with("/code-scanning/default-setup") {
            return (
                403,
                r#"{"message":"Code scanning is not enabled for this repository"}"#.to_string(),
            );
        }
        if method == "POST" && path.contains("/git/refs") {
            return (201, r#"{"ref":"refs/heads/develop"}"#.to_string());
        }
        full_apply_handler(method, path)
    });
    let target = target_for(&url);
    apply_confirmed(
        &target,
        &ctx_without_develop(),
        &[],
        true,
        Flow::Gitflow,
        false,
        false,
    )
    .unwrap();
    let calls = snapshot(&log);
    assert!(
        has_call(&log, "POST", "/repos/owner/repo/git/refs"),
        "develop must still be created when code scanning is refused: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(m, p)| m == "PATCH" && p.contains("code-scanning")),
        "a refused feature must never be enabled: {calls:?}"
    );
}

#[test]
fn apply_confirmed_propagates_step_error() {
    let (url, log) =
        start_recording_mock_server(|_, _| (500, r#"{"message":"Server Error"}"#.to_string()));
    let target = target_for(&url);
    assert!(apply_confirmed(
        &target,
        &ctx_without_develop(),
        &[],
        true,
        Flow::Gitflow,
        false,
        false
    )
    .is_err());
    assert!(has_call(&log, "GET", "/repos/owner/repo/labels"));
}

// ── --yes skips the team prompt, the confirmation and secret prompts ─

#[test]
fn run_apply_bad_team_fails_before_any_request() {
    // No mock server at all: a bad --team must fail before any client
    // exists, so there is nowhere a request could even go.
    let result = run_apply(
        Some("owner/repo"),
        false,
        None,
        vec!["backend:superuser".to_string()],
        true,
        false,
        false,
    );
    let err = result.unwrap_err();
    let msg = err.to_string();
    for valid in ["pull", "triage", "push", "admin"] {
        assert!(msg.contains(valid), "lists {valid}: {msg}");
    }
}

#[test]
fn resolve_apply_flow_yes_defaults_to_trunk() {
    assert_eq!(resolve_apply_flow(None, true).unwrap(), Flow::Trunk);
    assert_eq!(
        resolve_apply_flow(Some(Flow::Gitflow), true).unwrap(),
        Flow::Gitflow
    );
    assert_eq!(
        resolve_apply_flow(Some(Flow::Trunk), false).unwrap(),
        Flow::Trunk
    );
}

fn full_apply_handler(method: &str, path: &str) -> (u16, String) {
    if method == "GET" && path.contains("/labels?per_page=100") {
        (200, "[]".to_string())
    } else if method == "POST" && path.ends_with("/labels") {
        (
            201,
            r#"{"name":"x","color":"000000","description":"x"}"#.to_string(),
        )
    } else if method == "GET" && path == "/repos/owner/repo" {
        (
            200,
            r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","private":false,"topics":[]}"#.to_string(),
        )
    } else if method == "GET" && path.ends_with("/languages") {
        (200, r#"{"Rust":10}"#.to_string())
    } else if method == "GET"
        && (path.ends_with("/vulnerability-alerts")
            || path.ends_with("/automated-security-fixes")
            || path.ends_with("/code-scanning/default-setup"))
    {
        not_found()
    } else if method == "GET" && path.contains("/git/ref/heads/main") {
        (
            200,
            r#"{"ref":"refs/heads/main","object":{"sha":"abc123"}}"#.to_string(),
        )
    } else if method == "PUT" && path.contains("/branches/main/protection") {
        (200, "{}".to_string())
    } else if method == "PUT"
        && (path.contains("/teams/") || path.ends_with("/vulnerability-alerts"))
    {
        (204, String::new())
    } else if method == "PUT" && path.ends_with("/automated-security-fixes") {
        (200, "{}".to_string())
    } else if method == "PUT" && path.contains("/topics") {
        (200, r#"{"names":["github","scaffold"]}"#.to_string())
    } else if method == "PATCH" {
        (200, "{}".to_string())
    } else {
        not_found()
    }
}

#[test]
fn apply_changes_yes_applies_flag_teams_without_prompting() {
    let (url, log) = start_recording_mock_server(full_apply_handler);
    let target = target_for(&url);
    let flag_teams = team_access(&[("backend", "push")]);
    apply_changes(
        &target,
        &ctx_without_develop(),
        false,
        Flow::Trunk,
        &flag_teams,
        true,
        false,
    )
    .unwrap();
    assert!(has_call(
        &log,
        "PUT",
        "/orgs/owner/teams/backend/repos/owner/repo"
    ));
}

#[test]
fn apply_changes_subscribes_to_watch_as_last_step() {
    let (url, log) = start_recording_mock_server(full_apply_handler);
    let target = target_for(&url);
    apply_changes(
        &target,
        &ctx_without_develop(),
        false,
        Flow::Trunk,
        &[],
        true,
        false,
    )
    .unwrap();
    assert!(has_call(&log, "PUT", "/repos/owner/repo/subscription"));
    // Watch is the last step: no real request may come after the
    // subscription. (The recorder never consumes request bodies, so every
    // PUT/POST is followed by a phantom `(<body>, "/")` entry; compare only
    // entries with a real HTTP method.)
    let last_real = snapshot(&log)
        .into_iter()
        .rfind(|(m, _)| matches!(m.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE"));
    assert_eq!(
        last_real,
        Some((
            "PUT".to_string(),
            "/repos/owner/repo/subscription".to_string()
        ))
    );
}

#[test]
fn apply_changes_no_watch_sends_no_subscription() {
    let (url, log) = start_recording_mock_server(full_apply_handler);
    let mut target = target_for(&url);
    target.no_watch = true;
    apply_changes(
        &target,
        &ctx_without_develop(),
        false,
        Flow::Trunk,
        &[],
        true,
        false,
    )
    .unwrap();
    assert_eq!(count_calls(&log, "PUT", "/subscription"), 0);
}

#[test]
fn resolve_apply_teams_uses_flags_without_prompting() {
    // No TTY here, and any request panics: returning the flags proves
    // neither a prompt nor a request happened, even without --yes.
    let (url, log) =
        start_recording_mock_server(|_, path| panic!("no requests expected, got: {path}"));
    let target = target_for(&url);
    let flag_teams = team_access(&[("backend", "push")]);
    let resolved = resolve_apply_teams(&flag_teams, &target.client, &target.owner, false).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].team_slug, "backend");
    assert_eq!(resolved[0].permission, "push");
    assert!(snapshot(&log).is_empty());
}

#[test]
fn apply_changes_yes_dry_run_makes_no_requests() {
    let (url, log) = start_recording_mock_server(|_, path| {
        panic!("no requests expected for a dry run, got: {path}")
    });
    let target = target_for(&url);
    let flag_teams = team_access(&[("backend", "push")]);
    apply_changes(
        &target,
        &ctx_without_develop(),
        true,
        Flow::Trunk,
        &flag_teams,
        true,
        false,
    )
    .unwrap();
    assert!(snapshot(&log).is_empty());
}

#[test]
fn apply_missing_secrets_step_yes_skips_missing_secret() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = std::env::var_os(STEP_SECRET);
    std::env::remove_var(STEP_SECRET);

    let (url, log) = start_recording_mock_server(secrets_handler(r#"{"secrets":[]}"#.to_string()));
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, true);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    result.unwrap();
    assert!(
        !has_put(&log),
        "a skipped secret is never written: {:?}",
        snapshot(&log)
    );
}

#[test]
fn apply_missing_secrets_step_without_yes_prompts_for_missing_secret() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = std::env::var_os(STEP_SECRET);
    std::env::remove_var(STEP_SECRET);

    let (url, _) = start_recording_mock_server(secrets_handler(r#"{"secrets":[]}"#.to_string()));
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, false);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    assert!(
        result.is_err(),
        "without --yes a missing secret prompts, which fails without a TTY"
    );
}

// ── apply_production_environment_step ───────────────────────────────

fn production_workflow_b64(environment_line: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.encode(
        format!(
            "name: Deploy\non: [push]\njobs:\n  deploy:\n    runs-on: ubuntu-latest\n    {environment_line}\n    steps:\n      - run: echo ${{{{ secrets.{STEP_SECRET} }}}}\n"
        )
        .as_bytes(),
    )
}

/// Mock serving a repo whose deploy workflow carries `environment_line`,
/// plus the `/user` identity the environment step reads the reviewer from.
fn production_handler(
    environment_line: &'static str,
    put_status: u16,
) -> impl Fn(&str, &str) -> (u16, String) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let cargo_encoded = STANDARD.encode(b"[package]\nname = \"test\"");
    let workflow_encoded = production_workflow_b64(environment_line);
    move |method, path| {
        if method == "GET" && path == "/user" {
            (200, r#"{"login":"octocat","id":1}"#.to_string())
        } else if path.contains("/contents/Cargo.toml") {
            (
                200,
                format!(r#"{{"content":"{cargo_encoded}","encoding":"base64"}}"#),
            )
        } else if path.ends_with("/contents/.github/workflows") {
            (
                200,
                r#"[{"name":"deploy.yml","path":".github/workflows/deploy.yml","type":"file"}]"#
                    .to_string(),
            )
        } else if path.contains("/contents/") && path.contains("workflows") {
            (
                200,
                format!(r#"{{"content":"{workflow_encoded}","encoding":"base64"}}"#),
            )
        } else if method == "GET" && path.ends_with("/deployment-branch-policies") {
            (200, r#"{"total_count":0,"branch_policies":[]}"#.to_string())
        } else if method == "POST" && path.ends_with("/deployment-branch-policies") {
            (201, r#"{"name":"main"}"#.to_string())
        } else if method == "PUT" && path.ends_with("/environments/production") {
            (put_status, r#"{}"#.to_string())
        } else {
            not_found()
        }
    }
}

#[test]
fn production_step_creates_environment_for_production_workflow() {
    let (url, log) =
        start_recording_mock_server(production_handler("environment: production", 200));
    let target = target_for(&url);
    production::apply_production_environment_step(&target).unwrap();
    assert!(has_call(
        &log,
        "PUT",
        "/repos/owner/repo/environments/production"
    ));
    assert!(has_call(
        &log,
        "POST",
        "/repos/owner/repo/environments/production/deployment-branch-policies"
    ));
}

#[test]
fn production_step_sends_nothing_without_production_workflow() {
    let (url, log) = start_recording_mock_server(production_handler("environment: staging", 200));
    let target = target_for(&url);
    production::apply_production_environment_step(&target).unwrap();
    assert!(
        !snapshot(&log)
            .iter()
            .any(|(_, p)| p.contains("/environments/")),
        "no environment request without a production workflow: {:?}",
        snapshot(&log)
    );
}

#[test]
fn production_step_continues_when_creation_is_forbidden() {
    let (url, log) =
        start_recording_mock_server(production_handler("environment: production", 403));
    let target = target_for(&url);
    production::apply_production_environment_step(&target).unwrap();
    assert!(has_call(
        &log,
        "PUT",
        "/repos/owner/repo/environments/production"
    ));
}

#[test]
fn production_step_propagates_unexpected_errors() {
    let (url, _) = start_recording_mock_server(production_handler("environment: production", 500));
    let target = target_for(&url);
    assert!(production::apply_production_environment_step(&target).is_err());
}

// ── apply_missing_secrets_step with production ──────────────────────

/// Mock serving a production deploy workflow plus empty environment
/// secrets: the repo-level list already holds the secret, proving
/// presence is read from the environment instead.
fn production_secrets_handler() -> impl Fn(&str, &str) -> (u16, String) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let cargo_encoded = STANDARD.encode(b"[package]\nname = \"test\"");
    let workflow_encoded = production_workflow_b64("environment: production");
    let public_key = public_key_json();
    move |method, path| {
        if path.contains("/contents/Cargo.toml") {
            (
                200,
                format!(r#"{{"content":"{cargo_encoded}","encoding":"base64"}}"#),
            )
        } else if path.ends_with("/contents/.github/workflows") {
            (
                200,
                r#"[{"name":"deploy.yml","path":".github/workflows/deploy.yml","type":"file"}]"#
                    .to_string(),
            )
        } else if path.contains("/contents/") && path.contains("workflows") {
            (
                200,
                format!(r#"{{"content":"{workflow_encoded}","encoding":"base64"}}"#),
            )
        } else if method == "GET" && path.contains("/environments/production/secrets?per_page=100")
        {
            (200, r#"{"secrets":[]}"#.to_string())
        } else if method == "GET" && path.contains("/environments/production/secrets/public-key") {
            (200, public_key.clone())
        } else if method == "PUT" && path.contains("/environments/production/secrets/") {
            (204, String::new())
        } else if method == "GET" && path.contains("/actions/secrets?per_page=100") {
            (
                200,
                format!(r#"{{"secrets":[{{"name":"{STEP_SECRET}"}}]}}"#),
            )
        } else {
            not_found()
        }
    }
}

#[test]
fn apply_missing_secrets_step_writes_to_production_environment() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = set_step_secret_env();

    let (url, log) = start_recording_mock_server(production_secrets_handler());
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, false);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    result.unwrap();
    assert!(
        has_call(
            &log,
            "PUT",
            &format!("/repos/owner/repo/environments/production/secrets/{STEP_SECRET}")
        ),
        "secret must go to the environment path: {:?}",
        snapshot(&log)
    );
    assert!(
        !snapshot(&log)
            .iter()
            .any(|(m, p)| m == "PUT" && p.contains("/actions/secrets/")),
        "secret must not go to the repository path: {:?}",
        snapshot(&log)
    );
}

#[test]
fn apply_missing_secrets_step_skips_secret_present_in_production() {
    let _guard = env_lock();
    let (_home, prev_home) = isolate_home_with_rust_secrets();
    let prev_secret = set_step_secret_env();

    let present = format!(r#"{{"secrets":[{{"name":"{STEP_SECRET}"}}]}}"#);
    let (url, log) = start_recording_mock_server(move |method, path| {
        if method == "GET" && path.contains("/environments/production/secrets?per_page=100") {
            (200, present.clone())
        } else {
            production_secrets_handler()(method, path)
        }
    });
    let target = target_for(&url);
    let result = apply_missing_secrets_step(&target, false);

    restore_step_secret_env(prev_secret);
    restore_home(prev_home);
    result.unwrap();
    assert!(
        !has_put(&log),
        "a secret present in production must not be written again: {:?}",
        snapshot(&log)
    );
}
