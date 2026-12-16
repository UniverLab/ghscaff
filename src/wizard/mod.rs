use anyhow::{bail, Result};
use inquire::{Confirm, MultiSelect, Password, Select, Text};

use crate::flow::{self, Flow};
use crate::github::{
    client::{resolve_token, GithubClient},
    repo, sponsors, teams,
};
use crate::templates;

pub(crate) mod flags;
pub use flags::NewFlags;

pub(crate) mod license_choice;

mod execution;
use execution::execute;

const BANNER: &str = r#"
          █████       █████████                        ██████     ██████ 
         ░░███       ███░░░░░███                      ███░░███   ███░░███
  ███████ ░███████  ░███    ░░░   ██████   ██████    ░███ ░░░   ░███ ░░░ 
 ███░░███ ░███░░███ ░░█████████  ███░░███ ░░░░░███  ███████    ███████   
░███ ░███ ░███ ░███  ░░░░░░░░███░███ ░░░   ███████ ░░░███░    ░░░███░    
░███ ░███ ░███ ░███  ███    ░███░███  ███ ███░░███   ░███       ░███     
░░███████ ████ █████░░█████████ ░░██████ ░░████████  █████      █████    
 ░░░░░███░░░░ ░░░░░  ░░░░░░░░░   ░░░░░░   ░░░░░░░░  ░░░░░      ░░░░░     
 ███ ░███                                                                
░░██████                                                                 
 ░░░░░░                                                                  
"#;

#[derive(Debug)]
pub struct WizardConfig {
    pub name: String,
    pub description: String,
    #[allow(dead_code)]
    pub topics: Vec<String>,
    pub private: bool,
    pub owner: String,
    pub is_org: bool,
    pub language: Option<String>,
    pub default_branch: String,
    pub flow: Flow,
    pub license: Option<String>,
    pub create_labels: bool,
    pub no_signed_commits: bool,
    pub no_watch: bool,
    pub team_access: Vec<teams::TeamAccess>,
}

pub fn run(dry_run: bool, flow_override: Option<Flow>, flags: NewFlags, yes: bool) -> Result<()> {
    println!("{BANNER}");
    println!("  Create a new GitHub repository\n");

    // Fail fast — flag errors surface before the token or any API call.
    flags::require_yes_flags(&flags, yes)?;
    flags::parse_teams(&flags.team)?;

    // Fail fast — validate token before asking anything
    let (token, passphrase) = resolve_token()?;
    let client = GithubClient::new(&token);

    print!("  Validating token... ");
    let user = repo::get_user(&client)?;
    println!("ok  ({})", user.login);
    println!();

    let config = collect_config(&client, &user.login, &flags, yes, flow_override)?;

    // Under --yes the flags are the confirmation: never prompt.
    if !yes {
        println!();
        let confirmed = Confirm::new("Apply these changes?")
            .with_default(true)
            .prompt()?;

        if !confirmed {
            println!("  Aborted.");
            return Ok(());
        }
    }

    execute(&client, &config, dry_run, &token, &passphrase, yes)
}

fn collect_team_access(client: &GithubClient, _org: &str) -> Result<Vec<teams::TeamAccess>> {
    print!("  Fetching teams... ");
    let org_teams = teams::list_teams(client).unwrap_or_else(|_| {
        eprintln!();
        eprintln!("  ⚠  Could not list teams (token may need 'read:org' scope)");
        vec![]
    });
    println!("ok");

    if org_teams.is_empty() {
        println!("  ℹ  No teams found in organization");
        return Ok(vec![]);
    }

    let team_names: Vec<String> = org_teams.iter().map(|t| t.name.clone()).collect();

    let selected_teams = MultiSelect::new("Select teams to add:", team_names)
        .with_help_message("space select  enter confirm  (leave empty for no teams)")
        .prompt_skippable()?
        .unwrap_or_default();

    if selected_teams.is_empty() {
        return Ok(vec![]);
    }

    let mut team_access = vec![];

    for selected_team_display in selected_teams {
        let team = org_teams
            .iter()
            .find(|t| t.name == selected_team_display)
            .unwrap();

        let permission = Select::new(
            &format!("Permission for {} team:", team.name),
            vec!["pull", "triage", "push", "admin"],
        )
        .prompt()?;

        team_access.push(teams::TeamAccess {
            team_slug: team.slug.clone(),
            permission: permission.to_string(),
        });
    }

    Ok(team_access)
}

