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

# resq-flame

[![Crates.io](https://img.shields.io/crates/v/resq-flame.svg)](https://crates.io/crates/resq-flame)
[![License](https://img.shields.io/crates/l/resq-flame.svg)](LICENSE)

Interactive CPU profiler and SVG flame graph generator from ResQ Systems. Provides a TUI for selecting profiling targets and a subcommand interface for scripted profiling, and renders the output with the `inferno` library.

## Overview

`resq-flame` asks a running service for a CPU profile (`POST /admin/cpu-profile`, which must return a `.cpuprofile` JSON document) and converts it into the folded-stack format used by `inferno`. The result is an interactive SVG flame graph you can open in any browser. The pprof, py-spy and Linux perf targets are listed but not available yet.

## Profiling Pipeline

```mermaid
flowchart LR
    A[Launch resq-flame] --> B{Mode?}
    B -->|Interactive| C[TUI: Select Target]
    B -->|Subcommand| D[CLI: resq-flame node ...]

    C --> E[Dispatch Profiling Engine]
    D --> E

    E --> F{Engine}
    F -->|Node| G[V8 CPU Profile via HTTP]
    F -->|Rust| H[Rust pprof, not available yet]
    F -->|Python| I[py-spy, not available yet]
    F -->|Perf| J[Linux perf, not available yet]

    G --> K[Parse to Folded Stacks]
    H --> X[Exit with an error, no SVG]
    I --> X
    J --> X

    K --> L[inferno-flamegraph]
    L --> M[Output SVG]
    M --> N{--open flag?}
    N -->|Yes| O[Open in Browser]
    N -->|No| P[Done]
```

## Installation

```bash
# From the workspace root
cargo build --release -p resq-flame

# Binary location
target/release/resq-flame
```

### Prerequisites

No external tools: SVG rendering is built in through the `inferno` library. Profiling needs a running service and a credential in `RESQ_TOKEN` or `RESQ_API_KEY`.

## CLI Arguments

### Global Flags

| Flag | Short | Default | Description |
|------|-------|---------|-------------|
| `--output <path>` | `-o` | `flamegraph.svg` | Output SVG file path |
| `--open` | | `false` | Open the SVG in the default browser after generation |

### Subcommand: `node`

Fetch a V8 CPU profile from a Node.js or Bun service.

| Flag | Short | Default | Description |
|------|-------|---------|-------------|
| `--url <url>` | `-u` | `http://localhost:5000` | Service URL |
| `--duration <ms>` | `-d` | `5000` | Profile duration in milliseconds |

## Usage Examples

### Interactive TUI (default)

```bash
# Launch the target selection TUI
resq-flame
```

Use arrow keys or `j`/`k` to navigate, `Enter` to start profiling the selected target, and `q` or `Esc` to quit.

### Subcommand Mode

```bash
# Profile a local service for 5 seconds
resq-flame node

# Profile with custom URL and duration, output to custom path
resq-flame node --url http://staging:5000 --duration 10000 --output profile.svg

# Profile and auto-open in browser
resq-flame --open node --duration 3000
```

## Profiling Targets (TUI)

| Target | Engine | Description |
|--------|--------|-------------|
| Node.js/Bun service | `node` | V8 CPU profile over HTTP |
| Rust service | `rust` | pprof (not available yet) |
| Python service | `python` | py-spy (not available yet) |
| Linux Perf | `perf` | System-wide `perf record` (not available yet) |

## TUI Keybindings

| Key | Action |
|-----|--------|
| `q` / `Esc` | Quit |
| `Enter` | Profile the selected target |
| `Up` / `k` | Move selection up |
| `Down` / `j` | Move selection down |

## Environment Variables

| Variable | Description |
|----------|-------------|
| `RESQ_TOKEN` | Bearer token for the service being profiled |
| `RESQ_API_KEY` | API key for the service being profiled, used when `RESQ_TOKEN` is not set |

## Output Format

The tool generates interactive SVG flame graphs using the `inferno` crate:

- **Folded stacks** are the intermediate format (`frame1;frame2;frameN count`).
- **SVG output** supports interactive features when opened in a browser: click to zoom, `Ctrl+F` to search.

### Input Format Support

| Format | Function | Description |
|--------|----------|-------------|
| V8 `.cpuprofile` | `cpuprofile_to_folded` | Chrome/Node.js CPU profiles with tree structure |

### Reading Flame Graphs

- **Width** of a frame = proportion of total samples where that function was on the stack
- **Height** = call depth (bottom is root, top is leaf)
- **Wide frames at the top** = hot leaf functions (primary optimization targets)
- **Wide frames in the middle** = called frequently from many paths

## Safety Notes

- Profiling is **read-only** -- it does not modify the target service.
- No external profiler is run; the `rust`, `python` and `perf` targets stop with a "not yet implemented" error.
- Use reasonable durations when profiling production environments to minimize overhead.
- The `node` subcommand connects via HTTP and does not require kernel-level access.

## Typical Workflow

```bash
# 1. Start the target service
cd my-service && bun run start

# 2. Generate load with your usual load-testing tool

# 3. Profile while load is running
resq-flame --output before.svg node --duration 30000

# 4. Make optimizations, restart, re-profile
resq-flame --output after.svg node --duration 30000

# 5. Compare the two flame graphs visually
```

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](../../LICENSE) for details.
