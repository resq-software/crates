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
        .args(["-c", "core.hooksPath=/dev/null", "-c", "merge.ff=true"])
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

/// Lines of 20 characters or fewer used to be printed whole.
#[test]
fn a_short_secret_is_not_printed() {
    // Joined at run time so the source holds no connection string.
    let line = ["mysql://u:", "p@"].concat();
    let dir = repo();
    let root = dir.path();
    commit_file(root, "db.txt", &line, "add");
    let current = scan(root, &["-v"]);
    commit_file(root, "db.txt", "none\n", "remove");
    let history = scan(root, &["--history", "-v"]);
    for out in [current, history] {
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(failed(&out), "not found: {text}");
        assert!(text.contains("db.txt"), "{text}");
        assert!(text.contains("REDACTED"), "{text}");
        assert!(!text.contains("u:p"), "secret printed: {text}");
    }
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

/// Two branches that merge without a conflict, stopped before the merge commit.
fn repo_mid_merge() -> tempfile::TempDir {
    let dir = repo();
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "trunk"]);
    commit_file(root, "a.txt", "a\n", "base");
    git(root, &["checkout", "-q", "-b", "side"]);
    commit_file(root, "side.txt", "side\n", "side");
    git(root, &["checkout", "-q", "trunk"]);
    commit_file(root, "trunk.txt", "trunk\n", "trunk");
    git(root, &["merge", "-q", "--no-commit", "side"]);
    dir
}

