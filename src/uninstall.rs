//! `ghscaff uninstall`: remove `~/.ghscaff` and the running binary.
//!
//! The plan lives in the Designer spec note: list the full paths first,
//! confirm with default NO (like `update`), `--yes` skips the prompt and
//! `--dry-run` only prints. No terminal + no `--yes` deletes nothing and
//! names the flag. Missing paths are skipped; a path that cannot be deleted
//! names that path. A cargo-owned binary is never deleted — only
//! `~/.ghscaff` goes, plus the `cargo uninstall` line. The GitHub token
//! itself is never printed, only where to revoke it.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

use crate::updater::is_cargo_managed_with_root;

/// Where a surviving token is revoked. The token itself is never printed.
const REVOKE_URL: &str = "https://github.com/settings/tokens";
/// Remediation printed instead of deleting a cargo-owned binary.
const CARGO_UNINSTALL_HINT: &str = "cargo uninstall ghscaff";

/// Hermetic dependencies: every fallible external fact is injected, so the
/// unit tests below never touch the real home directory or binary.
pub struct UninstallDeps<'a> {
    /// `~/.ghscaff` (vault + boilerplate cache).
    pub dir: &'a Path,
    /// The running binary (`std::env::current_exe` in production).
    pub exe: &'a Path,
    /// Cargo install root (`None` skips the cargo guard entirely).
    pub cargo_bin: Option<&'a Path>,
    /// Consent prompt; production uses `inquire::Confirm` defaulting to NO.
    pub confirm: &'a dyn Fn() -> bool,
    /// Whether stdin is a terminal (`std::io::IsTerminal` in production).
    pub is_terminal: bool,
}

/// `~/.ghscaff`. Lives here — not in `vault.rs` — so that file stays under
/// the size budget.
pub(crate) fn data_dir() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Cannot resolve home directory")?;
    Ok(home.join(".ghscaff"))
}

/// True when the running binary lives below the cargo install root.
fn is_managed(deps: &UninstallDeps<'_>) -> bool {
    deps.cargo_bin
        .is_some_and(|root| is_cargo_managed_with_root(deps.exe, Some(root.to_path_buf())))
}

/// Paths to delete, in order. Cargo-managed installs only remove the data
/// directory; the binary belongs to cargo.
fn targets<'a>(deps: &'a UninstallDeps<'a>, managed: bool) -> Vec<&'a Path> {
    if managed {
        vec![deps.dir]
    } else {
        vec![deps.dir, deps.exe]
    }
}

/// Pure message builders, so tests can pin the user-visible wording
/// (cargo hint, token-survives note) without capturing stdout.
fn targets_text(targets: &[&Path]) -> String {
    let mut out = String::from("This will delete:");
    for target in targets {
        out.push_str(&format!("\n  {}", target.display()));
    }
    out
}

fn print_targets(targets: &[&Path]) {
    println!("{}", targets_text(targets));
}

/// Delete one path. Missing paths are skipped (`Ok(false)`); anything else
/// that cannot be deleted names the path in the error.
fn remove_one(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => bail!("failed to delete {}: {error:#}", path.display()),
    }
    if path.is_dir() {
        std::fs::remove_dir_all(path)
            .with_context(|| format!("failed to delete {}", path.display()))?;
    } else {
        std::fs::remove_file(path)
            .with_context(|| format!("failed to delete {}", path.display()))?;
    }
    Ok(true)
}

fn tail_text(managed: bool) -> String {
    let mut out = String::new();
    if managed {
        out.push_str(&format!(
            "installed with cargo — run: {CARGO_UNINSTALL_HINT}\n"
        ));
    }
    out.push_str(&format!(
        "Note: your GitHub token still exists — revoke it at {REVOKE_URL} if you no longer use it."
    ));
    out
}

fn print_tail(managed: bool) {
    println!("{}", tail_text(managed));
}

