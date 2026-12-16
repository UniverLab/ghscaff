use anyhow::{Context, Result};
use std::process::Command;

use crate::flow::{self, Flow};
use crate::github::{client::GithubClient, labels, repo, secrets, signing, teams, watch};
use secrets_detect::detect_template_secrets;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ApplyContext {
    pub owner: String,
    pub repo: String,
    pub current_labels: Vec<labels::Label>,
    pub has_develop: bool,
    pub branch_protection_enabled: bool,
    pub has_ci_workflow: bool,
    pub current_topics: Vec<String>,
}

/// Auto-detect owner/repo from git remote origin
/// Handles both HTTPS (https://github.com/owner/repo.git) and SSH (git@github.com:owner/repo.git)
pub fn auto_detect_repo() -> Result<(String, String)> {
    let output = Command::new("git")
        .arg("remote")
        .arg("get-url")
        .arg("origin")
        .output()
        .context("Failed to execute git command. Are you in a git repository?")?;

    if !output.status.success() {
        anyhow::bail!("Failed to get git remote. Make sure you're in a git repository with an 'origin' remote.");
    }

    let remote = String::from_utf8(output.stdout)
        .context("Invalid UTF-8 in git remote URL")?
        .trim()
        .to_string();

    parse_github_remote(&remote)
}

fn parse_github_remote(remote: &str) -> Result<(String, String)> {
    // Handle HTTPS: https://github.com/owner/repo.git
    if remote.starts_with("https://") {
        let trimmed = remote
            .strip_prefix("https://github.com/")
            .context("HTTPS remote must be from github.com")?
            .strip_suffix(".git")
            .unwrap_or(remote.strip_prefix("https://github.com/").unwrap());

        let parts: Vec<&str> = trimmed.split('/').collect();
        if parts.len() >= 2 {
            return Ok((parts[0].to_string(), parts[1].to_string()));
        }
    }

    // Handle SSH: git@github.com:owner/repo.git
    if remote.starts_with("git@github.com:") {
        let trimmed = remote
            .strip_prefix("git@github.com:")
            .unwrap()
            .strip_suffix(".git")
            .unwrap_or(remote.strip_prefix("git@github.com:").unwrap());

        let parts: Vec<&str> = trimmed.split('/').collect();
        if parts.len() >= 2 {
            return Ok((parts[0].to_string(), parts[1].to_string()));
        }
    }

    anyhow::bail!(
        "Could not parse GitHub remote: {}. Expected format: https://github.com/owner/repo.git or git@github.com:owner/repo.git",
        remote
    )
}

/// Fetch current state of the repository
pub fn get_repo_state(client: &GithubClient, owner: &str, repo_name: &str) -> Result<ApplyContext> {
    // Get current labels
    let current_labels = labels::list_labels(client, owner, repo_name)?;

    // Check for develop branch
    let has_develop = check_branch_exists(client, owner, repo_name, "develop")?;

    // Check branch protection status
    let branch_protection_enabled = check_branch_protection(client, owner, repo_name, "main")?;

    // Check if CI workflow exists
    let has_ci_workflow = check_file_exists(client, owner, repo_name, ".github/workflows/ci.yml")?;

    // Get current topics
    let gh_repo = repo::get_repo(client, owner, repo_name)?;
    let current_topics = gh_repo.topics.unwrap_or_default();

    Ok(ApplyContext {
        owner: owner.to_string(),
        repo: repo_name.to_string(),
        current_labels,
        has_develop,
        branch_protection_enabled,
        has_ci_workflow,
        current_topics,
    })
}

fn check_branch_exists(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
) -> Result<bool> {
    let path = format!("/repos/{owner}/{repo}/git/ref/heads/{branch}");
    match client.get::<serde_json::Value>(&path) {
        Ok(_) => Ok(true),
        Err(_) => Ok(false),
    }
}

fn check_branch_protection(
    client: &GithubClient,
    owner: &str,
    repo: &str,
    branch: &str,
) -> Result<bool> {
    let path = format!("/repos/{owner}/{repo}/branches/{branch}/protection");
    match client.get::<serde_json::Value>(&path) {
        Ok(_) => Ok(true),
        Err(_) => Ok(false),
    }
}

fn check_file_exists(client: &GithubClient, owner: &str, repo: &str, path: &str) -> Result<bool> {
    let encoded_path = urlencoding::encode(path);
    let api_path = format!("/repos/{owner}/{repo}/contents/{encoded_path}");
    match client.get::<serde_json::Value>(&api_path) {
        Ok(_) => Ok(true),
        Err(_) => Ok(false),
    }
}

/// Sync labels idempotently - create missing, update existing
pub fn sync_labels(
    client: &GithubClient,
    owner: &str,
    repo_name: &str,
    dry_run: bool,
) -> Result<SyncResult> {
    let current = labels::list_labels(client, owner, repo_name)?;
    let standard = labels::standard_labels();

    let mut created = 0;
    let mut updated = 0;
    let mut up_to_date = 0;
    let mut deleted = 0;

    for std_label in &standard {
        if let Some(existing) = current.iter().find(|l| l.name == std_label.name) {
            if existing.color != std_label.color || existing.description != std_label.description {
                if !dry_run {
                    labels::update_label(client, owner, repo_name, &std_label.name, std_label)?;
                }
                updated += 1;
            } else {
                up_to_date += 1;
            }
        } else {
            if !dry_run {
                labels::create_label(client, owner, repo_name, std_label)?;
            }
            created += 1;
        }
    }

    for existing in &current {
        if !standard.iter().any(|s| s.name == existing.name) {
            if !dry_run {
                let _ = labels::delete_label(client, owner, repo_name, &existing.name);
            }
            deleted += 1;
        }
    }

    Ok(SyncResult {
        created,
        updated,
        up_to_date,
        deleted,
    })
}

/// Merge topics - add template topics without removing existing
pub fn merge_topics(
    client: &GithubClient,
    owner: &str,
    repo_name: &str,
    template_topics: &[&str],
    dry_run: bool,
) -> Result<bool> {
    let repo_obj = repo::get_repo(client, owner, repo_name)?;
    let mut current_topics = repo_obj.topics.unwrap_or_default();

    let mut changed = false;
    for topic in template_topics {
        if !current_topics.contains(&topic.to_string()) {
            current_topics.push(topic.to_string());
            changed = true;
        }
    }

    if changed && !dry_run {
        repo::set_topics(client, owner, repo_name, &current_topics)?;
    }

    Ok(changed)
}

#[derive(Debug, Clone)]
pub struct SyncResult {
    pub created: usize,
    pub updated: usize,
    pub up_to_date: usize,
    pub deleted: usize,
}

