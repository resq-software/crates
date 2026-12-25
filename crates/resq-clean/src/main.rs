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

//! `ResQ` Cleanup-Explorer TUI v2.0
//!
//! Robust visual workspace cleaner.
//! Analyzes build artifacts and gitignored files with interactive deletion.

#![deny(missing_docs)]

use anyhow::{bail, Context, Result};
use clap::Parser;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use resq_tui::crossterm::event::{KeyCode, KeyEventKind};
use resq_tui::ratatui::{
    layout::{Constraint, Layout},
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState},
    Frame,
};
use resq_tui::terminal::TuiApp;
use resq_tui::{self as tui, terminal, Theme};

/// Visual workspace cleaner for `ResQ`.
#[derive(Parser, Debug)]
#[command(
    name = "cleanup-explorer",
    about = "Visual workspace cleaner for the terminal"
)]
struct Args {
    /// Preview what would be deleted without removing anything
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

struct App {
    root: PathBuf,
    entries: Vec<Entry>,
    list_state: ListState,
    theme: Theme,
    dry_run: bool,
    /// Result of the most recent delete pass, shown in the header. `Some(true)`
    /// on the error variant so the header can switch to the warning colour.
    status: Option<(String, bool)>,
}

#[derive(Debug)]
struct Entry {
    path: PathBuf,
    is_dir: bool,
    /// Bytes that deleting this frees, so without what is kept.
    size: u64,
    /// How many environment files and repositories in it stay in place.
    kept: usize,
    selected: bool,
}

impl App {
    fn new(root: PathBuf, dry_run: bool) -> Self {
        Self {
            root,
            entries: Vec::new(),
            list_state: ListState::default(),
            theme: Theme::adaptive(),
            dry_run,
            status: None,
        }
    }

    /// Rescan, returning the refusal text if the scan could not be trusted.
    ///
    /// The caller places it. At startup the refusal is the whole message, but
    /// after a delete it has to be appended to the deletion summary: that
    /// summary carries the removal count and any failed paths, and replacing it
    /// would hide results for work that already happened.
    #[must_use]
    fn scan(&mut self) -> Option<String> {
        match collect_ignored(&self.root) {
            Ok(entries) => {
                self.entries = entries;
                if self.entries.is_empty() {
                    self.list_state.select(None);
                } else {
                    self.list_state.select(Some(0));
                }
                None
            }
            Err(err) => {
                // Fail closed. With no authority on what is tracked there is no
                // safe candidate list, and an empty list that looks like "nothing
                // to clean" is a quieter lie than an error.
                self.entries.clear();
                self.list_state.select(None);
                Some(format!("Cannot determine what is safe to delete - {err}"))
            }
        }
    }

    /// Rescan and show the refusal on its own, for callers with nothing to keep.
    fn scan_and_report(&mut self) {
        if let Some(refusal) = self.scan() {
            self.status = Some((refusal, true));
        }
    }

    fn toggle_selected(&mut self) {
        if let Some(i) = self.list_state.selected() {
            self.entries[i].selected = !self.entries[i].selected;
        }
    }

    fn delete_selected(&mut self) {
        if self.dry_run {
            return;
        }
        let selected: Vec<&Entry> = self.entries.iter().filter(|e| e.selected).collect();
        let count = selected.len();
        let (errors, kept) = delete_entries(&self.root, &selected);
        self.status = Some(if errors.is_empty() {
            let left = if kept > 0 {
                format!(", left {kept} protected in place")
            } else {
                String::new()
            };
            (format!("Deleted {count} item(s){left}"), false)
        } else {
            // Surface (do not swallow) every failed removal; show the first inline.
            let (path, err) = &errors[0];
            (
                format!(
                    "{} of {count} failed — {}: {err}{}",
                    errors.len(),
                    path.display(),
                    if errors.len() > 1 { " (…)" } else { "" }
                ),
                true,
            )
        });
        if let Some(refusal) = self.scan() {
            // Keep the deletion summary; the rescan failing afterwards does not
            // un-delete anything, and the counts are the part worth preserving.
            let summary = self.status.take().map(|(msg, _)| msg);
            self.status = Some(match summary {
                Some(msg) => (format!("{msg} - but {refusal}"), true),
                None => (refusal, true),
            });
        }
    }
}

/// File names that must never be deleted, even when gitignored. Matches `.env`
/// and any `.env.*` variant (`.env.local`, `.env.production`, …) — see
/// resq-clean/CLAUDE.md: "Never delete `.env` files even if they are gitignored."
fn is_protected(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        // As bytes, because a name need not be valid UTF-8.
        let name = name.as_encoded_bytes();
        name == b".env" || name.starts_with(b".env.")
    })
}

/// Whether `path` is the `.git` of a repository: a directory in a clone, a file
/// in a linked worktree or a submodule.
fn is_git_dir(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == ".git")
}

/// The paths directly in `dir`, each with whether it is a directory. A symbolic
/// link is not one: deleting `dir` removes the link, not what it points to.
///
/// `dir` itself must not be a link either. One can take its place while the list
/// is on screen, and reading through it would lead out of the ignored directory.
fn children_of(dir: &Path) -> std::io::Result<Vec<(PathBuf, bool)>> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("no longer a directory"));
    }
    fs::read_dir(dir)?
        .map(|child| child.and_then(|c| Ok((c.path(), c.file_type()?.is_dir()))))
        .collect()
}