/// Remove `~/.ghscaff` and the running binary after consent.
///
/// Returns the process exit code (`0`); local failures surface as `Err` so
/// the CLI exits non-zero through the normal error print.
pub fn run_uninstall(dry_run: bool, yes: bool, deps: &UninstallDeps<'_>) -> Result<i32> {
    let managed = is_managed(deps);
    let targets = targets(deps, managed);
    print_targets(&targets);
    if dry_run {
        return Ok(0);
    }
    if !yes {
        if !deps.is_terminal {
            bail!("no terminal detected: re-run with --yes to uninstall without prompting");
        }
        if !(deps.confirm)() {
            println!("Aborted.");
            return Ok(0);
        }
    }
    for target in &targets {
        remove_one(target)?;
    }
    print_tail(managed);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never_confirm() -> bool {
        panic!("must not prompt")
    }

    fn write_file(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, "data").unwrap();
    }

    #[test]
    fn dry_run_deletes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ghscaff");
        let exe = tmp.path().join("ghscaff-bin");
        std::fs::create_dir_all(&dir).unwrap();
        write_file(&dir.join("vault.enc"));
        write_file(&exe);
        let deps = UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: None,
            confirm: &never_confirm,
            is_terminal: false,
        };
        let code = run_uninstall(true, false, &deps).unwrap();
        assert_eq!(code, 0);
        assert!(dir.exists(), "dry run must not delete the data dir");
        assert!(exe.exists(), "dry run must not delete the binary");
    }

    #[test]
    fn non_terminal_without_yes_fails_naming_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ghscaff");
        let exe = tmp.path().join("ghscaff-bin");
        std::fs::create_dir_all(&dir).unwrap();
        write_file(&exe);
        let deps = UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: None,
            confirm: &never_confirm,
            is_terminal: false,
        };
        let error = run_uninstall(false, false, &deps).unwrap_err();
        assert!(
            format!("{error:#}").contains("--yes"),
            "error must name --yes, got: {error:#}"
        );
        assert!(dir.exists(), "nothing is deleted without a terminal");
        assert!(exe.exists(), "nothing is deleted without a terminal");
    }

    #[test]
    fn missing_paths_succeed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("does-not-exist");
        let exe = tmp.path().join("also-missing");
        let deps = UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: None,
            confirm: &|| true,
            is_terminal: true,
        };
        let code = run_uninstall(false, true, &deps).unwrap();
        assert_eq!(code, 0);
    }

    #[test]
    fn cargo_managed_removes_dir_only() {
        let tmp = tempfile::tempdir().unwrap();
        let cargo_root = tmp.path().join("cargo");
        let bin_dir = cargo_root.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let exe = bin_dir.join("ghscaff");
        write_file(&exe);
        let dir = tmp.path().join("ghscaff");
        std::fs::create_dir_all(&dir).unwrap();
        write_file(&dir.join("vault.enc"));
        let deps = UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: Some(&cargo_root),
            confirm: &|| true,
            is_terminal: true,
        };
        let code = run_uninstall(false, true, &deps).unwrap();
        assert_eq!(code, 0);
        assert!(!dir.exists(), "cargo-managed uninstall removes ~/.ghscaff");
        assert!(
            exe.exists(),
            "cargo-managed uninstall never deletes the binary"
        );
    }

    #[test]
    fn undeletable_path_fails_naming_it() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("parent");
        let dir = parent.join("child");
        std::fs::create_dir_all(&dir).unwrap();
        write_file(&dir.join("vault.enc"));
        let exe = tmp.path().join("missing-exe");
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
        let deps = UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: None,
            confirm: &|| true,
            is_terminal: true,
        };
        let error = run_uninstall(false, true, &deps).unwrap_err();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            format!("{error:#}").contains(&*dir.to_string_lossy()),
            "error must name the path, got: {error:#}"
        );
    }

    #[test]
    fn declined_confirm_deletes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ghscaff");
        let exe = tmp.path().join("ghscaff-bin");
        std::fs::create_dir_all(&dir).unwrap();
        write_file(&dir.join("vault.enc"));
        write_file(&exe);
        let deps = UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: None,
            confirm: &|| false,
            is_terminal: true,
        };
        let code = run_uninstall(false, false, &deps).unwrap();
        assert_eq!(code, 0);
        assert!(dir.exists(), "declined prompt must not delete the data dir");
        assert!(exe.exists(), "declined prompt must not delete the binary");
    }

    #[test]
    fn listed_paths_cover_dir_and_binary() {
        let dir = Path::new("/home/user/.ghscaff");
        let exe = Path::new("/home/user/.local/bin/ghscaff");
        let text = targets_text(&[dir, exe]);
        assert!(
            text.contains(&*dir.to_string_lossy()),
            "list must show the data dir, got: {text}"
        );
        assert!(
            text.contains(&*exe.to_string_lossy()),
            "list must show the running binary, got: {text}"
        );
    }

    #[test]
    fn cargo_tail_prints_hint_and_token_note() {
        let text = tail_text(true);
        assert!(
            text.contains(CARGO_UNINSTALL_HINT),
            "cargo-managed tail must print the cargo line, got: {text}"
        );
        assert!(
            text.contains("still exists") && text.contains(REVOKE_URL),
            "tail must say the token survives and where to revoke it, got: {text}"
        );
    }

    #[test]
    fn plain_tail_omits_cargo_hint_but_keeps_token_note() {
        let text = tail_text(false);
        assert!(
            !text.contains(CARGO_UNINSTALL_HINT),
            "non-cargo tail must not mention cargo, got: {text}"
        );
        assert!(
            text.contains("still exists") && text.contains(REVOKE_URL),
            "tail must say the token survives and where to revoke it, got: {text}"
        );
    }
}