/// Validator for the first wizard prompt: reject an empty (or
/// whitespace-only) repository name before anything else is asked.
fn validate_repo_name(
    input: &str,
) -> Result<inquire::validator::Validation, inquire::CustomUserError> {
    if input.trim().is_empty() {
        Ok(inquire::validator::Validation::Invalid(
            "Repository name cannot be empty".into(),
        ))
    } else {
        Ok(inquire::validator::Validation::Valid)
    }
}

/// A flag that is given is never asked; a missing one still prompts,
/// unless `yes` is set (then the default applies — only `--name` and
/// `--visibility` are required under `--yes`).
fn resolve_flag_text(
    flag: &Option<String>,
    title: &str,
    default: &str,
    yes: bool,
) -> Result<String> {
    if let Some(value) = flag {
        return Ok(value.clone());
    }
    if yes {
        return Ok(default.to_string());
    }
    Text::new(title)
        .with_default(default)
        .prompt()
        .map_err(Into::into)
}

fn resolve_flag_name(flag: &Option<String>, yes: bool) -> Result<String> {
    if let Some(name) = flag {
        if name.trim().is_empty() {
            bail!("Repository name cannot be empty");
        }
        return Ok(name.clone());
    }
    if yes {
        bail!("missing required flag --name (--yes disables prompts)");
    }
    Text::new("Repository name:")
        .with_validator(validate_repo_name)
        .prompt()
        .map_err(Into::into)
}

fn resolve_flag_topics(flag: &Option<String>, yes: bool) -> Result<Vec<String>> {
    if let Some(raw) = flag {
        return Ok(split_topics_flag(raw));
    }
    if yes {
        return Ok(vec![]);
    }
    let raw = Text::new("Topics:")
        .with_default("")
        .with_help_message("comma-separated, e.g. rust,cli,tool")
        .prompt()?;
    Ok(split_topics_flag(&raw))
}

