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
- ✅ Branch protection on `main`, with required status checks automatically derived from the CI workflow.
- ✅ Topics — merged with existing ones.
- ✅ GitHub Actions secrets — from vault, env, or interactive prompt.
  Only asked for when a workflow file uses `secrets.<NAME>`; marker files
  alone (such as `pyproject.toml`) never trigger a prompt.
- ✅ Team access — optionally select teams and assign permissions interactively.
- ✅ CI/CD workflows — included in the boilerplate.
- ✅ `develop` branch — created if absent, **gitflow only**. Under
  trunk-based flow (the default) no `develop` branch is created, and an
  existing one is left untouched.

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
