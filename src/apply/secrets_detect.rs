//! Workflow-gated secret detection for `apply`.
//!
//! Marker files (`Cargo.toml`, `pyproject.toml`) select candidate [`SecretSpec`]s,
//! but a candidate is only asked for when some workflow of the repository reads
//! `secrets.<NAME>` as a whole identifier.

use super::check_file_exists;
use crate::github::{client::GithubClient, contents};
use crate::templates::SecretSpec;

/// Detect which template a repo was scaffolded from by its marker files and
/// return the secrets those templates declare. Unlike the wizard (which knows the
/// chosen template), `apply` runs against an existing repo, so we infer it from
/// language marker files. Secrets are de-duplicated by name across matches, then
/// kept only when a workflow of the repo reads `secrets.<NAME>`: a secret no
/// workflow uses is never asked for.
pub(crate) fn detect_template_secrets(
    client: &GithubClient,
    owner: &str,
    repo: &str,
) -> Vec<SecretSpec> {
    const MARKERS: &[(&str, &[&str])] = &[
        ("Cargo.toml", &["rust"]),
        ("pyproject.toml", &["python-fastapi", "python-module"]),
    ];
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let candidates: Vec<SecretSpec> = MARKERS
        .iter()
        .filter(|(marker, _)| check_file_exists(client, owner, repo, marker).unwrap_or(false))
        .flat_map(|(_, langs)| {
            langs
                .iter()
                .flat_map(|lang| crate::templates::load_secrets(lang))
        })
        .filter(|spec| seen.insert(spec.name.clone()))
        .collect();
    if candidates.is_empty() {
        return vec![];
    }
    let paths = contents::list_workflow_paths(client, owner, repo);
    if paths.is_empty() {
        return vec![];
    }
    let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let sources = contents::fetch_workflow_sources(client, owner, repo, &path_refs);
    filter_by_workflow_use(candidates, &sources)
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// True when any workflow source reads `secrets.<name>` as a whole
/// identifier: `secrets.PYPI_API_TOKEN` matches `PYPI_API_TOKEN`, while
/// `secrets.PYPI_API_TOKEN_TEST` does not.
pub(crate) fn secret_used_in_workflows(sources: &[(String, String)], name: &str) -> bool {
    let needle = format!("secrets.{name}");
    sources.iter().any(|(_, content)| {
        content.match_indices(needle.as_str()).any(|(start, _)| {
            let preceded_by_ident = content[..start]
                .chars()
                .next_back()
                .is_some_and(is_ident_char);
            let followed_by_ident = content[start + needle.len()..]
                .chars()
                .next()
                .is_some_and(is_ident_char);
            !preceded_by_ident && !followed_by_ident
        })
    })
}

/// Keep only the candidates read by at least one workflow source.
pub(crate) fn filter_by_workflow_use(
    candidates: Vec<SecretSpec>,
    sources: &[(String, String)],
) -> Vec<SecretSpec> {
    candidates
        .into_iter()
        .filter(|spec| secret_used_in_workflows(sources, &spec.name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{env_lock, mock_client, start_mock_server};
    use base64::{engine::general_purpose::STANDARD, Engine};

    const PYPI: &str = "PYPI_API_TOKEN";

    /// Point HOME at a temp dir holding python `secrets.toml` fixtures that
    /// declare `PYPI_API_TOKEN`, mirroring the real cached templates.
    fn isolate_home_with_python_secrets() -> (tempfile::TempDir, Option<std::ffi::OsString>) {
        let home = tempfile::tempdir().unwrap();
        for lang in ["python-fastapi", "python-module"] {
            let dir = home.path().join(".ghscaff").join("boilerplate").join(lang);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("secrets.toml"),
                format!(
                    "[[secrets]]\nname = \"{PYPI}\"\ndescription = \"pypi token\"\nrequired = true\n"
                ),
            )
            .unwrap();
        }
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

    fn file_response(content: &str) -> String {
        let encoded = STANDARD.encode(content.as_bytes());
        format!(r#"{{"content":"{encoded}","encoding":"base64"}}"#)
    }

    fn dir_response() -> String {
        r#"[{"name":"ci.yml","path":".github/workflows/ci.yml","type":"file"}]"#.to_string()
    }

    /// Mock repo with a `pyproject.toml` marker. `listing` is the workflows
    /// directory response (`None` serves 404); `workflow` is the content of
    /// the listed workflow file (`None` serves 404 for it).
    fn python_server(listing: Option<String>, workflow: Option<String>) -> String {
        let pyproject = file_response("[project]\nname = \"test\"");
        start_mock_server(move |path| {
            if path.ends_with("/contents/.github/workflows") {
                match &listing {
                    Some(body) => (200, body.clone()),
                    None => (404, r#"{"message":"Not Found"}"#.to_string()),
                }
            } else if path.contains("/contents/") && path.contains("workflows") {
                match &workflow {
                    Some(content) => (200, file_response(content)),
                    None => (404, r#"{"message":"Not Found"}"#.to_string()),
                }
            } else if path.contains("/contents/pyproject.toml") {
                (200, pyproject.clone())
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        })
    }

    fn names(secrets: &[SecretSpec]) -> Vec<&str> {
        secrets.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn secret_used_in_workflows_rejects_longer_names() {
        let sources = vec![(
            "ci.yml".to_string(),
            "run: echo ${{ secrets.PYPI_API_TOKEN_TEST }}".to_string(),
        )];
        assert!(!secret_used_in_workflows(&sources, PYPI));
    }

    #[test]
    fn secret_used_in_workflows_rejects_prefixed_context() {
        let sources = vec![(
            "ci.yml".to_string(),
            "run: echo ${{ mysecrets.PYPI_API_TOKEN }}".to_string(),
        )];
        assert!(!secret_used_in_workflows(&sources, PYPI));
    }

    #[test]
    fn secret_used_in_workflows_matches_whole_identifier() {
        let sources = vec![(
            "ci.yml".to_string(),
            "run: echo ${{ secrets.PYPI_API_TOKEN }}".to_string(),
        )];
        assert!(secret_used_in_workflows(&sources, PYPI));
    }

    #[test]
    fn python_repo_without_workflow_files_yields_no_secrets() {
        let _guard = env_lock();
        let (_home, prev_home) = isolate_home_with_python_secrets();
        let url = python_server(Some("[]".to_string()), None);
        let client = mock_client(&url);
        let secrets = detect_template_secrets(&client, "owner", "repo");
        restore_home(prev_home);
        assert!(secrets.is_empty());
    }

    #[test]
    fn python_repo_with_matching_workflow_yields_pypi_token() {
        let _guard = env_lock();
        let (_home, prev_home) = isolate_home_with_python_secrets();
        let url = python_server(
            Some(dir_response()),
            Some("run: echo ${{ secrets.PYPI_API_TOKEN }}".to_string()),
        );
        let client = mock_client(&url);
        let secrets = detect_template_secrets(&client, "owner", "repo");
        restore_home(prev_home);
        assert_eq!(names(&secrets), [PYPI]);
    }

    #[test]
    fn python_repo_with_only_longer_name_yields_no_secrets() {
        let _guard = env_lock();
        let (_home, prev_home) = isolate_home_with_python_secrets();
        let url = python_server(
            Some(dir_response()),
            Some("run: echo ${{ secrets.PYPI_API_TOKEN_TEST }}".to_string()),
        );
        let client = mock_client(&url);
        let secrets = detect_template_secrets(&client, "owner", "repo");
        restore_home(prev_home);
        assert!(secrets.is_empty());
    }

    #[test]
    fn python_repo_with_missing_workflows_dir_yields_no_secrets() {
        let _guard = env_lock();
        let (_home, prev_home) = isolate_home_with_python_secrets();
        let url = python_server(None, None);
        let client = mock_client(&url);
        let secrets = detect_template_secrets(&client, "owner", "repo");
        restore_home(prev_home);
        assert!(secrets.is_empty());
    }
}
