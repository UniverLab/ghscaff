---
title: The Wizard
description: The 7 interactive steps and everything ghscaff automates after you confirm.
order: 5
---

# The Wizard

Running `ghscaff` (or `ghscaff new`) starts a conversational wizard with
**7 steps**:

1. **Repository basics** — name, description, topics.
2. **Visibility & ownership** — public/private, personal or organization.
3. **Team access** (org only) — select teams and assign permissions
   (pull, triage, push, admin).
4. **Language / template** — choose a boilerplate (Rust today; more
   languages coming).
5. **Branches** — default branch, then **Branch flow**:
   `Trunk-based (main only)` (preselected) or `Gitflow (main + develop)`.
   Pass `--flow trunk|gitflow` to skip this prompt.
6. **Features** — LICENSE, standard labels.
7. **Review & confirm** — verify all settings before creation.

## License choices

The **License:** prompt offers, in order, `MIT OR Apache-2.0`, `MIT`,
`Apache-2.0`, `GPL-3.0`, and `None`. The preselected option depends on
the template: `rust` preselects `MIT OR Apache-2.0`, every other
template (and `none`) preselects `Apache-2.0`.

The dual choice writes two files instead of `LICENSE`: `LICENSE-MIT`
(the `mit` template text) and `LICENSE-APACHE` (the `apache-2.0`
template text), each with the year and owner filled in. Every other
choice writes a single `LICENSE` file as before.

## What happens after confirm

Ghscaff then performs the full setup automatically:

- Creates the repository.
- Subscribes you to the repository (`✓ Watching <owner>/<repo>`, or
  `✓ Already watching` when already subscribed) right after it exists —
  GitHub does not subscribe you to a repository created inside an
  organisation, so issues and pull requests there would otherwise go
  unseen. A failure prints `⚠ Watch skipped (<status>)` and setup
  continues. Pass `--no-watch` to skip this; `--dry-run` lists the step
  without calling.
- Commits all boilerplate files in a **single atomic commit**
  (`chore: init repository`) — no noisy per-file commits.
- Applies [branch protection](templates-and-conventions.md#branch-protection)
  to `main` (and `develop` under gitflow only), with required status checks
  automatically derived from the CI workflow. Under trunk-based flow no
  `develop` branch is created or protected.
- Requires verified signed commits on `main` (and `develop` under gitflow
  only) right after branch protection succeeds — never on feature
  branches, because headless loop committers may have no usable signing
  key, while GitHub already signs squash merges. A `403` prints
  `⚠ Signed commits requirement skipped (403 Forbidden)` and setup
  continues. Pass `--no-signed-commits` to skip this.
- Creates the `production` environment when the boilerplate deploys from
  it (a workflow file sets `environment: production`), with you as the
  required reviewer and a `main`-only branch policy
  (`✓ production environment protected (reviewer <login>, main only)`).
  A `403` or `422` prints `⚠ production environment skipped (<status>)`
  and setup continues; `--dry-run` calls nothing.
- Enables the [security features](apply-mode.md#security) — vulnerability
  alerts, automated security fixes, secret scanning (+ push protection on
  public repositories) and CodeQL default setup (when the repository has
  a supported language). Each is enabled only when it is off; when a
  feature answers `403` or `422` while it is read or enabled, setup
  prints `⚠ <feature> skipped (<status>: <reason>)` and continues with
  the next feature and the next step.
- Adds the selected teams with their assigned permissions.
- Enforces the [standard label set](templates-and-conventions.md#standard-labels)
  — creates missing, updates changed, removes non-standard.
- Configures required GitHub Actions
  [secrets](templates-and-conventions.md#secrets) from the vault,
  environment, or an interactive prompt — stored in the `production`
  environment (`✓ Secret <NAME> configured in production`) when the
  boilerplate deploys from it, on the repo otherwise.
- Offers to enable the GitHub Sponsor button.

## Non-interactive mode (agents)

Pass `--yes` (or `-y`) to answer every question with flags instead of
prompts — the same code path runs with or without a terminal. `--name`
and `--visibility` are required; each must be present or the command
fails before any API call:

```bash
ghscaff new --yes --name demo --visibility private --template none --flow trunk
```

All flags are listed under [`new` flags](cli-reference.md#new-flags).
Under `--yes` the final confirmation, the Sponsor-button offer and the
clone offer are skipped, and a template secret that has no vault value
is skipped with a `⚠ <NAME> not set (no vault value; --yes does not
prompt)` warning instead of prompting. `--dry-run --yes` prints the
plan without writing anything.

Every one of these operations is idempotent — if something already
matches, it is skipped, which is what makes
[Apply Mode](apply-mode.md) safe.