/// What deleting an ignored directory would do.
#[derive(Default)]
struct Survey {
    /// Bytes it would free.
    size: u64,
    /// Whether it would remove anything at all.
    removable: bool,
    /// Environment files and repositories that would stay.
    kept: usize,
    /// Whether some of it could not be read.
    unreadable: bool,
}

/// Look through an ignored directory for what must outlive it.
///
/// git names such a directory once and says nothing about what is in it, which
/// can be an environment file, or a repository with its own tracked files and
/// unpushed commits. `git clean` leaves such a repository in place, and so does
/// this.
fn survey(dir: &Path) -> Survey {
    let Ok(children) = children_of(dir) else {
        // Offered all the same, so that the failed removal is reported.
        return Survey {
            removable: true,
            unreadable: true,
            ..Survey::default()
        };
    };
    if children.iter().any(|(path, _)| is_git_dir(path)) {
        return Survey {
            kept: 1,
            ..Survey::default()
        };
    }
    let mut total = Survey {
        removable: children.is_empty(),
        ..Survey::default()
    };
    for (path, is_dir) in children {
        if is_protected(&path) {
            total.kept += 1;
        } else if is_dir {
            let sub = survey(&path);
            total.size += sub.size;
            total.removable |= sub.removable;
            total.kept += sub.kept;
            total.unreadable |= sub.unreadable;
        } else {
            total.size += file_size(&path);
            total.removable = true;
        }
    }
    total
}

/// Size of a regular file. A symbolic link counts as nothing.
fn file_size(path: &Path) -> u64 {
    fs::symlink_metadata(path).map_or(0, |m| if m.is_file() { m.len() } else { 0 })
}

/// Remove what is in `dir` except environment files and repositories, then `dir`
/// itself if nothing is left in it. Returns how many of those stayed.
///
/// This looks at the disk again instead of trusting the scan, because files can
/// appear while the list is on screen.
fn remove_dir_keeping(dir: &Path) -> std::io::Result<usize> {
    let found = survey(dir);
    if found.kept == 0 && !found.unreadable {
        return fs::remove_dir_all(dir).map(|()| 0);
    }
    let children = children_of(dir).map_err(|e| at_path(dir, &e))?;
    if children.iter().any(|(path, _)| is_git_dir(path)) {
        return Ok(1);
    }
    let mut kept = 0;
    for (path, is_dir) in children {
        if is_protected(&path) {
            kept += 1;
        } else if is_dir {
            kept += remove_dir_keeping(&path)?;
        } else {
            fs::remove_file(&path).map_err(|e| at_path(&path, &e))?;
        }
    }
    if kept == 0 {
        fs::remove_dir(dir).map_err(|e| at_path(dir, &e))?;
    }
    Ok(kept)
}

/// `err` with the path it is about, which an `io::Error` does not carry.
fn at_path(path: &Path, err: &std::io::Error) -> std::io::Error {
    std::io::Error::new(err.kind(), format!("{}: {err}", path.display()))
}

/// Environment variables that redirect git at a *different* repository. `-C`
/// does not override them, so a scan run with these inherited would list another
/// repository's ignored paths, which are then resolved against this root - and a
/// file tracked here can be ignored there. Verified: with `GIT_DIR` and
/// `GIT_WORK_TREE` pointing elsewhere, `git -C <root> ls-files` returned the
/// other repository's entries.
const GIT_REDIRECT_VARS: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CEILING_DIRECTORIES",
];

/// `git ls-files` arguments that mean exactly "ignored and not tracked", which is
/// the only set this tool may ever delete. `-z` keeps the output NUL-separated,
/// so a newline inside a path cannot split one entry into two and have half of it
/// resolve to a different file.
const LS_IGNORED: [&str; 5] = [
    "ls-files",
    "--others",
    "--ignored",
    "--exclude-standard",
    "-z",
];

/// Run `git` against `root` with any inherited repository redirection stripped.
fn git_at(root: &Path, args: &[&str]) -> Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(args);
    for var in GIT_REDIRECT_VARS {
        cmd.env_remove(var);
    }
    cmd.output().context(
        "could not run `git`, which resq-clean needs to tell tracked files from ignored ones",
    )
}

/// Split git's NUL-separated output, refusing on any non-UTF-8 path.
///
/// Refusing rather than converting lossily: a mangled path names a different
/// file, and this tool deletes the paths it is handed.
fn split_nul_paths(stdout: &[u8]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut bad = 0usize;
    for raw in stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        match std::str::from_utf8(raw) {
            Ok(s) => out.push(s.to_owned()),
            Err(_) => bad += 1,
        }
    }
    if bad > 0 {
        bail!("{bad} ignored path(s) are not valid UTF-8; refusing to act on a partial list");
    }
    Ok(out)
}

