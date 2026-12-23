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

//! Unified pre-commit hook logic with an optimized ratatui TUI.

use anyhow::{bail, Result};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
    ExecutableCommand,
};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};
use resq_tui::{self as tui, Theme};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

// ── CLI Args ─────────────────────────────────────────────────────────────────

/// Run all pre-commit checks with TUI progress output.
#[derive(clap::Args, Debug)]
pub struct PreCommitArgs {
    /// Project root (defaults to auto-detected)
    #[arg(long, default_value = ".")]
    pub root: PathBuf,

    /// Skip security audit (osv-scanner + npm audit-ci)
    #[arg(long)]
    pub skip_audit: bool,

    /// Skip formatting step
    #[arg(long)]
    pub skip_format: bool,

    /// Skip changeset/versioning prompt
    #[arg(long)]
    pub skip_versioning: bool,

    /// Maximum file size in bytes (default: 10 MiB)
    #[arg(long, default_value_t = 10_485_760)]
    pub max_file_size: u64,

    /// Disable TUI (plain output for CI or piped stderr)
    #[arg(long)]
    pub no_tui: bool,
}

// ── Step tracking ────────────────────────────────────────────────────────────

/// The status of a pre-commit step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepStatus {
    Pending,
    Running,
    Pass,
    Warn,
    Skip,
    Fail,
}

impl StepStatus {
    fn icon(self) -> &'static str {
        match self {
            Self::Pending => "○",
            Self::Running => "●",
            Self::Pass => "✅",
            Self::Warn => "⚠️ ",
            Self::Skip => "⏭️ ",
            Self::Fail => "❌",
        }
    }

    fn color(self, theme: &Theme) -> Color {
        match self {
            Self::Pending => theme.inactive,
            Self::Running => theme.primary,
            Self::Pass => theme.success,
            Self::Warn => theme.warning,
            Self::Skip => theme.inactive,
            Self::Fail => theme.error,
        }
    }

    fn is_terminal(self) -> bool {
        matches!(self, Self::Pass | Self::Warn | Self::Skip | Self::Fail)
    }
}

/// Visible state for one step in the TUI.
#[derive(Debug, Clone)]
struct StepState {
    name: String,
    emoji: String,
    status: StepStatus,
    detail: Option<String>,
    sub_lines: Vec<String>,
    elapsed: Option<Duration>,
    is_formatter: bool,
    is_versioning: bool,
}

/// Message sent from the worker thread to the TUI render loop.
#[derive(Debug)]
enum StepMsg {
    Started(usize),
    Finished(usize, StepStatus, Option<String>, Vec<String>, Duration),
    Output(usize, String),
    PromptChangeset(usize),
    AllDone,
}

#[derive(Debug)]
enum ChangesetResponse {
    Patch,
    Minor,
    Major,
    None,
}

impl ChangesetResponse {
    /// The `--bump` value for `resq version add`, or `None` for no changeset.
    fn bump(&self) -> Option<&'static str> {
        match self {
            Self::Patch => Some("patch"),
            Self::Minor => Some("minor"),
            Self::Major => Some("major"),
            Self::None => None,
        }
    }
}

// ── TUI Application State ────────────────────────────────────────────────────

struct App {
    steps: Vec<StepState>,
    start_time: Instant,
    done: bool,
    aborted: bool,
    spinner_tick: usize,
    scroll_offset: usize,
    theme: Theme,

    // Versioning Prompt State
    prompting_idx: Option<usize>,
    changeset_selector: usize, // 0: none, 1: patch, 2: minor, 3: major
    changeset_message: String,
    entering_message: bool,
}

impl App {
    fn new(steps: Vec<StepState>) -> Self {
        Self {
            steps,
            start_time: Instant::now(),
            done: false,
            aborted: false,
            spinner_tick: 0,
            scroll_offset: 0,
            theme: Theme::adaptive(),
            prompting_idx: None,
            changeset_selector: 0,
            changeset_message: String::new(),
            entering_message: false,
        }
    }

    fn apply(&mut self, msg: StepMsg) {
        match msg {
            StepMsg::Started(i) => {
                if let Some(s) = self.steps.get_mut(i) {
                    s.status = StepStatus::Running;
                }
            }
            StepMsg::Finished(i, status, detail, sub_lines, elapsed) => {
                if let Some(s) = self.steps.get_mut(i) {
                    s.status = status;
                    s.detail = detail;
                    s.sub_lines = sub_lines;
                    s.elapsed = Some(elapsed);
                }
            }
            StepMsg::Output(i, line) => {
                if let Some(s) = self.steps.get_mut(i) {
                    if s.sub_lines.len() > 10 {
                        s.sub_lines.remove(0);
                    }
                    s.sub_lines.push(line);
                }
            }
            StepMsg::PromptChangeset(i) => {
                self.prompting_idx = Some(i);
                if let Some(s) = self.steps.get_mut(i) {
                    s.status = StepStatus::Running;
                }
            }
            StepMsg::AllDone => {
                self.done = true;
            }
        }
    }

    /// Takes the user's answer to the changeset prompt and dismisses it.
    ///
    /// Dismissing here, rather than when the worker's `Finished` arrives, means
    /// an Enter pressed in between cannot record a second changeset.
    fn answer_prompt(&mut self) -> ChangesetResponse {
        self.prompting_idx = None;
        match self.changeset_selector {
            1 => ChangesetResponse::Patch,
            2 => ChangesetResponse::Minor,
            3 => ChangesetResponse::Major,
            _ => ChangesetResponse::None,
        }
    }

    /// Whether the dashboard may close without a key press: the worker is done,
    /// nobody aborted, and no prompt is still waiting for an answer.
    fn can_auto_exit(&self) -> bool {
        self.done && !self.aborted && self.prompting_idx.is_none()
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        let mut p = 0;
        let mut f = 0;
        let mut w = 0;
        let mut s = 0;
        for step in &self.steps {
            match step.status {
                StepStatus::Pass => p += 1,
                StepStatus::Fail => f += 1,
                StepStatus::Warn => w += 1,
                StepStatus::Skip => s += 1,
                _ => {}
            }
        }
        (p, f, w, s)
    }
}

// ── TUI Rendering ────────────────────────────────────────────────────────────

fn draw(frame: &mut Frame, app: &App) {
    let size = frame.area();
    let chunks = Layout::vertical([
        Constraint::Length(3), // Header
        Constraint::Min(5),    // Steps
        Constraint::Length(3), // Footer
    ])
    .split(size);

    draw_header(frame, chunks[0], app);
    draw_steps(frame, chunks[1], app);
    draw_footer(frame, chunks[2], app);

    if app.prompting_idx.is_some() {
        draw_prompt(frame, size, app);
    }
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let (pass, fail, _warn, _skip) = app.counts();
    let status_text = if app.done {
        if fail > 0 {
            format!("FAILED ({fail} ERROR)")
        } else {
            format!("PASSED ({pass} OK)")
        }
    } else if app.prompting_idx.is_some() {
        "WAITING FOR INPUT".to_string()
    } else {
        let done = app.steps.iter().filter(|s| s.status.is_terminal()).count();
        format!("RUNNING ({done}/{})", app.steps.len())
    };

    let status_color = if app.done {
        if fail > 0 {
            app.theme.error
        } else {
            app.theme.success
        }
    } else {
        app.theme.warning
    };

    tui::draw_header(
        frame,
        area,
        "Pre-commit",
        &status_text,
        status_color,
        None,
        &format!("{}s", app.start_time.elapsed().as_secs()),
        &app.theme,
    );
}

