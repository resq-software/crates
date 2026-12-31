/*
 * Copyright 2026 ResQ Systems, Inc.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Dependency and code-quality audit command.
//!
//! Runs Google OSV Scanner, npm audit-ci and React Doctor over the project.

use anyhow::{Context, Result};
use glob::glob;
use serde::Deserialize;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

// ── CLI Args ─────────────────────────────────────────────────────────────────

/// CLI arguments for the security and quality audit command.
#[derive(clap::Args, Debug)]
pub struct AuditArgs {
    /// Root directory to start search from
    #[arg(long, default_value = ".")]
    pub root: PathBuf,

    // ── npm audit-ci ─────────────────────────────────────────────────────────
    /// Minimum npm vulnerability severity to fail on (critical, high, moderate, low)
    #[arg(long, default_value = "critical")]
    pub level: String,

    /// audit-ci report verbosity (important, full, summary)
    #[arg(long, default_value = "important")]
    pub report_type: String,

    /// Skip the yarn.lock generation step required by audit-ci
    #[arg(long)]
    pub skip_prepare: bool,

    /// Skip the npm audit-ci pass
    #[arg(long)]
    pub skip_npm: bool,

    // ── OSV Scanner ──────────────────────────────────────────────────────────
    /// Skip the Google OSV Scanner pass (covers Rust, npm, Python, .NET, C/C++)
    #[arg(long)]
    pub skip_osv: bool,

    /// OSV Scanner output format (table, json, sarif, gh-annotations)
    #[arg(long, default_value = "table")]
    pub osv_format: String,

    // ── React Doctor ─────────────────────────────────────────────────────────
    /// Skip the react-doctor pass on the web dashboard
    #[arg(long)]
    pub skip_react: bool,

    /// Path to the React/Next.js project for react-doctor.
    /// Required unless --skip-react is given.
    #[arg(long)]
    pub react_target: Option<PathBuf>,

    /// Only scan React files changed vs this base branch (e.g. "main")
    #[arg(long)]
    pub react_diff: Option<String>,

    /// Minimum react-doctor health score to pass (0–100)
    #[arg(long, default_value_t = 75)]
    pub react_min_score: u8,
}

// ── Helpers ───────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct PackageJson {
    workspaces: Option<Vec<String>>,
}

fn resolve_root(root: &Path) -> PathBuf {
    if root == Path::new(".") {
        crate::utils::find_project_root()
    } else {
        root.to_path_buf()
    }
}

fn header(title: &str) {
    let bar = "━".repeat(74usize.saturating_sub(title.len() + 1));
    println!("\n━━━ {title} {bar}");
}

// ── Pass 1: OSV Scanner ───────────────────────────────────────────────────────

/// Returns true for OSV scanner stdout lines that are scan-walk progress noise
/// rather than actual vulnerability findings.
fn is_osv_noise(line: &str) -> bool {
    line.starts_with("Scanning dir ")
        || line.starts_with("Starting filesystem walk")
        || (line.starts_with("Scanned ") && line.contains("file and found"))
        || line.starts_with("End status:")
        || line.starts_with("Filtered ")
        || (line.len() > 3
            && line[..3].eq_ignore_ascii_case("cve")
            && line.contains("has been filtered"))
        || line == "No issues found"
}

/// What `osv-scanner`'s exit status means for this pass.
///
/// The statuses are distinct outcomes, not degrees of success, so they are
/// read as codes rather than through `ExitStatus::success`. Upstream returns
/// 1 for vulnerabilities and 128 when it parsed no package sources at all;
/// collapsing the two reports an empty scan as a security finding.
#[derive(Debug, PartialEq, Eq)]
enum OsvOutcome {
    /// Packages were scanned and none of them are vulnerable.
    Clean,
    /// At least one vulnerability was reported.
    Vulnerable,
    /// Nothing was scanned, so nothing was checked. Not a clean result.
    NothingScanned,
    /// The scanner itself failed; the payload is its status, absent when a
    /// signal killed it.
    Failed(Option<i32>),
}

/// Maps an `osv-scanner` exit status onto an [`OsvOutcome`].
///
/// Only the three documented statuses are given meaning. Anything else is a
/// failure of the scanner rather than a verdict about the tree, so a future
/// status cannot silently read as a pass.
fn classify_osv_status(code: Option<i32>) -> OsvOutcome {
    match code {
        Some(0) => OsvOutcome::Clean,
        Some(1) => OsvOutcome::Vulnerable,
        Some(128) => OsvOutcome::NothingScanned,
        other => OsvOutcome::Failed(other),
    }
}

/// Runs `osv-scanner scan source -r <root>` over the lock files it can parse
/// (Cargo.lock, package-lock.json, uv.lock, requirements.txt, …).
///
/// A manifest is not a lock file: a tree holding only `*.csproj`, with no
/// `packages.lock.json` beside it, yields no package sources and so is not
/// covered by this pass.
fn run_osv_scanner(root: &Path, args: &AuditArgs, failures: &mut Vec<String>) {
    header("OSV Scanner (cross-ecosystem)");

    // Gracefully skip when the binary is not installed.
    if Command::new("osv-scanner")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_err()
    {
        println!("  ⚠️  osv-scanner not found — skipping.");
        println!(
            "      Install: go install github.com/google/osv-scanner/v2/cmd/osv-scanner@latest"
        );
        return;
    }

    println!(
        "  🔍 Scanning {} (format: {})...",
        root.display(),
        args.osv_format
    );

    let mut cmd = Command::new("osv-scanner");
    cmd.arg("scan");

    // Explicitly pass config if found in root (must come before positional args)
    let config_path = root.join("osv-scanner.toml");
    if config_path.exists() {
        cmd.arg("--config").arg(&config_path);
    }

    let child = cmd
        .arg("--format")
        .arg(&args.osv_format)
        .arg("-r")
        .arg(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();

    let outcome = match child {
        Err(e) => {
            println!("  ❌ Failed to run: {e}");
            failures.push(format!("osv-scanner (exec: {e})"));
            return;
        }
        Ok(mut child) => {
            // Filter stdout: suppress OSV scanner's scan-walk progress lines
            // (emitted on stdout mixed with the vulnerability table).
            if let Some(stdout) = child.stdout.take() {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if !is_osv_noise(&line) {
                        println!("{line}");
                    }
                }
            }
            match child.wait() {
                Ok(status) => classify_osv_status(status.code()),
                Err(e) => {
                    println!("  ❌ Could not read scanner status: {e}");
                    failures.push(format!("osv-scanner (wait: {e})"));
                    return;
                }
            }
        }
    };

    match outcome {
        OsvOutcome::Clean => println!("  ✅ No vulnerabilities found."),
        OsvOutcome::Vulnerable => {
            println!("  ❌ Vulnerabilities detected.");
            failures.push("osv-scanner".to_string());
        }
        OsvOutcome::NothingScanned => {
            // Deliberately not a failure, and deliberately not reported as a
            // pass either: a tree with nothing to scan would otherwise be
            // unable to commit at all, while calling it clean would claim a
            // guarantee this pass never made.
            println!("  ⚠️  No package sources found — nothing was scanned.");
            println!("      This is not a clean result. Dependencies here are");
            println!("      uncovered until a lock file the scanner reads is");
            println!("      committed (for NuGet: packages.lock.json, via");
            println!("      `dotnet restore --use-lock-file`).");
        }
        OsvOutcome::Failed(code) => {
            match code {
                Some(c) => println!("  ❌ osv-scanner failed (exit {c})."),
                None => println!("  ❌ osv-scanner was killed by a signal."),
            }
            failures.push("osv-scanner".to_string());
        }
    }
}

// ── Pass 2: npm audit-ci ──────────────────────────────────────────────────────

/// Returns true if the `bun` binary is installed and can execute without crashing.
/// On machines without AVX2 (e.g. Intel Celeron N5100), `bun` exits with SIGILL.
fn bun_available() -> bool {
    Command::new("bun")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs `audit-ci` against the root and every npm workspace package.
/// Uses bun when available, falls back to npm/npx when bun cannot run.
fn run_npm_audit(root: &Path, args: &AuditArgs, failures: &mut Vec<String>) -> Result<()> {
    header("npm audit-ci");

    let pkg_path = root.join("package.json");
    if !pkg_path.exists() {
        println!("  ⚠️  No package.json at {} — skipping.", root.display());
        return Ok(());
    }

    let pkg_content = fs::read_to_string(&pkg_path).context("Failed to read package.json")?;
    let pkg: PackageJson =
        serde_json::from_str(&pkg_content).context("Failed to parse package.json")?;

    let mut dirs_to_check = vec![root.to_path_buf()];
    if let Some(workspaces) = pkg.workspaces {
        for ws_glob in workspaces {
            let pattern = root.join(&ws_glob).to_string_lossy().to_string();
            for path in glob(&pattern).context("Invalid glob pattern")?.flatten() {
                if path.is_dir() {
                    dirs_to_check.push(path);
                }
            }
        }
    }

    for dir in dirs_to_check {
        if !dir.join("package.json").exists() {
            continue;
        }

        println!("\n  🔍 Auditing: {}", dir.display());

        if !bun_available() {
            println!("  ⚠️  bun unavailable on this host — skipping npm audit.");
            continue;
        }

        if !args.skip_prepare {
            println!("  📦 Generating yarn.lock...");
            let yarn_lock_file = fs::File::create(dir.join("yarn.lock"))
                .context(format!("Cannot create yarn.lock in {}", dir.display()))?;

            let ok = Command::new("bun")
                .args(["install", "--yarn"])
                .stdout(yarn_lock_file)
                .current_dir(&dir)
                .status()
                .is_ok_and(|s| s.success());

            if !ok {
                println!("  ❌ yarn.lock generation failed.");
                failures.push(format!("npm-prepare: {}", dir.display()));
                continue;
            }
        }

        println!(
            "  🛡️  audit-ci (level: {}, report: {})...",
            args.level, args.report_type
        );

        let ok = Command::new("bunx")
            .arg("audit-ci@^7.1.0")
            .arg(format!("--{}", args.level))
            .args(["--report-type", &args.report_type])
            .current_dir(&dir)
            .status()
            .is_ok_and(|s| s.success());

        if ok {
            println!("  ✅ Passed.");
        } else {
            println!("  ❌ Vulnerabilities at or above '{}' level.", args.level);
            failures.push(format!("npm-audit: {}", dir.display()));
        }
    }

    Ok(())
}

// ── Pass 3: React Doctor ──────────────────────────────────────────────────────

/// Builds the `npx react-doctor@latest <target>` invocation shared by both
/// the diagnostic and score passes, including the optional `--diff <base>`
/// range.
fn react_doctor_cmd(args: &AuditArgs, target: &Path) -> Command {
    let mut cmd = Command::new("npx");
    cmd.args(["-y", "react-doctor@latest"]).arg(target);

    if let Some(ref base) = args.react_diff {
        cmd.args(["--diff", base]);
    }

    cmd
}

/// Looks for a Next.js project under `root`, at most two directories deep, so a
/// missing `--react-target` can name a real candidate instead of guessing one.
/// The depth is capped and `node_modules`, `target` and dot-directories are
/// skipped, because this runs on every audit in a repository of any size.
fn suggest_react_targets(root: &Path) -> Vec<PathBuf> {
    fn is_next_project(dir: &Path) -> bool {
        [
            "next.config.js",
            "next.config.mjs",
            "next.config.ts",
            "next.config.cjs",
        ]
        .iter()
        .any(|f| dir.join(f).exists())
    }

    let mut found = Vec::new();
    if is_next_project(root) {
        found.push(root.to_path_buf());
    }

    let mut level = vec![root.to_path_buf()];
    for _ in 0..2 {
        let mut deeper = Vec::new();
        for dir in &level {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') || name == "node_modules" || name == "target" {
                    continue;
                }
                if is_next_project(&path) {
                    found.push(path.clone());
                }
                deeper.push(path);
            }
        }
        level = deeper;
    }

    found.sort();
    found.dedup();
    found
}

/// Runs `npx react-doctor@latest` against the Next.js project.
/// Streams full diagnostic output to the terminal, then does a second
/// lightweight `--score` pass to enforce the numeric health threshold.
fn run_react_doctor(root: &Path, args: &AuditArgs, failures: &mut Vec<String>) {
    header("React Doctor");

    // No default. This used to fall back to one hard-coded project path, which
    // meant every other layout silently got "target not found -- skipping": an
    // audit that reported success while running no React check at all. Being
    // told which path to pass is strictly better than a default that is wrong
    // everywhere but one tree.
    let Some(target) = args.react_target.clone() else {
        println!("  ❌ --react-target is required (or pass --skip-react).");
        let found = suggest_react_targets(root);
        if found.is_empty() {
            println!("      No Next.js project found under {}.", root.display());
            println!("      Point it at one:  resq audit --react-target <path/to/project>");
        } else {
            println!("      Found a Next.js project -- try:");
            for candidate in found.iter().take(3) {
                println!("        resq audit --react-target {}", candidate.display());
            }
        }
        failures.push("react-doctor: no --react-target given".to_string());
        return;
    };

    // Still an explicit failure rather than a skip: the caller named this path,
    // so a path that is not there is a mistake worth reporting, not a silent pass.
    if !target.exists() {
        println!("  ❌ Target not found: {}", target.display());
        failures.push(format!(
            "react-doctor: --react-target does not exist: {}",
            target.display()
        ));
        return;
    }

    // ── Full diagnostic run ───────────────────────────────────────────────────
    println!("  🏥 Diagnosing: {} ...\n", target.display());

    let mut full_cmd = react_doctor_cmd(args, &target);
    full_cmd.args(["--verbose", "--yes"]);

    // Inherit stdio — let react-doctor write directly to the terminal.
    let _ = full_cmd.status();

    // ── Score check ───────────────────────────────────────────────────────────
    let mut score_cmd = react_doctor_cmd(args, &target);
    score_cmd
        .args(["--score", "--yes"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let score: Option<u8> = score_cmd
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok());

    match score {
        Some(s) if s >= args.react_min_score => {
            println!(
                "\n  ✅ Health score: {s}/100 (threshold: {}).",
                args.react_min_score
            );
        }
        Some(s) => {
            println!(
                "\n  ❌ Health score: {s}/100 — below threshold of {}.",
                args.react_min_score
            );
            failures.push(format!(
                "react-doctor: score {s} < {}",
                args.react_min_score
            ));
        }
        None => {
            println!("\n  ⚠️  Could not parse react-doctor score — skipping threshold check.");
        }
    }
}

// ── Entry Point ───────────────────────────────────────────────────────────────

/// Run the security and quality audit.
pub async fn run(args: AuditArgs) -> Result<()> {
    let root = resolve_root(&args.root);

    println!("🔒 ResQ Security & Quality Audit");
    println!("   Root: {}", root.display());

    let mut failures: Vec<String> = Vec::new();

    if !args.skip_osv {
        run_osv_scanner(&root, &args, &mut failures);
    }

    if !args.skip_npm {
        run_npm_audit(&root, &args, &mut failures)?;
    }

    if !args.skip_react {
        run_react_doctor(&root, &args, &mut failures);
    }

    println!("\n{}", "━".repeat(76));

    if failures.is_empty() {
        println!("✅ All audit passes completed successfully.");
        Ok(())
    } else {
        eprintln!("❌ {} pass(es) failed:", failures.len());
        for f in &failures {
            eprintln!("   • {f}");
        }
        anyhow::bail!("Audit failed")
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osv_noise_scanning_dir() {
        assert!(is_osv_noise("Scanning dir /home/user/project"));
    }

    #[test]
    fn osv_noise_starting_walk() {
        assert!(is_osv_noise("Starting filesystem walk"));
    }

    #[test]
    fn osv_noise_scanned_files() {
        assert!(is_osv_noise("Scanned 42 file and found 3 packages"));
    }

    #[test]
    fn osv_noise_end_status() {
        assert!(is_osv_noise("End status: 0"));
    }

    #[test]
    fn osv_noise_filtered() {
        assert!(is_osv_noise("Filtered 2 vulnerabilities"));
    }

    #[test]
    fn osv_noise_cve_filtered() {
        assert!(is_osv_noise("CVE-2024-1234 has been filtered"));
    }

    #[test]
    fn osv_noise_no_issues() {
        assert!(is_osv_noise("No issues found"));
    }

    #[test]
    fn clean_status_is_clean() {
        assert_eq!(classify_osv_status(Some(0)), OsvOutcome::Clean);
    }

    #[test]
    fn vulnerabilities_status_is_vulnerable() {
        assert_eq!(classify_osv_status(Some(1)), OsvOutcome::Vulnerable);
    }

    /// The regression this type exists for: 128 means the scanner parsed no
    /// package sources, which previously reported as "Vulnerabilities
    /// detected" and failed the pass for any tree without a readable lock
    /// file.
    #[test]
    fn no_packages_status_is_not_a_vulnerability() {
        assert_eq!(classify_osv_status(Some(128)), OsvOutcome::NothingScanned);
    }

    /// Nothing-scanned is distinct from clean, so a caller cannot report it
    /// as a guarantee the tree is free of advisories.
    #[test]
    fn nothing_scanned_is_not_clean() {
        assert_ne!(classify_osv_status(Some(128)), OsvOutcome::Clean);
    }

    #[test]
    fn general_error_status_is_a_failure() {
        assert_eq!(
            classify_osv_status(Some(127)),
            OsvOutcome::Failed(Some(127))
        );
    }

    /// An unrecognised status must not read as a pass: if upstream adds one,
    /// this pass fails loudly rather than reporting a clean tree.
    #[test]
    fn unknown_status_is_a_failure() {
        assert_eq!(classify_osv_status(Some(42)), OsvOutcome::Failed(Some(42)));
    }

    #[test]
    fn signal_death_is_a_failure() {
        assert_eq!(classify_osv_status(None), OsvOutcome::Failed(None));
    }

    #[test]
    fn osv_noise_real_output_is_not_noise() {
        assert!(!is_osv_noise(
            "GHSA-xxxx-yyyy-zzzz: critical vulnerability in lodash"
        ));
        assert!(!is_osv_noise("  lodash  4.17.20  CVE-2021-23337"));
        assert!(!is_osv_noise("╭───────────────────────────────────╮"));
    }
}
