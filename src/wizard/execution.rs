use anyhow::Result;

use crate::github::{
    branches, client::GithubClient, contents, environment, labels, repo, secrets, security,
    signing, teams, watch,
};
use crate::templates;

use super::{
    count_steps, current_year, license_choice, offer_gitkit_clone, offer_sponsor_button,
    prompt_secret_value, WizardConfig,
};
use crate::flow::Flow;

#[cfg(test)]
mod tests;

/// Counts and prints the wizard's "[n/total]" progress lines. In dry-run
/// mode the same lines are printed with a `[dry-run]` marker and the step
/// body is never run.
struct StepCounter {
    current: usize,
    total: usize,
    dry_run: bool,
}

impl StepCounter {
    fn new(total: usize, dry_run: bool) -> Self {
        Self {
            current: 0,
            total,
            dry_run,
        }
    }

    /// Report the start of the next step and return its `(n, total)` numbers.
    fn advance(&mut self) -> (usize, usize) {
        self.current += 1;
        (self.current, self.total)
    }

    /// Print one progress line and, unless this is a dry run, run `op`.
    fn run(&mut self, msg: &str, op: impl FnOnce() -> Result<()>) -> Result<()> {
        let (n, total) = self.advance();
        if self.dry_run {
            println!("  [{n}/{total}] [dry-run] {msg}");
            return Ok(());
        }
        print!("  [{n}/{total}] {msg}... ");
        op()?;
        println!("ok");
        Ok(())
    }

    /// Count a step that printed nothing of its own (a skipped secret).
    fn skip(&mut self) {
        self.advance();
    }
}

/// The boilerplate template the wizard fetched (when a language was chosen)
/// plus the secrets that template declares.
struct WizardInitPlan {
    template: Option<Box<dyn templates::LanguageTemplate>>,
    secret_specs: Vec<templates::SecretSpec>,
}

/// Fetch the selected template (if any) and the secrets it needs.
fn fetch_wizard_template(c: &WizardConfig, token: &str) -> Result<WizardInitPlan> {
    let template = if let Some(lang) = &c.language {
        print!("  Fetching boilerplate template... ");
        let t = templates::resolve(lang, token, true)?;
        println!("ok");
        Some(t)
    } else {
        None
    };
    let secret_specs = c
        .language
        .as_deref()
        .map(templates::load_secrets)
        .unwrap_or_default();
    Ok(WizardInitPlan {
        template,
        secret_specs,
    })
}

/// Collect every file for the single init commit: template boilerplate plus
/// .gitignore, and the LICENSE with its copyright placeholders filled in.
fn build_wizard_init_files(
    client: &GithubClient,
    c: &WizardConfig,
    template: Option<&dyn templates::LanguageTemplate>,
) -> Result<Vec<contents::TreeFile>> {
    let mut init_files: Vec<contents::TreeFile> = vec![];

    if let Some(tmpl) = template {
        for f in tmpl.boilerplate_files(&c.name, &c.description, &c.owner, c.license.as_deref()) {
            init_files.push(contents::TreeFile {
                path: f.path,
                content: f.content,
            });
        }

        let gitignore = repo::get_gitignore_template(client, &tmpl.gitignore_name())
            .unwrap_or_else(|_| {
                eprintln!("  ⚠  Could not fetch .gitignore template from GitHub");
                String::new()
            });
        init_files.push(contents::TreeFile {
            path: ".gitignore".into(),
            content: templates::assemble_gitignore(&gitignore),
        });
    }

    // LICENSE — full text from GitHub's license API, with copyright placeholders
    // filled in (owner + current year). MIT uses [year]/[fullname]; the Apache
    // and GPL appendices use [yyyy]/[name of copyright owner]. The dual choice
    // writes LICENSE-MIT + LICENSE-APACHE and no LICENSE.
    if let Some(lic) = &c.license {
        let year = current_year();
        if lic == license_choice::DUAL_LICENSE {
            init_files.extend(license_choice::dual_license_files(client, &c.owner, &year)?);
        } else {
            let license_text = license_choice::fill_placeholders(
                &repo::get_license_template(client, &lic.to_lowercase())?,
                &year,
                &c.owner,
            );
            for name in license_choice::license_file_names(lic) {
                init_files.push(contents::TreeFile {
                    path: (*name).to_string(),
                    content: license_text.clone(),
                });
            }
        }
    }

    Ok(init_files)
}

