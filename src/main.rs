use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::sync::atomic::{AtomicBool, Ordering};

mod apply;
mod checks;
mod doctor;
mod flow;
mod github;
mod sponsor_cmd;
mod templates;
mod uninstall;
mod updater;
mod vault;
mod wizard;

static DEBUG_MODE: AtomicBool = AtomicBool::new(false);

pub fn set_debug(enabled: bool) {
    DEBUG_MODE.store(enabled, Ordering::Relaxed);
}

pub fn is_debug() -> bool {
    DEBUG_MODE.load(Ordering::Relaxed)
}

#[derive(Parser)]
#[command(
    name = "ghscaff",
    version,
    about = "Interactive wizard for creating and configuring GitHub repositories"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Enable the GitHub Sponsor button on an existing repository (owner/repo), then exit
    #[arg(long, value_name = "OWNER/REPO")]
    sponsor: Option<String>,

    /// Preview changes without making any API call
    #[arg(long, global = true)]
    dry_run: bool,

    /// Never prompt: every question must be answered by a flag, vault value
    /// or default (missing answers fail instead of asking)
    #[arg(long, short = 'y', global = true)]
    yes: bool,

    /// Enable debug logging
    #[arg(long, global = true, hide = true)]
    debug: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new GitHub repository (default when no subcommand given)
    New {
        #[arg(long)]
        dry_run: bool,
        /// Branch flow: trunk (main only) or gitflow (main + develop).
        /// When omitted, the wizard asks with trunk-based preselected
        /// (under --yes it defaults to trunk).
        #[arg(long, value_enum)]
        flow: Option<flow::Flow>,
        /// Repository name (skips the "Repository name:" prompt)
        #[arg(long)]
        name: Option<String>,
        /// Repository description (default: empty)
        #[arg(long)]
        description: Option<String>,
        /// Comma-separated topics, e.g. rust,cli,tool (default: none)
        #[arg(long)]
        topics: Option<String>,
        /// Repository visibility (skips the "Visibility:" prompt)
        #[arg(long, value_parser = ["public", "private"])]
        visibility: Option<String>,
        /// Owner: the authenticated user or one of their organisations
        /// (default: the authenticated user)
        #[arg(long)]
        owner: Option<String>,
        /// Boilerplate language, or "none" for an empty repo (default: none
        /// under --yes, otherwise asked)
        #[arg(long)]
        template: Option<String>,
        /// License id (MIT OR Apache-2.0, MIT, Apache-2.0, GPL-3.0) or
        /// "none" (default under --yes: MIT OR Apache-2.0 with
        /// --template rust, Apache-2.0 otherwise; otherwise asked)
        #[arg(long)]
        license: Option<String>,
        /// Skip creating the standard labels (default: labels are created)
        #[arg(long)]
        no_labels: bool,
        /// Skip requiring verified signed commits on the long-lived
        /// branches (default: signed commits are enforced)
        #[arg(long)]
        no_signed_commits: bool,
        /// Skip subscribing you to the new repository (default: you are
        /// subscribed so issues and pull requests go seen)
        #[arg(long)]
        no_watch: bool,
        /// Team access as SLUG:PERMISSION (pull, triage, push, admin);
        /// repeatable. Replaces the team-selection prompts (org owners only).
        #[arg(long = "team")]
        team: Vec<String>,
    },
    /// Configure an existing repository
    Apply {
        /// owner/repo (auto-detected from git remote if omitted)
        repo: Option<String>,
        #[arg(long)]
        dry_run: bool,
        /// Branch flow: trunk (main only) or gitflow (main + develop).
        /// When omitted, the preview asks with trunk-based preselected
        /// (under --yes it defaults to trunk).
        #[arg(long, value_enum)]
        flow: Option<flow::Flow>,
        /// Team access as SLUG:PERMISSION (pull, triage, push, admin);
        /// repeatable. Replaces the team-selection prompts.
        #[arg(long = "team")]
        team: Vec<String>,
        /// Skip requiring verified signed commits on the long-lived
        /// branches (default: signed commits are enforced)
        #[arg(long)]
        no_signed_commits: bool,
        /// Skip subscribing you to the repository (default: you are
        /// subscribed so issues and pull requests go seen)
        #[arg(long)]
        no_watch: bool,
    },
    /// Reconfigure ghscaff credentials (wipes vault and starts fresh)
    Config,
    /// Check whether a repo's required status checks can ever be satisfied
    Doctor {
        /// owner/repo (auto-detected from git remote if omitted)
        repo: Option<String>,
    },
    /// Update ghscaff to the latest stable release (always asks first)
    ///
    /// Exit codes: 0 = up to date (or update installed / declined /
    /// cargo-managed refusal), 1 = an update is available (--check mode),
    /// 2 = the update check could not be completed (network, HTTP, or an
    /// unparsable response; the cause is printed on stderr).
    /// `--dry-run` behaves like `--check`: it reports and never downloads or installs.
    Update {
        /// Only report whether an update is available (exit 0 = up to date, 1 = update available, 2 = check failed)
        #[arg(long)]
        check: bool,
    },
    /// Remove `~/.ghscaff` and the running binary (asks first, default NO)
    ///
    /// `--dry-run` only lists the paths. `--yes` skips the prompt. With no
    /// terminal and no `--yes`, it deletes nothing and exits non-zero.
    /// A cargo install only removes `~/.ghscaff` and prints the
    /// `cargo uninstall` line instead of deleting the binary.
    Uninstall {},
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    set_debug(cli.debug);

    if let Some(target) = &cli.sponsor {
        return sponsor_cmd::run_sponsor(target);
    }

    // The explicit update command is handled before the silent startup
    // notice: `--check` must not pay for a duplicate lookup, and
    // GHSCAFF_NO_UPDATE_CHECK only silences the notice, never this.
    if let Some(Command::Update { check }) = &cli.command {
        // `--dry-run` is a real dry run of the update: the same report as
        // `--check`, never a download, an install or a prompt.
        let code = updater::run_update(
            update_check_mode(*check, cli.dry_run),
            cli.yes,
            &updater::RealFetcher::new(),
            &updater::RealDownloader,
        )?;
        std::process::exit(code);
    }

    if matches!(&cli.command, Some(Command::Uninstall {})) {
        let dir = uninstall::data_dir()?;
        let exe = std::env::current_exe().context("failed to locate ghscaff executable")?;
        let cargo_bin = updater::cargo_install_root();
        let deps = uninstall::UninstallDeps {
            dir: &dir,
            exe: &exe,
            cargo_bin: cargo_bin.as_deref(),
            confirm: &|| {
                inquire::Confirm::new("Delete the paths listed above?")
                    .with_default(false)
                    .prompt()
                    .unwrap_or(false)
            },
            is_terminal: std::io::IsTerminal::is_terminal(&std::io::stdin()),
        };
        let code = uninstall::run_uninstall(cli.dry_run, cli.yes, &deps)?;
        std::process::exit(code);
    }

    check_for_update();
    match cli.command {
        None => wizard::run(cli.dry_run, None, wizard::NewFlags::default(), cli.yes),
        Some(Command::New {
            flow,
            name,
            description,
            topics,
            visibility,
            owner,
            template,
            license,
            no_labels,
            no_signed_commits,
            no_watch,
            team,
            ..
        }) => wizard::run(
            cli.dry_run,
            flow,
            wizard::NewFlags {
                name,
                description,
                topics,
                visibility,
                owner,
                template,
                license,
                no_labels,
                no_signed_commits,
                no_watch,
                team,
            },
            cli.yes,
        ),
        Some(Command::Apply {
            repo,
            dry_run,
            flow,
            team,
            no_signed_commits,
            no_watch,
        }) => apply::run_apply(
            repo.as_deref(),
            dry_run,
            flow,
            team,
            cli.yes,
            no_signed_commits,
            no_watch,
        ),
        Some(Command::Config) => run_config(),
        Some(Command::Doctor { repo }) => doctor::run_doctor(repo.as_deref()),
        Some(Command::Update { .. }) => unreachable!("ghscaff update is handled above"),
        Some(Command::Uninstall {}) => unreachable!("ghscaff uninstall is handled above"),
    }
}