/// Ask git which paths under `root` are ignored *and* untracked.
///
/// Delegating to git instead of matching `.gitignore` by hand is deliberate.
/// The hand-rolled matcher this replaces had two defects, either of which could
/// destroy committed work:
///
/// * It never consulted the index, so a file force-added over an ignore rule
///   (`git add -f keep.log` against `*.log`) was offered for deletion.
/// * It folded every nested `.gitignore` into one matcher rooted at the top of
///   the tree, so a single `.ruff_cache/.gitignore` holding `*` matched the
///   whole repository - ordinary tracked source included, and pre-selected.
///
/// git already knows the index, per-directory scoping, negations,
/// `.git/info/exclude` and the global excludes file. `--others --ignored
/// --exclude-standard` is precisely "ignored and not tracked", which is the
/// only set this tool may ever delete.
///
/// Returns `Err` outside a repository, when git cannot be run, or when git
/// answers for a worktree that does not contain `root`. That is the point:
/// guessing is what produced the defects above.
fn collect_ignored(root: &Path) -> Result<Vec<Entry>> {
    // Confirm git is answering for the worktree that actually contains `root`,
    // not one inherited from the environment.
    let top = git_at(root, &["rev-parse", "--show-toplevel"])?;
    if !top.status.success() {
        bail!(
            "`git ls-files` failed in {}: {}",
            root.display(),
            String::from_utf8_lossy(&top.stderr).trim()
        );
    }
    let toplevel = PathBuf::from(String::from_utf8_lossy(&top.stdout).trim().to_owned());
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let canon_top = toplevel.canonicalize().unwrap_or_else(|_| toplevel.clone());
    if !canon_root.starts_with(&canon_top) {
        bail!(
            "git reports worktree {} which does not contain {}; refusing",
            canon_top.display(),
            canon_root.display()
        );
    }

    let mut args: Vec<&str> = LS_IGNORED.to_vec();
    args.push("--directory");
    let output = git_at(root, &args)?;
    if !output.status.success() {
        bail!(
            "`git ls-files` failed in {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let mut rel = split_nul_paths(&output.stdout)?;

    // When everything under `root` is ignored, `--directory` collapses the scan
    // root itself to `./`. Joining that gives `root/.`, and deleting it empties
    // the directory being scanned. The root is never a deletion target, so ask
    // again without `--directory` and offer its ignored children instead - git
    // is not required to list descendants alongside `./`.
    if rel.iter().any(|r| is_root_entry(r)) {
        let plain = git_at(root, &LS_IGNORED)?;
        if !plain.status.success() {
            bail!(
                "`git ls-files` failed in {}: {}",
                root.display(),
                String::from_utf8_lossy(&plain.stderr).trim()
            );
        }
        rel = split_nul_paths(&plain.stdout)?;
    }

    rel.sort();

    // A directory may only be collapsed when nothing protected sits beneath it.
    // git lists `sub/` *and* `sub/.env`, so suppressing descendants without this
    // check would hide the `.env` from `is_protected` and let `remove_dir_all`
    // take it - breaking the one guarantee this tool makes.
    let mut unsafe_to_collapse: Vec<String> = Vec::new();
    for r in &rel {
        if is_protected(&root.join(r.trim_end_matches('/'))) {
            for anc in ancestors_of(r) {
                if !unsafe_to_collapse.contains(&anc) {
                    unsafe_to_collapse.push(anc);
                }
            }
        }
    }

    let mut entries = Vec::new();
    // `rel` is sorted, so the descendants of a directory are contiguous and
    // immediately follow it. Tracking the one accepted prefix keeps suppression
    // linear; comparing against every directory seen so far made it quadratic.
    let mut accepted_dir: Option<String> = None;

    for r in rel {
        if let Some(d) = &accepted_dir {
            if r.starts_with(d.as_str()) {
                continue;
            }
            accepted_dir = None;
        }
        if is_root_entry(&r) {
            continue;
        }
        let path = root.join(r.trim_end_matches('/'));
        if is_protected(&path) || path.components().any(|c| c.as_os_str() == ".git") {
            continue;
        }
        let is_dir = r.ends_with('/');
        if is_dir && unsafe_to_collapse.contains(&r) {
            // Leave it uncollapsed; its children are judged individually below,
            // and the protected one among them is skipped.
            continue;
        }
        let found = if is_dir {
            accepted_dir = Some(r.clone());
            survey(&path)
        } else {
            Survey {
                size: file_size(&path),
                removable: true,
                ..Survey::default()
            }
        };
        if !found.removable {
            continue; // everything in it is kept
        }
        entries.push(Entry {
            path,
            is_dir,
            size: found.size,
            kept: found.kept,
            selected: true,
        });
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.size));
    Ok(entries)
}

/// Whether git named the scan root itself rather than something beneath it.
fn is_root_entry(rel: &str) -> bool {
    matches!(rel, "./" | "." | "")
}

/// Every directory prefix of `rel`, each with a trailing slash, so they compare
/// directly against the directory entries git reports.
fn ancestors_of(rel: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut acc = String::new();
    let trimmed = rel.trim_end_matches('/');
    let parts: Vec<&str> = trimmed.split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        acc.push_str(part);
        acc.push('/');
        out.push(acc.clone());
    }
    out
}

/// Fail if a folder between `root` and `path` is no longer a folder. A link that
/// took its place while the list was on screen would lead out of the repository.
fn check_parents(root: &Path, path: &Path) -> std::io::Result<()> {
    for dir in path.ancestors().skip(1).take_while(|dir| *dir != root) {
        if !fs::symlink_metadata(dir)?.is_dir() {
            let err = std::io::Error::other("no longer a directory");
            return Err(at_path(dir, &err));
        }
    }
    Ok(())
}