/// Everything `run_apply` resolves once up front: the API client, the
/// owner/repo being updated, and the vault passphrase used for template secrets.
struct ApplyTarget {
    client: GithubClient,
    owner: String,
    repo_name: String,
    passphrase: String,
    no_watch: bool,
}

impl ApplyTarget {
    /// Resolve the token, build the client and determine the target repo.
    fn resolve(repo_arg: Option<&str>) -> Result<Self> {
        let (token, passphrase) = crate::github::client::resolve_token()?;
        let client = GithubClient::new(&token);

        let (owner, repo_name) = if let Some(repo) = repo_arg {
            parse_owner_repo(repo)?
        } else {
            auto_detect_repo()?
        };

        Ok(Self {
            client,
            owner,
            repo_name,
            passphrase,
            no_watch: false,
        })
    }
}

/// Resolve the branch flow: `--flow` wins, otherwise `--yes` defaults to
/// trunk-based and an interactive run asks with trunk-based preselected.
fn resolve_apply_flow(flow_override: Option<Flow>, yes: bool) -> Result<Flow> {
    match flow_override {
        Some(flow) => Ok(flow),
        None if yes => Ok(Flow::Trunk),
        None => flow::resolve(None),
    }
}

/// Print the "checking" line, fetch the repo state and show the summary.
/// `--flow` skips the branch-flow prompt; otherwise the preview asks with
/// trunk-based preselected (or defaults to trunk under `--yes`),
/// before the confirmation.
fn print_apply_preview(
    target: &ApplyTarget,
    flow_override: Option<Flow>,
    yes: bool,
) -> Result<(ApplyContext, Flow)> {
    println!(
        "  Checking existing repo... {}/{}",
        target.owner, target.repo_name
    );
    let ctx = get_repo_state(&target.client, &target.owner, &target.repo_name)?;
    let flow = resolve_apply_flow(flow_override, yes)?;

    // Display summary
    println!();
    println!("  Summary of changes:");
    println!("  ◆ Labels: checking...");
    let label_result = sync_labels(&target.client, &target.owner, &target.repo_name, true)?; // dry check
    if label_result.created > 0 || label_result.updated > 0 || label_result.deleted > 0 {
        println!(
            "    • {} to create, {} to update, {} to delete, {} up to date",
            label_result.created,
            label_result.updated,
            label_result.deleted,
            label_result.up_to_date
        );
    } else {
        println!("    • all up to date");
    }

    println!("  ◆ Branch protection (main): {}", {
        if ctx.branch_protection_enabled {
            "enabled"
        } else {
            "would apply"
        }
    });

    println!("  ◆ develop branch: {}", {
        if flow == Flow::Trunk {
            "not used (trunk-based)"
        } else if ctx.has_develop {
            "exists"
        } else {
            "would create"
        }
    });

    println!("  ◆ CI workflow: {}", {
        if ctx.has_ci_workflow {
            "exists"
        } else {
            "would create"
        }
    });

    crate::github::security::preview_line(&target.client, &target.owner, &target.repo_name);

    if !target.no_watch {
        println!(
            "  ◆ Watch: would subscribe you to {}/{} (use --no-watch to skip)",
            target.owner, target.repo_name
        );
    }

    Ok((ctx, flow))
}

/// Ask whether to grant org teams access and, if so, collect the selected
/// teams with the permission picked for each of them.
fn collect_apply_team_access(client: &GithubClient, owner: &str) -> Result<Vec<teams::TeamAccess>> {
    let want_teams = inquire::Confirm::new("Add team access?")
        .with_default(false)
        .prompt()?;
    collect_team_access_after(client, owner, want_teams, |team_names| {
        Ok(inquire::MultiSelect::new("Select teams:", team_names)
            .with_help_message("space select  enter confirm")
            .prompt_skippable()?)
    })
}

/// The prompt-free remainder of [`collect_apply_team_access`]: list the org
/// teams and collect the selection once the user already said yes. The
/// team-selection prompt is injected so tests can drive every branch
/// without a TTY.
fn collect_team_access_after(
    client: &GithubClient,
    owner: &str,
    want_teams: bool,
    prompt_selections: impl Fn(Vec<String>) -> Result<Option<Vec<String>>>,
) -> Result<Vec<teams::TeamAccess>> {
    if !want_teams {
        return Ok(vec![]);
    }

    let Ok(org_teams) = list_org_teams(client, owner) else {
        return Ok(vec![]);
    };
    if org_teams.is_empty() {
        return Ok(vec![]);
    }

    let team_names: Vec<String> = org_teams.iter().map(|t| t.name.clone()).collect();
    let Some(selections) = prompt_selections(team_names)? else {
        return Ok(vec![]);
    };

    select_team_access(&org_teams, &selections, prompt_apply_team_permission)
}

/// Match each selected display name against the org team list and resolve
/// the permission for every match through `permission_for`.
fn select_team_access(
    org_teams: &[teams::Team],
    selections: &[String],
    permission_for: impl Fn(&teams::Team) -> Result<teams::TeamAccess>,
) -> Result<Vec<teams::TeamAccess>> {
    let mut selected_teams = vec![];
    for selected_team_display in selections {
        let Some(team) = org_teams.iter().find(|t| t.name == *selected_team_display) else {
            continue;
        };
        selected_teams.push(permission_for(team)?);
    }
    Ok(selected_teams)
}

/// Ask which permission to grant one selected team.
fn prompt_apply_team_permission(team: &teams::Team) -> Result<teams::TeamAccess> {
    let permission = inquire::Select::new(
        &format!("Permission for {} team:", team.name),
        vec!["pull", "triage", "push", "admin"],
    )
    .prompt()?;

    Ok(teams::TeamAccess {
        team_slug: team.slug.clone(),
        permission: permission.to_string(),
    })
}

/// Step 1 — sync the standard label set.
fn apply_labels_step(target: &ApplyTarget) -> Result<()> {
    sync_labels(&target.client, &target.owner, &target.repo_name, false)?;
    println!("  ✓ Labels synced");
    Ok(())
}