fn split_topics_flag(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn resolve_visibility(flag: &Option<String>, yes: bool) -> Result<bool> {
    if let Some(visibility) = flag {
        return match visibility.as_str() {
            "private" => Ok(true),
            "public" => Ok(false),
            other => bail!("unknown visibility '{other}' (expected one of: public, private)"),
        };
    }
    if yes {
        bail!("missing required flag --visibility (--yes disables prompts)");
    }
    let choice = Select::new("Visibility:", vec!["Public", "Private"]).prompt()?;
    Ok(choice == "Private")
}

fn fetch_owner_options(client: &GithubClient, username: &str) -> Vec<String> {
    let mut options = vec![username.to_string()];
    let orgs = repo::list_orgs(client).unwrap_or_else(|_| {
        eprintln!("  ⚠  Could not list orgs (token may need 'read:org' scope)");
        vec![]
    });
    for org in &orgs {
        options.push(org.login.clone());
    }
    options
}

fn resolve_owner(
    client: &GithubClient,
    username: &str,
    flag: &Option<String>,
    yes: bool,
) -> Result<(String, bool)> {
    let options = fetch_owner_options(client, username);
    if let Some(owner) = flag {
        if !options.contains(owner) {
            bail!(
                "unknown owner '{owner}' (expected one of: {})",
                options.join(", ")
            );
        }
        return Ok((owner.clone(), owner != username));
    }
    if yes {
        return Ok((username.to_string(), false));
    }
    let selection = Select::new("Owner:", options).prompt()?;
    Ok((selection.clone(), selection != username))
}

/// Flag teams replace the team-selection prompts; without them `--yes`
/// adds no team and a run without `--yes` still prompts. On `new` they
/// apply only when the owner is an organisation.
fn resolve_teams(
    client: &GithubClient,
    owner: &str,
    is_org: bool,
    flags: &NewFlags,
    yes: bool,
) -> Result<Vec<teams::TeamAccess>> {
    if !flags.team.is_empty() {
        let parsed = flags::parse_teams(&flags.team)?;
        return Ok(if is_org { parsed } else { vec![] });
    }
    if yes || !is_org {
        return Ok(vec![]);
    }
    collect_team_access(client, owner)
}

fn resolve_language(
    client: &GithubClient,
    flag: &Option<String>,
    yes: bool,
) -> Result<Option<String>> {
    if let Some(template) = flag {
        return resolve_template_flag(client, template);
    }
    if yes {
        return Ok(None);
    }
    prompt_template(client)
}

/// Validate a `--template` value against the live boilerplate list.
fn resolve_template_flag(client: &GithubClient, template: &str) -> Result<Option<String>> {
    if template == "none" {
        return Ok(None);
    }
    let mut available = templates::available(client);
    if available.iter().any(|t| t == template) {
        return Ok(Some(template.to_string()));
    }
    available.push("none".to_string());
    bail!(
        "unknown template '{template}' (expected one of: {})",
        available.join(", ")
    )
}

/// Ask for the template from the live boilerplate list.
fn prompt_template(client: &GithubClient) -> Result<Option<String>> {
    let mut options: Vec<String> = templates::available(client);
    options.push("none".to_string());
    let choice = Select::new("Template:", options)
        .with_help_message("Drives .gitignore, CI workflow, and boilerplate. 'none' = empty repo")
        .prompt()?;
    Ok(if choice == "none" { None } else { Some(choice) })
}

fn resolve_flow(flow_override: Option<Flow>, yes: bool) -> Result<Flow> {
    if let Some(flow) = flow_override {
        return Ok(flow);
    }
    if yes {
        return Ok(Flow::Trunk);
    }
    flow::prompt_choice()
}

fn prompt_license_select(template: Option<&str>) -> Result<Option<String>> {
    let lic = Select::new("License:", license_choice::LICENSE_OPTIONS.to_vec())
        .with_starting_cursor(license_choice::default_license_index(template))
        .prompt()?;
    Ok(if lic == "None" {
        None
    } else {
        Some(lic.to_string())
    })
}

fn prompt_features(template: Option<&str>) -> Result<(Option<String>, bool)> {
    let feature_items = vec!["LICENSE", "Standard labels"];
    let feature_defaults = vec![0usize, 1];
    let features = MultiSelect::new("Features:", feature_items.clone())
        .with_default(&feature_defaults)
        .with_help_message("space select  enter confirm")
        .prompt()?;
    let license = if features.contains(&"LICENSE") {
        prompt_license_select(template)?
    } else {
        None
    };
    Ok((license, features.contains(&"Standard labels")))
}

/// Resolve the license and labels. Under `--yes` the flags (or their
/// defaults) decide; otherwise a given flag is never re-asked. The
/// template selects the default: `rust` preselects the dual license,
/// every other template (and `none`) preselects `Apache-2.0`.
fn resolve_features(
    flags: &NewFlags,
    yes: bool,
    template: Option<&str>,
) -> Result<(Option<String>, bool)> {
    if yes {
        let default = license_choice::default_license(template);
        let license = match flags.license.as_deref().unwrap_or(default) {
            "none" => None,
            id if flags::VALID_LICENSES.contains(&id) => Some(id.to_string()),
            id => bail!(
                "unknown license '{id}' (expected one of: {}, none)",
                flags::VALID_LICENSES.join(", ")
            ),
        };
        return Ok((license, !flags.no_labels));
    }
    if flags.license.is_none() && !flags.no_labels {
        return prompt_features(template);
    }
    let license = match &flags.license {
        Some(id) => match id.as_str() {
            "none" => None,
            valid if flags::VALID_LICENSES.contains(&valid) => Some(valid.to_string()),
            id => bail!(
                "unknown license '{id}' (expected one of: {}, none)",
                flags::VALID_LICENSES.join(", ")
            ),
        },
        None => prompt_license_select(template)?,
    };
    let create_labels = if flags.no_labels {
        false
    } else {
        Confirm::new("Standard labels?")
            .with_default(true)
            .prompt()?
    };
    Ok((license, create_labels))
}

fn collect_config(
    client: &GithubClient,
    username: &str,
    flags: &NewFlags,
    yes: bool,
    flow_override: Option<Flow>,
) -> Result<WizardConfig> {
    // Under --yes every answer comes from flags (or flag defaults): one
    // prompt-free build, with failures before any further request.
    if yes {
        let flow = resolve_flow(flow_override, true)?;
        return flags::resolve_config(client, flags, true, username, flow);
    }
    // Step 1 — Repository basics
    let name = resolve_flag_name(&flags.name, yes)?;
    let description = resolve_flag_text(&flags.description, "Description:", "", yes)?;
    let topics = resolve_flag_topics(&flags.topics, yes)?;

    // Step 2 — Visibility & ownership
    let private = resolve_visibility(&flags.visibility, yes)?;
    let (owner, is_org) = resolve_owner(client, username, &flags.owner, yes)?;

    // Step 2.5 — Team access (only for organizations)
    let team_access = resolve_teams(client, &owner, is_org, flags, yes)?;

    // Step 3 — Language
    let language = resolve_language(client, &flags.template, yes)?;

    // Step 4 — Branches. `--flow` skips the prompt; `--yes` defaults to trunk.
    let default_branch = if yes {
        "main".to_string()
    } else {
        Text::new("Default branch:").with_default("main").prompt()?
    };
    let flow = resolve_flow(flow_override, yes)?;

    // Step 5 — Features (the template picks the preselected license)
    let (license, create_labels) = resolve_features(flags, yes, language.as_deref())?;

    Ok(WizardConfig {
        name,
        description,
        topics,
        private,
        owner,
        is_org,
        language,
        default_branch,
        flow,
        license,
        create_labels,
        no_signed_commits: flags.no_signed_commits,
        no_watch: flags.no_watch,
        team_access,
    })
}

/// Which way the user answered the Sponsor-button prompt, or that there was
/// no way to ask (non-interactive run — no TTY, or an explicit cancel).
enum SponsorAnswer {
    Yes,
    No,
    Skipped,
}

fn ask_sponsor_button() -> SponsorAnswer {
    match Confirm::new("Enable the Sponsor button for this repository?")
        .with_default(false)
        .prompt()
    {
        Ok(true) => SponsorAnswer::Yes,
        Ok(false) => SponsorAnswer::No,
        Err(_) => SponsorAnswer::Skipped,
    }
}

/// Asks whether to enable the GitHub Sponsor button and, only on an explicit
/// "yes", calls GS1's `enable_sponsorships`. A non-interactive run (no TTY)
/// or a "no" answer leaves the repository untouched — the repo is already
/// created and configured, so this step never fails the scaffold.
fn offer_sponsor_button(client: &GithubClient, owner: &str, name: &str) {
    apply_sponsor_answer(ask_sponsor_button(), || {
        sponsors::enable_sponsorships(client, owner, name)
    });
}

fn apply_sponsor_answer(
    answer: SponsorAnswer,
    enable: impl FnOnce() -> Result<sponsors::SponsorshipStatus>,
) {
    if !matches!(answer, SponsorAnswer::Yes) {
        return;
    }
    print!("  Enabling Sponsor button... ");
    println!("{}", sponsor_outcome_message(&enable()));
}

fn sponsor_outcome_message(result: &Result<sponsors::SponsorshipStatus>) -> String {
    match result {
        Ok(sponsors::SponsorshipStatus::Enabled) => "ok".to_string(),
        Ok(sponsors::SponsorshipStatus::AlreadyEnabled) => "ok  (already enabled)".to_string(),
        Err(e) => format!("failed: {e}"),
    }
}

fn offer_gitkit_clone(owner: &str, repo: &str) {
    let Ok(want_clone) = Confirm::new("Clone the repository with gitkit?")
        .with_default(true)
        .prompt()
    else {
        return;
    };
    if !want_clone {
        return;
    }

    let protocol = Select::new("Clone via:", vec!["SSH", "HTTPS"])
        .prompt()
        .unwrap_or("HTTPS");

    let clone_url = match protocol {
        "SSH" => format!("git@github.com:{owner}/{repo}.git"),
        _ => format!("https://github.com/{owner}/{repo}.git"),
    };

    if !is_command_available("gitkit") {
        println!("  gitkit not found. Installing...\n");
        install_gitkit();
        if !is_command_available("gitkit") {
            println!("  ⚠ gitkit installation failed — clone manually with:");
            println!("    gitkit clone {clone_url}");
            return;
        }
    }

    let _ = std::process::Command::new("gitkit")
        .args(["clone", &clone_url])
        .status();
}

fn is_command_available(cmd: &str) -> bool {
    std::process::Command::new("which")
        .arg(cmd)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn install_gitkit() {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("sh")
            .args([
                "-c",
                "curl -fsSL https://raw.githubusercontent.com/UniverLab/gitkit/main/scripts/install.sh | sh",
            ])
            .status();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("powershell")
            .args([
                "-Command",
                "irm https://raw.githubusercontent.com/UniverLab/gitkit/main/scripts/install.ps1 | iex",
            ])
            .status();
    }
}

/// Prompt the user for a template secret that wasn't found in env/vault.
///
/// A required secret re-prompts on an empty entry instead of silently skipping —
/// this both enforces the requirement and defends against a stray buffered newline
/// (left over from earlier prompts) auto-submitting an empty value before the user
/// can type. Skipping a required secret takes an explicit confirmation. An explicit
/// cancel (ESC) or a non-interactive stdin returns `None` without looping.
pub(crate) fn prompt_secret_value(
    spec: &templates::SecretSpec,
    passphrase: &str,
) -> Result<Option<String>> {
    let skipped = || {
        println!(
            "  ⚠ Secret {} not configured — re-run `ghscaff apply` to set it later",
            spec.name
        );
    };
    loop {
        let ans = Password::new(&format!("Secret {}:", spec.name))
            .with_help_message(&spec.description)
            .without_confirmation()
            .prompt_skippable()?;
        match ans.as_deref() {
            Some(v) if !v.is_empty() => {
                let save_it = Confirm::new("  Save this secret in the vault for future use?")
                    .with_default(true)
                    .prompt()
                    .unwrap_or(false);
                if save_it {
                    crate::vault::save_secret(&spec.name, v, passphrase)?;
                    println!("  \x1b[32m✓\x1b[0m Secret saved to vault");
                }
                return Ok(Some(v.to_string()));
            }
            // Empty entry on a required secret — likely an accidental/auto-submitted
            // skip. Ask for explicit intent; re-prompt unless the user confirms skip.
            Some(_) if spec.required => {
                let skip = Confirm::new(&format!(
                    "  Secret {} is required by this template. Skip and set it later?",
                    spec.name
                ))
                .with_default(false)
                .prompt()
                .unwrap_or(false);
                if skip {
                    skipped();
                    return Ok(None);
                }
                // otherwise loop and prompt again
            }
            // Explicit cancel (None) or an empty optional secret — skip without looping.
            _ => {
                skipped();
                return Ok(None);
            }
        }
    }
}

/// Current calendar year as a string, for the LICENSE copyright line. Uses the
/// average Gregorian year length — accurate to the day, which is fine here and
/// avoids pulling in a date crate.
fn current_year() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (1970 + secs / 31_556_952).to_string()
}

