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

# ResQ Crates

[![CI](https://img.shields.io/github/actions/workflow/status/resq-software/crates/ci.yml?branch=master&label=ci&style=flat-square)](https://github.com/resq-software/crates/actions)
[![Docs](https://img.shields.io/github/actions/workflow/status/resq-software/crates/docs.yml?branch=master&label=docs&style=flat-square)](https://resq-software.github.io/crates/)
[![codecov](https://img.shields.io/codecov/c/github/resq-software/crates?style=flat-square)](https://codecov.io/gh/resq-software/crates)
[![resq-dsa](https://img.shields.io/crates/v/resq-dsa?style=flat-square&label=resq-dsa)](https://crates.io/crates/resq-dsa)
[![resq-cli](https://img.shields.io/crates/v/resq-cli?style=flat-square&label=resq-cli)](https://crates.io/crates/resq-cli)
[![resq-tui](https://img.shields.io/crates/v/resq-tui?style=flat-square&label=resq-tui)](https://crates.io/crates/resq-tui)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue?style=flat-square)](LICENSE)

> Rust developer tools and a data-structures library from ResQ Systems.

## Overview

This monorepo contains 10 published Rust crates: a zero-dependency data structures library, a unified CLI entry point, a shared TUI component library, and 7 specialized developer tools. Every TUI tool shares a common look and feel via `resq-tui`, and all tools are accessible through the unified `resq` CLI.

## Architecture

```mermaid
graph TB
    subgraph Libraries
        DSA[resq-dsa\nData Structures & Algorithms\nzero deps, no_std]
        TUI[resq-tui\nShared TUI Components\nRatatui + Crossterm]
    end

    subgraph CLI[Unified CLI]
        RESQ[resq-cli\nresq binary]
    end

    subgraph Tools[Developer Tools]
        PERF[resq-perf\nPerformance Dashboard]
        FLAME[resq-flame\nCPU Profiler]
        BIN[resq-bin\nBinary Analyzer]
        CLEAN[resq-clean\nWorkspace Cleaner]
    end

    RESQ -->|resq perf| PERF
    RESQ -->|resq flame| FLAME
    RESQ -->|resq asm| BIN
    RESQ -->|resq clean| CLEAN

    TUI -.-> PERF
    TUI -.-> FLAME
    TUI -.-> BIN
    TUI -.-> CLEAN
    RESQ -.-> TUI
```

## Packages

| Crate | Description | crates.io |
| :--- | :--- | :--- |
| [`resq-dsa`](crates/resq-dsa/) | Data structures and algorithms -- zero dependencies, `no_std` | [![crates.io](https://img.shields.io/crates/v/resq-dsa?style=flat-square)](https://crates.io/crates/resq-dsa) |
| [`resq-cli`](crates/resq-cli/) | Unified CLI entry point (`resq` binary) | [![crates.io](https://img.shields.io/crates/v/resq-cli?style=flat-square)](https://crates.io/crates/resq-cli) |
| [`resq-tui`](crates/resq-tui/) | Shared Ratatui component library for all TUI tools | [![crates.io](https://img.shields.io/crates/v/resq-tui?style=flat-square)](https://crates.io/crates/resq-tui) |
| [`resq-perf`](crates/resq-perf/) | Performance monitoring dashboard | [![crates.io](https://img.shields.io/crates/v/resq-perf?style=flat-square)](https://crates.io/crates/resq-perf) |
| [`resq-flame`](crates/resq-flame/) | CPU profiler and flame graph generator | [![crates.io](https://img.shields.io/crates/v/resq-flame?style=flat-square)](https://crates.io/crates/resq-flame) |
| [`resq-bin`](crates/resq-bin/) | Machine code and binary analyzer | [![crates.io](https://img.shields.io/crates/v/resq-bin?style=flat-square)](https://crates.io/crates/resq-bin) |
| [`resq-clean`](crates/resq-clean/) | Interactive workspace cleaner | [![crates.io](https://img.shields.io/crates/v/resq-clean?style=flat-square)](https://crates.io/crates/resq-clean) |

---

## Quick Start

```sh
cargo install resq-cli
resq help
```

## CLI Commands

All tools are accessible through the unified `resq` binary, or can be installed and run independently.

| Command | Tool | Description |
| :--- | :--- | :--- |
| `resq audit` | resq-cli | Security audit (OSV/dependency scanning) |
| `resq perf` | resq-perf | Real-time performance metrics |
| `resq flame` | resq-flame | CPU profiling and flame graph generation |
| `resq asm` | resq-bin | Binary/machine code analysis |
| `resq clean` | resq-clean | Interactive workspace cleaner |
| `resq copyright` | resq-cli | Apache-2.0 license header enforcement |
| `resq secrets` | resq-cli | Secret scanning |
| `resq cost` | resq-cli | Dependency cost analysis |
| `resq tree-shake` | resq-cli | Unused dependency detection |
| `resq pre-commit` | resq-cli | Pre-commit hook runner |

---

## resq-dsa

Data structures and algorithms with **zero external dependencies**. Supports `no_std` environments with the `alloc` crate.

```sh
cargo add resq-dsa
```

### Data Structures

| Structure | Description | Key Operations |
| :--- | :--- | :--- |
| [`BloomFilter`](crates/resq-dsa/) | Probabilistic set membership | `add`, `has`, `union`, `intersection` |
| [`CountMinSketch`](crates/resq-dsa/) | Probabilistic frequency estimation | `increment`, `estimate` |
| [`Graph<Id>`](crates/resq-dsa/) | Weighted directed graph | `bfs`, `dijkstra`, `astar` |
| [`BoundedHeap<T>`](crates/resq-dsa/) | K-nearest neighbors heap | `insert`, `to_sorted`, `peek` |
| [`Trie`](crates/resq-dsa/) | Prefix tree with autocomplete | `insert`, `search`, `starts_with` |
| [`rabin_karp`](crates/resq-dsa/) | Rolling-hash string search | Pattern matching with all indices |

### Example: Graph Pathfinding

```rust
use resq_dsa::graph::Graph;

let mut g = Graph::<&str>::new();
g.add_edge("base", "waypoint-1", 100);
g.add_edge("waypoint-1", "target", 50);
g.add_edge("base", "target", 200);

let (path, cost) = g.dijkstra(&"base", &"target").unwrap();
assert_eq!(path, vec!["base", "waypoint-1", "target"]);
assert_eq!(cost, 150);
```

### Example: Bloom Filter

```rust
use resq_dsa::bloom::BloomFilter;

let mut bf = BloomFilter::new(1000, 0.01);
bf.add("drone-001");
assert!(bf.has("drone-001"));   // definitely added
assert!(!bf.has("drone-999"));  // definitely NOT added
```

See the full [resq-dsa README](crates/resq-dsa/README.md) for complete API reference with complexity tables.

---

## Examples

The [`examples/`](examples/) directory has runnable demos for every tool. Highlights:

```sh
# Run all resq-dsa examples
cargo run -p resq-dsa --example bloom_dedup
cargo run -p resq-dsa --example graph_routing
cargo run -p resq-dsa --example combined_pipeline

# See the full list
cat examples/README.md
```

Each tool also has usage guides in `examples/resq-<tool>/` with sample configs, mock data, and step-by-step instructions.

---

## Documentation

API docs are auto-generated and deployed to GitHub Pages on every push to `master`:

**[resq-software.github.io/crates](https://resq-software.github.io/crates/)**

Generate locally:

```sh
cargo doc --workspace --no-deps --open
```

---

## Workspace Structure

```
crates/
├── resq-dsa/       # Data structures library (no_std, zero deps)
├── resq-tui/       # Shared TUI components (Ratatui + Crossterm)
├── resq-cli/       # Unified CLI entry point
├── resq-bin/       # Binary analyzer
├── resq-clean/     # Workspace cleaner
├── resq-flame/     # CPU profiler
└── resq-perf/      # Performance dashboard
```

---

## Development

### Prerequisites

- **Rust:** Latest stable toolchain via `rustup` (pinned in `rust-toolchain.toml`). Edition 2021.
- **Nix (optional):** For reproducible development environments, use `nix develop`.
- **Docker (optional):** For containerized builds and deployment tools.

### Build

```sh
git clone https://github.com/resq-software/crates.git
cd crates
cargo build --release --workspace
```

### Test

```sh
# Run all tests
cargo test --workspace

# Run only resq-dsa tests (including ignored complexity tests)
cargo test -p resq-dsa -- --include-ignored
```

### Lint

```sh
cargo clippy --workspace -- -D warnings
cargo fmt --all --check
```

### Cargo Aliases

| Alias | Description |
| :--- | :--- |
| `cargo resq` | Run the ResQ CLI |
| `cargo health` | Launch health monitor |
| `cargo logs` | Launch log viewer |
| `cargo perf` | Launch performance dashboard |
| `cargo deploy` | Launch deployment TUI |
| `cargo flame` | Launch flame graph profiler |
| `cargo bin` | Launch binary explorer |
| `cargo cleanup` | Launch workspace cleaner |
| `cargo check-all` | Fastest correctness check |
| `cargo t` | Run all workspace tests |
| `cargo c` | Run clippy on all targets |

### Docker

```sh
docker build -t resq-cli .
docker run --rm resq-cli --help
```

---

## Contributing

We follow [Conventional Commits](https://www.conventionalcommits.org/).

1. **Branch:** Use `feat/`, `fix/`, or `refactor/` prefixes.
2. **Quality:** Run `cargo clippy --workspace -- -D warnings` before submitting.
3. **Tests:** All CI workflows must pass, including `osv-scan`.
4. **Headers:** Run `resq copyright` to enforce Apache-2.0 license headers on new source files.
5. **Agent Guides:** Run `./agent-sync.sh` if you modify `AGENTS.md` or `CLAUDE.md`.

---

## License

Copyright 2026 ResQ. Licensed under the [Apache License, Version 2.0](./LICENSE).
