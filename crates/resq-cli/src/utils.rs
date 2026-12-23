/*
 * Copyright 2026 ResQ Systems, Inc.
 * SPDX-License-Identifier: Apache-2.0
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

// Utility functions for the ResQ CLI.
//
// Provides common functions for path resolution, project detection,
// and other shared functionality.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Markers that indicate the root of the project
const ROOT_MARKERS: &[&str] = &[
    "resQ.sln",
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    ".git",
];

/// Finds the project root by climbing up the directory tree from the CWD.
/// Returns the current directory if no root marker is found.
#[must_use]
pub fn find_project_root() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    for ancestor in cwd.ancestors() {
        for marker in ROOT_MARKERS {
            if ancestor.join(marker).exists() {
                return ancestor.to_path_buf();
            }
        }
    }

    cwd
}

/// `--diff-filter` for every staged path whose content a check must read:
/// added, copied, modified, renamed and type-changed. An edited rename has
/// status `R`, so a filter without it drops the file from every check.
pub(crate) const STAGED_CONTENT: &[&str] = &["--diff-filter=ACMRT"];

/// Staged paths relative to the repository root, or `None` when git fails.
///
/// `-z` keeps a non-ASCII name as it is; without it git quotes the name and
/// the path no longer matches the file. `--no-relative` because the
/// `diff.relative` setting would drop files outside `dir`. `filter` holds the `--diff-filter`
/// and rename-detection flags.
pub(crate) fn staged_paths(dir: &Path, filter: &[&str]) -> Option<Vec<String>> {
    let output = Command::new("git")
        .args(["diff", "--cached", "--no-relative", "--name-only", "-z"])
        .args(filter)
        .current_dir(dir)
        .output()
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(String::from)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn staged_paths_see_an_edited_rename_and_a_non_ascii_name() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        fs::write(root.join("old.txt"), test_git::body())?;
        test_git::run(root, &["add", "--", "old.txt"])?;
        test_git::run(root, &["commit", "-q", "-m", "seed"])?;
        test_git::run(root, &["mv", "old.txt", "new.txt"])?;
        fs::write(root.join("new.txt"), format!("{}added\n", test_git::body()))?;
        fs::write(root.join("é.txt"), "x\n")?;
        test_git::run(root, &["add", "--", "new.txt", "é.txt"])?;

        let seen = staged_paths(root, STAGED_CONTENT).unwrap_or_default();
        assert!(
            seen.iter().any(|p| p == "new.txt"),
            "edited rename missing: {seen:?}"
        );
        assert!(
            seen.iter().any(|p| p == "é.txt"),
            "non-ASCII name missing: {seen:?}"
        );
        let without_renames = staged_paths(root, &["--diff-filter=ACM"]).unwrap_or_default();
        assert!(
            !without_renames.iter().any(|p| p == "new.txt"),
            "the rename was not detected, so this test proves nothing"
        );
        Ok(())
    }

    #[test]
    fn staged_paths_ignore_the_diff_relative_setting() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        test_git::run(root, &["config", "diff.relative", "true"])?;
        fs::create_dir(root.join("sub"))?;
        fs::write(root.join("top.txt"), "x\n")?;
        fs::write(root.join("sub/a.txt"), "x\n")?;
        test_git::run(root, &["add", "-A"])?;

        let seen = staged_paths(&root.join("sub"), STAGED_CONTENT).unwrap_or_default();
        assert_eq!(seen, ["sub/a.txt", "top.txt"]);
        Ok(())
    }

    #[test]
    fn test_find_project_root() -> anyhow::Result<()> {
        let dir = tempdir()?;
        let root = dir.path();

        // Create a marker file
        fs::write(root.join("resQ.sln"), "")?;

        // Create a subdirectory
        let sub = root.join("a/b/c");
        fs::create_dir_all(&sub)?;

        // Save current CWD to restore later
        let original_cwd = env::current_dir()?;

        // Change CWD to sub
        env::set_current_dir(&sub)?;

        let found_root = find_project_root();

        // Restore CWD
        env::set_current_dir(original_cwd)?;

        assert_eq!(found_root.canonicalize()?, root.canonicalize()?);
        Ok(())
    }
}

/// Git helpers for tests that build a throwaway repository.
#[cfg(test)]
pub(crate) mod test_git {
    use std::path::Path;
    use std::process::{Command, Stdio};

    /// Whether git variables inherited from a running hook would point git at
    /// the repository being committed instead of the test's own.
    pub(crate) fn runs_under_a_git_hook() -> bool {
        ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"]
            .iter()
            .any(|var| std::env::var_os(var).is_some())
    }

    /// Runs git in `dir` without signing and with a fixed identity. A new
    /// repository has only inactive sample hooks.
    pub(crate) fn run(dir: &Path, args: &[&str]) -> anyhow::Result<()> {
        let status = Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        anyhow::ensure!(status.success(), "git {args:?} failed");
        Ok(())
    }

    /// A new repository that detects renames whatever the global config says.
    pub(crate) fn init(dir: &Path) -> anyhow::Result<()> {
        run(dir, &["init", "-q"])?;
        run(dir, &["config", "diff.renames", "true"])
    }

    /// Twelve lines, so a rename with one more line is still detected as one.
    pub(crate) fn body() -> String {
        (1..=12).fold(String::new(), |mut body, n| {
            body.push_str("line ");
            body.push_str(&n.to_string());
            body.push('\n');
            body
        })
    }
}
