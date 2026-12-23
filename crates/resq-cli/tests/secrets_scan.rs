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

//! `resq scan secrets` against throwaway repositories.

use std::path::Path;
use std::process::{Command, Output};

const RESQ_BIN: &str = env!("CARGO_BIN_EXE_resq");

/// Variables a running git hook exports; they would point git at the
/// repository being committed instead of the test's own.
const HOOK_VARS: [&str; 3] = ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"];

fn git(dir: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    for var in HOOK_VARS {
        cmd.env_remove(var);
    }
    let status = cmd
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git")
        .status;
    assert!(status.success(), "git {args:?} failed");
}

fn scan(root: &Path, extra: &[&str]) -> Output {
    scan_with_env(root, extra, &[])
}

fn scan_with_env(root: &Path, extra: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(RESQ_BIN);
    for var in HOOK_VARS {
        cmd.env_remove(var);
    }
    cmd.args(["scan", "secrets", "--no-color", "--root"])
        .arg(root)
        .args(extra)
        .envs(env.iter().copied())
        .current_dir(root)
        .output()
        .expect("run resq")
}

/// A token in the shape of a classic GitHub PAT, made at run time so none
/// sits in the source.
fn fake_token() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let body: String = (0..36)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            CHARS[(state >> 33) as usize % CHARS.len()] as char
        })
        .collect();
    format!("ghp_{body}")
}

fn commit_file(dir: &Path, name: &str, body: &str, message: &str) {
    std::fs::write(dir.join(name), body).unwrap();
    git(dir, &["add", "--", name]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    git(dir.path(), &["init", "-q"]);
    dir
}

fn failed(out: &Output) -> bool {
    !out.status.success()
}

/// `diff.relative` makes git list staged paths from the current directory, so
/// they no longer matched the index and a staged secret read as clean.
#[test]
fn a_staged_secret_is_found_from_a_subdirectory_whatever_diff_relative_says() {
    for relative in ["false", "true"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).expect("mkdir");
        git(root, &["init", "-q"]);
        git(root, &["config", "diff.relative", relative]);
        std::fs::write(sub.join("a.txt"), "clean\n").expect("write");
        git(root, &["add", "-A"]);
        assert!(
            scan(&sub, &["--staged"]).status.success(),
            "a clean staged file failed with diff.relative={relative}"
        );

        std::fs::write(sub.join("a.txt"), format!("{}\n", fake_token())).expect("write");
        git(root, &["add", "-A"]);
        // The index is what gets committed, so cleaning the copy on disk
        // changes nothing.
        std::fs::write(sub.join("a.txt"), "clean\n").expect("write");
        assert_eq!(
            scan(&sub, &["--staged"]).status.code(),
            Some(1),
            "staged secret missed with diff.relative={relative}"
        );
    }
}

/// `git --literal-pathspecs commit` exports the variable to its hooks. The
/// index listing then came back empty and every staged file was skipped.
#[test]
fn a_staged_secret_is_found_with_literal_pathspecs() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), format!("{}\n", fake_token())).expect("write");
    git(root, &["add", "-A"]);
    for value in ["0", "1"] {
        let out = scan_with_env(root, &["--staged"], &[("GIT_LITERAL_PATHSPECS", value)]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "GIT_LITERAL_PATHSPECS={value}: {out:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn staged_symlinks_and_submodules_do_not_fail_a_clean_scan() {
    let inner = repo();
    commit_file(inner.path(), "lib.txt", "clean\n", "seed");
    let dir = repo();
    let root = dir.path();
    std::os::unix::fs::symlink("missing-target", root.join("link")).expect("symlink");
    let url = inner.path().to_str().expect("utf-8 path");
    git(
        root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            url,
            "sub",
        ],
    );
    git(root, &["add", "-A"]);
    let out = scan(root, &["--staged"]);
    assert!(!failed(&out), "{out:?}");
}

#[test]
fn a_history_finding_fails_the_scan() {
    let dir = repo();
    let root = dir.path();
    let leak = format!("TOKEN={}\n", fake_token());
    commit_file(root, "conf.txt", &leak, "add");
    commit_file(root, "conf.txt", "TOKEN=\n", "remove");

    let out = scan(root, &["--history"]);
    assert!(
        failed(&out),
        "history finding exited 0: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn since_a_tag_scans_the_commits_after_it() {
    let dir = repo();
    let root = dir.path();
    let leak = format!("TOKEN={}\n", fake_token());
    commit_file(root, "old.txt", &leak, "leak before the tag");
    commit_file(root, "old.txt", "TOKEN=\n", "remove it");
    git(root, &["tag", "v1.0.0"]);
    assert!(
        !failed(&scan(root, &["--history", "--since", "v1.0.0"])),
        "a leak before the tag was reported"
    );

    commit_file(root, "new.txt", &leak, "leak after the tag");
    commit_file(root, "new.txt", "TOKEN=\n", "remove it again");
    assert!(
        failed(&scan(root, &["--history", "--since", "v1.0.0"])),
        "a leak after the tag was missed"
    );
}

#[test]
fn since_neither_a_commit_nor_a_date_is_refused() {
    let dir = repo();
    let root = dir.path();
    commit_file(root, "a.txt", "a\n", "seed");

    let out = scan(root, &["--history", "--since", "no-such-ref"]);
    assert!(failed(&out), "an unknown --since value was accepted");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--since"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_history_scan_git_cannot_run_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();

    let out = scan(dir.path(), &["--history"]);
    assert!(
        failed(&out),
        "history scan outside a repository exited 0: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}
