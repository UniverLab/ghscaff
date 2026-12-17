//! Non-interactive flag parsing for `ghscaff new --yes`.
//!
//! Every wizard question has a flag, so an agent can create a repository
//! without a terminal. [`NewFlags`] mirrors the CLI flags; [`build_config`]
//! turns them into a [`WizardConfig`](super::WizardConfig) with no prompt,
//! and [`resolve_config`] fetches the org/template lists first. Anything
//! that can fail without the network (a missing required flag, an unknown
//! `--team` permission) fails before the first request.

use anyhow::{bail, Result};

use crate::flow::Flow;
use crate::github::teams::TeamAccess;

use super::{license_choice, WizardConfig};

/// Team permissions accepted by `--team` (the values of the team prompt).
pub const VALID_PERMISSIONS: [&str; 4] = ["pull", "triage", "push", "admin"];

/// License ids offered by the wizard, in prompt order.
pub const VALID_LICENSES: [&str; 4] = ["MIT OR Apache-2.0", "MIT", "Apache-2.0", "GPL-3.0"];

/// Flag values for one `ghscaff new` run. `None` means "not given": prompt
/// for it, unless `yes` is set (then fail with the missing-flag message).
#[derive(Debug, Clone, Default)]
pub struct NewFlags {
    pub name: Option<String>,
    pub description: Option<String>,
    pub topics: Option<String>,
    pub visibility: Option<String>,
    pub owner: Option<String>,
    pub template: Option<String>,
    pub license: Option<String>,
    pub no_labels: bool,
    pub no_signed_commits: bool,
    pub no_watch: bool,
    pub team: Vec<String>,
}

/// What [`build_config`] validates against.
pub struct ConfigContext<'a> {
    pub username: &'a str,
    pub orgs: &'a [String],
    pub available_templates: &'a [String],
}

/// Parse one `--team SLUG:PERMISSION` entry.
pub fn parse_team_entry(raw: &str) -> Result<TeamAccess> {
    let (slug, permission) = raw.split_once(':').unwrap_or((raw, ""));
    let slug = slug.trim();
    let permission = permission.trim();
    if slug.is_empty() || permission.is_empty() {
        bail!("invalid --team '{raw}' (expected SLUG:PERMISSION with permission one of: pull, triage, push, admin)");
    }
    if !VALID_PERMISSIONS.contains(&permission) {
        bail!("unknown permission '{permission}' (expected one of: pull, triage, push, admin)");
    }
    Ok(TeamAccess {
        team_slug: slug.to_string(),
        permission: permission.to_string(),
    })
}

/// Parse every `--team` entry, failing on the first bad one.
pub fn parse_teams(raw: &[String]) -> Result<Vec<TeamAccess>> {
    raw.iter().map(|s| parse_team_entry(s)).collect()
}

/// Fail when `--yes` lacks a required flag. Call this before any API call.
pub fn require_yes_flags(flags: &NewFlags, yes: bool) -> Result<()> {
    if !yes {
        return Ok(());
    }
    if flags
        .name
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        bail!("missing required flag --name (--yes disables prompts)");
    }
    if flags.visibility.is_none() {
        bail!("missing required flag --visibility (--yes disables prompts)");
    }
    Ok(())
}