/// Print the no-license notice once when the rust template was rendered
/// without a license, so the user knows why the crate is not publishable.
/// Returns whether the notice was printed.
fn warn_if_rust_without_license(c: &WizardConfig) -> bool {
    let warned = c
        .language
        .as_deref()
        .is_some_and(|lang| templates::is_rust_without_license(lang, c.license.as_deref()));
    if warned {
        println!("  {}", templates::NO_LICENSE_NOTICE);
    }
    warned
}

/// Step 1 — create the repo (empty; the initial commit follows via the Trees API).
fn create_wizard_repo_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
) -> Result<Option<repo::Repo>> {
    let (n, total) = progress.advance();
    if progress.dry_run {
        println!(
            "  [{n}/{total}] [dry-run] create repo {}/{}",
            c.owner, c.name
        );
        return Ok(None);
    }
    print!("  [{n}/{total}] create repo {}/{}... ", c.owner, c.name);
    let r = repo::create_repo(
        client,
        &c.owner,
        &c.name,
        &c.description,
        c.private,
        c.is_org,
    )?;
    println!("ok  ({})", r.html_url);
    Ok(Some(r))
}

/// Step 1b — subscribe the authenticated user to the repository now that
/// it exists, so issues and pull requests opened there go seen. Skipped
/// with `--no-watch`. Never fails: a failed check or subscription only
/// warns and the wizard continues.
fn ensure_watch_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
) -> Result<()> {
    if c.no_watch {
        return Ok(());
    }
    let (n, total) = progress.advance();
    if progress.dry_run {
        println!("  [{n}/{total}] [dry-run] watch");
        return Ok(());
    }
    println!("  [{n}/{total}] watch...");
    watch::ensure_watched(client, &c.owner, &c.name, false);
    Ok(())
}

/// Step 3 — one init commit with all the files (skipped for an empty repo
/// with no LICENSE); records the commit SHA the develop branch step needs.
fn commit_init_files_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    init_files: &[contents::TreeFile],
    init_sha: &mut String,
) -> Result<()> {
    if init_files.is_empty() {
        return Ok(());
    }
    progress.run("init repository", || {
        *init_sha = contents::create_tree_commit(
            client,
            &c.owner,
            &c.name,
            init_files,
            "chore: init repository",
            &c.default_branch,
        )?;
        Ok(())
    })
}

/// Step 4 — develop branch off the just-committed default branch. In dry-run
/// the branch SHA is not fetched: the repo was never created and the SHA is
/// only consumed by the op the dry-run skips.
fn create_develop_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    init_sha: &mut String,
) -> Result<()> {
    if c.flow != Flow::Gitflow {
        return Ok(());
    }
    if init_sha.is_empty() && !progress.dry_run {
        *init_sha = branches::get_branch_sha(client, &c.owner, &c.name, &c.default_branch)?;
    }
    let sha = init_sha.as_str();
    progress.run("create develop branch", || {
        branches::create_branch(client, &c.owner, &c.name, "develop", sha)?;
        Ok(())
    })
}

/// Step 5 — branch protection. Required contexts are derived from the
/// workflow files just committed, never hardcoded, so a renamed job can't
/// leave a required check pointing at a name nothing will ever report.
fn apply_wizard_protections_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    init_files: &[contents::TreeFile],
) -> Result<()> {
    let workflow_sources: Vec<crate::checks::WorkflowSource> = init_files
        .iter()
        .map(|f| crate::checks::WorkflowSource {
            path: &f.path,
            content: &f.content,
        })
        .collect();
    let required_contexts = crate::checks::derive_required_contexts(&workflow_sources);

    // Signed commits stay on the long-lived branches only (`main`, plus
    // `develop` under gitflow): feature branches are excluded because
    // headless loop committers may have no usable signing key. A branch
    // whose protection was skipped or failed gets no signing requirement.
    if protect_branch(progress, client, c, &c.default_branch, &required_contexts)?
        && c.default_branch == "main"
    {
        signing::ensure_signed_commits(
            client,
            &c.owner,
            &c.name,
            &c.default_branch,
            c.no_signed_commits,
        );
    }
    if c.flow == Flow::Gitflow
        && protect_branch(progress, client, c, "develop", &required_contexts)?
    {
        signing::ensure_signed_commits(client, &c.owner, &c.name, "develop", c.no_signed_commits);
    }
    Ok(())
}

/// Whether the boilerplate about to be committed deploys from
/// `production`: at least one workflow file carries that environment.
fn wizard_uses_production(init_files: &[contents::TreeFile]) -> bool {
    let sources: Vec<crate::checks::WorkflowSource> = init_files
        .iter()
        .map(|f| crate::checks::WorkflowSource {
            path: &f.path,
            content: &f.content,
        })
        .collect();
    crate::checks::workflows_use_production(&sources)
}