/// Step 2 — branch protection (always applied to ensure the correct config).
/// Required contexts are derived from the repo's live workflow files, never
/// hardcoded, so a renamed job can't leave a required check pointing at a
/// name nothing will ever report.
fn apply_branch_protection_step(target: &ApplyTarget, no_signed_commits: bool) -> Result<()> {
    let workflow_files = crate::github::contents::fetch_workflow_sources(
        &target.client,
        &target.owner,
        &target.repo_name,
        &[".github/workflows/ci.yml"],
    );
    let workflow_sources: Vec<crate::checks::WorkflowSource> = workflow_files
        .iter()
        .map(|(path, content)| crate::checks::WorkflowSource { path, content })
        .collect();
    let required_contexts = crate::checks::derive_required_contexts(&workflow_sources);
    match crate::github::branches::apply_branch_protection(
        &target.client,
        &target.owner,
        &target.repo_name,
        "main",
        &required_contexts,
    ) {
        Ok(()) => {
            println!("  ✓ Branch protection applied");
            // Signed commits stay on the long-lived branches only: feature
            // branches are excluded because headless loop committers may
            // have no usable signing key.
            signing::ensure_signed_commits(
                &target.client,
                &target.owner,
                &target.repo_name,
                "main",
                no_signed_commits,
            );
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("403") {
                println!("  ⚠ Branch protection skipped (403 Forbidden)");
                println!("    Possible causes:");
                println!("    • Private repo on a free org plan (requires GitHub Team)");
                println!("    • Token not authorized for this organization");
            } else {
                println!("  ⚠ Branch protection failed: {msg}");
            }
        }
    }
    Ok(())
}

/// Step 3 — develop branch, only under gitflow and when it doesn't exist
/// yet. Under trunk-based flow an existing `develop` is left untouched:
/// never created, never deleted, never protected.
fn apply_develop_branch_step(target: &ApplyTarget, ctx: &ApplyContext, flow: Flow) -> Result<()> {
    if flow != Flow::Gitflow || ctx.has_develop {
        return Ok(());
    }
    create_develop_branch(&target.client, &target.owner, &target.repo_name)?;
    println!("  ✓ develop branch created");
    Ok(())
}

/// Step 4 — merge the scaffold topics into the repo's topic list.
fn apply_topics_step(target: &ApplyTarget) -> Result<()> {
    match merge_topics(
        &target.client,
        &target.owner,
        &target.repo_name,
        &["github", "scaffold"],
        false,
    ) {
        Ok(true) => println!("  ✓ Topics updated"),
        Ok(false) => {}
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("403") {
                println!("  ⚠ Topics skipped (403 Forbidden) — token may lack org write access");
            } else {
                println!("  ⚠ Topics failed: {msg}");
            }
        }
    }
    Ok(())
}

/// Step 5 — grant the teams selected earlier access to the repo.
fn apply_team_access_step(
    target: &ApplyTarget,
    selected_teams: &[teams::TeamAccess],
) -> Result<()> {
    for team in selected_teams {
        match add_team_to_repo(
            &target.client,
            &target.owner,
            &target.repo_name,
            &team.team_slug,
            &team.permission,
            false,
        ) {
            Ok(()) => println!(
                "  ✓ Team {} added with {} access",
                team.team_slug, team.permission
            ),
            Err(e) => {
                let msg = format!("{e:#}");
                if msg.contains("403") {
                    println!(
                        "  ⚠ Team {} skipped (403 Forbidden) — token may lack org write access",
                        team.team_slug
                    );
                } else {
                    println!("  ⚠ Failed to add team {}: {msg}", team.team_slug);
                }
            }
        }
    }
    Ok(())
}

/// Step 6 — secrets from the template (detected from the repo's marker
/// files), skipping the ones the repo already has or its organization
/// provides. Under `--yes` a missing vault value is skipped with a
/// warning, never prompted. When the repo uses the `production`
/// environment, secrets live there instead of on the repo: presence is
/// read from the environment's list and values are written with
/// [`crate::github::environment::set_environment_secret`].
fn apply_missing_secrets_step(target: &ApplyTarget, yes: bool) -> Result<()> {
    let secret_specs = detect_template_secrets(&target.client, &target.owner, &target.repo_name);
    if secret_specs.is_empty() {
        return Ok(());
    }

    let uses_production = crate::github::environment::repo_uses_production(
        &target.client,
        &target.owner,
        &target.repo_name,
    );
    let mut present = if uses_production {
        crate::github::environment::list_environment_secret_names(
            &target.client,
            &target.owner,
            &target.repo_name,
            "production",
        )
    } else {
        secrets::list_secret_names(&target.client, &target.owner, &target.repo_name)
            .unwrap_or_default()
    };
    present.extend(secrets::list_org_secret_names(
        &target.client,
        &target.owner,
        &target.repo_name,
    ));
    let missing = crate::templates::secrets_to_configure(&secret_specs, &present);
    if missing.is_empty() {
        return Ok(());
    }

    println!();
    println!("  ◆ Secrets required by template:");
    for spec in &missing {
        println!("    • {} — {}", spec.name, spec.description);
    }
    println!();
    for spec in missing {
        let value = if let Some(val) = crate::vault::resolve_secret(&spec.name, &target.passphrase)?
        {
            Some(val)
        } else if yes {
            println!(
                "  ⚠ {} not set (no vault value; --yes does not prompt)",
                spec.name
            );
            None
        } else {
            crate::wizard::prompt_secret_value(spec, &target.passphrase)?
        };
        if let Some(val) = value {
            if uses_production {
                match crate::github::environment::set_environment_secret(
                    &target.client,
                    &target.owner,
                    &target.repo_name,
                    "production",
                    &spec.name,
                    &val,
                ) {
                    Ok(()) => println!("  ✓ Secret {} configured in production", spec.name),
                    Err(e) => println!("  ⚠ Failed to set {}: {e:#}", spec.name),
                }
            } else {
                match secrets::set_secret(
                    &target.client,
                    &target.owner,
                    &target.repo_name,
                    &spec.name,
                    &val,
                ) {
                    Ok(()) => println!("  ✓ Secret {} configured", spec.name),
                    Err(e) => println!("  ⚠ Failed to set {}: {e:#}", spec.name),
                }
            }
        }
    }
    Ok(())
}

/// Main apply mode orchestrator. Under `--yes` the flags are the answers:
/// teams come from `--team` only and the final confirmation is skipped.
pub fn run_apply(
    repo_arg: Option<&str>,
    dry_run: bool,
    flow_override: Option<Flow>,
    team_flags: Vec<String>,
    yes: bool,
    no_signed_commits: bool,
    no_watch: bool,
) -> Result<()> {
    // Fail fast — a bad --team never reaches the token or any API call.
    let flag_teams = crate::wizard::flags::parse_teams(&team_flags)?;
    let mut target = ApplyTarget::resolve(repo_arg)?;
    target.no_watch = no_watch;
    let (ctx, flow) = print_apply_preview(&target, flow_override, yes)?;
    apply_changes(
        &target,
        &ctx,
        dry_run,
        flow,
        &flag_teams,
        yes,
        no_signed_commits,
    )
}

/// Team source for apply: `--team` flags replace the team-selection
/// prompts on every run (interactive or not); without flags `--yes`
/// adds no team and an interactive run still asks.
fn resolve_apply_teams(
    flag_teams: &[teams::TeamAccess],
    client: &GithubClient,
    owner: &str,
    yes: bool,
) -> Result<Vec<teams::TeamAccess>> {
    if !flag_teams.is_empty() {
        return Ok(flag_teams.to_vec());
    }
    if yes {
        return Ok(vec![]);
    }
    collect_apply_team_access(client, owner)
}