fn draw_steps(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(app.theme.inactive))
        .title(" Verification Pipeline ");

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines = Vec::new();
    let mut saw_formatter = false;
    let mut saw_versioning = false;

    for step in &app.steps {
        if step.is_formatter && !saw_formatter {
            saw_formatter = true;
            lines.push(Line::from(
                "  ── Formatters ──────────────────────────────────────────".fg(app.theme.inactive),
            ));
        }
        if step.is_versioning && !saw_versioning {
            saw_versioning = true;
            lines.push(Line::from(
                "  ── Versioning ──────────────────────────────────────────".fg(app.theme.inactive),
            ));
        }

        let spinner = tui::SPINNER_FRAMES[app.spinner_tick % tui::SPINNER_FRAMES.len()];
        let icon = if step.status == StepStatus::Running {
            spinner
        } else {
            step.status.icon()
        };

        let mut spans = vec![
            Span::raw("  "),
            Span::styled(
                format!("{icon} "),
                Style::default().fg(step.status.color(&app.theme)),
            ),
            Span::styled(format!("{} ", step.emoji), Style::default()),
            Span::styled(
                step.name.clone(),
                Style::default().fg(if step.status == StepStatus::Pending {
                    app.theme.inactive
                } else {
                    app.theme.fg
                }),
            ),
        ];

        if let Some(ref d) = step.detail {
            spans.push(Span::raw(format!(" {d}")).fg(app.theme.inactive));
        }

        lines.push(Line::from(spans));

        if (step.status == StepStatus::Running
            || step.status == StepStatus::Fail
            || step.status == StepStatus::Warn)
            && !step.sub_lines.is_empty()
        {
            for sub in step.sub_lines.iter().rev().take(3).rev() {
                lines.push(Line::from(
                    format!("       └─ {sub}").fg(app.theme.inactive),
                ));
            }
        }
    }

    frame.render_widget(
        Paragraph::new(lines).scroll((app.scroll_offset as u16, 0)),
        inner,
    );
}

fn draw_prompt(frame: &mut Frame, area: Rect, app: &App) {
    let prompt_area = tui::centered_rect(60, 40, area);
    frame.render_widget(ratatui::widgets::Clear, prompt_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(app.theme.primary))
        .title(" Version Bump Intent ")
        .bg(Color::Black);

    let inner = block.inner(prompt_area);
    frame.render_widget(block, prompt_area);

    let chunks = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(3),
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Min(1),
    ])
    .split(inner);

    frame.render_widget(
        Paragraph::new("Does this change require a version bump?").bold(),
        chunks[0],
    );

    let options = [" None ", " Patch ", " Minor ", " Major "];
    let spans: Vec<Span> = options
        .iter()
        .enumerate()
        .map(|(i, &opt)| {
            if i == app.changeset_selector {
                Span::styled(
                    opt,
                    Style::default()
                        .bg(app.theme.primary)
                        .fg(app.theme.bg)
                        .bold(),
                )
            } else {
                Span::raw(opt).fg(app.theme.fg)
            }
        })
        .collect();

    frame.render_widget(Paragraph::new(Line::from(spans)), chunks[1]);

    if app.changeset_selector > 0 {
        let msg_style = if app.entering_message {
            app.theme.primary
        } else {
            app.theme.inactive
        };
        let msg_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(msg_style))
            .title(" Change Summary ");
        let msg = if app.changeset_message.is_empty() && !app.entering_message {
            "Press 'm' to add a summary..."
        } else {
            &app.changeset_message
        };
        frame.render_widget(Paragraph::new(msg).block(msg_block), chunks[3]);
    }

    let help = if app.entering_message {
        "Enter: confirm, Esc: cancel"
    } else {
        "←/→ Select, 'm' Message, Enter: Commit, Esc: Abort"
    };
    frame.render_widget(Paragraph::new(help).fg(app.theme.inactive), chunks[4]);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let keys = if app.done {
        vec![("Enter", "Exit"), ("q", "Quit")]
    } else if app.prompting_idx.is_some() {
        vec![("Enter", "Confirm"), ("Esc", "Abort")]
    } else {
        vec![("q", "Abort"), ("↑/↓", "Scroll")]
    };
    tui::draw_footer(frame, area, &keys, &app.theme);
}

// ── Logic Helpers ────────────────────────────────────────────────────────────

/// Staged additions, copies, modifications, renames and type changes, optionally
/// narrowed by extension.
///
/// An empty `exts` means every staged file, for a step that decides per file what
/// it can handle rather than being told in advance.
fn staged_files(exts: &[&str]) -> Vec<String> {
    staged_files_in(Path::new("."), exts)
}

/// [`staged_files`] for the repository at `root`.
///
/// A staged symlink is left out: its content is a path, and the copyright
/// and format steps would write through it to a file that may lie outside
/// the repository. A submodule is left out because a step that re-adds it
/// would change the commit it points to, and a file that sparse checkout keeps
/// off the disk because there is nothing to rewrite.
fn staged_files_in(root: &Path, exts: &[&str]) -> Vec<String> {
    crate::utils::staged_paths(root, crate::utils::STAGED_CONTENT)
        .unwrap_or_default()
        .into_iter()
        .filter(|f| exts.is_empty() || exts.iter().any(|ext| f.ends_with(ext)))
        .filter(|f| !is_vendored(f))
        .filter(|f| match std::fs::symlink_metadata(root.join(f)) {
            Ok(meta) if meta.is_dir() => !is_submodule(root, f),
            Ok(meta) => meta.is_file(),
            Err(_) => !is_skip_worktree(root, f),
        })
        .collect()
}

/// What `git ls-files <flag>` prints for the index entry of `file`, or nothing
/// when git fails.
fn index_entry(root: &Path, flag: &str, file: &str) -> Vec<u8> {
    Command::new("git")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(["ls-files", flag, "-z", "--", file])
        .current_dir(root)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map_or_else(Vec::new, |out| out.stdout)
}

/// Whether the index marks `file` skip-worktree, as sparse checkout does. The
/// tag is lower case when the entry is assume-unchanged as well.
fn is_skip_worktree(root: &Path, file: &str) -> bool {
    matches!(index_entry(root, "-v", file).first(), Some(b'S' | b's'))
}

/// Whether the index holds `file` as a submodule. A directory on disk does not
/// tell: it may have replaced a staged file.
fn is_submodule(root: &Path, file: &str) -> bool {
    index_entry(root, "-s", file).starts_with(b"160000 ")
}

/// Whether a repo-relative path lies under a `vendor` directory.
///
/// Compared per path component. A `contains("/vendor/")` test misses
/// `vendor/foo.rs` at the repository root — the leading slash is never there —
/// and would also match a `my-vendor-lib/` directory that is nothing of the kind.
fn is_vendored(path: &str) -> bool {
    path.split('/').any(|component| component == "vendor")
}

fn restage(root: &Path, files: &[String]) {
    if !files.is_empty() {
        // `--` because a path is not an option. Without it `git add` reads a file
        // named `-A` as the flag of that name and stages the entire worktree,
        // which is the failure this step exists to prevent. Literal pathspecs
        // for the same reason: a file named `a*.rs` must not stage `ab.rs`.
        let _ = Command::new("git")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .arg("add")
            .arg("--")
            .args(files)
            .current_dir(root)
            .status();
    }
}

/// Whether the hook runs on git's temporary index for a path-limited commit
/// (`git commit -- <path>` or `-o`). Git names that index `next-index-<pid>.lock`;
/// a plain, `-a` or `-i` commit uses the real index or its lock.
fn is_path_limited_commit(index_file: Option<&OsStr>) -> bool {
    index_file
        .and_then(|file| Path::new(file).file_name())
        .is_some_and(|name| name.to_string_lossy().starts_with("next-index"))
}

