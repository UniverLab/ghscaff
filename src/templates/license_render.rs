//! Rewrite the downloaded boilerplate's manifest and README so they name the
//! chosen license and only the license files the wizard actually creates.
//!
//! The boilerplate repository is shared and its text is stale by design: the
//! rust `Cargo.toml` hardcodes `license-file = "LICENSE"` (which `cargo
//! package` rejects when that file does not exist — and with the default
//! dual license no file named `LICENSE` is ever created) and the README
//! hardcodes "licensed under the MIT License, see LICENSE". The wizard
//! still creates the license files (`LICENSE` or `LICENSE-MIT` plus
//! `LICENSE-APACHE`); this module renames the references to match.

/// License files the wizard creates for a choice: both dual-license files
/// for the dual choice, a single `LICENSE` for any other chosen license,
/// and nothing when no license was chosen. Mirrors
/// `wizard::license_choice::license_file_names` so the manifest and the
/// README agree with the files in the init commit.
pub(crate) fn created_license_files(license: Option<&str>) -> Vec<&'static str> {
    match license {
        None => Vec::new(),
        Some(choice) => crate::wizard::license_choice::license_file_names(choice).to_vec(),
    }
}

/// Rewrite one already-rendered file for a chosen license. `spdx` is the
/// manifest identifier (`GPL-3.0-only` for the `GPL-3.0` choice) and `files`
/// the license files the wizard creates. Non-manifest files pass through.
pub(crate) fn rewrite_chosen_manifest(
    language: &str,
    rel: &str,
    content: String,
    spdx: &str,
    files: &[&str],
) -> String {
    if language == "rust" && rel == "Cargo.toml" {
        rewrite_cargo_manifest(&content, spdx)
    } else if language.starts_with("python") && rel == "pyproject.toml" {
        rewrite_python_manifest(&content, spdx, files)
    } else {
        content
    }
}

/// Replace the whole `## License` section body with one sentence naming the
/// chosen license and linking exactly the files that were created. The old
/// text is dropped rather than patched because the boilerplate hardcodes a
/// different license ("the MIT License, see LICENSE") whatever was chosen.
pub(crate) fn rewrite_readme_license(content: String, display: &str, files: &[&str]) -> String {
    let stripped = super::remove_markdown_section(&content, "## License");
    let mut out = stripped;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str("## License\n\n");
    out.push_str(&format!(
        "This project is licensed under {display} — see {} for details.\n",
        file_list(files),
    ));
    out
}

