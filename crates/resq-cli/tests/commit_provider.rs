#![allow(missing_docs)]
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

//! `resq commit --provider` against a throwaway repository, with no network.

use std::path::Path;
use std::process::{Command, Output};

const RESQ_BIN: &str = env!("CARGO_BIN_EXE_resq");

/// Variables a running git hook exports; they would point git at the
/// repository being committed instead of the test's own.
const HOOK_VARS: [&str; 3] = ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"];

const AI_VARS: [&str; 6] = [
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "RESQ_AI_PROVIDER",
    "RESQ_AI_MODEL",
    "RESQ_AI_BASE_URL",
];

fn run(cmd: &mut Command, dir: &Path) -> Output {
    for var in HOOK_VARS {
        cmd.env_remove(var);
    }
    cmd.current_dir(dir).output().expect("run command")
}

fn repo_with_a_staged_file() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    for args in [&["init", "-q"][..], &["add", "a.txt"]] {
        let out = run(Command::new("git").args(args), dir.path());
        assert!(out.status.success(), "git {args:?} failed");
    }
    dir
}

/// Runs with only `env` set. A request that is attempted anyway goes to a
/// closed local port, never to a provider.
fn commit(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(RESQ_BIN);
    for var in AI_VARS {
        cmd.env_remove(var);
    }
    cmd.args(["commit", "--dry-run", "--timeout", "5"])
        .args(args)
        .env("HOME", dir)
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "")
        .envs(env.iter().copied());
    run(&mut cmd, dir)
}

/// The key of the configured provider used to be sent to the one named by
/// `--provider`.
#[test]
fn another_providers_key_is_never_used() {
    let dir = repo_with_a_staged_file();
    let out = commit(
        dir.path(),
        &["--provider", "openai"],
        &[("ANTHROPIC_API_KEY", "test-placeholder-value")],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("OPENAI_API_KEY"), "{err}");
    assert!(
        !err.contains("Generating commit messages"),
        "a request was attempted: {err}"
    );
}

#[test]
fn the_named_providers_key_is_enough() {
    let dir = repo_with_a_staged_file();
    let out = commit(
        dir.path(),
        &["--provider", "openai"],
        &[("OPENAI_API_KEY", "test-placeholder-value")],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("Generating commit messages") && err.contains("OpenAI"),
        "the request was not attempted: {err}"
    );
}

#[test]
fn an_unknown_provider_is_refused() {
    let dir = repo_with_a_staged_file();
    let out = commit(
        dir.path(),
        &["--provider", "nobody"],
        &[("ANTHROPIC_API_KEY", "test-placeholder-value")],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("nobody"), "{err}");
}