/// The paths in `files` that also have unstaged changes, or `None` when git
/// cannot tell. Edits inside a submodule do not count: neither `git add` nor
/// `git stash` in this repository would clear them.
fn partly_staged(root: &Path, files: &[String]) -> Option<Vec<String>> {
    if files.is_empty() {
        return Some(vec![]);
    }
    let output = Command::new("git")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(["diff", "--no-relative", "--ignore-submodules=dirty"])
        .args(["--name-only", "-z", "--"])
        .args(files)
        .current_dir(root)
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

/// The paths in `files` that git does not compare with the working tree
/// (assume-unchanged or skip-worktree), or `None` when git cannot tell.
/// `git diff` and `git add` both pass over such a file, so a rewrite would
/// land in the working tree while the commit keeps the old copy.
fn not_compared(root: &Path, files: &[String]) -> Option<Vec<String>> {
    let output = Command::new("git")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(["ls-files", "-v", "-z", "--"])
        .args(files)
        .current_dir(root)
        .output()
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter_map(|entry| entry.split_once(' '))
            // `ls-files -v` tags an assume-unchanged entry in lower case and a
            // skip-worktree entry `S`.
            .filter(|(tag, _)| tag.chars().all(|c| c.is_ascii_lowercase()) || *tag == "S")
            .map(|(_, path)| path.to_string())
            .collect()
    })
}

/// A write step re-adds whole files after rewriting them. On a partly staged
/// file that sweeps the unstaged changes into the commit. On a path-limited
/// commit it updates only git's temporary index, so the real index keeps the
/// unformatted copy. Either way the step refuses before it writes anything.
fn refuse_restage(root: &Path, files: &[String], index_file: Option<&OsStr>) -> Option<StepResult> {
    if files.is_empty() {
        return None;
    }
    if is_path_limited_commit(index_file) {
        return Some(StepResult {
            status: StepStatus::Fail,
            detail: Some("path-limited commit".into()),
            sub_lines: vec![
                "git add the files, check that git diff --cached holds only what this commit should, then run git commit without paths."
                    .into(),
            ],
        });
    }
    match not_compared(root, files) {
        Some(hidden) if hidden.is_empty() => {}
        Some(hidden) => {
            let mut sub_lines: Vec<String> = hidden
                .iter()
                .map(|f| format!("not compared: {f}"))
                .collect();
            sub_lines.push(
                "Clear the flag (git update-index --no-assume-unchanged / --no-skip-worktree), then commit again."
                    .to_string(),
            );
            return Some(StepResult {
                status: StepStatus::Fail,
                detail: Some(format!("{} file(s) git does not compare", hidden.len())),
                sub_lines,
            });
        }
        None => {
            return Some(StepResult {
                status: StepStatus::Fail,
                detail: Some("could not check the index flags of staged files".into()),
                sub_lines: vec![],
            })
        }
    }
    let partly = match partly_staged(root, files) {
        Some(partly) if partly.is_empty() => return None,
        Some(partly) => partly,
        None => {
            return Some(StepResult {
                status: StepStatus::Fail,
                detail: Some("could not check for partly staged files".into()),
                sub_lines: vec![],
            })
        }
    };
    // The advice goes last: the dashboard shows only the last three lines.
    let mut sub_lines: Vec<String> = partly
        .iter()
        .map(|f| format!("partly staged: {f}"))
        .collect();
    sub_lines.push(partly_staged_advice(root).to_string());
    Some(StepResult {
        status: StepStatus::Fail,
        detail: Some(format!("{} partly staged file(s)", partly.len())),
        sub_lines,
    })
}

/// How to get past a partly staged file. `git stash` resets the repository
/// state, so during a merge, cherry-pick or revert it would drop that operation
/// and the next commit would be an ordinary one. The advice there is to copy the
/// file, not to save a patch: git writes no usable patch for a binary file or
/// through an external diff tool.
fn partly_staged_advice(root: &Path) -> &'static str {
    let in_progress = [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "SQUASH_MSG",
    ]
    .iter()
    .any(|name| git_state_exists(root, name));
    if in_progress {
        "Stage the whole file, or copy the file elsewhere, git restore it, commit, and copy it back. Do not stash: it drops the merge, cherry-pick or revert in progress."
    } else {
        "Stage the whole file, or set the rest aside (git stash push --keep-index; popping it can conflict), then commit again."
    }
}

/// Whether git's own directory holds the state file `name`. Git resolves the
/// path because a linked worktree keeps its own copy.
fn git_state_exists(root: &Path, name: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--git-path", name])
        .current_dir(root)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .is_some_and(|out| {
            let path = String::from_utf8_lossy(&out.stdout);
            root.join(path.trim_end_matches('\n')).exists()
        })
}

/// What plain mode prints under a failed step: its reason and detail lines,
/// as the dashboard shows them. Without them a refusal reads only
/// "❌ Copyright", with nothing to act on.
fn failure_lines(res: &StepResult) -> Vec<String> {
    if res.status != StepStatus::Fail {
        return vec![];
    }
    res.detail
        .iter()
        .map(|detail| format!("       {detail}"))
        .chain(res.sub_lines.iter().map(|sub| format!("       └─ {sub}")))
        .collect()
}

#[allow(dead_code)]
fn has_cmd(cmd: &str) -> bool {
    Command::new("which")
        .arg(cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn self_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("resq"))
}

struct StepResult {
    status: StepStatus,
    detail: Option<String>,
    sub_lines: Vec<String>,
}

// ── Step Implementations ─────────────────────────────────────────────────────

/// Records the changeset the user asked for by running `resq version add`.
fn step_changeset(root: &Path, response: &ChangesetResponse, message: &str) -> StepResult {
    let Some(bump) = response.bump() else {
        return StepResult {
            status: StepStatus::Skip,
            detail: Some("no bump".into()),
            sub_lines: vec![],
        };
    };
    // `output()` rather than `status()`: an inherited stdout would print over
    // the dashboard.
    let output = Command::new(self_exe())
        .args(["version", "add", "--bump", bump])
        // `=` so that a message starting with `-` is not parsed as a flag.
        .arg(format!("--message={message}"))
        .current_dir(root)
        .stdin(Stdio::null())
        .output();
    changeset_outcome(output)
}

/// Turns the outcome of `resq version add` into a step result, so a changeset
/// that was not written fails the step instead of showing as recorded.
fn changeset_outcome(output: io::Result<Output>) -> StepResult {
    // The dashboard draws only the last 3 sub-lines and the cause comes first,
    // so keeping more would push the cause out of view.
    const MAX_ERROR_LINES: usize = 3;

    let sub_lines = match output {
        Ok(out) if out.status.success() => {
            return StepResult {
                status: StepStatus::Pass,
                detail: Some("bump recorded".into()),
                sub_lines: vec![],
            };
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let lines: Vec<String> = stderr
                .lines()
                .filter(|line| !line.trim().is_empty())
                .take(MAX_ERROR_LINES)
                .map(str::to_owned)
                .collect();
            if lines.is_empty() {
                vec![format!("`resq version add` failed: {}", out.status)]
            } else {
                lines
            }
        }
        Err(e) => vec![format!("could not run `resq version add`: {e}")],
    };
    StepResult {
        status: StepStatus::Fail,
        detail: Some("changeset not recorded".into()),
        sub_lines,
    }
}