/// Markdown links to the created files: `[LICENSE](LICENSE)`, or
/// `[LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)`.
fn file_list(files: &[&str]) -> String {
    files
        .iter()
        .map(|f| format!("[{f}]({f})"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// `license = "<spdx>"` replaces every `license = …` line (placeholder
/// remnant or hardcoded value) and every `license-file = …` line is dropped:
/// `cargo package` requires a named `license-file` to exist, and the dual
/// license has no single `LICENSE`. With no `license` line at all the key is
/// inserted right after `[package]`.
fn rewrite_cargo_manifest(cargo_toml: &str, spdx: &str) -> String {
    let trailing = cargo_toml.ends_with('\n');
    let mut out: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in cargo_toml.lines() {
        if is_license_file_line(line) {
            continue;
        }
        if super::is_python_license_line(line) {
            if !replaced {
                out.push(format!("license = \"{spdx}\""));
                replaced = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    if !replaced {
        let at = out
            .iter()
            .position(|l| l.trim() == "[package]")
            .map_or(0, |i| i + 1);
        out.insert(at, format!("license = \"{spdx}\""));
    }
    super::join_lines(out, trailing)
}

/// `license = …` becomes `license = "<spdx>"` and `license-files` is set to
/// exactly the created files, replacing stale globs. A missing
/// `license-files` line is inserted right after the `license` line (or after
/// `[project]` when even that is absent).
fn rewrite_python_manifest(pyproject: &str, spdx: &str, files: &[&str]) -> String {
    let trailing = pyproject.ends_with('\n');
    let files_line = format!(
        "license-files = [{}]",
        files
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let mut out: Vec<String> = Vec::new();
    let mut license_at: Option<usize> = None;
    for line in pyproject.lines() {
        if super::is_python_license_line(line) {
            if license_at.is_none() {
                license_at = Some(out.len());
                out.push(format!("license = \"{spdx}\""));
            }
            continue;
        }
        if is_license_files_line(line) {
            continue;
        }
        out.push(line.to_string());
    }
    match license_at {
        Some(i) => out.insert(i + 1, files_line),
        None => {
            let at = out
                .iter()
                .position(|l| l.trim() == "[project]")
                .map_or(out.len(), |i| i + 1);
            out.insert(at, format!("license = \"{spdx}\""));
            out.insert(at + 1, files_line);
        }
    }
    super::join_lines(out, trailing)
}

/// True for a TOML `license-file = …` key line, however much whitespace
/// surrounds the `=`.
fn is_license_file_line(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("license-file")
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// True for a TOML `license-files = …` (or `license_files = …`) key line.
/// `license = …` alone does not match: the key must carry the suffix.
fn is_license_files_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed
        .strip_prefix("license-files")
        .or_else(|| trimmed.strip_prefix("license_files"))
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_license_files_match_the_wizard_commit() {
        assert!(created_license_files(None).is_empty());
        assert_eq!(created_license_files(Some("MIT")), ["LICENSE"]);
        assert_eq!(created_license_files(Some("Apache-2.0")), ["LICENSE"]);
        assert_eq!(created_license_files(Some("GPL-3.0")), ["LICENSE"]);
        assert_eq!(
            created_license_files(Some("MIT OR Apache-2.0")),
            ["LICENSE-MIT", "LICENSE-APACHE"],
        );
    }

    #[test]
    fn cargo_rewrite_replaces_license_and_drops_license_file() {
        let out = rewrite_cargo_manifest(
            "[package]\nname = \"demo\"\nlicense = \"MIT\"\nlicense-file = \"LICENSE\"\n",
            "GPL-3.0-only",
        );
        assert_eq!(
            out,
            "[package]\nname = \"demo\"\nlicense = \"GPL-3.0-only\"\n",
        );
    }

    #[test]
    fn cargo_rewrite_inserts_license_when_absent() {
        let out = rewrite_cargo_manifest("[package]\nname = \"demo\"\n", "MIT");
        assert_eq!(out, "[package]\nlicense = \"MIT\"\nname = \"demo\"\n");
    }

    #[test]
    fn cargo_rewrite_collapses_duplicate_license_lines() {
        let out = rewrite_cargo_manifest(
            "[package]\nlicense = \"MIT\"\nlicense = \"Apache-2.0\"\n",
            "MIT",
        );
        assert_eq!(out.matches("license = ").count(), 1);
    }

    #[test]
    fn cargo_rewrite_tolerates_whitespace_and_keeps_newline_style() {
        let out = rewrite_cargo_manifest("[package]\nlicense-file\t=\t\"L\"\nname = \"d\"", "MIT");
        assert_eq!(out, "[package]\nlicense = \"MIT\"\nname = \"d\"");
    }

    #[test]
    fn python_rewrite_sets_spdx_and_exact_files() {
        let out = rewrite_python_manifest(
            "[project]\nname = \"demo\"\nlicense = \"MIT\"\nlicense-files = [\"LICENSE*\"]\n",
            "Apache-2.0",
            &["LICENSE"],
        );
        assert_eq!(
            out,
            "[project]\nname = \"demo\"\nlicense = \"Apache-2.0\"\nlicense-files = [\"LICENSE\"]\n",
        );
    }

    #[test]
    fn python_rewrite_lists_both_dual_files() {
        let out = rewrite_python_manifest(
            "[project]\nlicense = \"{{license}}\"\n",
            "MIT OR Apache-2.0",
            &["LICENSE-MIT", "LICENSE-APACHE"],
        );
        assert_eq!(
            out,
            "[project]\nlicense = \"MIT OR Apache-2.0\"\nlicense-files = [\"LICENSE-MIT\", \"LICENSE-APACHE\"]\n",
        );
    }

    #[test]
    fn readme_rewrite_names_single_file_with_link() {
        let out = rewrite_readme_license(
            "# demo\n\n## License\n\nThis project is licensed under the MIT License — see LICENSE for details.\n".to_string(),
            "Apache-2.0",
            &["LICENSE"],
        );
        assert_eq!(
            out,
            "# demo\n\n## License\n\nThis project is licensed under Apache-2.0 — see [LICENSE](LICENSE) for details.\n",
        );
    }

    #[test]
    fn readme_rewrite_links_both_dual_files() {
        let out = rewrite_readme_license(
            "# demo\n\n## License\n\nOld text.\n".to_string(),
            "MIT OR Apache-2.0",
            &["LICENSE-MIT", "LICENSE-APACHE"],
        );
        assert!(out.contains("## License"));
        assert!(out.contains("MIT OR Apache-2.0"));
        assert!(out.contains(
            "see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE) for details",
        ));
        assert!(!out.contains("Old text."));
    }
}