fn split_topics(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn resolve_owner(flags: &NewFlags, ctx: &ConfigContext<'_>) -> Result<(String, bool)> {
    let owner = flags
        .owner
        .clone()
        .unwrap_or_else(|| ctx.username.to_string());
    if owner == ctx.username {
        return Ok((owner, false));
    }
    if ctx.orgs.contains(&owner) {
        return Ok((owner, true));
    }
    let mut valid = vec![ctx.username.to_string()];
    valid.extend(ctx.orgs.iter().cloned());
    bail!(
        "unknown owner '{owner}' (expected one of: {})",
        valid.join(", ")
    )
}

fn resolve_language(flags: &NewFlags, ctx: &ConfigContext<'_>) -> Result<Option<String>> {
    let template = flags.template.as_deref().unwrap_or("none");
    if template == "none" {
        return Ok(None);
    }
    if ctx.available_templates.iter().any(|t| t == template) {
        return Ok(Some(template.to_string()));
    }
    let mut valid: Vec<&str> = ctx.available_templates.iter().map(String::as_str).collect();
    valid.push("none");
    bail!(
        "unknown template '{template}' (expected one of: {})",
        valid.join(", ")
    )
}

/// The template picks the default: `rust` defaults to the dual license,
/// every other template (and `none`) to `Apache-2.0`.
fn resolve_license(flags: &NewFlags, template: Option<&str>) -> Result<Option<String>> {
    match flags
        .license
        .as_deref()
        .unwrap_or_else(|| license_choice::default_license(template))
    {
        "none" => Ok(None),
        id if VALID_LICENSES.contains(&id) => Ok(Some(id.to_string())),
        id => bail!(
            "unknown license '{id}' (expected one of: {}, none)",
            VALID_LICENSES.join(", ")
        ),
    }
}

/// Build a [`WizardConfig`](super::WizardConfig) from flags alone: no
/// prompt is ever shown. Missing `--name`/`--visibility` fail with the
/// `--yes` message so agents get a actionable error.
pub fn build_config(
    flags: &NewFlags,
    yes: bool,
    ctx: &ConfigContext<'_>,
    flow: Flow,
) -> Result<WizardConfig> {
    require_yes_flags(flags, yes)?;
    let teams = parse_teams(&flags.team)?;
    let name = flags
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("missing required flag --name (--yes disables prompts)"))?;
    let private = match flags.visibility.as_deref() {
        Some("private") => true,
        Some("public") => false,
        Some(other) => bail!("unknown visibility '{other}' (expected one of: public, private)"),
        None => bail!("missing required flag --visibility (--yes disables prompts)"),
    };
    let (owner, is_org) = resolve_owner(flags, ctx)?;
    let language = resolve_language(flags, ctx)?;
    let license = resolve_license(flags, flags.template.as_deref())?;
    let team_access = if is_org { teams } else { vec![] };
    Ok(WizardConfig {
        name,
        description: flags.description.clone().unwrap_or_default(),
        topics: split_topics(flags.topics.as_deref().unwrap_or("")),
        private,
        owner,
        is_org,
        language,
        default_branch: "main".to_string(),
        flow,
        license,
        create_labels: !flags.no_labels,
        no_signed_commits: flags.no_signed_commits,
        no_watch: flags.no_watch,
        team_access,
    })
}