/// Remove the given entries. Returns every failure instead of discarding it, and
/// how many environment files and repositories were left in place.
fn delete_entries(root: &Path, entries: &[&Entry]) -> (Vec<(PathBuf, std::io::Error)>, usize) {
    let mut errors = Vec::new();
    let mut kept = 0;
    for entry in entries {
        let result = check_parents(root, &entry.path).and_then(|()| {
            if entry.is_dir {
                remove_dir_keeping(&entry.path)
            } else {
                fs::remove_file(&entry.path).map(|()| 0)
            }
        });
        match result {
            Ok(left) => kept += left,
            Err(e) => errors.push((entry.path.clone(), e)),
        }
    }
    (errors, kept)
}

impl TuiApp for App {
    fn draw(&mut self, f: &mut Frame) {
        draw_ui(f, self);
    }

    fn handle_key(&mut self, key: resq_tui::crossterm::event::KeyEvent) -> Result<bool> {
        if key.kind != KeyEventKind::Press {
            return Ok(true);
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => Ok(false),
            KeyCode::Char(' ') => {
                self.toggle_selected();
                Ok(true)
            }
            KeyCode::Enter => {
                // Dry-run: nothing to delete, exit as before. Real run: delete,
                // then stay open so the rescan and any surfaced errors are visible
                // (the user quits with q/Esc). Previously this exited immediately,
                // making the post-delete rescan dead work.
                if self.dry_run {
                    return Ok(false);
                }
                self.delete_selected();
                Ok(true)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let i = self.list_state.selected().unwrap_or(0);
                if !self.entries.is_empty() {
                    self.list_state
                        .select(Some((i + 1).min(self.entries.len() - 1)));
                }
                Ok(true)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if !self.entries.is_empty() {
                    let i = self.list_state.selected().unwrap_or(0);
                    self.list_state.select(Some(i.saturating_sub(1)));
                }
                Ok(true)
            }
            _ => Ok(true),
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let root = std::env::current_dir()?;
    let mut app = App::new(root, args.dry_run);
    app.scan_and_report();

    let mut guard = terminal::init()?;
    terminal::run_loop(&mut guard, 100, &mut app)
}

fn draw_ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(f.area());
    let total_size: u64 = app
        .entries
        .iter()
        .filter(|e| e.selected)
        .map(|e| e.size)
        .sum();
    let (subtitle, header_color) = match &app.status {
        Some((msg, is_error)) => (
            msg.clone(),
            if *is_error {
                app.theme.error
            } else {
                app.theme.success
            },
        ),
        None => (
            format!("PENDING: {}", tui::format_bytes(total_size)),
            app.theme.warning,
        ),
    };
    tui::draw_header(
        f,
        chunks[0],
        "Cleanup-Explorer",
        &subtitle,
        header_color,
        None,
        &app.root.to_string_lossy(),
        &app.theme,
    );

    let items: Vec<ListItem> = app
        .entries
        .iter()
        .map(|e| {
            let prefix = if e.selected { " [x] " } else { " [ ] " };
            let icon = if e.is_dir { "📁 " } else { "📄 " };
            let rel_path = e
                .path
                .strip_prefix(&app.root)
                .unwrap_or(&e.path)
                .to_string_lossy();
            ListItem::new(Line::from(vec![
                Span::raw(prefix),
                Span::styled(icon, Style::default().fg(app.theme.primary)),
                Span::raw(format!("{rel_path:<40} ")),
                Span::styled(
                    tui::format_bytes(e.size),
                    Style::default().fg(app.theme.success),
                ),
                Span::styled(
                    if e.kept > 0 {
                        format!("  keeps {}", e.kept)
                    } else {
                        String::new()
                    },
                    Style::default().fg(app.theme.warning),
                ),
            ]))
        })
        .collect();

    let block = Block::default()
        .title(" BUILD ARTIFACTS & IGNORED FILES ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(app.theme.primary));
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(Style::default().bg(app.theme.highlight).bold()),
        chunks[1],
        &mut app.list_state,
    );

    tui::draw_footer(
        f,
        chunks[2],
        &[
            ("Q", "Quit"),
            ("Space", "Toggle"),
            (
                "Enter",
                if app.dry_run {
                    "Dry Run Exit"
                } else {
                    "Delete Selected"
                },
            ),
            ("↑↓", "Navigate"),
        ],
        &app.theme,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;

    /// Build a temp dir tree from (relative path, contents) pairs. A path ending
    /// in `/` is created as a directory. Returns the tempdir (kept alive by caller).
    fn make_tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        for (rel, contents) in files {
            let path = dir.path().join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("mkdir");
            }
            if rel.ends_with('/') {
                fs::create_dir_all(&path).expect("mkdir");
            } else {
                fs::write(&path, contents).expect("write");
            }
        }
        git_init(dir.path());
        dir
    }