/// The prompt-free remainder of [`run_apply`] after the preview: honour
/// `dry_run`, then resolve the team selection and ask the final
/// confirmation (both skipped under `--yes`, where the flags already
/// answered).
fn apply_changes(
    target: &ApplyTarget,
    ctx: &ApplyContext,
    dry_run: bool,
    flow: Flow,
    flag_teams: &[teams::TeamAccess],
    yes: bool,
    no_signed_commits: bool,
) -> Result<()> {
    if dry_run {
        println!();
        println!("  [dry-run] No changes applied.");
        return Ok(());
    }

    if yes {
        return apply_confirmed(target, ctx, flag_teams, true, flow, yes, no_signed_commits);
    }

    println!();
    let selected_teams = resolve_apply_teams(flag_teams, &target.client, &target.owner, yes)?;

    println!();
    let confirmed = inquire::Confirm::new("Apply these changes?")
        .with_default(true)
        .prompt()?;

    apply_confirmed(
        target,
        ctx,
        &selected_teams,
        confirmed,
        flow,
        yes,
        no_signed_commits,
    )
}

/// Run every apply step once the user confirmed; a declined confirmation
/// aborts before any request is made.
fn apply_confirmed(
    target: &ApplyTarget,
    ctx: &ApplyContext,
    selected_teams: &[teams::TeamAccess],
    confirmed: bool,
    flow: Flow,
    yes: bool,
    no_signed_commits: bool,
) -> Result<()> {
    if !confirmed {
        println!("  Aborted.");
        return Ok(());
    }

    // Apply all changes
    println!();
    println!("  Applying changes...");
    apply_labels_step(target)?;
    apply_branch_protection_step(target, no_signed_commits)?;
    crate::github::security::ensure_all(&target.client, &target.owner, &target.repo_name, false)?;
    apply_develop_branch_step(target, ctx, flow)?;
    apply_topics_step(target)?;
    apply_team_access_step(target, selected_teams)?;
    production::apply_production_environment_step(target)?;
    apply_missing_secrets_step(target, yes)?;
    watch::ensure_watched(
        &target.client,
        &target.owner,
        &target.repo_name,
        target.no_watch,
    );

    println!();
    println!("  Done!");
    Ok(())
}

pub fn parse_owner_repo(input: &str) -> Result<(String, String)> {
    let parts: Vec<&str> = input.split('/').collect();
    if parts.len() != 2 {
        anyhow::bail!("Invalid repo format. Use: owner/repo");
    }
    Ok((parts[0].to_string(), parts[1].to_string()))
}

/// List teams available in organization
pub fn list_org_teams(client: &GithubClient, _owner: &str) -> Result<Vec<teams::Team>> {
    teams::list_teams(client)
}

/// Add team to repository with specified permission
pub fn add_team_to_repo(
    client: &GithubClient,
    owner: &str,
    repo_name: &str,
    team_slug: &str,
    permission: &str,
    dry_run: bool,
) -> Result<()> {
    if !dry_run {
        teams::add_team_to_repo(client, owner, repo_name, team_slug, permission)?;
    }
    Ok(())
}

fn create_develop_branch(client: &GithubClient, owner: &str, repo_name: &str) -> Result<()> {
    use crate::github::branches;
    let main_sha = branches::get_branch_sha(client, owner, repo_name, "main")?;
    branches::create_branch(client, owner, repo_name, "develop", &main_sha)?;
    Ok(())
}

mod production;
mod secrets_detect;

