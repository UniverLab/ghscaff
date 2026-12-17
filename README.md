<p align="center">
  <img src="https://raw.githubusercontent.com/UniverLab/.github/main/assets/banner-ghscaff.svg" alt="ghScaff"/>
</p>

<p align="center">
  <a href="https://github.com/UniverLab/ghscaff/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/UniverLab/ghscaff/ci.yml?branch=main&style=for-the-badge&label=CI" alt="CI"/></a>
  <a href="https://crates.io/crates/ghscaff"><img src="https://img.shields.io/crates/v/ghscaff?style=for-the-badge&logo=rust&logoColor=white" alt="Crates.io"/></a>
  <img src="https://img.shields.io/badge/Status-Active-27AE60?style=for-the-badge" alt="Status"/>
  <a href="#license"><img src="https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-2E8B57?style=for-the-badge" alt="License"/></a>
</p>

Interactive CLI wizard for creating and configuring GitHub repositories. One binary, zero runtime dependencies.

[📖 Project website](https://univerlab.org/ghscaff)

---

![Demo](demo/dist/demo.gif)

---

## Features

- **🪄 Interactive wizard** — Create GitHub repos with a conversational guided flow
- **⚡ Zero dependencies** — Single binary, no runtime requirements
- **🔒 Encrypted vault** — Tokens stored locally with XSalsa20-Poly1305, never in env vars or plain text
- **🔄 Idempotent apply mode** — Configure existing repos without recreation
- **👥 Team access control** — Assign repositories to organization teams with custom permissions (read, triage, write, admin)
- **🏷️ Enforced labels** — 7 standard labels synced on every run (non-standard labels are removed)
- **🛡️ Branch protection** — Enforce reviews, status checks (auto-derived from CI workflows), and workflow validation
- **💰 Sponsor button** — Enable GitHub Sponsors on new or existing repositories
- **🏥 Doctor** — Validate that required status checks can be satisfied
- **🚀 Language templates** — Rust, Python module and Python FastAPI
- **📝 Boilerplate files** — README, Cargo.toml, CI/CD workflows, LICENSE
- **🔑 Template secrets** — Automatically configures required GitHub Actions secrets per template
- **⬆️ Explicit updates** — `ghscaff update` replaces the running binary, but only after asking (default: no). Binaries installed with `cargo install` are never touched — use `cargo install --force ghscaff` instead.

---

## Installation

### Quick install (recommended)

**Linux / macOS:**

```bash
curl -fsSL https://raw.githubusercontent.com/UniverLab/ghscaff/main/scripts/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/UniverLab/ghscaff/main/scripts/install.ps1 | iex
```

This downloads and installs `ghscaff`. No Rust toolchain required.

You can customize the install:

```bash
# Pin a specific version
VERSION=0.1.0 curl -fsSL https://raw.githubusercontent.com/UniverLab/ghscaff/main/scripts/install.sh | sh

# Install to a custom directory
INSTALL_DIR=/usr/local/bin curl -fsSL https://raw.githubusercontent.com/UniverLab/ghscaff/main/scripts/install.sh | sh
```

### Via cargo

```bash
cargo install ghscaff
```

Available on [crates.io](https://crates.io/crates/ghscaff).

### From source

```bash
git clone https://github.com/UniverLab/ghscaff.git
cd ghscaff
cargo build --release
# Binary at target/release/ghscaff
```

### GitHub Releases

Check the [Releases](https://github.com/UniverLab/ghscaff/releases) page for precompiled binaries (Linux x86_64, macOS x86_64/ARM64, Windows x86_64).

### Updates

Updating is always explicit — ghscaff never installs anything on its own:

```bash
ghscaff update            # asks "Update to 0.7.0? [y/N]" — default is NO
ghscaff update --yes      # skip the prompt
ghscaff update --check    # report only: exit 0 = up to date, 1 = update available, 2 = the check could not be completed
ghscaff update --dry-run  # same as --check: report only, never downloads or installs
```

On "yes", ghscaff downloads the release asset for your platform, verifies it
against the release's `SHA256SUMS.txt` (verification is skipped only when the
release ships no checksum file) and atomically replaces the running binary.
On success it prints `✓ updated to <version>` — no restart needed, the running
binary is replaced in place and the next invocation already runs the new one.
Your `~/.ghscaff` state — encrypted vault and boilerplate cache — is never
touched: it is not the binary.

Exit codes: `ghscaff update` (with or without `--check`) exits **2** when the
release check cannot be completed — no network, DNS or TLS failure, HTTP ≥ 400,
or an unparsable release-list response — and prints the cause on stderr; other
failures (download, checksum, permissions) are ordinary errors (exit 1).
`--check` exits 1 when an update is available, 0 when the binary is current.
`--dry-run` behaves like `--check`: it reports and never downloads or installs.

If you installed ghscaff with `cargo install`, `ghscaff update` refuses to
touch the binary and instead prints:
`installed with cargo — run: cargo install --force ghscaff`

On startup ghscaff only *notices* new releases and prints a one-line hint to
run `ghscaff update` — it never prompts and never installs. To silence the
notice:
```bash
GHSCAFF_NO_UPDATE_CHECK=1 ghscaff
```

### Uninstall

```bash
ghscaff uninstall              # lists ~/.ghscaff + the running binary, asks [y/N] (default NO)
ghscaff uninstall --yes        # skip the prompt
ghscaff uninstall --dry-run    # only list the paths, delete nothing
```

If the binary was installed with cargo, `ghscaff uninstall` only removes
`~/.ghscaff` and prints `cargo uninstall ghscaff` instead of deleting the
binary. Your GitHub token still exists afterwards — revoke it at
`https://github.com/settings/tokens` if you no longer use it.

---

## Quick Start

```bash
# Interactive wizard — create a new repo
# (token is requested on first run and stored in the encrypted vault)
ghscaff

# Or directly with a subcommand
ghscaff new

# Configure an existing repo
ghscaff apply owner/repo

# Enable GitHub Sponsor button on an existing repo
ghscaff --sponsor owner/repo

# Validate status checks on a repo
ghscaff doctor owner/repo

# Preview changes without API calls
ghscaff --dry-run

# Reconfigure credentials
ghscaff config
```

## Documentation

Full documentation lives in [`docs/`](docs/): installation, quick start,
authentication and the encrypted vault, the wizard, apply mode, templates
& conventions, and the complete CLI reference.

---

## Authentication

ghscaff resolves the GitHub token in this order:

1. **`GITHUB_TOKEN` env var** — for CI/CD and backward compatibility
2. **Encrypted vault** (`~/.ghscaff/vault.enc`) — for secure local usage
3. **Interactive prompt** — on first run, asks for the token and saves it to the vault

### Encrypted Vault

Tokens are encrypted with **XSalsa20-Poly1305** and a key derived from:

| Factor | Purpose |
|--------|---------|
| Username | Only your OS user can decrypt |
| Hostname | Copying the vault to another machine won't work |
| Binary path | Other programs can't derive the same key |
| Passphrase (optional) | Extra protection if desired |

The vault file (`~/.ghscaff/vault.enc`) has `0600` permissions and the directory has `0700`. Writes are atomic (temp file + rename) to prevent corruption.

### Reconfiguring

```bash
ghscaff config
```

This wipes the vault (with confirmation) and starts fresh — new token, optional passphrase. Template secrets will be requested on the next run.

### Required token scopes

- `repo` — Repository access
- `workflow` — GitHub Actions access
- `read:org` — (Optional) Organization and team access

**Note on team access:** If your token lacks the `read:org` scope, the wizard will skip the team selection step with a warning, but the rest of the repository setup will continue normally.

---

## Wizard Flow

The wizard guides you through **7 interactive steps**:

1. **Repository basics** — Name, description, topics
2. **Visibility & ownership** — Public/Private, personal or org
3. **Team access** (org only) — Select teams and assign permissions (pull, triage, push, admin)
4. **Language / template** — Choose boilerplate (Rust, Python, etc.)
5. **Branches** — Default branch, then **Branch flow**: `Trunk-based (main only)` (preselected) or `Gitflow (main + develop)`. Pass `--flow trunk|gitflow` to skip the prompt
6. **Features** — LICENSE, standard labels
7. **Review & confirm** — Verify all settings before creation

Then **automatically**:
- Creates the repository
- Subscribes you to the repository (`--no-watch` skips this)
- Commits all boilerplate files in a single atomic commit (`chore: init repository`)
- Applies branch protection to main (and develop under gitflow only), with required status checks automatically derived from the CI workflow. Under trunk-based flow no `develop` branch is created or protected
- Requires verified signed commits on main (and develop under gitflow only) — never on feature branches, since headless loop committers may have no usable signing key while GitHub already signs squash merges. `doctor` warns when the branch or your account (no SSH signing key registered) is not ready for this
- Creates the `production` environment when a workflow deploys from it (`environment: production`), with you as required reviewer and a `main`-only policy
- Adds selected teams with their assigned permissions
- Enforces standard labels (creates missing, updates changed, removes non-standard)
- Configures required GitHub Actions secrets (from vault, env, or interactive prompt — stored in `production` when a workflow uses `environment: production`)
- Offers to enable the GitHub Sponsor button

---

## Apply Mode

Idempotently configure an existing repository:

```bash
ghscaff apply owner/repo

# Auto-detects from git remote if omitted
cd my-existing-project
ghscaff apply
```

Applies:
- ✅ Atomic single commit with all boilerplate files (no individual file commits)
- ✅ Labels enforced (creates missing, updates changed, **removes non-standard**)
- ✅ Branch protection on `main` (and `develop` under gitflow only)
- ✅ Signed commits required on `main` (and `develop` under gitflow only; `--no-signed-commits` skips this)
- ✅ Topics (merges with existing)
- ✅ GitHub Actions secrets (from vault, env, or interactive prompt — stored in `production` when a workflow uses `environment: production`)
- ✅ Production environment (created with you as required reviewer and a `main`-only policy, only when a workflow uses `environment: production`)
- ✅ CI/CD workflows (included in the boilerplate)
- ✅ `develop` branch (created if absent, gitflow only — trunk-based flow never creates it and leaves an existing one untouched; pass `--flow gitflow` to opt in)
- ✅ Watch — subscribes you to the repository (`--no-watch` skips this)

Safe to run multiple times — idempotent operations only.

---

## Dry-Run Mode

Preview changes without making any API calls:

```bash
ghscaff --dry-run

# Or with apply mode
ghscaff apply owner/repo --dry-run
```

---

## Boilerplate Templates

Each language template includes:
- **Dependency manifest** — Cargo.toml, package.json, etc.
- **Entry point** — src/main.rs boilerplate
- **README.md** — Template with placeholders for name and description
- **.gitignore** — Language-specific (fetched from GitHub API)
- **.github/workflows/ci.yml** — CI/CD workflow with basic checks
- **.github/workflows/release.yml** — Release workflow (published on Git tags; omitted when no license is chosen)
- **LICENSE** — Placeholder (user selects license type during wizard; the `MIT OR Apache-2.0` choice writes `LICENSE-MIT` + `LICENSE-APACHE` instead)

All files are merged into a single atomic `chore: init repository` commit.

The **License:** prompt offers `MIT OR Apache-2.0`, `MIT`, `Apache-2.0`,
`GPL-3.0`, and `None`. With the `rust` template the dual license is
preselected (and is the `--yes` default); every other template
preselects `Apache-2.0`.

Choosing **None** for the license scaffolds an unpublishable project: a Rust
crate gets `publish = false` instead of `license-file` in `Cargo.toml`, the CI
workflow runs with `publish-check: false`, `release.yml` is not created, and a
Python project gets no `license = …` line in `pyproject.toml`.

---

## Standard Label Set

7 labels are enforced on every repo. Non-standard labels are removed.

| Label | Color | Description |
|-------|-------|-------------|
| `bug` | `#d73a4a` | Something isn't working |
| `feature` | `#a2eeef` | New feature or request |
| `documentation` | `#0075ca` | Improvements to docs |
| `breaking-change` | `#e4e669` | Introduces breaking changes |
| `target:main` | `#1d76db` | Targets the main branch |
| `target:develop` | `#0e8a16` | Targets the develop branch |
| `help wanted` | `#008672` | Extra attention needed |

---

## Branch Protection

When enabled, applies to the default branch:
- ✅ Require 1 approval before merging
- ✅ Require status checks to pass — **automatically derived from the CI workflow** ghscaff commits
- ✅ Dismiss stale reviews
- ✅ Disallow force-push
- ✅ Require verified signed commits — on `main` (and `develop` under
  gitflow only); never on feature branches, since headless loop
  committers may have no usable signing key while GitHub already signs
  squash merges. `ghscaff doctor` warns when the branch has no signature
  requirement or your account has no SSH signing key registered.

### Status Check Derivation

Branch protection normally requires you to type the exact names of CI checks that must pass, and those names must match your workflow job names exactly. A typo creates a protection rule that silently guards nothing.

Ghscaff reads the CI workflow it just wrote and derives the required check names from it. If you later rename a job in the workflow, the protection rule automatically refers to the new name on your next `ghscaff apply`.

To verify that your required checks can actually be satisfied, run:
```bash
ghscaff doctor owner/repo
```

---

### Secrets Configuration

Templates can declare required secrets in `secrets.toml`. ghscaff resolves them in order:

1. **Encrypted vault** — previously saved secrets
2. **Environment variable** — e.g. `CARGO_REGISTRY_TOKEN`
3. **Interactive prompt** — with option to save to vault for future use

For the Rust template:
- **`CARGO_REGISTRY_TOKEN`** — Required for publishing to crates.io ([get one here](https://crates.io/me))

---

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Releases up to 0.7.2 were published under MIT only.

---

An experiment of [UniverLab](https://github.com/UniverLab) — an open computational laboratory.
Made with ❤️ by [JheisonMB](https://github.com/JheisonMB)