    /// `collect_ignored` asks git what is ignored and untracked, so a fixture
    /// without a repository would exercise only the error path.
    fn git_init(root: &Path) {
        run_git(root, &["init", "-q"]);
        run_git(root, &["config", "user.email", "test@example.invalid"]);
        run_git(root, &["config", "user.name", "test"]);
        // Isolate the fixture from whatever the developer has configured
        // globally. Local config wins over global, so these two lines keep the
        // suite deterministic:
        //   * commit.gpgsign=true with no usable signer fails every commit here;
        //   * a global excludes file holding, say, `*.log` would make fixtures
        //     that expect no candidates find one.
        // Production scans deliberately still honour the global excludes file -
        // that is a real part of "what git considers ignored".
        run_git(root, &["config", "commit.gpgsign", "false"]);
        run_git(root, &["config", "tag.gpgsign", "false"]);
        let empty = root.join(".git").join("empty-excludes");
        fs::write(&empty, b"").expect("write excludes");
        run_git(
            root,
            &["config", "core.excludesFile", &empty.display().to_string()],
        );
    }

    fn run_git(root: &Path, args: &[&str]) {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(root).args(args);
        // Set while a git hook runs, these would aim the fixture's commits at
        // the repository being committed.
        for var in GIT_REDIRECT_VARS {
            cmd.env_remove(var);
        }
        let out = cmd.output().expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn collected_names(root: &Path) -> HashSet<String> {
        collect_ignored(root)
            .expect("collect_ignored")
            .into_iter()
            .map(|e| {
                e.path
                    .strip_prefix(root)
                    .unwrap_or(&e.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn env_file_is_never_collected_even_when_gitignored() {
        let dir = make_tree(&[
            (".gitignore", ".env\nbuild/\n"),
            (".env", "SECRET=1"),
            ("build/", ""),
        ]);
        let names = collected_names(dir.path());
        assert!(
            !names.contains(".env"),
            "`.env` must never be a deletion candidate; got {names:?}"
        );
        assert!(
            names.contains("build"),
            "gitignored artifacts must still be collected; got {names:?}"
        );
    }

    #[test]
    fn dotenv_variants_are_protected() {
        let dir = make_tree(&[
            (".gitignore", ".env*\n"),
            (".env", "A=1"),
            (".env.local", "B=2"),
            (".env.production", "C=3"),
        ]);
        let names = collected_names(dir.path());
        assert!(
            names.is_empty(),
            "no `.env*` file may be collected; got {names:?}"
        );
    }

    #[test]
    fn nested_negation_preserves_whitelisted_file() {
        // Root ignores every *.log; a nested rule re-includes keep.log.
        let dir = make_tree(&[
            (".gitignore", "*.log\n"),
            ("sub/.gitignore", "!keep.log\n"),
            ("a.log", "x"),
            ("sub/keep.log", "y"),
        ]);
        let names = collected_names(dir.path());
        assert!(
            names.contains("a.log"),
            "root-ignored a.log should be collected; got {names:?}"
        );
        assert!(
            !names.contains("sub/keep.log"),
            "nested `!keep.log` negation must preserve the file; got {names:?}"
        );
    }

    #[test]
    fn git_internal_files_are_skipped() {
        let dir = make_tree(&[
            (".gitignore", "*.log\n"),
            (".git/config", "[core]"),
            (".git/x.log", "z"),
            ("a.log", "x"),
        ]);
        let names = collected_names(dir.path());
        assert!(
            !names.iter().any(|n| n.starts_with(".git")),
            "`.git` contents must be skipped; got {names:?}"
        );
        assert!(names.contains("a.log"));
    }

    #[test]
    fn no_gitignore_yields_no_candidates() {
        let dir = make_tree(&[("src/main.rs", "fn main() {}"), ("a.log", "x")]);
        assert!(collected_names(dir.path()).is_empty());
    }

    #[test]
    fn dry_run_deletes_nothing() {
        let dir = make_tree(&[(".gitignore", "build/\n"), ("build/artifact.bin", "data")]);
        let mut app = App::new(dir.path().to_path_buf(), true);
        app.scan_and_report();
        assert!(
            !app.entries.is_empty(),
            "should have found the gitignored build/ dir"
        );
        app.delete_selected();
        assert!(
            dir.path().join("build/artifact.bin").exists(),
            "dry-run must not delete anything"
        );
    }

    #[test]
    fn real_delete_removes_selected_and_reports_success() {
        let dir = make_tree(&[
            (".gitignore", "build/\n.env\n"),
            ("build/artifact.bin", "data"),
            (".env", "SECRET=1"),
        ]);
        let mut app = App::new(dir.path().to_path_buf(), false);
        app.scan_and_report();
        app.delete_selected();
        assert!(
            !dir.path().join("build").exists(),
            "selected gitignored dir should be deleted"
        );
        assert!(
            dir.path().join(".env").exists(),
            "protected .env must survive a real delete"
        );
        assert!(
            matches!(app.status, Some((_, false))),
            "successful delete should report a non-error status"
        );
    }

    #[test]
    fn delete_errors_are_surfaced_not_swallowed() {
        // An entry pointing at a path that no longer exists yields an io error
        // that must be reported rather than discarded by `let _ =`.
        let missing = Entry {
            path: PathBuf::from("/nonexistent/resq-clean/definitely/not/here"),
            is_dir: false,
            size: 0,
            kept: 0,
            selected: true,
        };
        let (errors, _) = delete_entries(Path::new("/"), &[&missing]);
        assert_eq!(
            errors.len(),
            1,
            "a failed removal must be returned, not swallowed"
        );
        assert_eq!(errors[0].0, missing.path);
    }
    #[test]
    fn force_added_tracked_file_is_never_offered() {
        // `git add -f` over an ignore rule is the documented way to track a file
        // that matches one. Deleting it loses committed work, so it must not be
        // a candidate however well it matches `.gitignore`.
        let dir = make_tree(&[
            (".gitignore", "*.log\n"),
            ("keep.log", "committed"),
            ("junk.log", "scratch"),
        ]);
        run_git(dir.path(), &["add", "-f", "keep.log", ".gitignore"]);
        run_git(dir.path(), &["commit", "-qm", "init"]);

        let names = collected_names(dir.path());
        assert!(
            !names.contains("keep.log"),
            "force-added tracked file was offered for deletion: {names:?}"
        );
        assert!(
            names.contains("junk.log"),
            "genuinely ignored file should still be offered: {names:?}"
        );
    }

    #[test]
    fn nested_gitignore_patterns_do_not_escape_their_directory() {
        // The regression this guards: every nested `.gitignore` was folded into
        // one matcher rooted at the top, so `*` in a cache directory matched the
        // entire repository and pre-selected tracked source for deletion.
        let dir = make_tree(&[
            (".gitignore", ".ruff_cache/\n"),
            (".ruff_cache/.gitignore", "*\n"),
            (".ruff_cache/blob.bin", "cache"),
            ("src/main.rs", "fn main() {}"),
            ("README.md", "# readme"),
        ]);
        run_git(
            dir.path(),
            &["add", ".gitignore", "src/main.rs", "README.md"],
        );
        run_git(dir.path(), &["commit", "-qm", "init"]);

        let names = collected_names(dir.path());
        for tracked in ["src/main.rs", "README.md", ".gitignore", "src"] {
            assert!(
                !names.contains(tracked),
                "`*` in a nested .gitignore reached {tracked}: {names:?}"
            );
        }
        assert!(
            names.contains(".ruff_cache"),
            "the genuinely ignored directory should be offered: {names:?}"
        );
    }

    #[test]
    fn a_wholly_ignored_directory_is_offered_once_not_with_its_children() {
        let dir = make_tree(&[
            (".gitignore", "node_modules/\n"),
            ("node_modules/pkg/index.js", "dep"),
            ("node_modules/pkg/nested/deep.js", "dep"),
        ]);
        let names = collected_names(dir.path());
        assert!(names.contains("node_modules"), "{names:?}");
        assert_eq!(
            names.len(),
            1,
            "directory and its contents were both listed: {names:?}"
        );
    }

    #[test]
    fn outside_a_repository_it_refuses_rather_than_reporting_nothing() {
        // Reporting an empty list here would read as "nothing to clean" while
        // actually meaning "no idea what is tracked".
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("a.log"), "x").expect("write");
        let err = collect_ignored(dir.path()).expect_err("must refuse outside a repo");
        assert!(
            err.to_string().contains("git ls-files"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn a_directory_holding_a_protected_file_is_not_offered_wholesale() {
        // git reports `sub/` *and* `sub/.env` and `sub/a.log`. Collapsing to the
        // directory and suppressing its descendants would hide the `.env` from
        // the protected check and let remove_dir_all take it - breaking the one
        // guarantee this tool makes. Verified against git 2.56.1.
        let dir = make_tree(&[
            (".gitignore", "*.log\n.env\n"),
            ("sub/a.log", "log"),
            ("sub/.env", "SECRET=1"),
        ]);
        let entries = collect_ignored(dir.path()).expect("scan");
        let names: Vec<String> = entries
            .iter()
            .map(|e| {
                e.path
                    .strip_prefix(dir.path())
                    .unwrap_or(&e.path)
                    .display()
                    .to_string()
            })
            .collect();
        assert!(
            !names.iter().any(|n| n == "sub"),
            "offered the whole directory, which would delete the .env inside it: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n.rsplit('/').next() == Some(".env")),
            ".env was offered for deletion: {names:?}"
        );
        assert!(
            names.iter().any(|n| n.ends_with("a.log")),
            "the safe ignored file should still be offered: {names:?}"
        );
        assert!(dir.path().join("sub/.env").exists());
    }

    #[test]
    fn the_scan_root_is_never_offered_for_deletion() {
        // With every path under the scan root ignored, `--directory` collapses
        // the root itself to `./`. Joining that yields `root/.`, and deleting it
        // empties the directory being scanned - on Linux remove_dir_all wipes the
        // contents and then errors. The root must never be a target; its ignored
        // children are offered instead.
        let dir = make_tree(&[(".gitignore", "sub/\n"), ("sub/a.log", "log")]);
        let root = dir.path().join("sub");
        let entries = collect_ignored(&root).expect("scan");
        assert!(
            !entries.iter().any(|e| e.path == root
                || e.path == root.join(".")
                || e.path.file_name().is_none()),
            "offered the scan root itself: {:?}",
            entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>()
        );
        assert!(
            entries.iter().any(|e| e.path.ends_with("a.log")),
            "should still offer the ignored file inside the root: {:?}",
            entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>()
        );
        assert!(root.exists(), "the scan root must survive");
    }

    #[test]
    fn independent_sibling_directories_are_each_offered() {
        // Descendant suppression tracks one accepted prefix rather than checking
        // every directory seen so far, which keeps it linear. This guards the
        // edge that rewrite could plausibly get wrong: a sibling must not be
        // swallowed by the directory sorted before it.
        let dir = make_tree(&[
            (".gitignore", "alpha/\nalphabet/\nbeta/\n"),
            ("alpha/x", "1"),
            ("alphabet/x", "2"),
            ("beta/x", "3"),
        ]);
        let entries = collect_ignored(dir.path()).expect("scan");
        let mut names: Vec<String> = entries
            .iter()
            .filter_map(|e| e.path.strip_prefix(dir.path()).ok())
            .map(|p| p.display().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["alpha", "alphabet", "beta"],
            "each independent ignored directory should be offered exactly once"
        );
    }

    /// Every file left under `root`, outside its own `.git`.
    fn files_left(root: &Path) -> HashSet<String> {
        let mut left = HashSet::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for child in fs::read_dir(&dir).expect("read_dir") {
                let path = child.expect("child").path();
                if path == root.join(".git") {
                    continue;
                }
                if path.is_dir() {
                    pending.push(path);
                } else {
                    let rel = path.strip_prefix(root).expect("under root");
                    left.insert(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        left
    }

    fn delete_everything_offered(root: &Path) -> App {
        let mut app = App::new(root.to_path_buf(), false);
        app.scan_and_report();
        app.delete_selected();
        app
    }

    #[test]
    fn an_env_file_inside_an_ignored_directory_survives() {
        // git lists `build/` once and says nothing about what is in it.
        let dir = make_tree(&[
            (".gitignore", "build/\n"),
            ("build/a.o", "obj"),
            ("build/.env", "SECRET=1"),
            ("build/deep/er/.env.local", "SECRET=2"),
            ("build/deep/b.o", "obj"),
            ("build/cache/c.o", "obj"),
        ]);
        let entries = collect_ignored(dir.path()).expect("scan");
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].kept, 2);
        assert_eq!(entries[0].size, 9, "what is kept frees nothing");

        let app = delete_everything_offered(dir.path());
        assert_eq!(
            app.status,
            Some((
                "Deleted 1 item(s), left 2 protected in place".to_string(),
                false
            ))
        );
        assert!(
            app.entries.is_empty(),
            "nothing left to delete: {:?}",
            app.entries
        );
        assert!(!dir.path().join("build/cache").exists());
        assert_eq!(
            files_left(dir.path()),
            [".gitignore", "build/.env", "build/deep/er/.env.local"]
                .map(String::from)
                .into()
        );
    }

    #[test]
    fn a_repository_inside_an_ignored_directory_survives_whole() {
        let dir = make_tree(&[
            (".gitignore", "vendor/\nclone/\n"),
            ("vendor/junk.o", "obj"),
            ("vendor/lib/tracked.txt", "committed"),
            ("vendor/lib/target/unpushed.txt", "work"),
            ("clone/tracked.txt", "committed"),
        ]);
        run_git(&dir.path().join("vendor/lib"), &["init", "-q"]);
        run_git(&dir.path().join("clone"), &["init", "-q"]);

        let names = collected_names(dir.path());
        assert_eq!(names, ["vendor"].map(String::from).into());

        delete_everything_offered(dir.path());
        for kept in [
            "vendor/lib/.git/HEAD",
            "vendor/lib/tracked.txt",
            "vendor/lib/target/unpushed.txt",
            "clone/.git/HEAD",
            "clone/tracked.txt",
        ] {
            assert!(dir.path().join(kept).exists(), "{kept} was deleted");
        }
        assert!(!dir.path().join("vendor/junk.o").exists());
    }

    #[test]
    fn a_linked_worktree_inside_an_ignored_directory_survives() {
        // Its `.git` is a file, not a directory.
        let dir = make_tree(&[(".gitignore", ".worktrees/\n"), ("a.txt", "a")]);
        run_git(dir.path(), &["add", ".gitignore", "a.txt"]);
        run_git(dir.path(), &["commit", "-qm", "init"]);
        run_git(
            dir.path(),
            &["worktree", "add", "-q", ".worktrees/one", "-b", "one"],
        );
        fs::write(dir.path().join(".worktrees/one/new.txt"), "work").expect("write");

        assert!(collected_names(dir.path()).is_empty());
        delete_everything_offered(dir.path());
        assert!(dir.path().join(".worktrees/one/new.txt").exists());
    }

    #[test]
    fn a_repository_is_kept_when_the_scan_root_is_ignored() {
        // The listing without `--directory` names the repository, not its files.
        let dir = make_tree(&[
            (".gitignore", "all/\n"),
            ("all/x.o", "obj"),
            ("all/lib/tracked.txt", "committed"),
        ]);
        let root = dir.path().join("all");
        run_git(&root.join("lib"), &["init", "-q"]);
        assert_eq!(collected_names(&root), ["x.o"].map(String::from).into());
    }

    #[test]
    fn an_env_file_that_appears_after_the_scan_survives() {
        let dir = make_tree(&[(".gitignore", "build/\n"), ("build/a.o", "obj")]);
        let mut app = App::new(dir.path().to_path_buf(), false);
        app.scan_and_report();
        assert_eq!(app.entries.len(), 1);
        fs::write(dir.path().join("build/.env"), "SECRET=1").expect("write");

        app.delete_selected();
        assert!(dir.path().join("build/.env").exists());
        assert!(!dir.path().join("build/a.o").exists());
        assert_eq!(
            app.status,
            Some((
                "Deleted 1 item(s), left 1 protected in place".to_string(),
                false
            ))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_replaced_by_a_link_after_the_scan_is_not_followed() {
        let outside = tempfile::tempdir().expect("tempdir");
        for name in [".env", "precious.txt"] {
            fs::write(outside.path().join(name), "mine").expect("write");
        }
        let dir = make_tree(&[
            (".gitignore", "build/\n"),
            ("build/a.o", "obj"),
            ("build/.env", "SECRET=1"),
        ]);
        let mut app = App::new(dir.path().to_path_buf(), false);
        app.scan_and_report();
        let build = dir.path().join("build");
        fs::rename(&build, dir.path().join("moved")).expect("rename");
        std::os::unix::fs::symlink(outside.path(), &build).expect("link");

        app.delete_selected();
        assert!(
            outside.path().join("precious.txt").exists(),
            "followed a link"
        );
        assert!(outside.path().join(".env").exists());
        let (msg, is_error) = app.status.as_ref().expect("status");
        assert!(*is_error, "unexpected status: {msg}");
    }

    #[cfg(unix)]
    #[test]
    fn a_parent_replaced_by_a_link_after_the_scan_is_not_followed() {
        let outside = tempfile::tempdir().expect("tempdir");
        for name in ["build", "web/build"] {
            fs::create_dir_all(outside.path().join(name)).expect("mkdir");
        }
        fs::write(outside.path().join("build/precious.txt"), "mine").expect("write");
        fs::write(outside.path().join("a.log"), "mine").expect("write");
        let dir = make_tree(&[
            (".gitignore", "build/\n*.log\n"),
            ("web/main.js", "source"),
            ("web/build/a.o", "obj"),
            ("web/a.log", "log"),
        ]);
        let mut app = App::new(dir.path().to_path_buf(), false);
        app.scan_and_report();
        assert_eq!(app.entries.len(), 2, "{:?}", app.entries);
        let web = dir.path().join("web");
        fs::rename(&web, dir.path().join("moved")).expect("rename");
        std::os::unix::fs::symlink(outside.path(), &web).expect("link");

        app.delete_selected();
        for name in ["build/precious.txt", "a.log"] {
            assert!(outside.path().join(name).exists(), "deleted {name}");
        }
        let (msg, is_error) = app.status.as_ref().expect("status");
        assert!(
            *is_error && msg.contains("2 of 2"),
            "unexpected status: {msg}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_env_file_whose_name_is_not_utf8_survives() {
        use std::os::unix::ffi::OsStrExt;
        let dir = make_tree(&[(".gitignore", "build/\n"), ("build/a.o", "obj")]);
        let name = std::ffi::OsStr::from_bytes(b".env.\xff");
        let env = dir.path().join("build").join(name);
        fs::write(&env, "SECRET=1").expect("write");
        delete_everything_offered(dir.path());
        assert!(env.exists());
        assert!(!dir.path().join("build/a.o").exists());
    }

    #[test]
    fn empty_directories_go_and_kept_ones_are_not_offered_again() {
        let dir = make_tree(&[
            (".gitignore", "a/\nb/\n"),
            ("a/empty/", ""),
            ("a/x.o", "obj"),
            ("b/deep/.env", "SECRET=1"),
        ]);
        assert_eq!(collected_names(dir.path()), ["a"].map(String::from).into());
        delete_everything_offered(dir.path());
        assert!(!dir.path().join("a").exists());
        assert!(dir.path().join("b/deep/.env").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_an_ignored_directory_is_not_followed() {
        let outside = tempfile::tempdir().expect("tempdir");
        fs::write(outside.path().join(".env"), "SECRET=1").expect("write");
        let dir = make_tree(&[(".gitignore", "build/\n"), ("build/a.o", "obj")]);
        std::os::unix::fs::symlink(outside.path(), dir.path().join("build/link")).expect("link");

        assert_eq!(
            collected_names(dir.path()),
            ["build"].map(String::from).into()
        );
        delete_everything_offered(dir.path());
        assert!(!dir.path().join("build").exists());
        assert!(outside.path().join(".env").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_read_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = make_tree(&[(".gitignore", "data/\n"), ("data/locked/.env", "SECRET=1")]);
        let locked = dir.path().join("data/locked");
        let set_mode = |mode| {
            fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).expect("chmod");
        };
        set_mode(0o000);
        if fs::read_dir(&locked).is_ok() {
            return; // running as root, which can read anything
        }
        let app = delete_everything_offered(dir.path());
        set_mode(0o755);

        let (msg, is_error) = app.status.as_ref().expect("status");
        assert!(
            *is_error && msg.contains("data/locked"),
            "unexpected status: {msg}"
        );
        assert!(locked.join(".env").exists());
    }

    #[test]
    fn scan_surfaces_the_refusal_in_the_header() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = App::new(dir.path().to_path_buf(), true);
        app.scan_and_report();
        assert!(app.entries.is_empty());
        let (msg, is_error) = app.status.as_ref().expect("status set on failure");
        assert!(is_error, "failure must use the warning colour");
        assert!(
            msg.contains("Cannot determine what is safe to delete"),
            "unexpected status: {msg}"
        );
    }
}