fn count_steps(c: &WizardConfig, secrets: &[templates::SecretSpec]) -> usize {
    let mut n = 1; // create repo
    let has_files = c.language.is_some() || c.license.is_some();
    if has_files {
        n += 1; // init commit
    }
    if c.flow == Flow::Gitflow {
        n += 1; // create develop
        n += 1; // protect develop
    }
    n += 1; // protect main
    n += 1; // security features
    if c.create_labels {
        n += 1;
    }
    if !c.topics.is_empty() {
        n += 1;
    }
    n += c.team_access.len();
    n += secrets.len();
    if !c.no_watch {
        n += 1; // watch subscription
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_current_year_is_sane() {
        let year: u64 = current_year().parse().expect("year should be numeric");
        assert!((2024..=2100).contains(&year), "unexpected year: {year}");
    }

    #[test]
    fn test_wizard_config_with_team_access() {
        let team_access = vec![
            teams::TeamAccess {
                team_slug: "backend".to_string(),
                permission: "push".to_string(),
            },
            teams::TeamAccess {
                team_slug: "devops".to_string(),
                permission: "pull".to_string(),
            },
        ];

        let config = WizardConfig {
            name: "my-repo".to_string(),
            description: "Test repo".to_string(),
            topics: vec!["rust".to_string(), "cli".to_string()],
            private: false,
            owner: "my-org".to_string(),
            is_org: true,
            language: Some("rust".to_string()),
            default_branch: "main".to_string(),
            flow: Flow::Gitflow,
            license: Some("MIT".to_string()),
            create_labels: true,
            team_access,
            no_signed_commits: false,
            no_watch: false,
        };

        assert_eq!(config.name, "my-repo");
        assert_eq!(config.owner, "my-org");
        assert!(config.is_org);
        assert_eq!(config.team_access.len(), 2);
        assert_eq!(config.team_access[0].team_slug, "backend");
        assert_eq!(config.team_access[1].permission, "pull");
    }

    #[test]
    fn test_wizard_config_without_team_access() {
        let config = WizardConfig {
            name: "my-repo".to_string(),
            description: "Test repo".to_string(),
            topics: vec![],
            private: true,
            owner: "my-user".to_string(),
            is_org: false,
            language: Some("rust".to_string()),
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };

        assert!(!config.is_org);
        assert!(config.team_access.is_empty());
    }

    #[test]
    fn test_count_steps_with_teams() {
        let team_access = vec![
            teams::TeamAccess {
                team_slug: "team1".to_string(),
                permission: "push".to_string(),
            },
            teams::TeamAccess {
                team_slug: "team2".to_string(),
                permission: "pull".to_string(),
            },
        ];

        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec!["test".to_string()],
            private: false,
            owner: "org".to_string(),
            is_org: true,
            language: Some("rust".to_string()),
            default_branch: "main".to_string(),
            flow: Flow::Gitflow,
            license: Some("MIT".to_string()),
            create_labels: true,
            team_access,
            no_signed_commits: false,
            no_watch: false,
        };

        // 1: create repo
        // 2: init commit
        // 3: create develop
        // 4: protect develop
        // 5: protect main
        // 6: labels
        // 7: topics
        // 8-9: 2 teams
        // +1: security features
        // Total: 11 (no secrets, +1 watch)
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 11);
    }

    #[test]
    fn test_count_steps_without_teams() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: Some("rust".to_string()),
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };

        // 1: create repo
        // 2: init commit
        // 3: protect main
        // Total: 5 (no develop, no labels, no topics, no teams, no secrets, +1 watch)
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 5);
    }

    #[test]
    fn test_count_steps_all_features() {
        let team_access = vec![teams::TeamAccess {
            team_slug: "team".to_string(),
            permission: "admin".to_string(),
        }];

        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec!["test".to_string()],
            private: false,
            owner: "org".to_string(),
            is_org: true,
            language: Some("rust".to_string()),
            default_branch: "main".to_string(),
            flow: Flow::Gitflow,
            license: Some("Apache-2.0".to_string()),
            create_labels: true,
            team_access,
            no_signed_commits: false,
            no_watch: false,
        };

        let secret_specs = vec![
            templates::SecretSpec {
                name: "SECRET1".to_string(),
                description: "Test secret".to_string(),
                required: true,
            },
            templates::SecretSpec {
                name: "SECRET2".to_string(),
                description: "Another secret".to_string(),
                required: false,
            },
        ];

        // 1: create repo
        // 2: init commit
        // 3: create develop
        // 4: protect develop
        // 5: protect main
        // 6: labels
        // 7: topics
        // 8: 1 team
        // 9-10: 2 secrets
        // +1: security features
        // Total: 12 (+1 watch)
        let steps = count_steps(&config, &secret_specs);
        assert_eq!(steps, 12);
    }

    #[test]
    fn test_is_command_available_existing() {
        assert!(is_command_available("sh"));
    }

    #[test]
    fn test_is_command_available_nonexistent() {
        assert!(!is_command_available(
            "definitely-not-a-real-command-xyz123"
        ));
    }

    #[test]
    fn test_current_year_numeric_value() {
        let year: u64 = current_year().parse().unwrap();
        assert!(year >= 2025);
        assert!(year <= 2200);
    }

    #[test]
    fn test_current_year_length() {
        let y = current_year();
        assert!(y.len() >= 4);
        assert!(y.len() <= 5);
    }

    #[test]
    fn test_count_steps_no_language_no_license() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        // 1: create repo
        // 3: protect main
        // +1: security features
        // +1: watch
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 4);
    }

    #[test]
    fn test_count_steps_no_watch_skips_watch() {
        let mut config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: true,
        };
        // 1: create repo
        // 3: protect main
        // +1: security features (no watch with --no-watch)
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 3);
        config.no_watch = false;
        assert_eq!(count_steps(&config, &[]), 4);
    }

    #[test]
    fn test_count_steps_only_develop() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Gitflow,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        // 1: create repo
        // 3: create develop
        // 4: protect develop
        // 5: protect main
        // +1: security features
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 6);
    }

    #[test]
    fn test_count_steps_only_labels() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: true,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 5);
    }

    #[test]
    fn test_count_steps_only_topics() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec!["rust".to_string()],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 5);
    }

    #[test]
    fn test_count_steps_only_secrets() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let secrets = vec![templates::SecretSpec {
            name: "KEY".to_string(),
            description: "d".to_string(),
            required: true,
        }];
        let steps = count_steps(&config, &secrets);
        assert_eq!(steps, 5);
    }

    #[test]
    fn test_count_steps_many_teams() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "org".to_string(),
            is_org: true,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: (0..5)
                .map(|i| teams::TeamAccess {
                    team_slug: format!("t{i}"),
                    permission: "push".to_string(),
                })
                .collect(),
            no_signed_commits: false,
            no_watch: false,
        };
        let steps = count_steps(&config, &[]);
        assert_eq!(steps, 9);
    }

    #[test]
    fn test_count_steps_many_secrets() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let secrets: Vec<templates::SecretSpec> = (0..3)
            .map(|i| templates::SecretSpec {
                name: format!("S{i}"),
                description: format!("d{i}"),
                required: false,
            })
            .collect();
        let steps = count_steps(&config, &secrets);
        assert_eq!(steps, 7);
    }

    #[test]
    fn test_is_command_available_ls() {
        assert!(is_command_available("ls"));
    }

    #[test]
    fn test_is_command_available_cat() {
        assert!(is_command_available("cat"));
    }

    #[test]
    fn test_is_command_available_with_path_characters() {
        assert!(!is_command_available("/usr/bin/definitely-fake"));
    }

    #[test]
    fn test_resolve_features_yes_defaults_follow_the_template() {
        let flags = NewFlags::default();
        let (rust_license, _) = resolve_features(&flags, true, Some("rust")).unwrap();
        assert_eq!(rust_license, Some("MIT OR Apache-2.0".to_string()));
        for template in [None, Some("none"), Some("python-module")] {
            let (license, _) = resolve_features(&flags, true, template).unwrap();
            assert_eq!(
                license,
                Some("Apache-2.0".to_string()),
                "template {template:?} defaults to Apache-2.0"
            );
        }
    }

    #[test]
    fn test_resolve_features_yes_accepts_explicit_licenses() {
        for id in ["MIT OR Apache-2.0", "MIT", "Apache-2.0", "GPL-3.0"] {
            let flags = NewFlags {
                license: Some(id.to_string()),
                ..NewFlags::default()
            };
            let (license, _) = resolve_features(&flags, true, Some("rust")).unwrap();
            assert_eq!(license, Some(id.to_string()));
        }
        let flags = NewFlags {
            license: Some("WTFPL".to_string()),
            ..NewFlags::default()
        };
        assert!(resolve_features(&flags, true, Some("rust")).is_err());
    }

    #[test]
    fn test_wizard_config_clone() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec!["rust".to_string()],
            private: true,
            owner: "org".to_string(),
            is_org: true,
            language: Some("rust".to_string()),
            default_branch: "develop".to_string(),
            flow: Flow::Gitflow,
            license: Some("MIT".to_string()),
            create_labels: true,
            team_access: vec![teams::TeamAccess {
                team_slug: "t".to_string(),
                permission: "push".to_string(),
            }],
            no_signed_commits: false,
            no_watch: false,
        };
        assert_eq!(config.name, "repo");
        assert_eq!(config.description, "test");
        assert_eq!(config.topics, vec!["rust"]);
        assert!(config.private);
        assert_eq!(config.owner, "org");
        assert!(config.is_org);
        assert_eq!(config.language, Some("rust".to_string()));
        assert_eq!(config.default_branch, "develop");
        assert_eq!(config.flow, Flow::Gitflow);
        assert_eq!(config.license, Some("MIT".to_string()));
        assert!(config.create_labels);
        assert_eq!(config.team_access.len(), 1);
    }

    #[test]
    fn test_wizard_config_minimal() {
        let config = WizardConfig {
            name: String::new(),
            description: String::new(),
            topics: vec![],
            private: false,
            owner: String::new(),
            is_org: false,
            language: None,
            default_branch: String::new(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        assert!(config.name.is_empty());
        assert!(config.topics.is_empty());
        assert!(!config.private);
        assert!(!config.is_org);
        assert!(config.language.is_none());
        assert_eq!(config.flow, Flow::Trunk);
        assert!(config.license.is_none());
        assert!(!config.create_labels);
        assert!(config.team_access.is_empty());
    }

    #[test]
    fn test_count_steps_develop_no_files() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Gitflow,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let steps = count_steps(&config, &[]);
        // create repo + create develop + protect develop + protect main + security + watch = 6
        assert_eq!(steps, 6);
    }

    #[test]
    fn test_count_steps_labels_and_topics_and_secrets() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec!["rust".to_string(), "cli".to_string()],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: true,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let secrets = vec![templates::SecretSpec {
            name: "K".to_string(),
            description: "D".to_string(),
            required: true,
        }];
        let steps = count_steps(&config, &secrets);
        // create repo + protect main + security + labels + topics + secret + watch = 7
        assert_eq!(steps, 7);
    }

    #[test]
    fn test_count_steps_everything_enabled() {
        let config = WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec!["a".to_string()],
            private: true,
            owner: "org".to_string(),
            is_org: true,
            language: Some("rust".to_string()),
            default_branch: "main".to_string(),
            flow: Flow::Gitflow,
            license: Some("MIT".to_string()),
            create_labels: true,
            team_access: (0..3)
                .map(|i| teams::TeamAccess {
                    team_slug: format!("t{i}"),
                    permission: "push".to_string(),
                })
                .collect(),
            no_signed_commits: false,
            no_watch: false,
        };
        let secrets = vec![
            templates::SecretSpec {
                name: "S1".to_string(),
                description: "D1".to_string(),
                required: true,
            },
            templates::SecretSpec {
                name: "S2".to_string(),
                description: "D2".to_string(),
                required: false,
            },
        ];
        let steps = count_steps(&config, &secrets);
        // create repo + init commit + create develop + protect develop + protect main
        // + security + labels + topics + 3 teams + 2 secrets + watch = 14
        assert_eq!(steps, 14);
    }

    #[test]
    fn test_count_steps_trunk_counts_two_fewer_than_gitflow() {
        let base = || WizardConfig {
            name: "repo".to_string(),
            description: "test".to_string(),
            topics: vec![],
            private: false,
            owner: "user".to_string(),
            is_org: false,
            language: None,
            default_branch: "main".to_string(),
            flow: Flow::Trunk,
            license: None,
            create_labels: false,
            team_access: vec![],
            no_signed_commits: false,
            no_watch: false,
        };
        let mut gitflow = base();
        gitflow.flow = Flow::Gitflow;
        // create repo + create develop + protect develop + protect main + security + watch = 6;
        // trunk drops the two develop steps, leaving 4.
        assert_eq!(count_steps(&gitflow, &[]), 6);
        assert_eq!(count_steps(&base(), &[]), 4);
    }

    #[test]
    fn test_banner_is_const_str() {
        assert!(!BANNER.is_empty());
        assert!(BANNER.contains("██"));
    }

    #[test]
    fn test_apply_sponsor_answer_yes_calls_enable() {
        let called = std::cell::Cell::new(false);
        apply_sponsor_answer(SponsorAnswer::Yes, || {
            called.set(true);
            Ok(sponsors::SponsorshipStatus::Enabled)
        });
        assert!(called.get(), "answering yes must invoke GS1's function");
    }

    #[test]
    fn test_apply_sponsor_answer_no_skips_enable() {
        apply_sponsor_answer(
            SponsorAnswer::No,
            || -> Result<sponsors::SponsorshipStatus> {
                panic!("answering no must never call GS1's function")
            },
        );
    }

    #[test]
    fn test_apply_sponsor_answer_skipped_skips_enable() {
        apply_sponsor_answer(
            SponsorAnswer::Skipped,
            || -> Result<sponsors::SponsorshipStatus> {
                panic!("a non-interactive run must never call GS1's function")
            },
        );
    }

    #[test]
    fn test_sponsor_outcome_message_enabled() {
        let result = Ok(sponsors::SponsorshipStatus::Enabled);
        assert_eq!(sponsor_outcome_message(&result), "ok");
    }

    #[test]
    fn test_sponsor_outcome_message_already_enabled() {
        let result = Ok(sponsors::SponsorshipStatus::AlreadyEnabled);
        assert_eq!(sponsor_outcome_message(&result), "ok  (already enabled)");
    }

    #[test]
    fn test_sponsor_outcome_message_error() {
        let result: Result<sponsors::SponsorshipStatus> = Err(anyhow::anyhow!("boom"));
        assert_eq!(sponsor_outcome_message(&result), "failed: boom");
    }

    #[test]
    fn validate_repo_name_rejects_empty_accepts_name() {
        use inquire::validator::Validation;

        let empty: inquire::validator::ErrorMessage = "Repository name cannot be empty".into();
        assert_eq!(
            validate_repo_name("").unwrap(),
            Validation::Invalid(empty.clone())
        );
        assert_eq!(
            validate_repo_name("   ").unwrap(),
            Validation::Invalid(empty)
        );
        assert_eq!(validate_repo_name("my-repo").unwrap(), Validation::Valid);
    }
}
