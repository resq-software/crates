# resq-flame — Agent Guide

## Mission
SVG CPU flame graph profiler from ResQ Systems. Provides an interactive TUI for selecting profiling targets and a `node` subcommand for scripted profiling, and renders the output with the `inferno` library.

## Stack
- Runtime: Rust
- Profiling engine: V8 `.cpuprofile` over HTTP, rendered with `inferno`
- UI: Ratatui + Crossterm
- CLI: Clap
- Shared UI: `resq-tui`

## Repo Map
- `src/main.rs` — TUI application and profiler logic
- `README.md` — User usage and profiler types
- `Cargo.toml` — Crate manifest

## Commands
```bash
cargo build -p resq-flame
cargo test -p resq-flame
```

## Rules
- New profiling targets must be added as options in the TUI.
- Maintain compatibility with `inferno` folded stack format.
- `AGENTS.md` is the source of truth for the local `CLAUDE.md` mirror — never edit `CLAUDE.md` directly.

## Safety
- Targets that are not available yet must stop with a clear "not yet implemented" error.
- Be cautious when profiling production environments — use reasonable durations.

## Workflow
1. Run `cargo build -p resq-flame` before finalizing code changes.
2. Verify SVG generation with a sample folded stack file.
3. If you edited any `AGENTS.md`, run `./agent-sync.sh` from the repo root before finishing.
4. Summarize: files changed, new profiling targets (if any), and test results.

## References
- [README](README.md)
- [Tools Guide](../../AGENTS.md)