/// Environment step — ensure the `production` environment when the new
/// repo's workflows deploy from it. A 403 or 422 (a plan or scope the
/// token cannot satisfy) prints a skip warning and setup continues; any
/// other error still stops the wizard. Under `--dry-run` nothing is
/// called. This step prints its own lines, outside the numbered counter,
/// so step totals never depend on the template's workflows.
fn apply_wizard_environment_step(
    progress: &StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    uses_production: bool,
) -> Result<()> {
    if !uses_production {
        return Ok(());
    }
    if progress.dry_run {
        println!("  [dry-run] production environment");
        return Ok(());
    }
    let user = repo::get_user(client)?;
    match environment::ensure_production(client, &c.owner, &c.name, user.id) {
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

/// Protect one branch. A 403 means the account's plan has no branch protection
/// for this repo (a private repo on a free plan): the wizard says so and goes on
/// to labels, topics, teams and secrets instead of leaving the repo half set up.
/// Any other error still stops the wizard. Returns whether the protection was
/// actually applied (a dry run or a skipped branch reports `false` so the
/// caller adds no signing requirement on top of nothing).
fn protect_branch(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    branch: &str,
    required_contexts: &[String],
) -> Result<bool> {
    let dry_run = progress.dry_run;
    let result = progress.run(&format!("apply branch protection ({branch})"), || {
        branches::apply_branch_protection(client, &c.owner, &c.name, branch, required_contexts)
    });
    match result {
        Err(e) if format!("{e:#}").contains("403") => {
            println!("skipped");
            println!("    ⚠ GitHub refused branch protection (403): a private repo on a free plan has none.");
            println!(
                "      Protect {branch} by hand if the plan changes, or make the repo public."
            );
            Ok(false)
        }
        Err(e) => Err(e),
        Ok(()) => Ok(!dry_run),
    }
}

/// Step 5b — security features (vulnerability alerts, security fixes,
/// secret scanning + push protection, code scanning).
fn apply_wizard_security_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    dry_run: bool,
) -> Result<()> {
    let (n, total) = progress.advance();
    if dry_run {
        println!("  [{n}/{total}] [dry-run] security");
        return Ok(());
    }
    println!("  [{n}/{total}] security...");
    security::ensure_all(client, &c.owner, &c.name, false)?;
    Ok(())
}

/// Step 6 — labels.
fn sync_wizard_labels_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
) -> Result<()> {
    if !c.create_labels {
        return Ok(());
    }
    progress.run("sync labels", || {
        let existing = labels::list_labels(client, &c.owner, &c.name)?;
        let standard = labels::standard_labels();
        for label in &standard {
            if existing.iter().any(|e| e.name == label.name) {
                labels::update_label(client, &c.owner, &c.name, &label.name, label)?;
            } else {
                labels::create_label(client, &c.owner, &c.name, label)?;
            }
        }
        for existing_label in &existing {
            if !standard.iter().any(|s| s.name == existing_label.name) {
                let _ = labels::delete_label(client, &c.owner, &c.name, &existing_label.name);
            }
        }
        Ok(())
    })
}

/// Step 7 — topics.
fn set_wizard_topics_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
) -> Result<()> {
    if c.topics.is_empty() {
        return Ok(());
    }
    progress.run("set topics", || {
        repo::set_topics(client, &c.owner, &c.name, &c.topics)?;
        Ok(())
    })
}

/// Step 8 — team access for each team picked during configuration.
fn grant_wizard_team_access_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
) -> Result<()> {
    for team in &c.team_access {
        progress.run(
            &format!(
                "add team {} with {} access",
                team.team_slug, team.permission
            ),
            || {
                teams::add_team_to_repo(
                    client,
                    &c.owner,
                    &c.name,
                    &team.team_slug,
                    &team.permission,
                )?;
                Ok(())
            },
        )?;
    }
    Ok(())
}

