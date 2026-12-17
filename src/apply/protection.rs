//! The branch-protection step shared by `apply`'s long-lived branches.
//!
//! Under trunk-based flow only `main` is protected; under gitflow `develop`
//! gets the exact same protection (and signed-commit requirement) once it
//! exists. A refused protection warns and lets the remaining steps run.

use anyhow::Result;

use super::ApplyTarget;

/// Apply branch protection plus the signed-commit requirement to `branch`.
///
/// `required_contexts` is derived once per run so every protected branch
/// carries the same required checks. Never fails: a refused protection
/// warns exactly like `main` always did and the run continues, with no
/// signed-commit requirement on the refused branch.
pub(super) fn protect_one_branch(
    target: &ApplyTarget,
    branch: &str,
    required_contexts: &[String],
    no_signed_commits: bool,
) -> Result<()> {
    match crate::github::branches::apply_branch_protection(
        &target.client,
        &target.owner,
        &target.repo_name,
        branch,
        required_contexts,
    ) {
        Ok(()) => {
            println!("  ✓ Branch protection applied ({branch})");
            // Signed commits stay on the long-lived branches only: feature
            // branches are excluded because headless loop committers may
            // have no usable signing key.
            crate::github::signing::ensure_signed_commits(
                &target.client,
                &target.owner,
                &target.repo_name,
                branch,
                no_signed_commits,
            );
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("403") {
                println!("  ⚠ Branch protection skipped ({branch}, 403 Forbidden)");
                println!("    Possible causes:");
                println!("    • Private repo on a free org plan (requires GitHub Team)");
                println!("    • Token not authorized for this organization");
            } else {
                println!("  ⚠ Branch protection failed ({branch}): {msg}");
            }
        }
    }
    Ok(())
}