/// `git log -p` prints no diff for a merge, so what a conflict resolution
/// added was never looked at.
#[test]
fn a_secret_added_only_in_a_merge_commit_is_found() {
    let dir = repo_mid_merge();
    let root = dir.path();
    let leak = format!("# one\n# two\nTOKEN={}\n", fake_token());
    commit_file(root, "conf.txt", &leak, "merge");
    commit_file(root, "conf.txt", "TOKEN=\n", "remove");

    let out = scan(root, &["--history"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(failed(&out), "the merge was not scanned: {text}");
    assert!(text.contains("conf.txt L3"), "{text}");
}

/// The merge brings the line in, but the branch commit already reports it.
#[test]
fn a_secret_from_a_merged_branch_is_reported_once() {
    let dir = repo();
    let root = dir.path();
    git(root, &["checkout", "-q", "-b", "trunk"]);
    commit_file(root, "a.txt", "a\n", "base");
    git(root, &["checkout", "-q", "-b", "side"]);
    commit_file(
        root,
        "conf.txt",
        &format!("TOKEN={}\n", fake_token()),
        "leak",
    );
    git(root, &["checkout", "-q", "trunk"]);
    commit_file(root, "b.txt", "b\n", "trunk");
    git(root, &["merge", "-q", "--no-edit", "side"]);
    commit_file(root, "conf.txt", "TOKEN=\n", "remove");

    let out = scan(root, &["--history"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(failed(&out), "{text}");
    assert_eq!(text.matches("conf.txt L1").count(), 1, "{text}");
}

/// git stores a stash as a merge commit.
#[test]
fn a_secret_in_a_stash_is_found() {
    let dir = repo();
    let root = dir.path();
    commit_file(root, "conf.txt", "TOKEN=\n", "seed");
    std::fs::write(root.join("conf.txt"), format!("TOKEN={}\n", fake_token())).unwrap();
    git(root, &["stash", "-q"]);

    let assert_found = |which: &str| {
        for args in [&["--history"][..], &["--history", "--since", "1 day ago"]] {
            let out = scan(root, args);
            assert!(
                failed(&out),
                "{which} was not scanned with {args:?}: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
    };
    assert_found("the only stash");

    // `--all` reaches the newest stash alone; the older ones are in its reflog.
    std::fs::write(root.join("conf.txt"), "harmless\n").unwrap();
    git(root, &["stash", "-q"]);
    assert_found("an older stash");
}

#[cfg(unix)]
#[test]
fn a_secret_in_a_file_that_replaced_a_link_is_found() {
    let leak = format!("TOKEN={}\n", fake_token());
    for in_merge in [false, true] {
        let dir = repo_mid_merge();
        let root = dir.path();
        git(root, &["commit", "-q", "-m", "merge"]);
        std::os::unix::fs::symlink("a.txt", root.join("link")).unwrap();
        git(root, &["add", "--", "link"]);
        git(root, &["commit", "-q", "-m", "link"]);
        if in_merge {
            git(root, &["checkout", "-q", "-b", "other"]);
            commit_file(root, "other.txt", "other\n", "other");
            git(root, &["checkout", "-q", "trunk"]);
            commit_file(root, "more.txt", "more\n", "more");
            git(root, &["merge", "-q", "--no-commit", "other"]);
        }
        std::fs::remove_file(root.join("link")).unwrap();
        commit_file(root, "link", &leak, "replace the link");
        commit_file(root, "link", "TOKEN=\n", "remove");

        let out = scan(root, &["--history"]);
        assert!(
            failed(&out),
            "in_merge={in_merge}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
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

/// Writes a leaking `name` and a `.secretsignore`, and stages both.
fn staged_leak(name: &str, ignore: &str) -> tempfile::TempDir {
    let dir = repo();
    std::fs::write(dir.path().join(name), format!("TOKEN={}\n", fake_token())).unwrap();
    std::fs::write(dir.path().join(".secretsignore"), ignore).unwrap();
    git(dir.path(), &["add", "-A"]);
    dir
}

#[test]
fn a_scoped_allowlist_entry_needs_both_the_path_and_the_pattern() {
    let token = fake_token();
    for (ignore, clean) in [
        (format!("conf.txt::{token}\n"), true),
        ("conf.txt::TOKEN=ghp_\n".to_string(), true),
        (format!("other.txt::{token}\n"), false),
        ("conf.txt::not-in-the-line\n".to_string(), false),
        // Half an entry is not a wildcard.
        ("conf.txt::\n".to_string(), false),
        ("::TOKEN\n".to_string(), false),
        // Bare entries match the line or the path, as before.
        (format!("{token}\n"), true),
        ("conf.txt\n".to_string(), true),
    ] {
        let dir = staged_leak("conf.txt", &ignore);
        for mode in ["--staged", "--git-only"] {
            let out = scan(dir.path(), &[mode]);
            assert_eq!(!failed(&out), clean, "{mode} with {ignore:?}: {out:?}");
        }
    }
}

#[test]
fn a_scoped_allowlist_entry_covers_history_too() {
    let leak = format!("TOKEN={}\n", fake_token());
    for (ignore, clean) in [
        ("conf file.txt::TOKEN=ghp_\n", true),
        ("other.txt::TOKEN=ghp_\n", false),
    ] {
        let dir = repo();
        let root = dir.path();
        commit_file(root, ".secretsignore", ignore, "allowlist");
        commit_file(root, "conf file.txt", &leak, "add");
        commit_file(root, "conf file.txt", "TOKEN=\n", "remove");
        let out = scan(root, &["--history"]);
        assert_eq!(!failed(&out), clean, "{ignore:?}: {out:?}");
    }
}

#[test]
fn the_allowlist_file_in_use_is_not_scanned() {
    // A comment is not an entry, so nothing else would excuse this line.
    let note = format!("# false positive: TOKEN={}\n", fake_token());
    let dir = repo();
    let root = dir.path();
    commit_file(root, ".secretsignore", &note, "allowlist");
    for args in [&["--git-only"][..], &["--history"], &[]] {
        assert!(!failed(&scan(root, args)), "{args:?}");
    }

    // Only the file in use: with another allowlist it is an ordinary file, and
    // so is a file of the same name elsewhere.
    commit_file(root, "allow.txt", "unrelated\n", "another allowlist");
    let other = root.join("allow.txt");
    let other = other.to_str().unwrap();
    assert!(failed(&scan(root, &["--git-only", "--allowlist", other])));
    std::fs::create_dir(root.join("sub")).unwrap();
    commit_file(root, "sub/.secretsignore", &note, "nested");
    assert!(failed(&scan(root, &["--git-only"])));
}

#[test]
fn history_scan_reads_added_lines_that_start_with_plus_signs() {
    let dir = repo();
    let root = dir.path();
    commit_file(root, "a.txt", &format!("++TOKEN={}\n", fake_token()), "add");
    commit_file(root, "a.txt", "\n", "remove");
    assert!(failed(&scan(root, &["--history"])));
}

#[test]
fn a_content_entry_holding_colons_is_not_a_path_rule() {
    for (entry, dir_name, tail) in [
        ("crate::dummy", "crates", "// dummy"),
        ("std::env::var", "mystd", "// env::var"),
        ("Type::from(", "Type", "// from("),
    ] {
        let dir = repo();
        let root = dir.path();
        std::fs::create_dir(root.join(dir_name)).unwrap();
        std::fs::write(
            root.join(dir_name).join("prod.rs"),
            format!("TOKEN={} {tail}\n", fake_token()),
        )
        .unwrap();
        std::fs::write(root.join(".secretsignore"), format!("{entry}\n")).unwrap();
        git(root, &["add", "-A"]);
        let out = scan(root, &["--git-only"]);
        assert!(failed(&out), "{entry} hid a token: {out:?}");
    }
    // A file name without a dot still works as the path.
    let dir = staged_leak("Makefile", "Makefile::TOKEN=ghp_\n");
    assert!(!failed(&scan(dir.path(), &["--git-only"])));
}

#[test]
fn history_paths_are_relative_to_the_scanned_directory() {
    let note = format!("# false positive: TOKEN={}\n", fake_token());
    let dir = repo();
    let top = dir.path();
    let sub = top.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("package.json"), "{}\n").unwrap();
    // The allowlist in use, and a file it excuses by a path below `sub`.
    let allow = format!("{note}./a.txt::x\nconf.txt::TOKEN=ghp_\n");
    commit_file(top, "sub/.secretsignore", &allow, "allowlist");
    commit_file(top, "sub/conf.txt", &note, "add");
    let out = scan(&sub, &["--history"]);
    assert!(!failed(&out), "{out:?}");

    // The file of the same name above it is not in use.
    commit_file(top, ".secretsignore", &note, "leak above");
    commit_file(top, ".secretsignore", "\n", "remove");
    let out = scan(&sub, &["--history"]);
    assert!(failed(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("../.secretsignore"),
        "finding does not name its file: {out:?}"
    );
}

#[test]
fn history_scan_does_not_depend_on_the_users_git_config() {
    let leak = format!("TOKEN={}\n", fake_token());
    for (key, value) in [
        ("color.ui", "always"),
        ("color.diff", "always"),
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.relative", "true"),
        ("log.showRoot", "false"),
    ] {
        let dir = repo();
        let root = dir.path();
        git(root, &["config", key, value]);
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("package.json"), "{}\n").unwrap();
        // The leak is in the first commit.
        commit_file(root, "sub/conf.txt", &leak, "add");
        commit_file(root, "sub/conf.txt", "TOKEN=\n", "remove");
        for from in [root, &sub] {
            let out = scan(from, &["--history"]);
            assert!(failed(&out), "{key}={value}");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(!stdout.contains("../"), "{key}={value}: {stdout}");
        }
        commit_file(root, "sub/.secretsignore", "conf.txt::TOKEN\n", "allow");
        assert!(!failed(&scan(&sub, &["--history"])), "{key}={value}");
    }
}

#[test]
fn a_history_finding_names_the_line_in_its_file() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "1\n2\n3\n4\n5\n").unwrap();
    std::fs::write(root.join("b.txt"), "1\n2\n3\n4\n5\n6\n7\n8\n9\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "seed"]);
    std::fs::write(root.join("a.txt"), "1\n2\n3\n4\n5\n6\n").unwrap();
    let body = format!("new\n1\n2\n3\n4\n5\n6\n7\nTOKEN={}\n9\n", fake_token());
    commit_file(root, "a.txt", "1\n2\n3\n4\n5\n6\n", "more");
    commit_file(root, "b.txt", &body, "leak");
    let out = scan(root, &["--history"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("b.txt L9:"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn a_linked_allowlist_does_not_hide_the_file_it_points_to() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("prod.env"), format!("# TOKEN={}\n", fake_token())).unwrap();
    std::os::unix::fs::symlink("prod.env", root.join(".secretsignore")).unwrap();
    git(root, &["add", "-A"]);
    assert!(failed(&scan(root, &["--git-only"])));
}