#[cfg(test)]
mod step_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_https_remote() {
        let remote = "https://github.com/owner/repo.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_https_remote_no_git_suffix() {
        let remote = "https://github.com/owner/repo";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_ssh_remote() {
        let remote = "git@github.com:owner/repo.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_ssh_remote_no_git_suffix() {
        let remote = "git@github.com:owner/repo";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_invalid_remote() {
        let remote = "https://gitlab.com/owner/repo.git";
        let result = parse_github_remote(remote);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_owner_repo_valid() {
        let (owner, repo) = parse_owner_repo("myowner/myrepo").unwrap();
        assert_eq!(owner, "myowner");
        assert_eq!(repo, "myrepo");
    }

    #[test]
    fn test_parse_owner_repo_invalid() {
        let result = parse_owner_repo("invalid-format");
        assert!(result.is_err());
    }

    #[test]
    fn test_sync_result_struct() {
        let result = SyncResult {
            created: 2,
            updated: 1,
            up_to_date: 9,
            deleted: 3,
        };
        assert_eq!(result.created, 2);
        assert_eq!(result.updated, 1);
        assert_eq!(result.up_to_date, 9);
        assert_eq!(result.deleted, 3);
    }

    #[test]
    fn test_parse_https_remote_deep_path() {
        let remote = "https://github.com/org-name/repo-name.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "org-name");
        assert_eq!(repo, "repo-name");
    }

    #[test]
    fn test_parse_ssh_remote_deep_path() {
        let remote = "git@github.com:org-name/repo-name.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "org-name");
        assert_eq!(repo, "repo-name");
    }

    #[test]
    fn test_parse_empty_remote() {
        assert!(parse_github_remote("").is_err());
    }

    #[test]
    fn test_parse_ssh_single_component() {
        assert!(parse_github_remote("git@github.com:onlyone").is_err());
    }

    #[test]
    fn test_parse_https_single_component() {
        assert!(parse_github_remote("https://github.com/onlyone").is_err());
    }

    #[test]
    fn test_parse_http_not_github() {
        assert!(parse_github_remote("http://github.com/a/b").is_err());
    }

    #[test]
    fn test_parse_owner_repo_empty() {
        assert!(parse_owner_repo("").is_err());
    }

    #[test]
    fn test_parse_owner_repo_too_many_slashes() {
        assert!(parse_owner_repo("a/b/c").is_err());
    }

    #[test]
    fn test_apply_context_struct() {
        let ctx = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: vec![],
            has_develop: true,
            branch_protection_enabled: false,
            has_ci_workflow: true,
            current_topics: vec!["rust".into()],
        };
        assert_eq!(ctx.owner, "o");
        assert!(ctx.has_develop);
        assert!(!ctx.branch_protection_enabled);
        assert!(ctx.has_ci_workflow);
        assert_eq!(ctx.current_topics, vec!["rust"]);
    }

    #[test]
    fn test_add_team_to_repo_dry_run() {
        // dry_run=true should succeed without any client
        // We can't test with a real client, but we verify the function compiles
        // and the dry_run path doesn't panic by checking the signature
        let _: fn(&GithubClient, &str, &str, &str, &str, bool) -> Result<()> = add_team_to_repo;
    }

    #[test]
    fn test_list_org_teams_signature() {
        let _: fn(&GithubClient, &str) -> Result<Vec<teams::Team>> = list_org_teams;
    }

    #[test]
    fn test_parse_ssh_with_different_host() {
        // SSH but not github.com
        let remote = "git@gitlab.com:owner/repo.git";
        assert!(parse_github_remote(remote).is_err());
    }

    #[test]
    fn test_parse_https_with_trailing_slash() {
        let remote = "https://github.com/owner/repo/";
        let result = parse_github_remote(remote);
        // Trailing slash means split gives ["owner", "repo", ""] -> 3 parts but last is empty
        assert!(result.is_ok());
        let (owner, repo) = result.unwrap();
        assert_eq!(owner, "owner");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_owner_repo_with_hyphens() {
        let (owner, repo) = parse_owner_repo("my-org/my-repo").unwrap();
        assert_eq!(owner, "my-org");
        assert_eq!(repo, "my-repo");
    }

    #[test]
    fn test_parse_owner_repo_with_underscores() {
        let (owner, repo) = parse_owner_repo("my_org/my_repo").unwrap();
        assert_eq!(owner, "my_org");
        assert_eq!(repo, "my_repo");
    }

    #[test]
    fn test_parse_owner_repo_with_dots() {
        let (owner, repo) = parse_owner_repo("org/my.repo").unwrap();
        assert_eq!(owner, "org");
        assert_eq!(repo, "my.repo");
    }

    #[test]
    fn test_parse_owner_repo_single_slash() {
        let (owner, repo) = parse_owner_repo("/").unwrap();
        assert_eq!(owner, "");
        assert_eq!(repo, "");
    }

    #[test]
    fn test_sync_result_all_zeros() {
        let result = SyncResult {
            created: 0,
            updated: 0,
            up_to_date: 0,
            deleted: 0,
        };
        assert_eq!(
            result.created + result.updated + result.up_to_date + result.deleted,
            0
        );
    }

    #[test]
    fn test_sync_result_clone() {
        let result = SyncResult {
            created: 1,
            updated: 2,
            up_to_date: 3,
            deleted: 4,
        };
        let cloned = result.clone();
        assert_eq!(result.created, cloned.created);
        assert_eq!(result.updated, cloned.updated);
        assert_eq!(result.up_to_date, cloned.up_to_date);
        assert_eq!(result.deleted, cloned.deleted);
    }

    #[test]
    fn test_sync_result_debug() {
        let result = SyncResult {
            created: 1,
            updated: 2,
            up_to_date: 3,
            deleted: 4,
        };
        let dbg = format!("{:?}", result);
        assert!(dbg.contains("SyncResult"));
    }

    #[test]
    fn test_apply_context_clone() {
        let ctx = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: vec![],
            has_develop: false,
            branch_protection_enabled: true,
            has_ci_workflow: false,
            current_topics: vec![],
        };
        let cloned = ctx.clone();
        assert_eq!(ctx.owner, cloned.owner);
        assert_eq!(ctx.repo, cloned.repo);
        assert_eq!(ctx.has_develop, cloned.has_develop);
        assert_eq!(
            ctx.branch_protection_enabled,
            cloned.branch_protection_enabled
        );
        assert_eq!(ctx.has_ci_workflow, cloned.has_ci_workflow);
    }

    #[test]
    fn test_apply_context_debug() {
        let ctx = ApplyContext {
            owner: "org".into(),
            repo: "repo".into(),
            current_labels: vec![],
            has_develop: true,
            branch_protection_enabled: false,
            has_ci_workflow: true,
            current_topics: vec!["rust".into()],
        };
        let dbg = format!("{:?}", ctx);
        assert!(dbg.contains("ApplyContext"));
        assert!(dbg.contains("org"));
        assert!(dbg.contains("repo"));
    }

    #[test]
    fn test_apply_context_with_labels() {
        let ctx = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: vec![
                labels::Label {
                    name: "bug".into(),
                    color: "d73a4a".into(),
                    description: "A bug".into(),
                },
                labels::Label {
                    name: "feature".into(),
                    color: "a2eeef".into(),
                    description: "A feature".into(),
                },
            ],
            has_develop: false,
            branch_protection_enabled: false,
            has_ci_workflow: false,
            current_topics: vec![],
        };
        assert_eq!(ctx.current_labels.len(), 2);
    }

