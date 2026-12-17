---
title: CLI Reference
description: Every ghscaff command and flag.
order: 8
---

# CLI Reference

```
ghscaff [command] [options]
```

Running `ghscaff` with no command starts the creation wizard (same as
`ghscaff new`).

## Commands

| Command | Description |
|---|---|
| `ghscaff` / `ghscaff new` | Create a new GitHub repository with the wizard |
| `ghscaff apply [owner/repo]` | Configure an existing repository (auto-detected from git remote if omitted) |
| `ghscaff doctor [owner/repo]` | Verify that required status checks can be satisfied (auto-detected from git remote if omitted), then report repository hygiene |
| `ghscaff config` | Reconfigure credentials — wipes the vault and starts fresh |
| `ghscaff update [--check] [--yes]` | Update to the latest stable release; asks first unless `--yes` is given. Exit codes: 0 = up to date (or installed / declined / cargo refusal), 1 = update available (`--check`), 2 = update check could not be completed (cause on stderr; also applies to plain `update`). `--dry-run` behaves like `--check`: it reports and never downloads or installs. |
| `ghscaff uninstall [--yes] [--dry-run]` | Remove `~/.ghscaff` and the running binary; asks first (default NO). `--dry-run` only lists the paths. With no terminal and no `--yes`, it deletes nothing and exits non-zero naming `--yes`. A cargo install only removes `~/.ghscaff` and prints the `cargo uninstall` line. |

## Global flags

| Flag | Description |
|---|---|
| `--sponsor OWNER/REPO` | Enable GitHub Sponsor button on an existing repository |
| `--dry-run` | Preview changes without making any API calls (`update --dry-run` reports like `--check`) |
| `--yes`, `-y` | Never prompt: every question must be answered by a flag, vault value or default. `--name` and `--visibility` are required for `new`; missing answers fail instead of asking. Secrets come from the vault only (missing ones are skipped with a warning). |
| `--help` | Show help for any command |
| `--version` | Show ghscaff version |

## `new` flags

Every wizard question has a flag. A flag that is given is never asked;
a missing one still prompts, unless `--yes` is set (then `--name` and
`--visibility` are required and everything else falls back to a default).

| Flag | Description |
|---|---|
| `--flow trunk\|gitflow` | Branch flow: `trunk` (`main` only, the default) or `gitflow` (`main` + `develop`). When omitted, the wizard asks **Branch flow:** with trunk-based preselected (under `--yes` it defaults to `trunk`). |
| `--name NAME` | Repository name (same non-empty rule as the prompt). Required under `--yes`. |
| `--description TEXT` | Repository description (default: empty). |
| `--topics A,B,C` | Comma-separated topics (default: none). |
| `--visibility public\|private` | Repository visibility. Required under `--yes`. |
| `--owner LOGIN` | The authenticated user or one of their organisations (default: the user). An unknown owner fails naming the valid logins. |
| `--template LANGUAGE\|none` | Boilerplate language, or `none` for an empty repo (default: `none` under `--yes`). An unknown language fails listing the available ones. |
| `--license ID\|none` | One of `MIT OR Apache-2.0`, `MIT`, `Apache-2.0`, `GPL-3.0`, or `none` (default under `--yes`: `MIT OR Apache-2.0` with `--template rust`, `Apache-2.0` otherwise). |
| `--no-labels` | Skip creating the standard labels (default: labels are created). |
| `--no-signed-commits` | Skip requiring verified signed commits on the long-lived branches (default: signed commits are enforced on `main`, and on `develop` under gitflow). |
| `--no-watch` | Skip subscribing you to the new repository (default: you are subscribed so issues and pull requests go seen). |
| `--team SLUG:PERMISSION` | Team access, repeatable. `PERMISSION` is one of `pull`, `triage`, `push`, `admin`. Given at least once, it replaces the team-selection prompts (org owners only; ignored for personal repos). |

## `apply` flags

| Flag | Description |
|---|---|
| `--flow trunk\|gitflow` | Branch flow, as for `new` (under `--yes` it defaults to `trunk`). |
| `--team SLUG:PERMISSION` | Team access, repeatable, as for `new`. Replaces the team-selection prompts; without it, `--yes` adds no team. |
| `--no-signed-commits` | Skip requiring verified signed commits on `main` (and on `develop` under gitflow; default: signed commits are enforced). |
| `--no-watch` | Skip subscribing you to the repository (default: you are subscribed so issues and pull requests go seen). |

## `uninstall`

`ghscaff uninstall` lists the full paths it will delete — `~/.ghscaff`
(the vault and the boilerplate cache) and the running binary — then asks
`Delete the paths listed above? [y/N]` (default NO). `--yes` skips the
prompt; `--dry-run` only prints the list and deletes nothing. With no
terminal and no `--yes`, it deletes nothing and exits non-zero naming
`--yes`. A path that does not exist is skipped; a path that cannot be
deleted names that path and exits non-zero. A binary installed with cargo
is never deleted: only `~/.ghscaff` is removed and the command prints
`cargo uninstall ghscaff`. Afterwards it notes that the GitHub token still
exists and where to revoke it (`https://github.com/settings/tokens`); the
token itself is never printed.

## `doctor`

`ghscaff doctor` first verifies required status checks (as before), then
prints a **Repository hygiene** section: one `⚠ <feature> is off (ghscaff
apply enables it)` line per applicable security feature that is off (see
[Security](apply-mode.md#security)), plus one `⚠ could not check
<feature> (<status>: <reason>)` line per feature that could not be
checked, plus the signed-commit checks — a
warning when the default branch does not require signed commits, and an
account warning when no SSH signing key is registered (or the token
lacks the `admin:ssh_signing_key` scope to list them) — plus a watch
warning when you do not watch the repository (`⚠ you are not watching
<owner>/<repo> (ghscaff apply subscribes you)`), or when the watch
state is unreadable — plus production warnings when a workflow file
sets `environment: production` (missing environment, no required
reviewer, non-`main` branch scope, and each repo-level deploy secret).
Hygiene never changes the exit code.

## Non-interactive example

```bash
ghscaff new --yes --name demo --visibility private --template none --flow trunk
```

Creates a private `demo` repo for the authenticated user with trunk-based
flow, the Apache-2.0 license (the default for `--template none`) and
standard labels — no prompt is ever shown.

## Environment

| Variable | Description |
|---|---|
| `GITHUB_TOKEN` | Token override — takes precedence over the vault (CI/CD friendly) |
| `CARGO_REGISTRY_TOKEN` | Resolved as a template secret for the Rust template |
| `GHSCAFF_NO_UPDATE_CHECK=1` | Silence the startup update notice (does not affect `ghscaff update`) |

## Files

| Path | Description |
|---|---|
| `~/.ghscaff/vault.enc` | Encrypted vault (token + template secrets) |
| `~/.ghscaff/` | Boilerplate cache |
