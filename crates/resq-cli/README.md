<!--
  Copyright 2026 ResQ Systems, Inc.

  Licensed under the Apache License, Version 2.0 (the "License");
  you may not use this file except in compliance with the License.
  You may obtain a copy of the License at

      http://www.apache.org/licenses/LICENSE-2.0

  Unless required by applicable law or agreed to in writing, software
  distributed under the License is distributed on an "AS IS" BASIS,
  WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
  See the License for the specific language governing permissions and
  limitations under the License.
-->

# resq-cli

[![Crates.io](https://img.shields.io/crates/v/resq-cli.svg)](https://crates.io/crates/resq-cli)
[![License](https://img.shields.io/crates/l/resq-cli.svg)](LICENSE)

Developer command-line tool from ResQ Systems. Provides commands for license headers, secret scanning, dependency audits, code formatting, git hooks, commit messages and monorepo versioning, and launches terminal tools for performance monitoring, workspace cleanup and binary analysis.

## Overview

`resq` wraps standalone TUI applications (perf, clean, asm) and provides built-in commands for CI workflows, pre-commit hooks, and repository maintenance.

```mermaid
graph TD
    resq["resq (CLI)"]

    resq --> scan["scan"]
    scan --> copyright["scan copyright"]
    scan --> audit["scan audit"]
    scan --> secrets["scan secrets"]

    resq --> format["format"]
    resq --> pre_commit["pre-commit"]
    resq --> commit["commit"]

    resq --> hooks["hooks"]
    hooks --> hooks_install["hooks install"]
    hooks --> hooks_scaffold["hooks scaffold-local"]
    hooks --> hooks_doctor["hooks doctor"]
    hooks --> hooks_update["hooks update"]
    hooks --> hooks_status["hooks status"]

    resq --> dev["dev"]
    dev --> kill_ports["dev kill-ports"]
    dev --> sync_env["dev sync-env"]
    dev --> upgrade["dev upgrade"]
    dev --> install_hooks["dev install-hooks"]

    resq --> version["version"]
    version --> version_add["version add"]
    version --> version_apply["version apply"]
    version --> version_check["version check"]

    resq --> docs["docs"]

    resq --> completions["completions"]

    resq --> tui["tui"]
    tui --> explore["tui explore (resq-perf)"]
    tui --> clean["tui clean (resq-clean)"]
    tui --> asm["tui asm (resq-bin)"]

    style resq fill:#2563eb,color:#fff
    style scan fill:#7c3aed,color:#fff
    style hooks fill:#7c3aed,color:#fff
    style tui fill:#7c3aed,color:#fff
    style dev fill:#7c3aed,color:#fff
    style version fill:#7c3aed,color:#fff
    style explore fill:#059669,color:#fff
    style clean fill:#059669,color:#fff
    style asm fill:#059669,color:#fff
```

**Legend:** Blue = entry point, Purple = commands with subcommands, Green = TUI launchers.

## Installation

```bash
# Build from the workspace root
cargo build --release -p resq-cli

# Install globally
cargo install --path crates/resq-cli

# Or use the cargo alias (defined in .cargo/config.toml)
cargo resq help
```

`cargo build` puts the binary at `target/release/resq`. `cargo install` puts `resq` in Cargo's `bin` directory, usually `~/.cargo/bin`.

### Cargo Aliases

The following workspace aliases are defined in `.cargo/config.toml`:

| Alias             | Maps to              |
| ----------------- | -------------------- |
| `cargo resq`      | `resq`               |
| `cargo perf`      | `resq-perf` binary   |
| `cargo cleanup`   | `resq-clean` binary  |
| `cargo bin`       | `resq-bin` binary    |
| `cargo check-all` | workspace check      |
| `cargo t`         | workspace test       |
| `cargo c`         | workspace clippy      |
| `cargo flame`     | `resq-flame` binary  |

---

## Commands

> **Changed command names:** `copyright`, `audit` and `secrets` are now under `resq scan`, and `explore`, `clean` and `asm` are under `resq tui`. The short forms, such as `resq audit`, still work in this release but print a warning, and a later release will remove them.

### `scan copyright` -- License Header Management

Adds or checks copyright/license headers across all source files in the repository. Supports multiple comment styles (C-style block, XML/HTML, hash-line, double-dash, Elisp, AsciiDoc). Shebangs (`#!/...`) are always preserved at line 0.

Rewriting a header replaces only the header itself: other comments around it are kept. A header is reported and left as it is when it carries another licence (see `--relicense`), names more than one copyright holder, or cannot be told apart from the text around it.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `-l, --license <LICENSE>` | `String` | `apache-2.0` | License type: `apache-2.0`, `mit`, `gpl-3.0`, `bsd-3-clause` |
| `-a, --author <AUTHOR>` | `String` | `ResQ Systems, Inc.` | Copyright holder name |
| `-y, --year <YEAR>` | `String` | current year | Copyright year |
| `--force` | `bool` | `false` | Overwrite existing headers |
| `--dry-run` | `bool` | `false` | Preview changes without writing files |
| `--check` | `bool` | `false` | CI mode -- exits non-zero if any headers are missing |
| `--relicense` | `bool` | `false` | Replace a header that carries a different license from `--license`; `--force` does not do this |
| `-v` | `bool` | `false` | Print detailed processing info (short form only; `--verbose` sets the log level) |
| `--glob <PATTERN>...` | `Vec<String>` | none | Glob patterns to match files (e.g. `src/**/*.rs`) |
| `--ext <EXT,...>` | `Vec<String>` | none | Comma-separated file extensions to include (e.g. `rs,js,py`) |
| `-e, --exclude <PATTERN>...` | `Vec<String>` | none | Patterns to exclude from processing |

#### Examples

```bash
# Check all tracked files (CI -- exits 1 if any missing)
resq scan copyright --check

# Preview what would be added without writing
resq scan copyright --dry-run

# Add headers to all files missing them
resq scan copyright

# Overwrite existing headers with a different author and year
resq scan copyright --force --author "Acme Corp" --year 2026

# Change the license of files that already have a header
resq scan copyright --license mit --relicense --author "Acme Corp"

# Process only Rust and TypeScript files
resq scan copyright --ext rs,ts

# Process files matching a glob pattern
resq scan copyright --glob "crates/**/*.rs"
```

---

### `scan audit` -- Security & Quality Audit

Three-pass security and quality sweep covering all language ecosystems. Runs Google OSV Scanner (cross-ecosystem), npm audit-ci, and React Doctor.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--root <DIR>` | `PathBuf` | `.` | Root directory to start search from |
| `--level <SEVERITY>` | `String` | `critical` | Minimum npm vulnerability severity to fail on (`critical`, `high`, `moderate`, `low`) |
| `--report-type <TYPE>` | `String` | `important` | audit-ci report verbosity (`important`, `full`, `summary`) |
| `--skip-prepare` | `bool` | `false` | Skip the yarn.lock generation step required by audit-ci |
| `--skip-npm` | `bool` | `false` | Skip the npm audit-ci pass |
| `--skip-osv` | `bool` | `false` | Skip the Google OSV Scanner pass |
| `--osv-format <FORMAT>` | `String` | `table` | OSV Scanner output format (`table`, `json`, `sarif`, `gh-annotations`) |
| `--skip-react` | `bool` | `false` | Skip the react-doctor pass |
| `--react-target <DIR>` | `PathBuf` | _(required unless `--skip-react`)_ | Path to the React/Next.js project for react-doctor |
| `--react-diff <BRANCH>` | `String` | none | Only scan React files changed vs this base branch |
| `--react-min-score <N>` | `u8` | `75` | Minimum react-doctor health score to pass (0-100) |

#### Examples

```bash
# Full audit (all three passes)
resq scan audit

# Run only the OSV Scanner pass
resq scan audit --skip-npm --skip-react

# Strict npm audit (fail on moderate)
resq scan audit --skip-osv --skip-react --level moderate

# OSV Scanner with JSON output
resq scan audit --skip-npm --skip-react --osv-format json

# React Doctor with custom threshold and diff mode
resq scan audit --skip-osv --skip-npm --react-min-score 90 --react-diff main
```

---

### `scan secrets` -- Secret Scanner

Scans source files for hardcoded credentials, API keys, private keys, tokens, and high-entropy strings. Uses pattern matching with entropy analysis (Shannon entropy with charset-specific thresholds for hex, base64, and alphanumeric strings) and Aho-Corasick multi-pattern matching for performance.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--root <DIR>` | `PathBuf` | `.` | Root directory to scan |
| `--git-only` | `bool` | `true` | Only scan git-tracked files |
| `-v` | `bool` | `false` | Show progress and a redacted excerpt of each finding |
| `--allowlist <FILE>` | `PathBuf` | none | Path to allowlist file, one entry per line: `pattern` or `path::pattern` |
| `--staged` | `bool` | `false` | Scan only staged git changes (for pre-commit hook) |
| `--history` | `bool` | `false` | Also scan git history (every commit on every branch and tag, and every stash); a finding fails the scan |
| `--since <REV>` | `String` | none | Limit the history scan. A commit or tag (e.g. `"v1.0.0"`) covers the commits after it up to `HEAD`; a date (e.g. `"30 days ago"`) covers every branch, tag and stash |

#### Examples

```bash
# Scan all git-tracked files (default)
resq scan secrets

# Only scan staged changes (pre-commit hook)
resq scan secrets --staged

# Scan with history and allowlist
resq scan secrets --history --since "v1.0.0" --allowlist .secrets-allowlist

# Show a redacted excerpt of each finding
resq scan secrets -v
```

---

### `format` -- Source Formatter

Runs the formatter for each language it detects in the project: `cargo fmt` for Rust, Biome for TypeScript and JavaScript, `ruff format` for Python, and `clang-format` for C++ sources and C/C++ headers (`.cpp`, `.cc`, `.h` and `.hpp`, but not `.c`). It skips a language that it does not detect or whose formatter is not installed. If Biome is not installed but Bun is, it runs `bunx --bun biome`, which may download a package. C# support uses `dotnet format` and runs only when the solution is at one fixed path, so most projects skip it.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--language <LANGUAGE>` | `String` | every detected language | `rust`, `ts`, `python`, `cpp`, `csharp` or `all` |
| `--check` | `bool` | `false` | Report issues without rewriting files; exits non-zero if any are found |

#### Examples

```bash
# Format everything
resq format

# Check Rust files only (CI)
resq format --check --language rust
```

---

### `dev` -- Development Utilities

Unified entry point for repository-level development tasks.

#### Subcommands

##### `dev kill-ports` -- Kill Processes on Ports

Finds and terminates processes listening on specified TCP ports.

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `<TARGETS>...` | `Vec<String>` | *required* | Ports or ranges (e.g. `8000` or `8000..8010`) |
| `-f, --force` | `bool` | `false` | Use SIGKILL instead of SIGTERM |
| `-y, --yes` | `bool` | `false` | Skip confirmation prompt |

```bash
# Kill process on port 3000
resq dev kill-ports 3000

# Kill range of ports without confirmation
resq dev kill-ports 8000..8010 --yes

# Force kill
resq dev kill-ports 3000 --force
```

##### `dev sync-env` -- Sync Environment Variables to turbo.json

Scans `.env.example` files across the monorepo and synchronizes discovered environment variable names into `turbo.json` task configurations.

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `-t, --tasks <LIST>` | `String` | `build,dev,start,test` | Comma-separated tasks to update in turbo.json |
| `-d, --dry-run` | `bool` | `false` | Preview changes without writing |
| `--max-depth <N>` | `usize` | `10` | Maximum directory depth to search |

```bash
# Sync all environment variables
resq dev sync-env

# Preview changes
resq dev sync-env --dry-run

# Sync only for build and dev tasks
resq dev sync-env --tasks build,dev
```

##### `dev upgrade` -- Upgrade Dependencies

Upgrades dependencies across all language silos in the monorepo (Python/uv, Rust/cargo, JS/bun, C++/Conan, C#/dotnet, Nix).

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `<SILO>` | `String` | `all` | Silo to upgrade: `python`, `rust`, `js`, `cpp`, `csharp`, `nix`, or `all` |

```bash
# Upgrade all ecosystems
resq dev upgrade

# Upgrade only Rust dependencies
resq dev upgrade rust

# Upgrade only JavaScript dependencies
resq dev upgrade js
```

##### `dev install-hooks` -- Install Git Hooks

Configures `git core.hooksPath` to point at the `.git-hooks` directory and makes all hook scripts executable.

```bash
resq dev install-hooks
```

---

### `pre-commit` -- Unified Pre-Commit Hook

Runs a suite of checks suitable for a git pre-commit hook: copyright headers, secret scanning, formatting, audits, and versioning prompts. Includes an interactive TUI progress display.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--root <DIR>` | `PathBuf` | `.` | Project root (defaults to auto-detected) |
| `--skip-audit` | `bool` | `false` | Skip security audit (osv-scanner + npm audit-ci) |
| `--skip-format` | `bool` | `false` | Skip formatting step |
| `--skip-versioning` | `bool` | `false` | Skip changeset/versioning prompt |
| `--max-file-size <BYTES>` | `u64` | `10485760` (10 MiB) | Maximum file size in bytes |
| `--no-tui` | `bool` | `false` | Disable TUI (plain output for CI or piped stderr) |

#### Examples

```bash
# Run all pre-commit checks
resq pre-commit

# Skip audit and formatting (fast mode)
resq pre-commit --skip-audit --skip-format

# CI-friendly plain output
resq pre-commit --no-tui
```

---

### `hooks` -- Git Hook Maintenance

Installs the git hooks that ship with `resq` and keeps them up to date. The pre-commit hook runs `resq pre-commit`, which adds a ResQ Systems, Inc. Apache-2.0 header to the source files you commit. Do not install the hooks in a project that you license differently.

| Subcommand | Description |
| --- | --- |
| `install` | Write the hooks to `.git-hooks/` and set `core.hooksPath` |
| `scaffold-local` | Create a `.git-hooks/local-<hook>` file for steps of your own; options: `--kind`, `--hook`, `--force` |
| `doctor` | Report each hook's state; exits 1 if a hook is missing or has changed |
| `update` | Rewrite the installed hooks and keep your `local-*` files |
| `status` | Print a one-line summary for scripts |

```bash
resq hooks install
resq hooks doctor
```

---

### `commit` -- Commit Message Suggestions

Sends your staged diff and the subjects of your last 10 commits to an AI provider, suggests commit messages in the Conventional Commits format, and commits with the one you choose. Do not use it on changes that you may not share with that provider.

Set the key for your provider: `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` or `GEMINI_API_KEY`. To choose the provider, set `RESQ_AI_PROVIDER` to `anthropic`, `openai` or `gemini`. If it is not set, the command uses `provider` from the project's `.resq/ai.toml`, then from `~/.resq/ai.toml`, then Anthropic. Check for a `.resq/ai.toml` before you run this in a repository that you did not set up.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `-n, --count <N>` | `u8` | `3` | Number of messages to suggest |
| `-m, --max-diff <N>` | `usize` | `2000` | Largest diff to send, in estimated tokens; a longer diff is cut |
| `-s, --scope <SCOPE>` | `String` | none | Hint for the commit scope (e.g. `auth`, `ui`) |
| `--yes` | `bool` | `false` | Commit with the first suggestion without asking |
| `--dry-run` | `bool` | `false` | Print the suggestions without committing |
| `--provider <PROVIDER>` | `String` | configured provider | Provider for this run. It uses that provider's API key, and ignores a model that is configured for another provider |
| `--model <MODEL>` | `String` | configured model, or else the provider's default | Model for this run. To configure one, set `RESQ_AI_MODEL`, or `model` in the project's `.resq/ai.toml` or in `~/.resq/ai.toml`; the command uses the first one it finds, in that order. If that model is configured for another provider, the command uses the provider's default instead |
| `--timeout <SECONDS>` | `u64` | `30` | Request timeout |
| `-v` | `bool` | `false` | Show the system prompt, the estimated size of the message that holds your diff, and the raw response. It does not print the diff |

#### Examples

```bash
# Suggest messages without committing
resq commit --dry-run

# Suggest five messages for the "ui" scope
resq commit --count 5 --scope ui
```

---

### `version` -- Monorepo Versioning

Manages package versions and changesets across the monorepo using a changeset-based workflow. Supports Cargo.toml, package.json, pyproject.toml, and Directory.Build.props manifests.

#### Subcommands

##### `version add` -- Create a Changeset

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `-b, --bump <TYPE>` | `String` | `patch` | Type of change: `patch`, `minor`, `major` |
| `-m, --message <MSG>` | `String` | *required* | Summary of what changed |

```bash
resq version add --bump minor --message "Add new health check endpoint"
```

##### `version apply` -- Apply Version Bumps

Consumes all pending changesets, determines the highest bump level, updates all manifests, and appends to CHANGELOG.md.

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--dry-run` | `bool` | `false` | Preview what would change without modifying files |

```bash
# Apply version bumps
resq version apply

# Preview only
resq version apply --dry-run
```

##### `version check` -- Verify Version Sync

Checks that all manifest files contain the same version string.

```bash
resq version check
```

---

### `docs` -- API Spec Export

Runs the commands you list to export API specs, such as OpenAPI files, and can upload the results to a GitHub repository. It works with any language or framework, because each spec names its own command.

#### Configuration

Add `.resq/docs.toml` to the project root, which is the top folder of the git repository:

```toml
publish_to = "your-org/your-docs"

[[spec]]
name = "orders"
dir = "services/orders"
command = ["npm", "run", "export-openapi", "--", "{output}"]
output = "build/orders.json"
publish_path = "specs/orders.json"
```

| Key | Required | Description |
| --- | --- | --- |
| `publish_to` | with `--publish` | GitHub repository that receives the specs, as `owner/name` |
| `name` | yes | Name shown in the output |
| `dir` | no | Folder the command runs in (default: project root) |
| `command` | yes | Program and arguments, run without a shell; `{output}` becomes the absolute path of `output` |
| `output` | yes | File the command writes; it must be written on every run |
| `publish_path` | no | Path of the file in `publish_to`; without it the spec is only exported |

`dir` and `output` are relative to the project root. The commands run as you, so check this file before you run `resq docs` in a project you don't trust.

#### Arguments

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `-c, --config <FILE>` | `PathBuf` | `.resq/docs.toml` | Config file that lists the specs |
| `-e, --export-only` | `bool` | `false` | Only export the specs, even when `--publish` is given |
| `-p, --publish` | `bool` | `false` | Upload the exported specs to `publish_to` |
| `--dry-run` | `bool` | `false` | Show what would be run and uploaded, without doing it |

`--publish` needs the [GitHub CLI](https://cli.github.com) (`gh`), signed in with write access. Each file becomes one commit on the repository's default branch. Nothing is uploaded if an export fails.

#### Examples

```bash
# Export the specs
resq docs

# Export them, then upload them
resq docs --publish

# Preview both steps
resq docs --publish --dry-run
```

---

### `completions` -- Shell Completions

Prints a completion script for `bash`, `zsh`, `fish`, `elvish` or `powershell`.

```bash
resq completions bash > ~/.local/share/bash-completion/completions/resq
```

---

### `tui` -- TUI Launchers

These commands launch standalone TUI applications from the ResQ workspace. Each delegates to a separate binary via `cargo run -p <tool>`.

#### `tui explore` -- Performance Monitor (resq-perf)

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `<URL>` | `String` | `http://localhost:3000/admin/status` | Service URL to monitor |
| `--refresh-ms <MS>` | `u64` | `500` | Refresh rate in milliseconds |

```bash
resq tui explore
resq tui explore http://localhost:8080/status --refresh-ms 1000
```

#### `tui clean` -- Workspace Cleaner (resq-clean)

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--dry-run` | `bool` | `false` | Preview what would be deleted without removing anything |

```bash
resq tui clean
resq tui clean --dry-run
```

#### `tui asm` -- Binary Analyzer (resq-bin)

| Flag / Option | Type | Default | Description |
| --- | --- | --- | --- |
| `--file <PATH>` | `String` | none | Analyze a single binary (conflicts with `--dir`) |
| `--dir <PATH>` | `String` | none | Analyze binaries under a directory (conflicts with `--file`) |
| `--recursive` | `bool` | `false` | Recursively traverse directory in batch mode |
| `--ext <SUFFIX>` | `String` | none | Suffix filter in batch mode (e.g. `.so`, `.o`) |
| `--config <PATH>` | `String` | none | Path to resq-bin config TOML |
| `--no-cache` | `bool` | `false` | Disable cache reads/writes |
| `--rebuild-cache` | `bool` | `false` | Force cache rebuild |
| `--no-disasm` | `bool` | `false` | Only collect metadata, skip disassembly |
| `--max-functions <N>` | `usize` | none | Maximum functions to disassemble per binary |
| `--tui` | `bool` | `false` | Force interactive TUI mode |
| `--plain` | `bool` | `false` | Use non-interactive plain output |
| `--json` | `bool` | `false` | Emit JSON report output |

```bash
resq tui asm --file target/release/resq
resq tui asm --dir target/release/ --recursive --ext .so
resq tui asm --file mylib.o --plain --no-cache
resq tui asm --dir . --recursive --json --max-functions 100
```

---

## Environment Variables

| Variable | Used By | Description |
| --- | --- | --- |
| `RUST_LOG` | all commands | Controls `tracing-subscriber` log level (e.g. `debug`, `info`, `warn`) |
| `GH_TOKEN` / `GITHUB_TOKEN` | `docs --publish` | GitHub API authentication for publishing specs |
| `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY` | `commit` | API key for the provider in use |
| `RESQ_AI_PROVIDER` / `RESQ_AI_MODEL` | `commit` | Provider and model to use |
| `RESQ_AI_BASE_URL` | `commit` | HTTPS address to use instead of the provider's own. Set `RESQ_AI_PROVIDER` with it: the command stops if the address is set for one provider and the run uses another |

The `pre-commit` and `scan audit` commands shell out to external tools (`osv-scanner`, `bun`, `npx`, `audit-ci`, `react-doctor`) which may read their own environment variables.

## Configuration

- **Project root detection**: The CLI walks up the directory tree looking for `resQ.sln`, `package.json`, `Cargo.toml`, `pyproject.toml`, or `.git` to locate the project root.
- **Gitignore integration**: The `scan secrets` and `scan copyright` commands parse `.gitignore` for directory exclusion. When `.gitignore` is missing, a built-in fallback list is used (`node_modules`, `.git`, `dist`, `build`, `.next`, `target`, `__pycache__`, `.venv`, `venv`, `vendor`, `.turbo`, `coverage`).
- **OSV Scanner config**: If `osv-scanner.toml` exists at the project root, it is passed automatically to the `scan audit` command.
- **Secrets allowlist**: Put one entry per line in `.secretsignore` at the repository root, or pass another file via `--allowlist`. `path::pattern` excuses lines containing `pattern` in files whose path contains `path`, which must hold a `/` or `.` or be a whole file name. A bare `pattern` excuses any line or file path containing it, in `--history` too. The allowlist file itself is not scanned, so never put a real credential in it.
- **Changesets**: Version changesets are stored as markdown files in `.changesets/` at the repository root.

## Exit Codes

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `1` | Command failed (e.g. audit found vulnerabilities, copyright headers missing in `--check` mode, secrets detected, versions out of sync) |
| `2` | CLI argument parsing error |

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](../../LICENSE) for the full text.