// Scoped to the staged set, like every other rewriting step.
//
// This used to run `resq copyright` with no paths — which walks every tracked
// file in the repository — and then `git add -u`, which stages every tracked
// modification rather than the files the rewrite touched. Two ways for a commit
// to grow behind the author's back: headers appeared on files unrelated to the
// change, and any unrelated edit already sitting in the working tree was staged
// along with them. Neither is visible in the hook's output, so the first sign is
// the diff on the pull request.
//
// Extensions are not filtered here. `copyright` skips a file it has no comment
// style for, and a second list in this file would drift from that one.
fn step_copyright(root: &Path) -> StepResult {
    let files = staged_files(&[]);
    if files.is_empty() {
        return StepResult {
            status: StepStatus::Skip,
            detail: Some("no files".into()),
            sub_lines: vec![],
        };
    }
    if let Some(refused) =
        refuse_restage(root, &files, std::env::var_os("GIT_INDEX_FILE").as_deref())
    {
        return refused;
    }
    let exe = self_exe();
    let written = Command::new(&exe)
        .arg("copyright")
        .arg("--")
        .args(&files)
        .current_dir(root)
        .stderr(Stdio::null())
        .output();
    let Some(written) = written.ok().filter(|out| out.status.success()) else {
        return StepResult {
            status: StepStatus::Fail,
            detail: Some("write failed".into()),
            sub_lines: vec![],
        };
    };
    restage(root, &files);
    let checked = Command::new(&exe)
        .args(["copyright", "--check", "--"])
        .args(&files)
        .current_dir(root)
        .stderr(Stdio::null())
        .output();
    match checked {
        Ok(out) if out.status.success() => StepResult {
            status: StepStatus::Pass,
            detail: None,
            sub_lines: vec![],
        },
        Ok(out) => copyright_failure(
            root,
            &String::from_utf8_lossy(&written.stdout),
            &String::from_utf8_lossy(&out.stdout),
        ),
        Err(e) => StepResult {
            status: StepStatus::Fail,
            detail: Some("check failed".into()),
            sub_lines: vec![e.to_string()],
        },
    }
}

/// Describes the headers `resq copyright --check` still objects to after the
/// rewrite, from the output of both runs.
///
/// Most of them are headers the rewrite refused to touch, and that refusal is
/// what the user has to act on: the file has a header, so "missing" would send
/// them looking for the wrong thing.
fn copyright_failure(root: &Path, written: &str, checked: &str) -> StepResult {
    let path_of = |line: &str| line.split_once("): ").map(|(_, path)| path.to_string());
    let refused: Vec<&str> = written
        .lines()
        .filter(|l| l.starts_with("Refusing to rewrite"))
        .collect();

    let root_prefix = format!("{}/", root.display());
    let mut refusals = 0;
    let sub_lines: Vec<String> = checked
        .lines()
        .map(|problem| {
            let refusal = path_of(problem)
                .and_then(|path| refused.iter().find(|r| path_of(r).as_ref() == Some(&path)));
            refusals += usize::from(refusal.is_some());
            refusal.unwrap_or(&problem).replace(&root_prefix, "")
        })
        .collect();
    StepResult {
        status: StepStatus::Fail,
        detail: Some(if refusals > 0 {
            format!("{refusals} header(s) left as they are, fix by hand")
        } else {
            "headers missing or wrong".into()
        }),
        sub_lines,
    }
}

fn step_large_files(max_size: u64) -> StepResult {
    // `-M100%` keeps only exact moves as renames, which the filter leaves out:
    // a file that was only moved is not newly flagged, but one moved and
    // edited shows as an addition and is checked.
    let Some(files) = crate::utils::staged_paths(Path::new("."), &["-M100%", "--diff-filter=ACMT"])
    else {
        return StepResult {
            status: StepStatus::Skip,
            detail: None,
            sub_lines: vec![],
        };
    };
    let mut large = Vec::new();
    for f in &files {
        if let Ok(m) = std::fs::metadata(f) {
            if m.len() > max_size {
                large.push(format!("{f} ({:.1} MiB)", m.len() as f64 / 1048576.0));
            }
        }
    }
    if large.is_empty() {
        StepResult {
            status: StepStatus::Pass,
            detail: None,
            sub_lines: vec![],
        }
    } else {
        StepResult {
            status: StepStatus::Fail,
            detail: Some(format!("{} files too large", large.len())),
            sub_lines: large,
        }
    }
}

fn step_debug_statements() -> StepResult {
    let files = staged_files(&[".rs", ".ts", ".tsx", ".js", ".jsx", ".py"]);
    let mut warnings = Vec::new();
    for file in &files {
        let out = Command::new("git")
            .args(["diff", "--cached", "--", file])
            .output();
        let Ok(out) = out else { continue };
        let diff = String::from_utf8_lossy(&out.stdout);
        let patterns = if file.ends_with(".py") {
            vec!["print(", "breakpoint(", "import pdb"]
        } else {
            vec!["console.log", "dbg!", "debugger;"]
        };
        for line in diff
            .lines()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
        {
            if patterns.iter().any(|p| line.contains(p)) {
                warnings.push(file.clone());
                break;
            }
        }
    }
    if warnings.is_empty() {
        StepResult {
            status: StepStatus::Pass,
            detail: None,
            sub_lines: vec![],
        }
    } else {
        StepResult {
            status: StepStatus::Warn,
            detail: Some(format!("{} debug stmts", warnings.len())),
            sub_lines: warnings,
        }
    }
}

