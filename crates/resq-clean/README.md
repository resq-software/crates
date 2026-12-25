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

# resq-clean

[![Crates.io](https://img.shields.io/crates/v/resq-clean.svg)](https://crates.io/crates/resq-clean)
[![License](https://img.shields.io/crates/l/resq-clean.svg)](LICENSE)

Interactive, `.gitignore`-aware workspace cleaner from ResQ Systems. Provides a TUI that scans for build artifacts and gitignored files, lets you select what to remove, and reclaims disk space safely.

## Overview

`resq-clean` asks git which files and directories under the current directory are ignored and not tracked, and presents them in an interactive list sorted by size. The list covers every `.gitignore` file in the repository, `.git/info/exclude` and your global git excludes file. Every item starts selected. You can toggle individual items on or off before confirming deletion.

The tool needs `git` on your `PATH` and must run inside a git repository. Otherwise it shows an error and offers nothing.

## Cleanup Decision Tree

```mermaid
flowchart TD
    A[Launch resq-clean] --> B[Ask git for ignored, untracked paths]
    B --> C{Did git answer?}
    C -->|No| D[Show an error and an empty list]
    D --> K
    C -->|Yes| E{For each listed path}

    E --> G{.env file or inside .git?}
    G -->|Yes| F[Skip]
    G -->|No| H[Calculate size without protected contents]

    H --> T{Anything to delete?}
    T -->|No| F
    T -->|Yes| I[Add to entries list]

    I --> J[Sort entries by size descending]
    J --> K[Display TUI]

    K --> L{User action}
    L -->|Space| M[Toggle item selection]
    M --> K
    L -->|Up/Down| N[Navigate list]
    N --> K
    L -->|Enter| O{--dry-run?}
    O -->|Yes| P[Exit without deleting]
    O -->|No| Q[Delete selected items]
    Q --> R[Re-scan workspace]
    R --> K
    L -->|q / Esc| S[Exit]
```

## Installation

```bash
# From the workspace root
cargo build --release -p resq-clean

# Binary location
target/release/resq-clean
```

## CLI Arguments

| Flag | Default | Description |
|------|---------|-------------|
| `--dry-run` | `false` | Preview what would be deleted without removing anything. Pressing `Enter` in the TUI exits instead of deleting. |

## Usage Examples

### Interactive TUI (default)

```bash
# Launch the cleanup TUI in the current directory
resq-clean
```

The TUI displays all ignored, untracked files and directories sorted by size, with checkboxes. All items are selected by default.

### Dry Run

```bash
# Preview mode -- nothing is deleted
resq-clean --dry-run
```

In dry-run mode, pressing `Enter` exits the TUI without performing any deletions, letting you inspect what would be removed.

### Targeted Cleanup

```bash
# Run from a specific subdirectory
cd services/my-service && resq-clean
```

The scanner uses the current working directory as its root, so you can scope cleanup to a single service or library.

## TUI Keybindings

| Key | Action |
|-----|--------|
| `q` / `Esc` | Quit without deleting |
| `Space` | Toggle selection on the highlighted item |
| `Enter` | Delete all selected items (or exit in `--dry-run` mode) |
| `Up` / `k` | Move selection up |
| `Down` / `j` | Move selection down |

## What Gets Deleted

Anything that git ignores and does not track, apart from the `.env` files and nested repositories described in [Safety Notes](#safety-notes). That typically includes:

| Pattern | Description |
|---------|-------------|
| `target/` | Rust build output |
| `node_modules/` | npm/bun dependencies |
| `.next/` | Next.js build cache |
| `dist/` | TypeScript/Bun build output |
| `build/` | CMake build directories |
| `__pycache__/` | Python bytecode cache |
| `*.pyc` | Compiled Python files |
| `.pytest_cache/` | Pytest cache |
| `*.o`, `*.a`, `*.so` | C/C++ object files and libraries |
| `*.nettrace` | .NET profiling traces |
| `flamegraph.svg` | Generated flame graph profiles |

A file that a negated pattern brings back is not offered. For example, `dist/*` with `!dist/keep-this.json` keeps that file. With `dist/`, git ignores the whole directory, so the negated pattern has no effect and the file is deleted with it.

## Environment Variables

No environment variables are required. The tool operates entirely on the local filesystem using the current working directory as its root.

## Output Format

The TUI header displays the total size of all currently selected items (e.g., `PENDING: 2.4 GB`). Each entry in the list shows:

```
[x] <icon> <relative-path>                      <size>  keeps <n>
```

- `[x]` / `[ ]` -- selection checkbox
- Icon -- folder or file indicator
- Relative path -- path relative to the scan root
- Size -- human-readable size (B, KB, MB, GB)
- `keeps <n>` -- shown only for a directory with protected contents: how many `.env` files and repositories stay in place

After deletion, the workspace is re-scanned and the list refreshes to reflect the current state.

## Safety Notes

- **Dry-run first**: Always use `--dry-run` on the first pass to review what will be removed.
- **Ignored and untracked only**: Git decides what is offered, so files that the current repository tracks are never deleted. Files ignored by `.git/info/exclude` or your global git excludes file are offered too, not only `.gitignore` matches.
- **`.env` files**: A `.env` or `.env.*` file is never deleted, even inside an ignored directory. Deleting `build/` removes everything else in it and leaves `build/.env` in place. This also applies to templates such as `.env.example`, so a few folders in `node_modules` can remain.
- **Negated patterns**: A file that a pattern such as `!important.log` brings back is not offered, unless its whole directory is ignored.
- **The repository's `.git` directory**: It is never offered.
- **Nested repositories**: A clone or worktree inside an ignored directory is never deleted. The tool recognizes one by its `.git`, so a bare repository is not protected.
- **What stays is shown**: A directory with protected contents shows how many, for example `keeps 2`. Its size does not count them. A directory where everything is protected is not listed.
- **Interactive confirmation**: Nothing is deleted until you press `Enter` in the TUI. You can deselect individual items with `Space` before confirming.
- **Re-scan after deletion**: After deleting, the tool re-scans to show the updated state, so you can verify the results.
- **Directories removed recursively**: Selected directories are removed with everything in them, except `.env` files and nested repositories. Deselect anything else that you want to keep.

## When to Use

- Before committing, to ensure no build artifacts slip through
- After switching branches, to avoid stale build caches
- Periodic deep clean when disk space is low

For ecosystem-specific cleanup without the TUI:

```bash
cargo clean                                              # Rust only
rm -rf services/my-service/node_modules                  # Node only
find . -type d -name __pycache__ -exec rm -rf {} +       # Python only
```

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](../../LICENSE) for details.