    #[test]
    fn test_apply_context_multiple_topics() {
        let ctx = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: vec![],
            has_develop: false,
            branch_protection_enabled: false,
            has_ci_workflow: false,
            current_topics: vec![
                "rust".into(),
                "cli".into(),
                "github".into(),
                "scaffold".into(),
            ],
        };
        assert_eq!(ctx.current_topics.len(), 4);
    }

    #[test]
    fn test_parse_owner_repo_white_space() {
        assert!(parse_owner_repo("  ").is_err());
    }

    #[test]
    fn test_parse_owner_repo_tabs() {
        // Tabs are valid in split, so this actually parses as "a\t" and "\tb"
        let result = parse_owner_repo("a\t/\tb");
        assert!(result.is_ok());
        let (owner, repo) = result.unwrap();
        assert_eq!(owner, "a\t");
        assert_eq!(repo, "\tb");
    }

    #[test]
    fn test_parse_https_url_with_port() {
        let remote = "https://github.com:8443/owner/repo.git";
        // This is not a valid github HTTPS URL (port in URL)
        assert!(parse_github_remote(remote).is_err());
    }

    #[test]
    fn test_parse_ssh_port_in_host() {
        let remote = "ssh://git@github.com/owner/repo.git";
        // ssh:// prefix is not handled
        assert!(parse_github_remote(remote).is_err());
    }

    #[test]
    fn test_parse_https_remote_with_nested_path() {
        let remote = "https://github.com/org/sub/repo.git";
        let result = parse_github_remote(remote);
        assert!(result.is_ok());
        let (owner, repo) = result.unwrap();
        assert_eq!(owner, "org");
        assert_eq!(repo, "sub");
    }

    #[test]
    fn test_parse_ssh_remote_with_nested_path() {
        let remote = "git@github.com:org/sub/repo.git";
        let result = parse_github_remote(remote);
        assert!(result.is_ok());
        let (owner, repo) = result.unwrap();
        assert_eq!(owner, "org");
        assert_eq!(repo, "sub");
    }

    #[test]
    fn test_parse_owner_repo_single_char() {
        let (owner, repo) = parse_owner_repo("a/b").unwrap();
        assert_eq!(owner, "a");
        assert_eq!(repo, "b");
    }

    #[test]
    fn test_parse_owner_repo_long_names() {
        let (owner, repo) = parse_owner_repo("very-long-owner-name/very-long-repo-name").unwrap();
        assert_eq!(owner, "very-long-owner-name");
        assert_eq!(repo, "very-long-repo-name");
    }

    #[test]
    fn test_sync_result_fields_access() {
        let result = SyncResult {
            created: 10,
            updated: 20,
            up_to_date: 30,
            deleted: 40,
        };
        assert_eq!(
            result.created + result.updated + result.up_to_date + result.deleted,
            100
        );
    }

    #[test]
    fn test_apply_context_with_multiple_labels() {
        let labels: Vec<labels::Label> = (0..10)
            .map(|i| labels::Label {
                name: format!("label{i}"),
                color: format!("{:06x}", i * 1000),
                description: format!("Label {i}"),
            })
            .collect();
        let ctx = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: labels.clone(),
            has_develop: true,
            branch_protection_enabled: true,
            has_ci_workflow: true,
            current_topics: vec![],
        };
        assert_eq!(ctx.current_labels.len(), 10);
        assert_eq!(ctx.current_labels[5].name, "label5");
    }

    #[test]
    fn test_apply_context_equality() {
        let a = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: vec![],
            has_develop: true,
            branch_protection_enabled: false,
            has_ci_workflow: true,
            current_topics: vec!["rust".into()],
        };
        let b = a.clone();
        assert_eq!(a.owner, b.owner);
        assert_eq!(a.repo, b.repo);
        assert_eq!(a.has_develop, b.has_develop);
        assert_eq!(a.branch_protection_enabled, b.branch_protection_enabled);
        assert_eq!(a.has_ci_workflow, b.has_ci_workflow);
        assert_eq!(a.current_topics, b.current_topics);
    }

    #[test]
    fn test_apply_context_debug_format() {
        let ctx = ApplyContext {
            owner: "test-owner".into(),
            repo: "test-repo".into(),
            current_labels: vec![],
            has_develop: false,
            branch_protection_enabled: false,
            has_ci_workflow: false,
            current_topics: vec![],
        };
        let dbg = format!("{:?}", ctx);
        assert!(dbg.contains("test-owner"));
        assert!(dbg.contains("test-repo"));
    }

    #[test]
    fn test_sync_result_debug_format() {
        let result = SyncResult {
            created: 5,
            updated: 3,
            up_to_date: 10,
            deleted: 2,
        };
        let dbg = format!("{:?}", result);
        assert!(dbg.contains("5"));
        assert!(dbg.contains("3"));
        assert!(dbg.contains("10"));
        assert!(dbg.contains("2"));
    }

    #[test]
    fn test_sync_result_clone_fields() {
        let result = SyncResult {
            created: 1,
            updated: 2,
            up_to_date: 3,
            deleted: 4,
        };
        let cloned = result.clone();
        assert_eq!(result.created, cloned.created);
        assert_eq!(result.updated, cloned.updated);
        assert_eq!(result.up_to_date, cloned.up_to_date);
        assert_eq!(result.deleted, cloned.deleted);
    }

    #[test]
    fn test_parse_owner_repo_numeric_parts() {
        let (owner, repo) = parse_owner_repo("123/456").unwrap();
        assert_eq!(owner, "123");
        assert_eq!(repo, "456");
    }

    #[test]
    fn test_parse_https_remote_with_dot_git_suffix_only() {
        let remote = "https://github.com/user/project.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "user");
        assert_eq!(repo, "project");
    }

    #[test]
    fn test_parse_ssh_remote_with_dot_git_suffix_only() {
        let remote = "git@github.com:user/project.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "user");
        assert_eq!(repo, "project");
    }

    #[test]
    fn test_parse_https_not_github() {
        assert!(parse_github_remote("https://gitlab.com/owner/repo.git").is_err());
    }

    #[test]
    fn test_parse_ssh_not_github() {
        assert!(parse_github_remote("git@gitlab.com:owner/repo.git").is_err());
    }

    #[test]
    fn test_parse_github_remote_bitbucket() {
        assert!(parse_github_remote("https://bitbucket.org/owner/repo.git").is_err());
    }

    #[test]
    fn test_apply_context_clone_debug() {
        let ctx = ApplyContext {
            owner: "org".into(),
            repo: "repo".into(),
            current_labels: vec![labels::Label {
                name: "bug".into(),
                color: "ff0000".into(),
                description: "Bug".into(),
            }],
            has_develop: true,
            branch_protection_enabled: true,
            has_ci_workflow: true,
            current_topics: vec!["rust".into(), "cli".into()],
        };
        let cloned = ctx.clone();
        assert_eq!(cloned.current_labels.len(), 1);
        assert_eq!(cloned.current_topics.len(), 2);
    }

    #[test]
    fn test_add_team_to_repo_signature_types() {
        let _: fn(&GithubClient, &str, &str, &str, &str, bool) -> Result<()> = add_team_to_repo;
    }

    #[test]
    fn test_list_org_teams_signature_types() {
        let _: fn(&GithubClient, &str) -> Result<Vec<teams::Team>> = list_org_teams;
    }

    #[test]
    fn test_apply_context_empty_topics() {
        let ctx = ApplyContext {
            owner: "o".into(),
            repo: "r".into(),
            current_labels: vec![],
            has_develop: false,
            branch_protection_enabled: false,
            has_ci_workflow: false,
            current_topics: vec![],
        };
        assert!(ctx.current_topics.is_empty());
    }

    #[test]
    fn test_sync_result_negative_impossible() {
        let result = SyncResult {
            created: 0,
            updated: 0,
            up_to_date: 0,
            deleted: 0,
        };
        assert_eq!(result.created, 0);
        assert_eq!(result.updated, 0);
        assert_eq!(result.up_to_date, 0);
        assert_eq!(result.deleted, 0);
    }

    #[test]
    fn test_parse_github_remote_exact_https() {
        let remote = "https://github.com/octocat/hello-world.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "octocat");
        assert_eq!(repo, "hello-world");
    }

    #[test]
    fn test_parse_github_remote_exact_ssh() {
        let remote = "git@github.com:octocat/hello-world.git";
        let (owner, repo) = parse_github_remote(remote).unwrap();
        assert_eq!(owner, "octocat");
        assert_eq!(repo, "hello-world");
    }

    #[test]
    fn test_parse_owner_repo_exact_match() {
        let (owner, repo) = parse_owner_repo("octocat/hello-world").unwrap();
        assert_eq!(owner, "octocat");
        assert_eq!(repo, "hello-world");
    }

    #[test]
    fn test_apply_context_all_fields_set() {
        let ctx = ApplyContext {
            owner: "my-org".into(),
            repo: "my-repo".into(),
            current_labels: vec![
                labels::Label {
                    name: "bug".into(),
                    color: "d73a4a".into(),
                    description: "Bug".into(),
                },
                labels::Label {
                    name: "enhancement".into(),
                    color: "a2eeef".into(),
                    description: "Enhancement".into(),
                },
            ],
            has_develop: true,
            branch_protection_enabled: true,
            has_ci_workflow: true,
            current_topics: vec!["rust".into(), "cli".into(), "github".into()],
        };
        assert_eq!(ctx.owner, "my-org");
        assert_eq!(ctx.repo, "my-repo");
        assert_eq!(ctx.current_labels.len(), 2);
        assert!(ctx.has_develop);
        assert!(ctx.branch_protection_enabled);
        assert!(ctx.has_ci_workflow);
        assert_eq!(ctx.current_topics.len(), 3);
    }

    #[test]
    fn test_apply_context_clone_preserves_all_fields() {
        let ctx = ApplyContext {
            owner: "org".into(),
            repo: "repo".into(),
            current_labels: vec![labels::Label {
                name: "bug".into(),
                color: "ff0000".into(),
                description: "Bug".into(),
            }],
            has_develop: true,
            branch_protection_enabled: true,
            has_ci_workflow: true,
            current_topics: vec!["rust".into()],
        };
        let cloned = ctx.clone();
        assert_eq!(ctx.owner, cloned.owner);
        assert_eq!(ctx.repo, cloned.repo);
        assert_eq!(ctx.current_labels.len(), cloned.current_labels.len());
        assert_eq!(ctx.has_develop, cloned.has_develop);
        assert_eq!(
            ctx.branch_protection_enabled,
            cloned.branch_protection_enabled
        );
        assert_eq!(ctx.has_ci_workflow, cloned.has_ci_workflow);
        assert_eq!(ctx.current_topics, cloned.current_topics);
    }

    #[test]
    fn test_sync_result_all_positive() {
        let result = SyncResult {
            created: 100,
            updated: 200,
            up_to_date: 300,
            deleted: 400,
        };
        assert_eq!(result.created, 100);
        assert_eq!(result.updated, 200);
        assert_eq!(result.up_to_date, 300);
        assert_eq!(result.deleted, 400);
    }

    #[test]
    fn test_parse_github_remote_just_prefix_https() {
        assert!(parse_github_remote("https://github.com/").is_err());
    }

    #[test]
    fn test_parse_github_remote_just_prefix_ssh() {
        assert!(parse_github_remote("git@github.com:").is_err());
    }

    #[test]
    fn test_parse_owner_repo_only_slash() {
        let (owner, repo) = parse_owner_repo("/").unwrap();
        assert_eq!(owner, "");
        assert_eq!(repo, "");
    }

    #[test]
    fn test_add_team_to_repo_types() {
        let _: fn(&GithubClient, &str, &str, &str, &str, bool) -> Result<()> = add_team_to_repo;
    }

    #[test]
    fn test_list_org_teams_types() {
        let _: fn(&GithubClient, &str) -> Result<Vec<teams::Team>> = list_org_teams;
    }

    #[test]
    fn test_apply_context_debug_format_all_fields() {
        let ctx = ApplyContext {
            owner: "org".into(),
            repo: "repo".into(),
            current_labels: vec![],
            has_develop: true,
            branch_protection_enabled: false,
            has_ci_workflow: true,
            current_topics: vec!["rust".into()],
        };
        let dbg = format!("{:?}", ctx);
        assert!(dbg.contains("org"));
        assert!(dbg.contains("repo"));
        assert!(dbg.contains("true"));
        assert!(dbg.contains("false"));
    }

    #[test]
    fn test_sync_result_debug_format_all_fields() {
        let result = SyncResult {
            created: 1,
            updated: 2,
            up_to_date: 3,
            deleted: 4,
        };
        let dbg = format!("{:?}", result);
        assert!(dbg.contains("1"));
        assert!(dbg.contains("2"));
        assert!(dbg.contains("3"));
        assert!(dbg.contains("4"));
    }

    // ── Mock-based integration tests ──────────────────────────────

    use super::super::github::test_utils::{mock_client, start_mock_server};

    #[test]
    fn check_branch_exists_returns_true_when_found() {
        let url = start_mock_server(|path| {
            if path.contains("/git/ref/heads/") {
                (200, r#"{"ref":"refs/heads/main","sha":"abc"}"#.to_string())
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });
        let client = mock_client(&url);
        let result = check_branch_exists(&client, "owner", "repo", "main").unwrap();
        assert!(result);
    }

    #[test]
    fn check_branch_exists_returns_false_when_missing() {
        let url = start_mock_server(|_| (404, r#"{"message":"Not Found"}"#.to_string()));
        let client = mock_client(&url);
        let result = check_branch_exists(&client, "owner", "repo", "nonexistent").unwrap();
        assert!(!result);
    }

    #[test]
    fn check_branch_protection_returns_true_when_enabled() {
        let url = start_mock_server(|path| {
            if path.contains("/branches/") && path.contains("/protection") {
                (
                    200,
                    r#"{"required_status_checks":{"contexts":[]}}"#.to_string(),
                )
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });
        let client = mock_client(&url);
        let result = check_branch_protection(&client, "owner", "repo", "main").unwrap();
        assert!(result);
    }

    #[test]
    fn check_branch_protection_returns_false_when_not_configured() {
        let url = start_mock_server(|_| (404, r#"{"message":"Not Found"}"#.to_string()));
        let client = mock_client(&url);
        let result = check_branch_protection(&client, "owner", "repo", "main").unwrap();
        assert!(!result);
    }

    #[test]
    fn check_file_exists_returns_true_when_found() {
        let url = start_mock_server(|path| {
            if path.contains("/contents/") {
                (
                    200,
                    r#"{"name":"ci.yml","path":".github/workflows/ci.yml"}"#.to_string(),
                )
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });
        let client = mock_client(&url);
        let result =
            check_file_exists(&client, "owner", "repo", ".github/workflows/ci.yml").unwrap();
        assert!(result);
    }

    #[test]
    fn check_file_exists_returns_false_when_missing() {
        let url = start_mock_server(|_| (404, r#"{"message":"Not Found"}"#.to_string()));
        let client = mock_client(&url);
        let result = check_file_exists(&client, "owner", "repo", "missing.txt").unwrap();
        assert!(!result);
    }

    #[test]
    fn get_repo_state_assembles_apply_context() {
        use base64::{engine::general_purpose::STANDARD, Engine};

        let cargo_encoded = STANDARD.encode(b"[package]\nname = \"test\"");
        let ci_encoded = STANDARD.encode(b"name: CI");

        let url = start_mock_server(move |path| {
            if path.contains("/labels?per_page=100") {
                (
                    200,
                    r#"[{"name":"bug","color":"d73a4a","description":"Bug"}]"#.to_string(),
                )
            } else if path.contains("/git/ref/heads/develop") {
                (404, r#"{"message":"Not Found"}"#.to_string())
            } else if path.contains("/branches/main/protection") {
                (
                    200,
                    r#"{"required_status_checks":{"contexts":["ci / Test"]}}"#.to_string(),
                )
            } else if path.contains("/contents/.github") {
                (
                    200,
                    format!(r#"{{"content":"{}","encoding":"base64"}}"#, ci_encoded),
                )
            } else if path.contains("/contents/Cargo.toml") {
                (
                    200,
                    format!(r#"{{"content":"{}","encoding":"base64"}}"#, cargo_encoded),
                )
            } else if path == "/repos/owner/repo" {
                (200, r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":["rust"]}"#.to_string())
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });

        let client = mock_client(&url);
        let ctx = get_repo_state(&client, "owner", "repo").unwrap();
        assert_eq!(ctx.owner, "owner");
        assert_eq!(ctx.repo, "repo");
        assert!(!ctx.has_develop);
        assert!(ctx.branch_protection_enabled);
        assert_eq!(ctx.current_topics, vec!["rust".to_string()]);
    }

    #[test]
    fn sync_labels_creates_missing_updates_differing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let create_count = Arc::new(AtomicUsize::new(0));
        let cc = create_count.clone();
        let update_count = Arc::new(AtomicUsize::new(0));
        let uc = update_count.clone();

        let url = start_mock_server(move |path| {
            if path.contains("/labels?per_page=100") {
                // Return one existing label with different color
                (
                    200,
                    r#"[{"name":"bug","color":"ff0000","description":"Old desc"}]"#.to_string(),
                )
            } else if path.contains("/labels") && !path.contains("per_page") {
                // POST (create) or PATCH (update) or DELETE
                if path.ends_with("/labels") {
                    // POST - create
                    cc.fetch_add(1, Ordering::SeqCst);
                    (
                        201,
                        r#"{"name":"feature","color":"a2eeef","description":"New feature"}"#
                            .to_string(),
                    )
                } else {
                    // PATCH - update (path has /labels/name)
                    uc.fetch_add(1, Ordering::SeqCst);
                    (200, r#"{"name":"bug","color":"d73a4a","description":"Something isn't working"}"#.to_string())
                }
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });

        let client = mock_client(&url);
        let result = sync_labels(&client, "owner", "repo", false).unwrap();
        assert!(result.created > 0);
        assert!(result.up_to_date > 0 || result.updated > 0);
    }

    #[test]
    fn sync_labels_dry_run_does_not_modify() {
        let url = start_mock_server(move |path| {
            if path.contains("/labels?per_page=100") {
                (
                    200,
                    r#"[{"name":"bug","color":"ff0000","description":"Old"}]"#.to_string(),
                )
            } else {
                // Any create/update/delete call means dry_run failed
                panic!("dry_run should not make write API calls, but got: {path}");
            }
        });

        let client = mock_client(&url);
        let result = sync_labels(&client, "owner", "repo", true).unwrap();
        // dry_run counts are calculated but no API calls are made
        // "bug" exists but color differs → updated=1; 6 other standard labels missing → created=6
        assert_eq!(result.updated, 1);
        assert_eq!(result.created, 6);
    }

    #[test]
    fn merge_topics_adds_missing_topics() {
        let url = start_mock_server(move |path| {
            if path == "/repos/owner/repo" {
                (200, r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":["existing"]}"#.to_string())
            } else if path.contains(":put") || path.contains("topics") {
                (200, r#"{"names":["existing","new_topic"]}"#.to_string())
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });

        let client = mock_client(&url);
        let result = merge_topics(&client, "owner", "repo", &["new_topic"], false).unwrap();
        assert!(result);
    }

    #[test]
    fn merge_topics_returns_false_when_nothing_to_add() {
        let url = start_mock_server(move |path| {
            if path == "/repos/owner/repo" {
                (200, r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":["existing"]}"#.to_string())
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });

        let client = mock_client(&url);
        let result = merge_topics(&client, "owner", "repo", &["existing"], false).unwrap();
        assert!(!result);
    }

    #[test]
    fn merge_topics_dry_run_does_not_set() {
        let url = start_mock_server(move |path| {
            if path == "/repos/owner/repo" {
                (200, r#"{"full_name":"owner/repo","html_url":"https://github.com/owner/repo","default_branch":"main","topics":[]}"#.to_string())
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });

        let client = mock_client(&url);
        let result = merge_topics(&client, "owner", "repo", &["new_topic"], true).unwrap();
        assert!(result); // changed=true but no API call made
    }

    #[test]
    fn detect_template_secrets_finds_rust_markers() {
        use super::super::github::test_utils::env_lock;
        use base64::{engine::general_purpose::STANDARD, Engine};
        let _guard = env_lock();

        let cargo_encoded = STANDARD.encode(b"[package]\nname = \"test\"");
        let workflow_encoded = STANDARD.encode(b"run: echo ${{ secrets.CARGO_REGISTRY_TOKEN }}");

        let url = start_mock_server(move |path| {
            if path.contains("/contents/Cargo.toml") {
                (
                    200,
                    format!(r#"{{"content":"{}","encoding":"base64"}}"#, cargo_encoded),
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
                    format!(
                        r#"{{"content":"{}","encoding":"base64"}}"#,
                        workflow_encoded
                    ),
                )
            } else {
                (404, r#"{"message":"Not Found"}"#.to_string())
            }
        });

        // Ensure the cache secrets file exists so load_secrets returns data.
        let secrets_dir = dirs::home_dir()
            .unwrap()
            .join(".ghscaff")
            .join("boilerplate")
            .join("rust");
        let secrets_path = secrets_dir.join("secrets.toml");
        let created_file = if !secrets_path.exists() {
            std::fs::create_dir_all(&secrets_dir).ok();
            std::fs::write(
                &secrets_path,
                "[[secrets]]\nname = \"CARGO_REGISTRY_TOKEN\"\ndescription = \"crates.io token\"\n",
            )
            .ok();
            true
        } else {
            false
        };

        let client = mock_client(&url);
        let secrets = detect_template_secrets(&client, "owner", "repo");
        // Should find secrets from the "rust" template
        assert!(!secrets.is_empty());

        if created_file {
            let _ = std::fs::remove_file(&secrets_path);
        }
    }

    #[test]
    fn detect_template_secrets_returns_empty_when_no_markers() {
        let url = start_mock_server(|_| (404, r#"{"message":"Not Found"}"#.to_string()));
        let client = mock_client(&url);
        let secrets = detect_template_secrets(&client, "owner", "repo");
        assert!(secrets.is_empty());
    }
}
