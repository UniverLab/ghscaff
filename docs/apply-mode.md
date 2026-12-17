---
title: Apply Mode
description: Idempotently bring an existing repository up to your conventions.
order: 6
---

# Apply Mode

Apply mode configures an **existing** repository without recreating it:

```bash
ghscaff apply owner/repo

# Auto-detects owner/repo from the git remote if omitted
cd my-existing-project
ghscaff apply
```

## What gets applied

- ✅ Atomic single commit with all boilerplate files (no individual file
  commits).
- ✅ Labels enforced — creates missing, updates changed, **removes
  non-standard**.
- ✅ Branch protection on `main` — and on `develop` under gitflow —
  with required status checks automatically derived from the CI workflow
  (both branches carry the same checks). Each protection line names its
  branch. A refused protection prints a warning and the run continues,
  with no signed-commit requirement on the refused branch.
- ✅ Signed commits required on `main` (and on `develop` under gitflow;
  verified signatures), applied only after branch protection succeeds —
  never on feature branches, since headless loop committers may have no
  usable signing key while GitHub already signs squash merges. A `403`
  prints `⚠ Signed commits requirement skipped (403 Forbidden)` and the
  run continues. Pass `--no-signed-commits` to skip this.
- ✅ Topics — merged with existing ones.
- ✅ GitHub Actions secrets — from vault, env, or interactive prompt.
  Only asked for when a workflow file uses `secrets.<NAME>`; marker files
  alone (such as `pyproject.toml`) never trigger a prompt. When a
  workflow file sets `environment: production`, secrets are stored in
  the `production` environment instead of on the repo
  (`✓ Secret <NAME> configured in production`).
- ✅ Production environment — when a workflow file sets
  `environment: production` (or `environment: { name: production }`),
  apply creates the `production` environment with you as the required
  reviewer and a `main`-only branch policy
  (`✓ production environment protected (reviewer <login>, main only)`).
  A `403` or `422` prints `⚠ production environment skipped (<status>)`
  and the run continues. With `--dry-run` nothing is called.
- ✅ Team access — optionally select teams and assign permissions interactively.
- ✅ CI/CD workflows — included in the boilerplate.
- ✅ `develop` branch — created if absent and protected like `main`
  (same required checks plus signed commits), **gitflow only**. Under
  trunk-based flow (the default) no `develop` branch is created, and an
  existing one is left untouched: never created, deleted or protected.
- ✅ Security — vulnerability alerts, automated security fixes, secret
  scanning (+ push protection) and CodeQL default setup, each enabled
  only when it is off (see [Security](#security)).
- ✅ Watch — subscribes you to the repository as the last step
  (`✓ Watching <owner>/<repo>`, or `✓ Already watching` when already
  subscribed; an ignored subscription counts as not watched and is
  replaced). A failure prints `⚠ Watch skipped (<status>)` and never
  fails the run. Pass `--no-watch` to skip this; with `--dry-run` the
  preview lists the step and nothing is subscribed.

## Security

After branch protection, apply enables five security features — each
only when it is currently off:

- **Vulnerability alerts** and **automated security fixes** — always apply.
- **Secret scanning** and **push protection** — only on public
  repositories (skipped with `ℹ <feature> skipped (private repository)`).
- **Code scanning (CodeQL default setup)** — only when the repository has
  at least one supported language (`C`, `C++`, `C#`, `Go`, `Java`,
  `Kotlin`, `JavaScript`, `TypeScript`, `Python`, `Ruby`, `Swift`, `Rust`;
  otherwise skipped with `ℹ code scanning skipped (no supported language)`).

A refusal never stops the run: when a feature answers `403` or `422`
while it is read or enabled, the run prints one warning with its name
and the reason GitHub gave — `⚠ <feature> skipped (<status>:
<reason>)` — and goes on with the next feature and the next step, so
features the repository accepts are still enabled. Anything else (no
network, an invalid token) still stops the run. With `--dry-run`
nothing is enabled; the preview lists the features that would be
enabled instead.

## Branch flow

```bash
ghscaff apply owner/repo --flow gitflow
```

Without `--flow`, the preview asks **Branch flow:**
(`Trunk-based (main only)`, preselected, or `Gitflow (main + develop)`)
before the confirmation. The preview reports
`develop branch: not used (trunk-based)` under trunk-based flow.

Safe to run multiple times: every operation is idempotent.

To verify that your required status checks can be satisfied, run:
```bash
ghscaff doctor owner/repo
```

`doctor` also prints a **Repository hygiene** section listing every
applicable security feature that is off
(`⚠ <feature> is off (ghscaff apply enables it)`), plus one line per
feature it could not check (`⚠ could not check <feature> (<status>:
<reason>)`), plus two
signed-commit checks: `⚠ signed commits are not required on <branch>
(ghscaff apply enables it)` when the default branch has no signature
requirement, and an account check — `⚠ no SSH signing key is
registered on your GitHub account, so signed-commit rules will reject
your commits; register one with gitkit sign setup` when no key is
registered, or `⚠ cannot list your signing keys (token lacks the
admin:ssh_signing_key scope)` when the token cannot list them — plus a
watch check: `⚠ you are not watching <owner>/<repo> (ghscaff apply
subscribes you)` when you do not watch the repository, or `⚠ cannot
read the watch state (<status>)` when the watch state is unreadable —
plus production checks when a workflow file sets
`environment: production`: `⚠ production environment is missing
(ghscaff apply creates it)`, `⚠ production environment has no required
reviewer`, `⚠ production environment accepts branches other than main`,
and one `⚠ deploy secret <NAME> is repository-level; move it into the
production environment` per deploy secret stored on the repo instead of
in the environment.
It prints `✓ No hygiene issues found.` only when every check ran and
passed. Hygiene findings never change the exit code: `doctor` still
exits non-zero only when a required status check can never be
satisfied.

## Previewing

```bash
ghscaff apply owner/repo --dry-run
```

Shows every change that would be made without any API calls.

## Non-interactive mode (agents)

```bash
ghscaff apply owner/repo --yes --team backend:push --flow trunk
```

Under `--yes` the final confirmation is skipped and every step applies;
teams come from `--team` only (repeatable, `pull`/`triage`/`push`/`admin`)
— without it no team is added and nothing prompts. `--flow` defaults to
`trunk` when omitted. Secrets come from the vault only: a missing value
prints `⚠ <NAME> not set (no vault value; --yes does not prompt)` and is
skipped. `--dry-run --yes` prints the plan without writing anything.

> **Note:** label enforcement removes labels that are not in the
> [standard set](templates-and-conventions.md#standard-labels). If the
> target repo uses custom labels you want to keep, review the dry-run
> output first.