fn step_secrets() -> StepResult {
    let exe = self_exe();
    let ok = Command::new(&exe)
        .args(["secrets", "--staged"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    StepResult {
        status: if ok {
            StepStatus::Pass
        } else {
            StepStatus::Fail
        },
        detail: if ok {
            None
        } else {
            Some("secrets detected".into())
        },
        sub_lines: vec![],
    }
}

fn step_audit(root: &Path, tx: &mpsc::Sender<StepMsg>, idx: usize) -> StepResult {
    let exe = self_exe();
    let mut args = vec!["audit", "--skip-react"];
    if staged_files(&["package.json", "bun.lockb", "bun.lock"]).is_empty() {
        args.push("--skip-npm");
    }
    let child = Command::new(&exe)
        .args(&args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(child) = child else {
        return StepResult {
            status: StepStatus::Fail,
            detail: Some("spawn failed".into()),
            sub_lines: vec![],
        };
    };
    let output = child.wait_with_output();
    let Ok(output) = output else {
        return StepResult {
            status: StepStatus::Fail,
            detail: Some("exec failed".into()),
            sub_lines: vec![],
        };
    };
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let interesting: Vec<String> = combined
        .lines()
        .filter(|l| l.contains("✅") || l.contains("❌") || l.contains("Vulnerabilities"))
        .map(|l| l.trim().to_string())
        .take(5)
        .collect();
    for line in &interesting {
        let _ = tx.send(StepMsg::Output(idx, line.clone()));
    }
    StepResult {
        status: if output.status.success() {
            StepStatus::Pass
        } else {
            StepStatus::Fail
        },
        detail: None,
        sub_lines: interesting,
    }
}

// Per-language format steps delegate their implementations to
// `commands::format`, so both `resq pre-commit` and `resq format` stay in
// sync. This wrapper captures the staged file list, calls the shared
// function, and restages any rewrites.
fn run_format_step<F>(root: &Path, exts: &[&str], formatter: F) -> StepResult
where
    F: FnOnce(&Path, &[String], bool) -> anyhow::Result<crate::commands::format::FormatOutcome>,
{
    let files = staged_files(exts);
    if files.is_empty() {
        return StepResult {
            status: StepStatus::Skip,
            detail: Some("no files".into()),
            sub_lines: vec![],
        };
    }
    if let Some(refused) =
        refuse_restage(root, &files, std::env::var_os("GIT_INDEX_FILE").as_deref())
    {
        return refused;
    }
    match formatter(root, &files, false) {
        Ok(
            crate::commands::format::FormatOutcome::Clean
            | crate::commands::format::FormatOutcome::Formatted,
        ) => {
            restage(root, &files);
            StepResult {
                status: StepStatus::Pass,
                detail: None,
                sub_lines: vec![],
            }
        }
        Ok(crate::commands::format::FormatOutcome::Skipped(reason)) => StepResult {
            status: StepStatus::Skip,
            detail: Some(reason),
            sub_lines: vec![],
        },
        Ok(crate::commands::format::FormatOutcome::Failed(stderr)) => {
            if !stderr.trim().is_empty() {
                eprintln!("{stderr}");
            }
            StepResult {
                status: StepStatus::Fail,
                detail: None,
                sub_lines: vec![],
            }
        }
        Err(e) => StepResult {
            status: StepStatus::Fail,
            detail: Some(e.to_string()),
            sub_lines: vec![],
        },
    }
}

fn step_format_rust(root: &Path) -> StepResult {
    run_format_step(root, &[".rs"], crate::commands::format::format_rust)
}

fn step_format_ts(root: &Path) -> StepResult {
    run_format_step(
        root,
        &[".ts", ".tsx", ".js", ".jsx", ".json", ".css"],
        crate::commands::format::format_ts,
    )
}

fn step_format_python(root: &Path) -> StepResult {
    run_format_step(root, &[".py"], crate::commands::format::format_python)
}

fn step_format_cpp(root: &Path) -> StepResult {
    run_format_step(
        root,
        &[".cpp", ".cc", ".h", ".hpp"],
        crate::commands::format::format_cpp,
    )
}

fn step_format_csharp(root: &Path) -> StepResult {
    run_format_step(root, &[".cs"], crate::commands::format::format_csharp)
}

// ── Worker & Main ────────────────────────────────────────────────────────────

fn build_step_list(skip_audit: bool, skip_format: bool, skip_versioning: bool) -> Vec<StepState> {
    let mut steps = vec![
        StepState {
            name: "Copyright headers".into(),
            emoji: "📝".into(),
            status: StepStatus::Pending,
            detail: None,
            sub_lines: vec![],
            elapsed: None,
            is_formatter: false,
            is_versioning: false,
        },
        StepState {
            name: "Large file check".into(),
            emoji: "📦".into(),
            status: StepStatus::Pending,
            detail: None,
            sub_lines: vec![],
            elapsed: None,
            is_formatter: false,
            is_versioning: false,
        },
        StepState {
            name: "Debug statements".into(),
            emoji: "🐛".into(),
            status: StepStatus::Pending,
            detail: None,
            sub_lines: vec![],
            elapsed: None,
            is_formatter: false,
            is_versioning: false,
        },
        StepState {
            name: "Secrets scan".into(),
            emoji: "🔐".into(),
            status: StepStatus::Pending,
            detail: None,
            sub_lines: vec![],
            elapsed: None,
            is_formatter: false,
            is_versioning: false,
        },
        StepState {
            name: "Security audit".into(),
            emoji: "🔒".into(),
            status: if skip_audit {
                StepStatus::Skip
            } else {
                StepStatus::Pending
            },
            detail: None,
            sub_lines: vec![],
            elapsed: None,
            is_formatter: false,
            is_versioning: false,
        },
    ];
    if !skip_format {
        steps.extend(vec![
            StepState {
                name: "Format Rust".into(),
                emoji: "🦀".into(),
                status: StepStatus::Pending,
                detail: None,
                sub_lines: vec![],
                elapsed: None,
                is_formatter: true,
                is_versioning: false,
            },
            StepState {
                name: "Format TS/JS".into(),
                emoji: "🎨".into(),
                status: StepStatus::Pending,
                detail: None,
                sub_lines: vec![],
                elapsed: None,
                is_formatter: true,
                is_versioning: false,
            },
            StepState {
                name: "Format Python".into(),
                emoji: "🐍".into(),
                status: StepStatus::Pending,
                detail: None,
                sub_lines: vec![],
                elapsed: None,
                is_formatter: true,
                is_versioning: false,
            },
            StepState {
                name: "Format C++".into(),
                emoji: "⚙️ ".into(),
                status: StepStatus::Pending,
                detail: None,
                sub_lines: vec![],
                elapsed: None,
                is_formatter: true,
                is_versioning: false,
            },
            StepState {
                name: "Format C#".into(),
                emoji: "🔷".into(),
                status: StepStatus::Pending,
                detail: None,
                sub_lines: vec![],
                elapsed: None,
                is_formatter: true,
                is_versioning: false,
            },
        ]);
    }
    if !skip_versioning {
        steps.push(StepState {
            name: "Versioning / Changeset".into(),
            emoji: "🏷️".into(),
            status: StepStatus::Pending,
            detail: None,
            sub_lines: vec![],
            elapsed: None,
            is_formatter: false,
            is_versioning: true,
        });
    }
    steps
}

fn run_worker(
    tx: mpsc::Sender<StepMsg>,
    res_rx: mpsc::Receiver<StepResult>,
    root: PathBuf,
    skip_audit: bool,
    skip_format: bool,
    skip_versioning: bool,
    max_file_size: u64,
) {
    let mut idx = 0;
    macro_rules! run {
        ($step_fn:expr) => {{
            let _ = tx.send(StepMsg::Started(idx));
            let start = Instant::now();
            let res = $step_fn;
            let _ = tx.send(StepMsg::Finished(
                idx,
                res.status,
                res.detail,
                res.sub_lines,
                start.elapsed(),
            ));
            idx += 1;
        }};
    }

    run!(step_copyright(&root));
    run!(step_large_files(max_file_size));
    run!(step_debug_statements());
    run!(step_secrets());
    if skip_audit {
        idx += 1;
    } else {
        run!(step_audit(&root, &tx, idx));
    }

    if !skip_format {
        run!(step_format_rust(&root));
        run!(step_format_ts(&root));
        run!(step_format_python(&root));
        run!(step_format_cpp(&root));
        run!(step_format_csharp(&root));
    }

    if !skip_versioning {
        let _ = tx.send(StepMsg::PromptChangeset(idx));
        if let Ok(res) = res_rx.recv() {
            let _ = tx.send(StepMsg::Finished(
                idx,
                res.status,
                res.detail,
                res.sub_lines,
                Duration::ZERO,
            ));
        }
    }
    let _ = tx.send(StepMsg::AllDone);
}

/// Main entry point for the pre-commit command.
///
/// Runs verification checks and formatters with a TUI progress dashboard.
pub async fn run(args: PreCommitArgs) -> Result<()> {
    let root = if args.root == Path::new(".") {
        crate::utils::find_project_root()
    } else {
        args.root.clone()
    };
    if args.no_tui
        || !crossterm::tty::IsTty::is_tty(&io::stderr())
        || std::env::var_os("GIT_INDEX_FILE").is_some()
    {
        return run_plain(
            &root,
            args.skip_audit,
            args.skip_format,
            args.skip_versioning,
            args.max_file_size,
        );
    }

    let steps = build_step_list(args.skip_audit, args.skip_format, args.skip_versioning);
    let mut app = App::new(steps);
    let (tx, rx) = mpsc::channel();
    let (res_tx, res_rx) = mpsc::channel();
    let worker_root = root.clone();

    std::thread::spawn(move || {
        run_worker(
            tx,
            res_rx,
            worker_root,
            args.skip_audit,
            args.skip_format,
            args.skip_versioning,
            args.max_file_size,
        );
    });

    enable_raw_mode()?;
    io::stderr().execute(EnterAlternateScreen)?;
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(io::stderr()))?;
    let mut done_at: Option<Instant> = None;

    loop {
        while let Ok(msg) = rx.try_recv() {
            app.apply(msg);
        }
        if app.done && done_at.is_none() {
            done_at = Some(Instant::now());
        }
        if let Some(t) = done_at {
            if t.elapsed() > Duration::from_millis(500) && app.can_auto_exit() {
                break;
            }
        }
        app.spinner_tick = app.spinner_tick.wrapping_add(1);
        terminal.draw(|f| draw(f, &app))?;

        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                if app.prompting_idx.is_some() {
                    if app.entering_message {
                        match key.code {
                            KeyCode::Char(c) => app.changeset_message.push(c),
                            KeyCode::Backspace => {
                                app.changeset_message.pop();
                            }
                            KeyCode::Enter => app.entering_message = false,
                            KeyCode::Esc => {
                                app.entering_message = false;
                                app.changeset_message.clear();
                            }
                            _ => {}
                        }
                    } else {
                        match key.code {
                            KeyCode::Left => {
                                app.changeset_selector = app.changeset_selector.saturating_sub(1);
                            }
                            KeyCode::Right if app.changeset_selector < 3 => {
                                app.changeset_selector += 1;
                            }
                            KeyCode::Char('m') if app.changeset_selector > 0 => {
                                app.entering_message = true;
                            }
                            KeyCode::Enter => {
                                let response = app.answer_prompt();
                                let result =
                                    step_changeset(&root, &response, &app.changeset_message);
                                let _ = res_tx.send(result);
                            }
                            KeyCode::Esc => {
                                app.aborted = true;
                                break;
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => {
                        app.aborted = true;
                        break;
                    }
                    KeyCode::Enter if app.done => break,
                    KeyCode::Up => app.scroll_offset = app.scroll_offset.saturating_sub(1),
                    KeyCode::Down => app.scroll_offset = app.scroll_offset.saturating_add(1),
                    _ => {}
                }
            }
        }
    }

    disable_raw_mode()?;
    io::stderr().execute(LeaveAlternateScreen)?;
    if app.aborted {
        bail!("pre-commit aborted");
    }
    let (_, fail, _, _) = app.counts();
    if fail > 0 {
        bail!("pre-commit checks failed");
    }
    Ok(())
}

/// The non-interactive path: `--no-tui`, a non-TTY stderr, or a git hook
/// invocation (git sets `GIT_INDEX_FILE` for every hook).
///
/// `skip_versioning` is accepted but cannot be honoured, and that is deliberate
/// rather than an oversight. The versioning step is a PROMPT — it sends
/// `StepMsg::PromptChangeset` and blocks on the reply — so it cannot run
/// without a terminal, and running it from a hook would block every commit,
/// CI included.
///
/// What was wrong was staying silent about it. The canonical pre-commit hook
/// advertises a `versioning` token (template lines 35 and 57, "changeset /
/// version prompt"), prints a skip banner for it, and translates it into
/// `--skip-versioning` — and that flag was then dropped at the call site,
/// because a hook invocation always lands here. The check therefore never ran
/// during a commit under any configuration, while three layers of UI said it
/// could be skipped.
///
/// Now it says so. `--skip-versioning` suppresses the notice, because then not
/// running it is exactly what was asked for.
fn run_plain(
    root: &Path,
    skip_audit: bool,
    skip_format: bool,
    skip_versioning: bool,
    max_file_size: u64,
) -> Result<()> {
    eprintln!("🔍 ResQ Pre-commit Checks\n━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    if !skip_versioning {
        eprintln!("  ⏭️  Versioning / Changeset — not run in plain mode (it runs only in the interactive dashboard)");
    }
    let mut fail = false;
    macro_rules! run {
        ($name:expr, $fn:expr) => {{
            eprint!("  {}...", $name);
            let res = $fn;
            eprintln!("\r  {} {}", res.status.icon(), $name);
            for line in failure_lines(&res) {
                eprintln!("{line}");
            }
            if res.status == StepStatus::Fail {
                fail = true;
            }
        }};
    }
    run!("Copyright", step_copyright(root));
    run!("Large Files", step_large_files(max_file_size));
    run!("Debug Stmts", step_debug_statements());
    run!("Secrets", step_secrets());
    if !skip_audit {
        run!("Audit", step_audit(root, &mpsc::channel().0, 0));
    }
    if !skip_format {
        run!("Format Rust", step_format_rust(root));
        run!("Format TS", step_format_ts(root));
        run!("Format Python", step_format_python(root));
        run!("Format C++", step_format_cpp(root));
        run!("Format C#", step_format_csharp(root));
    }
    if fail {
        bail!("checks failed");
    }
    Ok(())
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::{
        build_step_list, changeset_outcome, copyright_failure, failure_lines,
        is_path_limited_commit, is_vendored, partly_staged, partly_staged_advice, refuse_restage,
        restage, staged_files_in, step_changeset, App, ChangesetResponse, StepMsg, StepResult,
        StepStatus,
    };
    use crate::utils::test_git;
    use std::ffi::OsStr;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    /// An app showing the changeset prompt, as after `StepMsg::PromptChangeset`.
    fn prompting_app(selector: usize) -> (App, usize) {
        let mut app = App::new(build_step_list(true, true, false));
        let idx = app.steps.len() - 1;
        app.apply(StepMsg::PromptChangeset(idx));
        app.changeset_selector = selector;
        (app, idx)
    }

    #[test]
    fn dashboard_can_close_after_the_changeset_prompt_is_answered() {
        // `prompting_idx` was set by the prompt and never cleared, so the
        // dashboard stayed open forever and Esc (an abort) was the only way out.
        for selector in 0..=3 {
            let (mut app, idx) = prompting_app(selector);

            let _ = app.answer_prompt();
            app.apply(StepMsg::Finished(
                idx,
                StepStatus::Pass,
                None,
                vec![],
                Duration::ZERO,
            ));
            app.apply(StepMsg::AllDone);

            assert!(app.can_auto_exit(), "stuck after selector {selector}");
        }
    }

    #[test]
    fn answering_dismisses_the_prompt_before_the_worker_replies() {
        // No `Finished` applied yet, on purpose: Enter only records a bump while
        // `prompting_idx` is set, and a key press can beat `Finished`.
        let (mut app, _) = prompting_app(1);

        assert!(matches!(app.answer_prompt(), ChangesetResponse::Patch));

        assert!(app.prompting_idx.is_none());
    }

    #[test]
    fn dashboard_stays_open_while_the_prompt_is_unanswered() {
        let (mut app, _) = prompting_app(0);
        app.apply(StepMsg::AllDone);
        assert!(!app.can_auto_exit());
    }

    /// Runs this test binary, a program that exists on every platform CI uses.
    fn run_self(arg: &str) -> std::io::Result<std::process::Output> {
        Command::new(std::env::current_exe().expect("test binary path"))
            .arg(arg)
            .output()
    }

    #[test]
    fn a_refused_header_is_reported_as_refused_not_missing() {
        let written = "Refusing to rewrite (unrecognised header, target apache-2.0): /r/a.rs\n\
                       Refusing to rewrite (unrecognised header, target apache-2.0): /r/fine.rs\n\
                       Done. Updated: 1, Migrated: 0, Skipped: 2, Errors: 0\n";
        let checked = "Mismatched author (X → ResQ Systems, Inc.): /r/a.rs\n";
        let res = copyright_failure(Path::new("/r"), written, checked);
        assert_eq!(res.status, StepStatus::Fail);
        assert!(!res.detail.unwrap_or_default().contains("missing"));
        assert_eq!(
            res.sub_lines,
            ["Refusing to rewrite (unrecognised header, target apache-2.0): a.rs"]
        );
    }

    #[test]
    fn a_missing_header_is_still_reported_as_missing() {
        let res = copyright_failure(Path::new("/r"), "", "Missing header: /r/a.rs\n");
        assert_eq!(res.detail.as_deref(), Some("headers missing or wrong"));
        assert_eq!(res.sub_lines, ["Missing header: a.rs"]);
    }

    #[test]
    fn changeset_step_passes_when_the_command_succeeds() {
        let res = changeset_outcome(run_self("--list"));
        assert_eq!(res.status, StepStatus::Pass);
        assert_eq!(res.detail.as_deref(), Some("bump recorded"));
    }

    #[test]
    fn changeset_step_fails_with_the_reason_when_the_command_fails() {
        // The exit status used to be dropped, so this showed "bump recorded".
        let res = changeset_outcome(run_self("--no-such-flag"));
        assert_eq!(res.status, StepStatus::Fail);
        assert_eq!(res.detail.as_deref(), Some("changeset not recorded"));
        assert!(!res.sub_lines.is_empty(), "the reason must be shown");
    }

    #[test]
    fn changeset_step_keeps_the_cause_where_the_dashboard_shows_it() {
        let mut out = run_self("--no-such-flag").expect("run test binary");
        out.stderr = b"error: the cause\n\none\ntwo\nthree\nfour\n".to_vec();
        let res = changeset_outcome(Ok(out));
        assert_eq!(res.sub_lines, ["error: the cause", "one", "two"]);
    }

    #[test]
    fn changeset_step_reports_the_exit_status_when_stderr_is_empty() {
        let mut out = run_self("--no-such-flag").expect("run test binary");
        out.stderr.clear();
        let res = changeset_outcome(Ok(out));
        assert_eq!(res.status, StepStatus::Fail);
        assert_eq!(res.sub_lines.len(), 1);
    }

    #[test]
    fn changeset_step_fails_when_the_command_cannot_start() {
        let res = changeset_outcome(Command::new("resq-no-such-program").output());
        assert_eq!(res.status, StepStatus::Fail);
        assert!(!res.sub_lines.is_empty(), "the reason must be shown");
    }

    #[test]
    fn changeset_step_is_skipped_when_no_bump_is_wanted() {
        let res = step_changeset(Path::new("."), &ChangesetResponse::None, "");
        assert_eq!(res.status, StepStatus::Skip);
    }

    #[test]
    fn a_partly_staged_file_is_refused_before_any_write() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        for name in ["partly.txt", "whole.txt"] {
            std::fs::write(root.join(name), "staged\n")?;
        }
        test_git::run(root, &["add", "--", "partly.txt", "whole.txt"])?;
        std::fs::write(root.join("partly.txt"), "staged\nnot staged\n")?;
        let staged = vec!["partly.txt".to_string(), "whole.txt".to_string()];

        assert_eq!(
            partly_staged(root, &staged),
            Some(vec!["partly.txt".to_string()])
        );
        let Some(refused) = refuse_restage(root, &staged, None) else {
            anyhow::bail!("a partly staged file was not refused");
        };
        assert!(matches!(refused.status, StepStatus::Fail));
        assert!(refused
            .sub_lines
            .iter()
            .any(|l| l == "partly staged: partly.txt"));
        // The dashboard shows the last three lines, so the advice goes last.
        assert!(refused
            .sub_lines
            .last()
            .is_some_and(|l| l.contains("git stash push --keep-index")));
        assert!(refuse_restage(root, &["whole.txt".to_string()], None).is_none());
        assert!(refuse_restage(root, &[], None).is_none());
        Ok(())
    }

    #[test]
    fn a_path_limited_commit_is_refused_before_any_write() {
        let partial = OsStr::new("/repo/.git/next-index-4242.lock");
        let Some(refused) = refuse_restage(Path::new("."), &["a.rs".to_string()], Some(partial))
        else {
            panic!("a path-limited commit was not refused");
        };
        assert!(matches!(refused.status, StepStatus::Fail));
        assert_eq!(refused.detail.as_deref(), Some("path-limited commit"));
        // Committing without paths takes the whole index, so the advice must
        // have the user check what else is staged first.
        assert!(refused
            .sub_lines
            .iter()
            .any(|l| l.contains("git diff --cached")));
        assert!(refuse_restage(Path::new("."), &[], Some(partial)).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_staged_symlink_is_never_a_rewrite_target() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let outside = tempfile::tempdir()?;
        std::fs::write(outside.path().join("target.txt"), "outside\n")?;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        std::fs::write(root.join("a.txt"), "a\n")?;
        std::os::unix::fs::symlink(outside.path().join("target.txt"), root.join("link.txt"))?;
        test_git::run(root, &["add", "--", "a.txt", "link.txt"])?;

        let files = staged_files_in(root, &[]);
        assert_eq!(files, vec!["a.txt".to_string()]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn pathspec_characters_in_a_name_are_taken_literally() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        std::fs::write(root.join("ab.txt"), "committed\n")?;
        test_git::run(root, &["add", "--", "ab.txt"])?;
        test_git::run(root, &["commit", "-q", "-m", "seed"])?;
        std::fs::write(root.join("ab.txt"), "committed\nnot staged\n")?;
        std::fs::write(root.join("a*.txt"), "staged\n")?;
        test_git::run(root, &["add", "--", ":(literal)a*.txt"])?;
        std::fs::write(root.join("ac.txt"), "untracked\n")?;
        let star = vec!["a*.txt".to_string()];

        assert_eq!(partly_staged(root, &star), Some(vec![]));
        restage(root, &star);
        let staged = crate::utils::staged_paths(root, &[]).unwrap_or_default();
        assert_eq!(staged, star, "restage widened the commit");
        Ok(())
    }

    /// A repository with one commit holding `names`, each with the same body.
    fn repo_with(names: &[&str]) -> anyhow::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        test_git::init(dir.path())?;
        for name in names {
            let path = dir.path().join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, test_git::body())?;
        }
        test_git::run(dir.path(), &["add", "-A"])?;
        test_git::run(dir.path(), &["commit", "-q", "-m", "seed"])?;
        Ok(dir)
    }

    #[test]
    fn stash_is_not_suggested_while_a_merge_is_in_progress() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = repo_with(&["a.txt", "b.txt"])?;
        let root = dir.path();
        let advice = |root: &Path| {
            refuse_restage(root, &["a.txt".to_string()], None)
                .and_then(|refused| refused.sub_lines.last().cloned())
                .unwrap_or_default()
        };
        test_git::run(root, &["checkout", "-q", "-b", "side"])?;
        std::fs::write(root.join("b.txt"), "side\n")?;
        test_git::run(root, &["commit", "-q", "-a", "-m", "side"])?;
        test_git::run(root, &["checkout", "-q", "-"])?;

        std::fs::write(root.join("a.txt"), "staged\n")?;
        test_git::run(root, &["add", "--", "a.txt"])?;
        std::fs::write(root.join("a.txt"), "staged\nunstaged\n")?;
        assert!(advice(root).contains("git stash push"), "{}", advice(root));

        test_git::run(root, &["reset", "-q", "--hard"])?;
        test_git::run(root, &["merge", "-q", "--no-ff", "--no-commit", "side"])?;
        std::fs::write(root.join("a.txt"), "staged\n")?;
        test_git::run(root, &["add", "--", "a.txt"])?;
        std::fs::write(root.join("a.txt"), "staged\nunstaged\n")?;
        assert!(
            !advice(root).contains("git stash push"),
            "stashing would drop the merge: {}",
            advice(root)
        );
        assert!(advice(root).contains("Stage the whole file"));
        Ok(())
    }

    /// Git cannot turn every edit into a patch: a binary file or an external
    /// diff tool leaves nothing to apply.
    #[test]
    fn the_advice_during_a_merge_keeps_a_copy_of_the_file() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = repo_with(&["a.txt"])?;
        let root = dir.path();
        assert!(partly_staged_advice(root).contains("git stash push"));
        std::fs::write(root.join(".git/SQUASH_MSG"), "squashed\n")?;
        let squash = partly_staged_advice(root);
        assert!(!squash.contains("git stash push"), "{squash}");
        assert!(squash.contains("copy the file"), "{squash}");
        assert!(!squash.contains("git diff"), "{squash}");
        Ok(())
    }

    #[test]
    fn a_staged_file_replaced_by_a_directory_is_still_refused() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = repo_with(&["a.txt"])?;
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "changed\n")?;
        test_git::run(root, &["add", "--", "a.txt"])?;
        std::fs::remove_file(root.join("a.txt"))?;
        std::fs::create_dir(root.join("a.txt"))?;
        std::fs::write(root.join("a.txt/inner"), "x\n")?;
        assert!(refuse_restage(root, &staged_files_in(root, &[]), None).is_some());
        Ok(())
    }

    #[test]
    fn a_submodule_with_local_edits_does_not_block_the_commit() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let inner = repo_with(&["lib.txt"])?;
        let outer = repo_with(&["a.txt"])?;
        let root = outer.path();
        let url = inner.path().to_string_lossy().into_owned();
        test_git::run(
            root,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                &url,
                "sub",
            ],
        )?;
        std::fs::write(root.join("sub/lib.txt"), "edited\n")?;

        let staged = staged_files_in(root, &[]);
        assert!(!staged.iter().any(|f| f == "sub"), "{staged:?}");
        assert!(refuse_restage(root, &staged, None).is_none());
        assert_eq!(partly_staged(root, &["sub".to_string()]), Some(vec![]));
        Ok(())
    }

    #[test]
    fn a_file_left_out_by_sparse_checkout_is_not_rewritten_or_refused() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = repo_with(&["in.txt", "out.txt"])?;
        let root = dir.path();
        test_git::run(root, &["rm", "-q", "--cached", "--", "out.txt"])?;
        test_git::run(root, &["commit", "-q", "-m", "drop"])?;
        std::fs::write(root.join("in.txt"), "changed\n")?;
        test_git::run(root, &["add", "--", "in.txt", "out.txt"])?;
        test_git::run(root, &["update-index", "--skip-worktree", "--", "out.txt"])?;
        // Still on disk: a rewrite would not reach the commit, so it is kept
        // in the list and refused.
        assert!(refuse_restage(root, &staged_files_in(root, &[]), None).is_some());

        std::fs::remove_file(root.join("out.txt"))?;
        let staged = staged_files_in(root, &[]);
        assert_eq!(staged, ["in.txt"]);
        assert!(refuse_restage(root, &staged, None).is_none());
        Ok(())
    }

    #[test]
    fn a_staged_file_deleted_from_disk_is_still_refused() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = repo_with(&["a.txt"])?;
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "changed\n")?;
        test_git::run(root, &["add", "--", "a.txt"])?;
        std::fs::remove_file(root.join("a.txt"))?;
        assert!(refuse_restage(root, &staged_files_in(root, &[]), None).is_some());
        Ok(())
    }

    #[test]
    fn files_git_does_not_compare_are_refused() -> anyhow::Result<()> {
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        let names = ["assumed.txt", "skipped.txt", "plain.txt"];
        for name in names {
            std::fs::write(root.join(name), "one\n")?;
        }
        test_git::run(
            root,
            &["add", "--", "assumed.txt", "skipped.txt", "plain.txt"],
        )?;
        test_git::run(root, &["commit", "-q", "-m", "seed"])?;
        for name in names {
            std::fs::write(root.join(name), "two\n")?;
        }
        test_git::run(
            root,
            &["add", "--", "assumed.txt", "skipped.txt", "plain.txt"],
        )?;
        test_git::run(
            root,
            &["update-index", "--assume-unchanged", "--", "assumed.txt"],
        )?;
        test_git::run(
            root,
            &["update-index", "--skip-worktree", "--", "skipped.txt"],
        )?;
        for name in ["assumed.txt", "skipped.txt"] {
            std::fs::write(root.join(name), "two\nnot staged\n")?;
        }

        for name in ["assumed.txt", "skipped.txt"] {
            let Some(refused) = refuse_restage(root, &[name.to_string()], None) else {
                anyhow::bail!("{name} was not refused");
            };
            assert!(matches!(refused.status, StepStatus::Fail));
            assert!(refused.sub_lines.iter().any(|l| l.ends_with(name)));
        }
        assert!(refuse_restage(root, &["plain.txt".to_string()], None).is_none());
        Ok(())
    }

    #[test]
    fn plain_mode_prints_why_a_step_failed() {
        let failed = StepResult {
            status: StepStatus::Fail,
            detail: Some("path-limited commit".into()),
            sub_lines: vec!["git add the files, then run git commit without paths.".into()],
        };
        let lines = failure_lines(&failed);
        assert!(lines.iter().any(|l| l.contains("path-limited commit")));
        assert!(lines.iter().any(|l| l.contains("git add the files")));
        let passed = StepResult {
            status: StepStatus::Pass,
            detail: Some("not shown".into()),
            sub_lines: vec!["not shown".into()],
        };
        assert_eq!(failure_lines(&passed), Vec::<String>::new());
    }

    #[test]
    fn only_the_temporary_partial_index_counts_as_path_limited() {
        assert!(is_path_limited_commit(Some(OsStr::new(
            "/r/.git/next-index-1.lock"
        ))));
        assert!(!is_path_limited_commit(Some(OsStr::new(
            "/r/.git/index.lock"
        ))));
        assert!(!is_path_limited_commit(Some(OsStr::new(".git/index"))));
        assert!(!is_path_limited_commit(None));
    }

    #[test]
    fn vendor_is_matched_at_the_repository_root() {
        // The case the old `contains("/vendor/")` test missed: there is no leading
        // slash on a repo-relative path, so a root-level vendor tree was swept into
        // every rewriting step.
        assert!(is_vendored("vendor/foo.rs"));
        assert!(is_vendored("vendor/nested/deep/foo.rs"));
    }

    #[test]
    fn vendor_is_matched_when_nested() {
        assert!(is_vendored("crates/thing/vendor/foo.rs"));
        assert!(is_vendored("a/b/vendor/c/d.rs"));
    }

    #[test]
    fn a_name_merely_containing_vendor_is_not_vendored() {
        // Component equality, not substring: these are ordinary source files.
        assert!(!is_vendored("my-vendor-lib/foo.rs"));
        assert!(!is_vendored("crates/vendored/foo.rs"));
        assert!(!is_vendored("src/vendor.rs"));
        assert!(!is_vendored("src/vendoring/foo.rs"));
    }
}
