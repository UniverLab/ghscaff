//! License choices shared by the wizard prompt and the `--license` flag.
//!
//! Decision 10eadef1 (2026-10-14) sets the lab's licence: `MIT OR
//! Apache-2.0` for Rust crates, Apache-2.0 elsewhere. The dual choice is a
//! first-class option: it renders `MIT OR Apache-2.0` into `Cargo.toml`
//! and writes two files (`LICENSE-MIT` + `LICENSE-APACHE`) instead of one
//! `LICENSE`.

use anyhow::Result;

use crate::github::{client::GithubClient, contents, repo};

/// License options in prompt order; `None` means no license file.
pub const LICENSE_OPTIONS: [&str; 5] =
    ["MIT OR Apache-2.0", "MIT", "Apache-2.0", "GPL-3.0", "None"];

/// The dual-license choice: two files instead of `LICENSE`.
pub const DUAL_LICENSE: &str = "MIT OR Apache-2.0";

/// Default license for a template: the dual license for `rust`,
/// `Apache-2.0` for every other template (including `none`).
pub fn default_license(template: Option<&str>) -> &'static str {
    if template == Some("rust") {
        DUAL_LICENSE
    } else {
        "Apache-2.0"
    }
}

/// Index of the template default inside [`LICENSE_OPTIONS`].
pub fn default_license_index(template: Option<&str>) -> usize {
    let default = default_license(template);
    LICENSE_OPTIONS
        .iter()
        .position(|option| *option == default)
        .unwrap_or(0)
}

/// Fill the GitHub license-template placeholders (`[year]`/`[yyyy]` and
/// `[fullname]`/`[name of copyright owner]`) with the year and owner.
pub fn fill_placeholders(text: &str, year: &str, owner: &str) -> String {
    text.replace("[year]", year)
        .replace("[yyyy]", year)
        .replace("[fullname]", owner)
        .replace("[name of copyright owner]", owner)
}

/// Names of the license files the wizard commits for a chosen license: two
/// files for the dual choice, a single `LICENSE` for any other choice.
/// `templates::license_render` maps the same list so the rewritten manifest
/// and README name exactly the files that land in the init commit.
pub fn license_file_names(license: &str) -> &'static [&'static str] {
    if license == DUAL_LICENSE {
        &["LICENSE-MIT", "LICENSE-APACHE"]
    } else {
        &["LICENSE"]
    }
}

/// Fetch the `mit` and `apache-2.0` texts and return them as `LICENSE-MIT`
/// and `LICENSE-APACHE` with the placeholders filled in.
pub fn dual_license_files(
    client: &GithubClient,
    owner: &str,
    year: &str,
) -> Result<Vec<contents::TreeFile>> {
    let mit = fill_placeholders(&repo::get_license_template(client, "mit")?, year, owner);
    let apache = fill_placeholders(
        &repo::get_license_template(client, "apache-2.0")?,
        year,
        owner,
    );
    Ok(vec![
        contents::TreeFile {
            path: "LICENSE-MIT".to_string(),
            content: mit,
        },
        contents::TreeFile {
            path: "LICENSE-APACHE".to_string(),
            content: apache,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_recording_mock_server};

    #[test]
    fn license_options_list_dual_first_then_none_last() {
        assert_eq!(
            LICENSE_OPTIONS,
            ["MIT OR Apache-2.0", "MIT", "Apache-2.0", "GPL-3.0", "None"]
        );
    }

    #[test]
    fn default_license_is_dual_for_rust_and_apache_otherwise() {
        assert_eq!(default_license(Some("rust")), DUAL_LICENSE);
        assert_eq!(default_license(Some("python-module")), "Apache-2.0");
        assert_eq!(default_license(Some("none")), "Apache-2.0");
        assert_eq!(default_license(None), "Apache-2.0");
    }

    #[test]
    fn default_license_index_preselects_the_default() {
        assert_eq!(
            LICENSE_OPTIONS[default_license_index(Some("rust"))],
            DUAL_LICENSE
        );
        assert_eq!(
            LICENSE_OPTIONS[default_license_index(Some("go"))],
            "Apache-2.0"
        );
        assert_eq!(LICENSE_OPTIONS[default_license_index(None)], "Apache-2.0");
    }

    #[test]
    fn license_file_names_match_the_committed_files() {
        assert_eq!(license_file_names("MIT"), ["LICENSE"]);
        assert_eq!(license_file_names("Apache-2.0"), ["LICENSE"]);
        assert_eq!(license_file_names("GPL-3.0"), ["LICENSE"]);
        assert_eq!(
            license_file_names(DUAL_LICENSE),
            ["LICENSE-MIT", "LICENSE-APACHE"]
        );
    }

    #[test]
    fn fill_placeholders_replaces_year_and_owner_forms() {
        let out = fill_placeholders(
            "[year] [yyyy] [fullname] [name of copyright owner]",
            "2026",
            "octo",
        );
        assert_eq!(out, "2026 2026 octo octo");
        assert!(!out.contains('['));
    }

    #[test]
    fn dual_license_files_fetch_mit_and_apache_with_placeholders_filled() {
        let (url, _) = start_recording_mock_server(|method, path| {
            if method == "GET" && path == "/licenses/mit" {
                (200, r#"{"body":"MIT [year] [fullname]"}"#.to_string())
            } else if method == "GET" && path == "/licenses/apache-2.0" {
                (
                    200,
                    r#"{"body":"Apache [yyyy] [name of copyright owner]"}"#.to_string(),
                )
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });
        let client = mock_client(&url);
        let files = dual_license_files(&client, "octo", "2026").unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "LICENSE-MIT");
        assert_eq!(files[0].content, "MIT 2026 octo");
        assert_eq!(files[1].path, "LICENSE-APACHE");
        assert_eq!(files[1].content, "Apache 2026 octo");
    }
}