/// Resolve the read-only report mode of `update`: `--dry-run` implies
/// `--check`, so a dry run reports exactly like a check (exit 0 = up to date,
/// 1 = update available, 2 = check failed) and never reaches the prompt,
/// the download or the install. `--yes` stays inert in that mode, which is
/// what `run_update`'s early return guarantees.
fn update_check_mode(check: bool, dry_run: bool) -> bool {
    check || dry_run
}

fn run_config() -> Result<()> {
    println!();
    println!(
        "  \x1b[33m⚠  This will delete ALL stored credentials and secrets from the vault.\x1b[0m"
    );
    println!("  \x1b[33m   This action cannot be undone.\x1b[0m");
    println!();

    let confirmed = inquire::Confirm::new("Continue with reconfiguration?")
        .with_default(false)
        .prompt()?;

    if !confirmed {
        println!("  Aborted.");
        return Ok(());
    }

    if vault::destroy()? {
        println!("  \x1b[32m✓\x1b[0m Vault deleted");
    } else {
        println!("  ℹ  No vault found");
    }

    println!();
    let (token, _) = vault::prompt_and_save_github_token()?;

    // Validate token
    let client = github::client::GithubClient::new(&token);
    print!("  Validating token... ");
    client.validate_scopes()?;
    let user = github::repo::get_user(&client)?;
    println!("ok  ({})", user.login);

    println!();
    println!(
        "  \x1b[32m✓\x1b[0m ghscaff reconfigured. Template secrets will be requested on next run."
    );
    println!();
    Ok(())
}