/// Step 9 — template secrets: organization → vault → prompt. A secret the
/// organization already provides is never copied onto the repo. Under
/// `--yes` the vault is the last resort: a missing value is skipped with
/// a warning, never prompted. When the new repo uses the `production`
/// environment, secrets live there instead of on the repo: presence is
/// read from the environment's list and values are written with
/// [`environment::set_environment_secret`].
fn configure_wizard_secrets_step(
    progress: &mut StepCounter,
    client: &GithubClient,
    c: &WizardConfig,
    passphrase: &str,
    secret_specs: &[templates::SecretSpec],
    yes: bool,
    uses_production: bool,
) -> Result<()> {
    if secret_specs.is_empty() {
        return Ok(());
    }
    let mut present = secrets::list_org_secret_names(client, &c.owner, &c.name);
    if uses_production {
        present.extend(environment::list_environment_secret_names(
            client,
            &c.owner,
            &c.name,
            "production",
        ));
    }
    let to_configure = templates::secrets_to_configure(secret_specs, &present);
    for spec in secret_specs {
        if !to_configure.iter().any(|s| s.name == spec.name) {
            println!("  ◆ Secret {}: provided by the organization", spec.name);
            progress.skip();
            continue;
        }
        let value = if let Some(val) = crate::vault::resolve_secret(&spec.name, passphrase)? {
            println!("  ◆ Secret {}: found", spec.name);
            Some(val)
        } else if yes {
            println!(
                "  ⚠ {} not set (no vault value; --yes does not prompt)",
                spec.name
            );
            None
        } else {
            prompt_secret_value(spec, passphrase)?
        };
        if let Some(val) = value {
            if uses_production {
                progress.run(
                    &format!("configure secret {} in production", spec.name),
                    || {
                        environment::set_environment_secret(
                            client,
                            &c.owner,
                            &c.name,
                            "production",
                            &spec.name,
                            &val,
                        )?;
                        Ok(())
                    },
                )?;
                if !progress.dry_run {
                    println!("  ✓ Secret {} configured in production", spec.name);
                }
            } else {
                progress.run(&format!("configure secret {}", spec.name), || {
                    secrets::set_secret(client, &c.owner, &c.name, &spec.name, &val)?;
                    Ok(())
                })?;
            }
        } else {
            progress.skip(); // keep total consistent even when skipped
        }
    }
    Ok(())
}

/// The clone-offer / sponsor-button follow-ups run only on a real
/// (non dry-run) run that actually created a repo and may prompt.
fn followups_enabled(dry_run: bool, created: bool, yes: bool) -> bool {
    !dry_run && created && !yes
}

pub(super) fn execute(
    client: &GithubClient,
    c: &WizardConfig,
    dry_run: bool,
    token: &str,
    passphrase: &str,
    yes: bool,
) -> Result<()> {
    println!();

    // Fetch template if selected
    let plan = fetch_wizard_template(c, token)?;
    let total = count_steps(c, &plan.secret_specs);
    let mut progress = StepCounter::new(total, dry_run);

    // 1. Create repo (empty — initial commit via Trees API below)
    let created_repo = create_wizard_repo_step(&mut progress, client, c)?;

    // 1b. Watch — subscribe the owner now that the repository exists.
    ensure_watch_step(&mut progress, client, c)?;

    // 2. Collect all boilerplate files for a single init commit
    let init_files = build_wizard_init_files(client, c, plan.template.as_deref())?;
    warn_if_rust_without_license(c);

    // 3. Single init commit with all files (skip if empty repo with no LICENSE)
    let mut init_sha = String::new();
    commit_init_files_step(&mut progress, client, c, &init_files, &mut init_sha)?;

    // 4. develop branch
    create_develop_step(&mut progress, client, c, &mut init_sha)?;

    // 5. Branch protection (default branch, then develop when requested)
    apply_wizard_protections_step(&mut progress, client, c, &init_files)?;

    // 5b. Security features
    apply_wizard_security_step(&mut progress, client, c, dry_run)?;

    // 5c. Production environment, only when the boilerplate deploys from it.
    let uses_production = wizard_uses_production(&init_files);
    apply_wizard_environment_step(&progress, client, c, uses_production)?;

    // 6. Labels
    sync_wizard_labels_step(&mut progress, client, c)?;

    // 7. Topics
    set_wizard_topics_step(&mut progress, client, c)?;

    // 8. Team access
    grant_wizard_team_access_step(&mut progress, client, c)?;

    // 9. Template secrets: env → vault → prompt (vault-only under --yes)
    configure_wizard_secrets_step(
        &mut progress,
        client,
        c,
        passphrase,
        &plan.secret_specs,
        yes,
        uses_production,
    )?;

    println!();
    if let Some(r) = &created_repo {
        println!("  Done  —  {}", r.html_url);
    } else {
        println!("  Done  (dry-run)");
    }
    println!();

    if followups_enabled(dry_run, created_repo.is_some(), yes) {
        offer_gitkit_clone(&c.owner, &c.name);
        offer_sponsor_button(client, &c.owner, &c.name);
    }

    Ok(())
}
