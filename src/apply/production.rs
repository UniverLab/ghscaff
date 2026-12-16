//! The "Environment" apply step: create and verify the `production`
//! environment for repositories whose workflows deploy from it.

use anyhow::Result;

use super::ApplyTarget;
use crate::github::{environment, repo, watch};

/// Ensure the `production` environment when the repo uses it. A missing
/// production workflow means nothing to do. A 403 or 422 (a plan or scope
/// the token cannot satisfy) prints a skip warning and the run continues;
/// any other error still stops the run.
pub(super) fn apply_production_environment_step(target: &ApplyTarget) -> Result<()> {
    if !environment::repo_uses_production(&target.client, &target.owner, &target.repo_name) {
        return Ok(());
    }
    let user = repo::get_user(&target.client)?;
    match environment::ensure_production(&target.client, &target.owner, &target.repo_name, user.id)
    {
        Ok(()) => {
            println!(
                "  ✓ production environment protected (reviewer {}, main only)",
                user.login
            );
            Ok(())
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("403") || msg.contains("422") {
                println!(
                    "  ⚠ production environment skipped ({})",
                    watch::status_text(&e)
                );
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}