/// Fetch the org and template lists over `client`, then build. Required-flag
/// and `--team` failures happen before the first request.
pub fn resolve_config(
    client: &crate::github::client::GithubClient,
    flags: &NewFlags,
    yes: bool,
    username: &str,
    flow: Flow,
) -> Result<WizardConfig> {
    require_yes_flags(flags, yes)?;
    parse_teams(&flags.team)?;
    let orgs = crate::github::repo::list_orgs(client).unwrap_or_default();
    let logins: Vec<String> = orgs.iter().map(|o| o.login.clone()).collect();
    let available = crate::templates::available(client);
    let ctx = ConfigContext {
        username,
        orgs: &logins,
        available_templates: &available,
    };
    build_config(flags, yes, &ctx, flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::test_utils::{mock_client, start_recording_mock_server};

    fn org_ctx<'a>(
        username: &'a str,
        orgs: &'a [String],
        templates: &'a [String],
    ) -> ConfigContext<'a> {
        ConfigContext {
            username,
            orgs,
            available_templates: templates,
        }
    }

    fn full_flags() -> NewFlags {
        NewFlags {
            name: Some("demo".to_string()),
            description: Some("Demo repo".to_string()),
            topics: Some("rust,cli".to_string()),
            visibility: Some("private".to_string()),
            owner: Some("my-org".to_string()),
            template: Some("rust".to_string()),
            license: Some("MIT".to_string()),
            no_labels: false,
            no_signed_commits: false,
            no_watch: false,
            team: vec!["backend:push".to_string(), "devops:pull".to_string()],
        }
    }

    #[test]
    fn build_config_from_flags_alone_needs_no_prompt() {
        let orgs = vec!["my-org".to_string()];
        let templates = vec!["rust".to_string()];
        let config = build_config(
            &full_flags(),
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert_eq!(config.name, "demo");
        assert_eq!(config.description, "Demo repo");
        assert_eq!(config.topics, vec!["rust", "cli"]);
        assert!(config.private);
        assert_eq!(config.owner, "my-org");
        assert!(config.is_org);
        assert_eq!(config.language, Some("rust".to_string()));
        assert_eq!(config.default_branch, "main");
        assert_eq!(config.flow, Flow::Trunk);
        assert_eq!(config.license, Some("MIT".to_string()));
        assert!(config.create_labels);
        assert_eq!(config.team_access.len(), 2);
        assert_eq!(config.team_access[0].team_slug, "backend");
        assert_eq!(config.team_access[0].permission, "push");
        assert_eq!(config.team_access[1].team_slug, "devops");
        assert_eq!(config.team_access[1].permission, "pull");
    }

    #[test]
    fn build_config_passes_through_no_watch() {
        let orgs = vec!["my-org".to_string()];
        let templates = vec!["rust".to_string()];
        let mut flags = full_flags();
        flags.no_watch = true;
        let config = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert!(config.no_watch);
        let config = build_config(
            &full_flags(),
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert!(!config.no_watch);
    }

    #[test]
    fn build_config_personal_owner_ignores_teams() {
        let orgs = vec!["my-org".to_string()];
        let templates = vec!["rust".to_string()];
        let mut flags = full_flags();
        flags.owner = None;
        let config = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert_eq!(config.owner, "user");
        assert!(!config.is_org);
        assert!(config.team_access.is_empty());
    }

    #[test]
    fn build_config_applies_flag_defaults() {
        let flags = NewFlags {
            name: Some("demo".to_string()),
            visibility: Some("public".to_string()),
            ..NewFlags::default()
        };
        let orgs: Vec<String> = vec![];
        let templates = vec!["rust".to_string()];
        let config = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Gitflow,
        )
        .unwrap();
        assert_eq!(config.description, "");
        assert!(config.topics.is_empty());
        assert!(!config.private);
        assert_eq!(config.language, None);
        assert_eq!(config.license, Some("Apache-2.0".to_string()));
        assert!(config.create_labels);
        assert_eq!(config.flow, Flow::Gitflow);
    }

    #[test]
    fn build_config_defaults_to_dual_license_for_rust() {
        let flags = NewFlags {
            name: Some("demo".to_string()),
            visibility: Some("public".to_string()),
            template: Some("rust".to_string()),
            ..NewFlags::default()
        };
        let orgs: Vec<String> = vec![];
        let templates = vec!["rust".to_string()];
        let config = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert_eq!(config.language, Some("rust".to_string()));
        assert_eq!(
            config.license,
            Some("MIT OR Apache-2.0".to_string()),
            "rust defaults to the dual license"
        );
    }

    #[test]
    fn build_config_defaults_to_apache_for_non_rust_templates() {
        let orgs: Vec<String> = vec![];
        for template in [None, Some("none"), Some("python-module")] {
            let flags = NewFlags {
                name: Some("demo".to_string()),
                visibility: Some("public".to_string()),
                template: template.map(str::to_string),
                ..NewFlags::default()
            };
            let templates = vec!["rust".to_string(), "python-module".to_string()];
            let config = build_config(
                &flags,
                true,
                &org_ctx("user", &orgs, &templates),
                Flow::Trunk,
            )
            .unwrap();
            assert_eq!(
                config.license,
                Some("Apache-2.0".to_string()),
                "template {template:?} defaults to Apache-2.0"
            );
        }
    }

    #[test]
    fn build_config_accepts_an_explicit_dual_license() {
        let flags = NewFlags {
            name: Some("demo".to_string()),
            visibility: Some("public".to_string()),
            license: Some("MIT OR Apache-2.0".to_string()),
            ..NewFlags::default()
        };
        let orgs: Vec<String> = vec![];
        let templates: Vec<String> = vec![];
        let config = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert_eq!(config.license, Some("MIT OR Apache-2.0".to_string()));
    }

    #[test]
    fn build_config_license_none_and_no_labels() {
        let flags = NewFlags {
            name: Some("demo".to_string()),
            visibility: Some("public".to_string()),
            license: Some("none".to_string()),
            no_labels: true,
            ..NewFlags::default()
        };
        let orgs: Vec<String> = vec![];
        let templates: Vec<String> = vec![];
        let config = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap();
        assert_eq!(config.license, None);
        assert!(!config.create_labels);
    }

    #[test]
    fn missing_name_fails_with_exact_message() {
        let flags = NewFlags {
            visibility: Some("private".to_string()),
            ..NewFlags::default()
        };
        let orgs: Vec<String> = vec![];
        let templates: Vec<String> = vec![];
        let err = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "missing required flag --name (--yes disables prompts)"
        );
    }

    #[test]
    fn missing_visibility_fails_with_exact_message() {
        let flags = NewFlags {
            name: Some("demo".to_string()),
            ..NewFlags::default()
        };
        let orgs: Vec<String> = vec![];
        let templates: Vec<String> = vec![];
        let err = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "missing required flag --visibility (--yes disables prompts)"
        );
    }

    #[test]
    fn unknown_permission_fails_listing_the_four() {
        let err = parse_team_entry("backend:superuser").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("superuser"), "names the bad permission: {msg}");
        for valid in ["pull", "triage", "push", "admin"] {
            assert!(msg.contains(valid), "lists {valid}: {msg}");
        }
    }

    #[test]
    fn malformed_team_entry_fails() {
        assert!(parse_team_entry("backend").is_err());
        assert!(parse_team_entry(":push").is_err());
        assert!(parse_team_entry("backend:").is_err());
        let access = parse_team_entry(" backend : push ").unwrap();
        assert_eq!(access.team_slug, "backend");
        assert_eq!(access.permission, "push");
    }

    #[test]
    fn invalid_owner_names_valid_logins() {
        let flags = NewFlags {
            owner: Some("stranger".to_string()),
            ..full_flags()
        };
        let orgs = vec!["my-org".to_string()];
        let templates = vec!["rust".to_string()];
        let err = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("stranger"), "names the bad owner: {msg}");
        assert!(msg.contains("user"), "lists the user: {msg}");
        assert!(msg.contains("my-org"), "lists the org: {msg}");
    }

    #[test]
    fn unknown_template_lists_available() {
        let flags = NewFlags {
            template: Some("cobol".to_string()),
            ..full_flags()
        };
        let orgs = vec!["my-org".to_string()];
        let templates = vec!["rust".to_string()];
        let err = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("cobol"), "names the bad template: {msg}");
        assert!(msg.contains("rust"), "lists available templates: {msg}");
        assert!(msg.contains("none"), "lists none: {msg}");
    }

    #[test]
    fn unknown_license_lists_valid_ids() {
        let flags = NewFlags {
            license: Some("WTFPL".to_string()),
            ..full_flags()
        };
        let orgs = vec!["my-org".to_string()];
        let templates = vec!["rust".to_string()];
        let err = build_config(
            &flags,
            true,
            &org_ctx("user", &orgs, &templates),
            Flow::Trunk,
        )
        .unwrap_err();
        let msg = err.to_string();
        for valid in ["MIT OR Apache-2.0", "MIT", "Apache-2.0", "GPL-3.0", "none"] {
            assert!(msg.contains(valid), "lists {valid}: {msg}");
        }
    }

    fn orgs_and_templates_handler(method: &str, path: &str) -> (u16, String) {
        if method == "GET" && path == "/user/orgs" {
            (200, r#"[{"login":"my-org"}]"#.to_string())
        } else if method == "GET" && path == "/repos/UniverLab/ghscaff-boilerplate/contents" {
            (200, r#"[{"name":"rust","type":"dir"}]"#.to_string())
        } else {
            (404, r#"{"message":"Not Found"}"#.to_string())
        }
    }

    #[test]
    fn resolve_config_missing_name_fails_before_any_request() {
        let (url, log) = start_recording_mock_server(orgs_and_templates_handler);
        let client = mock_client(&url);
        let flags = NewFlags {
            visibility: Some("private".to_string()),
            ..NewFlags::default()
        };
        let err = resolve_config(&client, &flags, true, "user", Flow::Trunk).unwrap_err();
        assert_eq!(
            err.to_string(),
            "missing required flag --name (--yes disables prompts)"
        );
        assert!(
            log.lock().unwrap().is_empty(),
            "no request may precede the failure: {:?}",
            log.lock().unwrap()
        );
    }

    #[test]
    fn resolve_config_bad_permission_fails_before_any_request() {
        let (url, log) = start_recording_mock_server(orgs_and_templates_handler);
        let client = mock_client(&url);
        let flags = NewFlags {
            name: Some("demo".to_string()),
            visibility: Some("private".to_string()),
            team: vec!["backend:superuser".to_string()],
            ..NewFlags::default()
        };
        let err = resolve_config(&client, &flags, true, "user", Flow::Trunk).unwrap_err();
        assert!(err.to_string().contains("admin"));
        assert!(
            log.lock().unwrap().is_empty(),
            "no request may precede the failure: {:?}",
            log.lock().unwrap()
        );
    }

    #[test]
    fn resolve_config_builds_from_live_lists() {
        let (url, log) = start_recording_mock_server(orgs_and_templates_handler);
        let client = mock_client(&url);
        let config = resolve_config(&client, &full_flags(), true, "user", Flow::Trunk).unwrap();
        assert_eq!(config.owner, "my-org");
        assert!(config.is_org);
        assert_eq!(config.language, Some("rust".to_string()));
        assert_eq!(config.team_access.len(), 2);
        assert!(
            !log.lock().unwrap().is_empty(),
            "org/template lookups use the API"
        );
    }
}