/// Silent, read-only startup notice (CM34): when a newer stable release
/// exists, print one line pointing at `ghscaff update` and return. It never
/// prompts and never installs — the explicit command is the only path that
/// downloads anything, and it always asks first. Every failure (DNS, HTTP,
/// rate limit, JSON) is silent here.
fn check_for_update() {
    if std::env::var("GHSCAFF_NO_UPDATE_CHECK").is_ok() {
        return;
    }
    let fetcher = updater::RealFetcher::with_timeout(std::time::Duration::from_secs(3));
    let current = updater::current_version();
    if let Some(tag) = updater::check_notice(&fetcher, &current) {
        println!(
            "  \x1b[33m⬆  Update available:\x1b[0m {} → {} — run 'ghscaff update'",
            updater::display_version(&current),
            updater::display_version(&tag)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_parses_sponsor_flag() {
        let cli = Cli::try_parse_from(["ghscaff", "--sponsor", "UniverLab/ghscaff"]).unwrap();
        assert_eq!(cli.sponsor.as_deref(), Some("UniverLab/ghscaff"));
        assert!(cli.command.is_none());
    }

    #[test]
    fn test_cli_sponsor_flag_absent_by_default() {
        let cli = Cli::try_parse_from(["ghscaff"]).unwrap();
        assert!(cli.sponsor.is_none());
    }

    #[test]
    fn test_cli_sponsor_flag_requires_value() {
        assert!(Cli::try_parse_from(["ghscaff", "--sponsor"]).is_err());
    }

    #[test]
    fn test_cli_parses_new_flow_gitflow() {
        let cli = Cli::try_parse_from(["ghscaff", "new", "--flow", "gitflow"]).unwrap();
        match cli.command {
            Some(Command::New { flow, .. }) => {
                assert_eq!(flow, Some(flow::Flow::Gitflow));
            }
            _ => panic!("expected Command::New"),
        }
    }

    #[test]
    fn test_cli_parses_new_flow_absent_by_default() {
        let cli = Cli::try_parse_from(["ghscaff", "new"]).unwrap();
        match cli.command {
            Some(Command::New { flow, .. }) => {
                assert_eq!(flow, None);
            }
            _ => panic!("expected Command::New"),
        }
    }

    #[test]
    fn test_cli_parses_apply_flow_trunk() {
        let cli =
            Cli::try_parse_from(["ghscaff", "apply", "owner/repo", "--flow", "trunk"]).unwrap();
        match cli.command {
            Some(Command::Apply { repo, flow, .. }) => {
                assert_eq!(repo.as_deref(), Some("owner/repo"));
                assert_eq!(flow, Some(flow::Flow::Trunk));
            }
            _ => panic!("expected Command::Apply"),
        }
    }

    #[test]
    fn test_cli_rejects_invalid_flow() {
        assert!(Cli::try_parse_from(["ghscaff", "new", "--flow", "main-only"]).is_err());
    }

    #[test]
    fn test_cli_parses_update() {
        let cli = Cli::try_parse_from(["ghscaff", "update"]).unwrap();
        assert!(!cli.yes, "--yes defaults to false");
        match cli.command {
            Some(Command::Update { check }) => {
                assert!(!check, "--check defaults to false");
            }
            _ => panic!("expected Command::Update"),
        }
    }

    #[test]
    fn test_cli_parses_update_check_yes() {
        let cli = Cli::try_parse_from(["ghscaff", "update", "--check", "--yes"]).unwrap();
        assert!(cli.yes, "global --yes is set");
        match cli.command {
            Some(Command::Update { check }) => {
                assert!(check);
            }
            _ => panic!("expected Command::Update"),
        }
    }

    #[test]
    fn test_cli_parses_new_yes_short_flag() {
        let cli = Cli::try_parse_from([
            "ghscaff",
            "new",
            "-y",
            "--name",
            "demo",
            "--visibility",
            "private",
            "--team",
            "backend:push",
            "--team",
            "devops:pull",
        ])
        .unwrap();
        assert!(cli.yes, "global -y is set");
        match cli.command {
            Some(Command::New {
                name,
                visibility,
                team,
                ..
            }) => {
                assert_eq!(name.as_deref(), Some("demo"));
                assert_eq!(visibility.as_deref(), Some("private"));
                assert_eq!(team, vec!["backend:push", "devops:pull"]);
            }
            _ => panic!("expected Command::New"),
        }
    }

    #[test]
    fn test_cli_parses_new_non_interactive_flags() {
        let cli = Cli::try_parse_from([
            "ghscaff",
            "new",
            "--yes",
            "--name",
            "demo",
            "--description",
            "Demo repo",
            "--topics",
            "rust,cli",
            "--visibility",
            "public",
            "--owner",
            "my-org",
            "--template",
            "none",
            "--license",
            "MIT",
            "--no-labels",
        ])
        .unwrap();
        assert!(cli.yes, "global --yes is set");
        match cli.command {
            Some(Command::New {
                description,
                topics,
                owner,
                template,
                license,
                no_labels,
                ..
            }) => {
                assert_eq!(description.as_deref(), Some("Demo repo"));
                assert_eq!(topics.as_deref(), Some("rust,cli"));
                assert_eq!(owner.as_deref(), Some("my-org"));
                assert_eq!(template.as_deref(), Some("none"));
                assert_eq!(license.as_deref(), Some("MIT"));
                assert!(no_labels);
            }
            _ => panic!("expected Command::New"),
        }
    }

    #[test]
    fn test_cli_rejects_invalid_visibility() {
        assert!(
            Cli::try_parse_from(["ghscaff", "new", "--visibility", "internal"]).is_err(),
            "only public|private are accepted"
        );
    }

    #[test]
    fn test_cli_parses_apply_team_flags() {
        let cli = Cli::try_parse_from(["ghscaff", "apply", "owner/repo", "--team", "backend:push"])
            .unwrap();
        match cli.command {
            Some(Command::Apply { team, .. }) => {
                assert_eq!(team, vec!["backend:push"]);
            }
            _ => panic!("expected Command::Apply"),
        }
    }

    #[test]
    fn test_cli_parses_update_dry_run_as_global_flag() {
        let cli = Cli::try_parse_from(["ghscaff", "update", "--dry-run"]).unwrap();
        assert!(cli.dry_run, "global --dry-run is set");
        match cli.command {
            Some(Command::Update { check }) => {
                assert!(!check, "--check defaults to false");
            }
            _ => panic!("expected Command::Update"),
        }
    }

    #[test]
    fn test_cli_parses_update_dry_run_before_subcommand() {
        let cli = Cli::try_parse_from(["ghscaff", "--dry-run", "update"]).unwrap();
        assert!(cli.dry_run, "global --dry-run is set before the subcommand");
        assert!(matches!(cli.command, Some(Command::Update { .. })));
    }

    #[test]
    fn test_cli_parses_uninstall() {
        let cli = Cli::try_parse_from(["ghscaff", "uninstall"]).unwrap();
        assert!(!cli.yes, "--yes defaults to false");
        assert!(!cli.dry_run, "--dry-run defaults to false");
        assert!(matches!(cli.command, Some(Command::Uninstall {})));
    }

    #[test]
    fn test_cli_parses_uninstall_yes_dry_run() {
        let cli = Cli::try_parse_from(["ghscaff", "uninstall", "--yes", "--dry-run"]).unwrap();
        assert!(cli.yes, "global --yes is set");
        assert!(cli.dry_run, "global --dry-run is set");
        assert!(matches!(cli.command, Some(Command::Uninstall {})));
    }

    #[test]
    fn update_dry_run_forces_check_mode() {
        assert!(
            update_check_mode(false, true),
            "--dry-run alone reports like --check"
        );
        assert!(update_check_mode(true, false), "--check alone still checks");
        assert!(
            update_check_mode(true, true),
            "--check --dry-run stays a report"
        );
        assert!(
            !update_check_mode(false, false),
            "plain update still installs after asking"
        );
    }

    #[test]
    fn debug_flag_round_trip() {
        set_debug(false);
        assert!(!is_debug(), "flag starts false after an explicit reset");
        set_debug(true);
        assert!(is_debug(), "enable takes effect");
        set_debug(true);
        assert!(is_debug(), "re-enabling stays true");
        set_debug(false);
        assert!(!is_debug(), "disable takes effect");
        set_debug(false);
        assert!(!is_debug(), "re-disabling stays false");
    }
}
