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

//! Copyright header command.
//!
//! Checks and updates copyright headers in source files to ensure
//! proper licensing and attribution.

mod header;

use anyhow::{Context, Result};
use chrono::Datelike;
use glob::glob;
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

use header::Located;

// ── CLI Args ────────────────────────────────────────────────────────────────

/// CLI arguments for the copyright header management command.
#[derive(clap::Args, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct CopyrightArgs {
    /// License type (apache-2.0, mit, gpl-3.0, bsd-3-clause)
    #[arg(short, long, default_value = "apache-2.0")]
    pub license: String,

    /// Copyright holder name
    #[arg(short, long, default_value = "ResQ Systems, Inc.")]
    pub author: String,

    /// Copyright year (defaults to current year)
    #[arg(short, long)]
    pub year: Option<String>,

    /// Overwrite existing headers
    #[arg(long)]
    pub force: bool,

    /// Preview changes without writing files
    #[arg(long)]
    pub dry_run: bool,

    /// Check for missing headers (CI mode, exits non-zero if any missing)
    #[arg(long)]
    pub check: bool,

    /// Replace a header that carries a different licence from `--license`.
    ///
    /// Separate from `--force` on purpose. `--force` means "rewrite even if
    /// the header already looks right"; this means "change which licence this
    /// file is under", which is a legal act rather than a formatting one, and
    /// is irreversible in any copy already distributed. Without it a file
    /// whose existing licence is recognised-and-different, or cannot be
    /// classified at all, is reported and left untouched — including
    /// third-party notices the repository does not own.
    #[arg(long)]
    pub relicense: bool,

    /// Print detailed processing info.
    ///
    /// Short form only, and carrying its own arg id, for the reason spelled out
    /// on `SecretsArgs::verbose`: the root `Cli` declares a `global = true`
    /// `--verbose` counter, clap identifies arguments by id, and a second
    /// `verbose` here made the root's `remove_one::<u8>("verbose")` panic on
    /// every invocation.
    #[arg(short = 'v', id = "copyright_verbose")]
    pub verbose: bool,

    /// Glob patterns to match files (e.g. "src/**/*.rs")
    #[arg(long)]
    pub glob: Vec<String>,

    /// File extensions to include (e.g. --ext rs,js,py)
    #[arg(long, value_delimiter = ',')]
    pub ext: Vec<String>,

    /// Patterns to exclude from processing
    #[arg(short, long)]
    pub exclude: Vec<String>,

    /// Files to process. Without these, every tracked file in the repository is
    /// processed — right for a one-off sweep, wrong for a pre-commit hook, where
    /// the rewrite has to stay inside the commit being made.
    #[arg(value_name = "FILE")]
    pub paths: Vec<PathBuf>,
}

// ── License Templates ───────────────────────────────────────────────────────

const VALID_LICENSES: &[&str] = &["apache-2.0", "mit", "gpl-3.0", "bsd-3-clause"];

fn get_license_template(license: &str, author: &str, year: &str) -> Result<String> {
    let text = match license {
        "apache-2.0" => format!(
            "Copyright {year} {author}\n\n\
             Licensed under the Apache License, Version 2.0 (the \"License\");\n\
             you may not use this file except in compliance with the License.\n\
             You may obtain a copy of the License at\n\n\
             \x20   http://www.apache.org/licenses/LICENSE-2.0\n\n\
             Unless required by applicable law or agreed to in writing, software\n\
             distributed under the License is distributed on an \"AS IS\" BASIS,\n\
             WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.\n\
             See the License for the specific language governing permissions and\n\
             limitations under the License."
        ),
        "mit" => format!(
            "Copyright (c) {year} {author}\n\n\
             Permission is hereby granted, free of charge, to any person obtaining a copy\n\
             of this software and associated documentation files (the \"Software\"), to deal\n\
             in the Software without restriction, including without limitation the rights\n\
             to use, copy, modify, merge, publish, distribute, sublicense, and/or sell\n\
             copies of the Software, and to permit persons to whom the Software is\n\
             furnished to do so, subject to the following conditions:\n\n\
             The above copyright notice and this permission notice shall be included in all\n\
             copies or substantial portions of the Software.\n\n\
             THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR\n\
             IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,\n\
             FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE\n\
             AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER\n\
             LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,\n\
             OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE\n\
             SOFTWARE."
        ),
        "gpl-3.0" => format!(
            "Copyright (C) {year} {author}\n\n\
             This program is free software: you can redistribute it and/or modify\n\
             it under the terms of the GNU General Public License as published by\n\
             the Free Software Foundation, either version 3 of the License, or\n\
             (at your option) any later version.\n\n\
             This program is distributed in the hope that it will be useful,\n\
             but WITHOUT ANY WARRANTY; without even the implied warranty of\n\
             MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the\n\
             GNU General Public License for more details.\n\n\
             You should have received a copy of the GNU General Public License\n\
             along with this program. If not, see <https://www.gnu.org/licenses/>."
        ),
        "bsd-3-clause" => format!(
            "Copyright (c) {year}, {author}\n\
             All rights reserved.\n\n\
             Redistribution and use in source and binary forms, with or without\n\
             modification, are permitted provided that the following conditions are met:\n\n\
             1. Redistributions of source code must retain the above copyright notice, this\n\
             \x20  list of conditions and the following disclaimer.\n\
             2. Redistributions in binary form must reproduce the above copyright notice,\n\
             \x20  this list of conditions and the following disclaimer in the documentation\n\
             \x20  and/or other materials provided with the distribution.\n\
             3. Neither the name of the copyright holder nor the names of its\n\
             \x20  contributors may be used to endorse or promote products derived from\n\
             \x20  this software without specific prior written permission.\n\n\
             THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS \"AS IS\"\n\
             AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE\n\
             IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE\n\
             DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE\n\
             FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL\n\
             DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR\n\
             SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER\n\
             CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,\n\
             OR (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE\n\
             OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."
        ),
        _ => anyhow::bail!("Unsupported license: '{license}'. Valid options: {VALID_LICENSES:?}"),
    };
    Ok(text)
}

// ── Comment Styles ──────────────────────────────────────────────────────────

#[derive(Debug)]
struct CommentStyle {
    /// Set for block comments, `None` for line comments.
    open: Option<&'static str>,
    line: &'static str,
    close: Option<&'static str>,
}

impl CommentStyle {
    const fn block(open: &'static str, line: &'static str, close: &'static str) -> Self {
        Self {
            open: Some(open),
            line,
            close: Some(close),
        }
    }

    const fn line(prefix: &'static str) -> Self {
        Self {
            open: None,
            line: prefix,
            close: None,
        }
    }
}

const C_STYLE_BLOCK: CommentStyle = CommentStyle::block("/**", " *", " */");
/// Rust uses `/* */` instead of `/** */` to avoid creating a doc comment that
/// conflicts with `//!` inner doc comments in `lib.rs` crate roots.
const RUST_BLOCK: CommentStyle = CommentStyle::block("/*", " *", " */");
const XML_BLOCK: CommentStyle = CommentStyle::block("<!--", " ", "-->");
const ASCIIDOC_BLOCK: CommentStyle = CommentStyle::block("////", "", "////");
const HASH_LINE: CommentStyle = CommentStyle::line("#");
const DASH_LINE: CommentStyle = CommentStyle::line("--");
const ELISP_LINE: CommentStyle = CommentStyle::line(";;");

/// Map file extension / filename to comment style.
/// Returns `None` for unsupported or binary file types.
fn get_comment_style(path: &Path, content: &str) -> Option<&'static CommentStyle> {
    // Agent/Claude instruction files are not source files — omit copyright headers.
    static SKIP_FILENAMES: &[&str] = &["AGENTS.md", "CLAUDE.md"];
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if SKIP_FILENAMES.contains(&name) {
            return None;
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

    match ext.as_str() {
        // C-family block comments
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "css" | "scss" | "less" | "styl" | "c"
        | "cc" | "cpp" | "h" | "hpp" | "cs" | "java" | "kt" | "kts" | "swift" | "m" | "mm"
        | "go" | "php" | "dart" | "scala" | "groovy" | "gradle" | "proto" | "zig" | "v" | "sv" => {
            Some(&C_STYLE_BLOCK)
        }

        // Rust — non-doc block comment to avoid conflicting with //! inner docs
        "rs" => Some(&RUST_BLOCK),

        // Markup / XML
        "html" | "htm" | "xml" | "xhtml" | "svg" | "md" | "rst" | "xsl" | "xslt" | "vue"
        | "svelte" => Some(&XML_BLOCK),

        // AsciiDoc
        "adoc" | "asciidoc" => Some(&ASCIIDOC_BLOCK),

        // Hash-line comments
        "sh" | "bash" | "zsh" | "fish" | "py" | "pyi" | "rb" | "pl" | "pm" | "yml" | "yaml"
        | "toml" | "ini" | "cfg" | "conf" | "env" | "mk" | "make" | "r" | "jl" | "tf" | "hcl"
        | "nix" | "cmake" => Some(&HASH_LINE),

        // Double-dash comments
        "sql" | "lua" | "hs" | "elm" => Some(&DASH_LINE),

        // Elisp / Clojure
        "el" | "clj" | "cljs" | "cljc" | "edn" => Some(&ELISP_LINE),

        _ => {
            // Fallback: match well-known filenames
            static HASH_FILENAMES: &[&str] = &[
                "Makefile",
                "Dockerfile",
                "Containerfile",
                "Vagrantfile",
                ".env",
                ".gitignore",
                ".dockerignore",
                ".editorconfig",
                "Gemfile",
                "Rakefile",
                "Justfile",
                "CMakeLists.txt",
            ];
            if HASH_FILENAMES
                .iter()
                .any(|&name| name.eq_ignore_ascii_case(filename))
                // The extension decides first: a `.ts` file run by a shebang is
                // still TypeScript, where a `#` comment does not parse.
                || content.starts_with("#!/")
            {
                Some(&HASH_LINE)
            } else {
                None
            }
        }
    }
}

// ── Header Construction ─────────────────────────────────────────────────────

/// The licence text with `prefix` before each line.
fn license_lines(prefix: &str, license_text: &str) -> String {
    let mut out = String::with_capacity(license_text.len() * 2);
    for line in license_text.split('\n') {
        // Avoid trailing whitespace on blank comment lines
        if line.is_empty() {
            out.push_str(prefix.trim_end());
        } else {
            out.push_str(prefix);
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

fn build_header(style: &CommentStyle, license_text: &str) -> String {
    let open = style.open.map_or_default(|o| format!("{o}\n"));
    let close = style.close.map_or_default(|c| format!("{c}\n"));
    format!("{open}{}{close}\n", license_lines(style.line, license_text))
}

// ── Header Detection ────────────────────────────────────────────────────────

/// Compiled regexes, initialized once.
#[allow(clippy::expect_used)]
static HEADER_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r"(?i)copyright\s*(?:(?:\(c\)|©)\s*)?\d{4}|SPDX-(?:License-Identifier|FileCopyrightText):",
    )
    .expect("Static regex pattern is valid")
});

/// Check whether `content` contains a copyright header, anywhere in the file.
///
/// Deliberately unbounded. A fixed prefix window cannot work here: a
/// `CHANGELOG.md` keeps its header below the `# Changelog` title, and every
/// release inserts a section *above* it, so the header drifts downwards
/// without limit. Once past the window it becomes invisible and a second
/// header is prepended — then a third, once per release.
///
/// Not hypothetical. Against the previous 20-line window the header crossed
/// the boundary after two releases, and each rewrite is a change inside
/// `crates/<pkg>/`, which release-plz reads as releasable and cuts a version
/// for. Six releases were published that way in one night.
///
/// The trade is explicit: scanning the whole file means prose that merely
/// mentions a copyright year reads as "already has a header" (`HEADER_RE` is
/// only `copyright <4 digits>`), so the tool declines to add one. That
/// failure is bounded and visible — `--check` reports the file. The windowed
/// failure was unbounded and silent.
fn has_header(content: &str) -> bool {
    HEADER_RE.is_match(content)
}

// ── License Detection ───────────────────────────────────────────────────────

/// Fingerprints that uniquely identify each supported license inside a header.
#[allow(clippy::expect_used)]
static APACHE_FP: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(?i)Apache\s+License|apache\.org/licenses").expect("Static regex pattern is valid")
});
#[allow(clippy::expect_used)]
static MIT_FP: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(?i)Permission is hereby granted|\bMIT\s+License\b")
        .expect("Static regex pattern is valid")
});
#[allow(clippy::expect_used)]
static GPL3_FP: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(?i)GNU\s+General\s+Public\s+License|gnu\.org/licenses")
        .expect("Static regex pattern is valid")
});
#[allow(clippy::expect_used)]
static BSD3_FP: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    // The licence text wraps between these words.
    Regex::new(r"(?i)Redistribution and use[\s\S]{0,120}?permitted|BSD.*3.*Clause")
        .expect("Static regex pattern is valid")
});

/// SPDX tag regex — captures the identifier value.
#[allow(clippy::expect_used)]
static SPDX_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(r"(?i)SPDX-License-Identifier:\s*([\w\-.]+)").expect("Static regex pattern is valid")
});

/// `Copyright [(c)] YEAR[-YEAR] <AUTHOR>` — captures the author tail up to
/// end-of-line. The caller strips trailing "All rights reserved."
/// boilerplate; legal-name periods (`Inc.`, `LLC.`) are preserved.
#[allow(clippy::expect_used)]
static AUTHOR_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(concat!(
        r"(?im)(?:Copyright\s*(?:\(c\)|©)?\s*\d{4}",
        // The year is optional in an SPDX tag.
        r"|SPDX-FileCopyrightText:\s*(?:Copyright\s*)?(?:\(c\)|©)?\s*(?:\d{4})?)",
        r"(?:\s*[-,]\s*\d{4})?\s*,?\s*([^\r\n]+)$",
    ))
    .expect("Static regex pattern is valid")
});

/// Detect the author name in the existing header.
/// Returns the trimmed author string, or `None` if no recognisable
/// `Copyright YEAR <author>` line is found.
///
/// Takes the text to search, not necessarily a whole file: the caller passes the
/// header's own text when [`header::locate`] finds one, and the same text to
/// [`detect_header_license`].
fn detect_header_author(content: &str) -> Option<String> {
    let caps = AUTHOR_RE.captures(content)?;
    let raw = caps.get(1)?.as_str().trim();

    // `AUTHOR_RE` captures to end of line, so cut licence prose following the
    // holder on the same line before anything else. Without this a Markdown
    // line yields a holder of
    //
    //     ResQ. Licensed under the [Apache License, Version 2.0](./LICENSE)
    //
    // and that value is WRITTEN BACK into files as the author. It is the more
    // dangerous of the two capture defects precisely because it reads as almost
    // plausible in a diff, where a stray trailing period looks obviously wrong.
    let raw = PROSE_RE
        .find(raw)
        .map_or(raw, |m| raw.get(..m.start()).unwrap_or(raw));

    // Strip "All rights reserved" boilerplate (case-insensitive).
    let lower = raw.to_ascii_lowercase();
    let cleaned = if let Some(idx) = lower.rfind("all rights reserved") {
        raw[..idx].trim_end().trim_end_matches(',').trim_end()
    } else {
        raw.trim_end_matches(|c: char| c == ',' || c.is_whitespace())
    };

    // A trailing period is sentence punctuation unless it abbreviates a legal
    // suffix. `ResQ. All Rights Reserved.` means the holder is `ResQ`, so
    // keeping the period filed it separately from plain `ResQ` and split one
    // holder into two across an entire census. `Inc.` and `Corp.` keep theirs.
    let cleaned = cleaned.strip_suffix('.').map_or(cleaned, |stem| {
        let last = stem.rsplit([' ', ',']).next().unwrap_or("");
        if LEGAL_SUFFIXES.iter().any(|s| last.eq_ignore_ascii_case(s)) {
            cleaned
        } else {
            stem.trim_end()
        }
    });

    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// Licence prose that can follow the holder on the same line. The capture is cut
/// at the earliest match.
///
/// Every alternative requires licence CONTEXT, not merely a suggestive word. An
/// earlier version listed a bare `" see "`, which also matches holder names:
/// `--author "John See Smith"` was captured as `John`, reported as a mismatch by
/// `--check`, and rewritten on every normal run — a header that could never
/// reach a steady state. `see` now counts only when followed by a URL or a
/// licence-file reference.
#[allow(clippy::expect_used)]
static PROSE_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
    Regex::new(
        r"(?i)\s(?:licensed under|licen[cs]e:|spdx-|https?://|see\s+(?:https?://|LICEN[CS]E|COPYING))",
    )
    .expect("Static regex pattern is valid")
});

/// Abbreviations whose trailing period belongs to the name, not the sentence.
static LEGAL_SUFFIXES: &[&str] = &["inc", "corp", "ltd", "co", "llc", "plc", "gmbh"];

/// Detect which license the existing header uses.
/// Returns a SPDX-style identifier or `None` if unrecognised.
///
/// Searches whatever text it is given. For a file with a header at the top that
/// must be the header alone: a test string further down that names another
/// licence says nothing about this file.
fn detect_header_license(head: &str) -> Option<&'static str> {
    // Prefer an explicit SPDX tag if present.
    if let Some(caps) = SPDX_RE.captures(head) {
        // A choice or combination of licences is none of the supported ones.
        let rest = caps.get(0).map_or("", |m| &head[m.end()..]);
        let line = rest.lines().next().unwrap_or("");
        if [" OR ", " AND ", " WITH "]
            .iter()
            .any(|op| line.contains(op))
        {
            return None;
        }
        let id = caps.get(1).map_or("", |m| m.as_str());
        return match id.to_ascii_lowercase().as_str() {
            "apache-2.0" => Some("apache-2.0"),
            "mit" => Some("mit"),
            "gpl-3.0" | "gpl-3.0-only" | "gpl-3.0-or-later" => Some("gpl-3.0"),
            "bsd-3-clause" => Some("bsd-3-clause"),
            _ => None,
        };
    }

    // Fingerprint-based detection.
    if APACHE_FP.is_match(head) {
        return Some("apache-2.0");
    }
    if MIT_FP.is_match(head) {
        return Some("mit");
    }
    if GPL3_FP.is_match(head) {
        return Some("gpl-3.0");
    }
    if BSD3_FP.is_match(head) {
        return Some("bsd-3-clause");
    }
    None
}

// ── Body License-Name Replacement ───────────────────────────────────────────

/// Human-readable display name for a SPDX identifier.
fn license_display_name(spdx: &str) -> &'static str {
    match spdx {
        "apache-2.0" => "Apache License, Version 2.0",
        "mit" => "MIT License",
        "gpl-3.0" => "GNU General Public License v3.0",
        "bsd-3-clause" => "BSD 3-Clause License",
        _ => "Unknown",
    }
}

/// Shields.io badge fragment for a license (used in `img.shields.io/badge/…`).
fn license_badge_fragment(spdx: &str) -> &'static str {
    match spdx {
        "apache-2.0" => "License-Apache%202.0-blue.svg",
        "mit" => "License-MIT-blue.svg",
        "gpl-3.0" => "License-GPL%20v3-blue.svg",
        "bsd-3-clause" => "License-BSD%203--Clause-blue.svg",
        _ => "License-Unknown-lightgrey.svg",
    }
}

/// Shields.io Markdown badge label for a license.
fn license_badge_label(spdx: &str) -> &'static str {
    match spdx {
        "apache-2.0" => "License: Apache 2.0",
        "mit" => "License: MIT",
        "gpl-3.0" => "License: GPL v3",
        "bsd-3-clause" => "License: BSD 3-Clause",
        _ => "License",
    }
}

/// SPDX identifier in the canonical casing expected by tooling.
fn license_spdx_canonical(spdx: &str) -> &str {
    match spdx {
        "apache-2.0" => "Apache-2.0",
        "mit" => "MIT",
        "gpl-3.0" => "GPL-3.0-only",
        "bsd-3-clause" => "BSD-3-Clause",
        _ => spdx,
    }
}

/// Replace targeted license-name patterns in the body of a file.
///
/// This only touches well-known patterns (SPDX tags, shield.io badges,
/// "licensed under" prose) — generic mentions of license names (e.g. in
/// dependency lists) are intentionally left alone.
fn replace_license_mentions(content: &str, from: &str, to: &str) -> Result<String> {
    let mut out = content.to_string();

    // 1. SPDX-License-Identifier tags.
    let spdx_from = license_spdx_canonical(from);
    let spdx_to = license_spdx_canonical(to);
    let spdx_pat = Regex::new(&format!(
        r"(?i)(SPDX-License-Identifier:\s*){}",
        regex::escape(spdx_from)
    ))
    .context("Invalid Regex pattern for SPDX-License-Identifier")?;
    out = spdx_pat
        .replace_all(&out, format!("${{1}}{spdx_to}"))
        .to_string();

    // 2. Shields.io badge URLs.
    let badge_from = license_badge_fragment(from);
    let badge_to = license_badge_fragment(to);
    out = out.replace(badge_from, badge_to);

    // 3. Shields.io badge alt-text / Markdown label.
    let label_from = license_badge_label(from);
    let label_to = license_badge_label(to);
    out = out.replace(label_from, label_to);

    // 4. "licensed under the <License Name>" prose (case-insensitive).
    let name_from = license_display_name(from);
    let name_to = license_display_name(to);
    if name_from != "Unknown" && name_to != "Unknown" {
        // Plain text.
        let prose_pat = Regex::new(&format!(r"(?i){}", regex::escape(name_from)))
            .context("Invalid Regex pattern for license prose")?;
        out = prose_pat.replace_all(&out, name_to).to_string();
        // Bold Markdown variant: **MIT License** → **Apache License, Version 2.0**
        let bold_from = format!("**{name_from}**");
        let bold_to = format!("**{name_to}**");
        out = out.replace(&bold_from, &bold_to);
    }

    Ok(out)
}

// ── Binary Detection ────────────────────────────────────────────────────────

fn is_binary(content: &str) -> bool {
    if content.contains('\0') {
        return true;
    }
    let mut limit = content.len().min(1024);
    while limit > 0 && !content.is_char_boundary(limit) {
        limit -= 1;
    }
    let sample = &content[..limit];
    if sample.is_empty() {
        return false;
    }
    let non_printable = sample
        .chars()
        .filter(|c| {
            let code = *c as u32;
            code < 9 || (code > 13 && code < 32) || (code > 126 && code < 160)
        })
        .count();
    #[allow(clippy::cast_precision_loss)]
    let ratio = non_printable as f64 / sample.len() as f64;
    ratio > 0.1
}

// ── File Discovery ──────────────────────────────────────────────────────────

// Directory excludes are now sourced from `.gitignore` via crate::gitignore.

fn collect_files_from_globs(patterns: &[String], verbose: bool) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if verbose {
        eprintln!("Searching with glob patterns...");
    }
    for pattern in patterns {
        for entry in glob(pattern).context("Failed to read glob pattern")? {
            match entry {
                Ok(path) if path.is_file() => files.push(path),
                _ => {}
            }
        }
    }
    Ok(files)
}

fn collect_files_from_git(verbose: bool) -> Option<Vec<PathBuf>> {
    if verbose {
        eprintln!("Attempting git ls-files...");
    }
    let output = Command::new("git").arg("ls-files").output().ok()?;
    if !output.status.success() {
        return None;
    }

    let mut files: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .collect();

    // Also pick up untracked (but not ignored) files
    if let Ok(untracked) = Command::new("git")
        .args(["ls-files", "-o", "--exclude-standard"])
        .output()
    {
        if untracked.status.success() {
            files.extend(
                String::from_utf8_lossy(&untracked.stdout)
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(PathBuf::from),
            );
        }
    }

    Some(files)
}

fn collect_files_from_walk(root: &Path) -> Vec<PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(walkdir::DirEntry::into_path)
        .collect()
}

/// Whether a path is a git hook this tool does not own.
///
/// Hook files are installed artifacts, not repository source. Their canonical
/// content lives in `crates/resq-cli/templates/git-hooks`, carries its own header
/// naming `ResQ Software`, and `install-hooks.sh` verifies each one against a
/// pinned SHA-256 before writing it.
///
/// Stamping them breaks that. This command's default author is
/// `ResQ Systems, Inc.`, which it reads as an author mismatch on a canonical hook,
/// so it strips the header and writes its own — and the file no longer matches the
/// pinned digest. Re-installing restores canonical, the next commit rewrites it
/// again, and the two fight forever. Measured across the org: six repositories
/// carried hooks, and not one still matched canonical.
///
/// Skipped even when named explicitly, since the `pre-commit` step passes its
/// staged set and would otherwise rewrite a hook the moment anyone commits one.
///
/// Only the six canonical names, and only inside a hooks directory. Everything
/// else there — `local-*` overrides, a `README.md` — is written by the repository
/// that hosts it, is not digest-pinned, and stays under the normal policy.
/// How far into a file to look for a generator's self-identification.
///
/// Generators put the marker in the first comment block. Scanning further would
/// start matching the same words in ordinary prose — a contributing guide that
/// says "do not edit the generated output" is not itself generated.
const GENERATED_MARKER_SCAN_LINES: usize = 10;

/// Generated files belong to whatever produced them, not to this tool.
///
/// Two separate harms, both observed rather than imagined:
///
/// 1. Corruption. `prepend_header` knows how to step over a shebang and nothing
///    else, so in a file whose first line is a required directive of some other
///    kind the header goes *above* it. Compiled agentic-workflow lock files must
///    open with `# gh-aw-metadata: {...}`; in four repositories here that line
///    ended up on line 15, behind a fourteen-line licence header.
/// 2. Churn. Even placed correctly, the header is dropped the next time the file
///    is produced, so every recompile shows as a spurious diff.
///
/// Skipping is the honest answer. A licence header on a file no human edits buys
/// nothing, and the generator's output is covered by the repository's licence
/// regardless. This runs before the explicit-path check, as `is_managed_hook`
/// does: naming the file does not make rewriting it correct.
fn is_generated(path: &Path) -> bool {
    // By name first: cheap, and this is the case that corrupts rather than
    // merely churns, so it should not depend on the marker surviving.
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".lock.yml"))
    {
        return true;
    }

    // A file that cannot be read as text is not something to claim is generated;
    // let the normal path report whatever error it reports.
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };

    has_generated_marker(&content)
}

/// Whether a generator identified itself near the top of `content`.
///
/// Split out from [`is_generated`] so the matching rule can be tested without
/// touching the filesystem.
fn has_generated_marker(content: &str) -> bool {
    const MARKERS: [&str; 4] = [
        "do not edit",
        "@generated",
        "automatically generated",
        "autogenerated",
    ];

    content
        .lines()
        .take(GENERATED_MARKER_SCAN_LINES)
        .any(|line| {
            let lower = line.to_ascii_lowercase();
            MARKERS.iter().any(|m| lower.contains(m))
        })
}

/// A markdown file whose frontmatter must stay at the very start.
///
/// `prepend_header` places a header above everything but a BOM, a shebang and
/// an XML or PHP opening tag. A YAML frontmatter fence belongs in that same
/// category and is not in it, so the header goes above the opening `---` and
/// the frontmatter stops being frontmatter.
///
/// That is not hypothetical. Across this organisation it has silently broken
/// compiled workflow sources -- `gh-aw` reports `Frontmatter text (0 chars)`
/// and then a config hash mismatch -- and agent skill files, which load with
/// no description because their `name` and `description` keys are never read.
///
/// Skipping, rather than placing the header after the fence: putting it there
/// would also require `locate` to look there, and the two functions already
/// disagree about where a preamble ends. Skipping cannot corrupt and cannot
/// loop, and it matches what the unaffected repositories do -- their
/// frontmatter-led workflow files carry no header at all.
///
/// Deliberately restricted to markdown. In YAML a leading `---` is a document
/// start, not frontmatter, and a comment above it is perfectly legal -- those
/// files should still be stamped.
fn has_protected_frontmatter(path: &Path) -> bool {
    let is_markdown = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        let e = e.to_ascii_lowercase();
        e == "md" || e == "markdown" || e == "mdx"
    });
    if !is_markdown {
        return false;
    }

    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };

    starts_with_frontmatter(&content)
}

/// Whether `content` opens with a closed YAML frontmatter block.
///
/// A closing fence is required. Without that check a markdown file opening
/// with a horizontal rule would be mistaken for frontmatter and never stamped.
fn starts_with_frontmatter(content: &str) -> bool {
    let body = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut lines = body.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return false;
    }
    lines.any(|l| {
        let t = l.trim_end();
        t == "---" || t == "..."
    })
}

fn is_managed_hook(path: &Path) -> bool {
    const CANONICAL: [&str; 6] = [
        "pre-commit",
        "commit-msg",
        "prepare-commit-msg",
        "pre-push",
        "post-checkout",
        "post-merge",
    ];

    let in_hooks_dir = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == ".git-hooks" || n == "git-hooks");

    in_hooks_dir
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| CANONICAL.contains(&n))
}

fn discover_files(args: &CopyrightArgs) -> Result<Vec<PathBuf>> {
    let root = crate::utils::find_project_root();

    // Naming a file is a more specific instruction than any discovery rule, so the
    // gitignore filter below is skipped for it. `git add -f` makes "tracked and
    // ignored" a reachable combination, and a staged file in that state would
    // otherwise be dropped here — leaving `pre-commit` reporting success on a file
    // it never gave a header. `--exclude` and `--ext` still apply: those are the
    // caller's own narrowing, not a rule inferred from the repository.
    let explicit = !args.paths.is_empty();

    let raw = if explicit {
        args.paths
            .iter()
            .map(|p| {
                if p.is_absolute() {
                    p.clone()
                } else {
                    root.join(p)
                }
            })
            .collect()
    } else if !args.glob.is_empty() {
        // Adjust globs to be relative to root or handle them as is
        collect_files_from_globs(&args.glob, args.verbose)?
    } else if let Some(git_files) = collect_files_from_git(args.verbose) {
        git_files.into_iter().map(|p| root.join(p)).collect()
    } else {
        if args.verbose {
            eprintln!(
                "git not available, falling back to directory walk from {}.",
                root.display()
            );
        }
        collect_files_from_walk(&root)
    };

    // Gitignore rules are matched correctly (wildcards, negations, anchoring)
    // via the `ignore` crate. User-supplied `--exclude` values keep their
    // original substring semantics. The old code merged both into one bag and
    // substring-matched everything, so `copyright` rewrote gitignored
    // `generated/*.rs` and skipped any path merely containing an excluded name.
    let ignore_matcher = crate::gitignore::load(&root);

    // Normalize extensions for filtering
    let ext_filter: HashSet<String> = args
        .ext
        .iter()
        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
        .collect();

    let files: Vec<PathBuf> = raw
        .into_iter()
        .filter(|p| !is_managed_hook(p))
        .filter(|p| !is_generated(p))
        .filter(|p| !has_protected_frontmatter(p))
        .filter(|p| explicit || !ignore_matcher.is_ignored(p, false))
        .filter(|p| {
            let s = p.to_string_lossy();
            !args.exclude.iter().any(|ex| s.contains(ex.as_str()))
        })
        .filter(|p| {
            if ext_filter.is_empty() {
                return true;
            }
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| ext_filter.contains(&e.to_ascii_lowercase()))
        })
        .collect();

    // Deduplicate (globs or git can return dupes)
    let mut seen = HashSet::with_capacity(files.len());
    Ok(files
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect())
}

// ── Processing ──────────────────────────────────────────────────────────────

#[derive(Default)]
struct Stats {
    updated: usize,
    skipped: usize,
    missing: usize,
    mismatched: usize,
    errors: usize,
}

/// Process a single file to update its copyright header.
///
/// # Errors
/// Returns an error if reading from or writing to the file fails, or if license replacement fails.
fn process_file(
    path: &Path,
    license_body: &str,
    args: &CopyrightArgs,
    stats: &mut Stats,
) -> Result<()> {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) => {
            if args.verbose {
                eprintln!("Skipping {}: {e}", path.display());
            }
            stats.skipped += 1;
            return Ok(());
        }
    };

    if content.trim().is_empty() || is_binary(&content) {
        stats.skipped += 1;
        return Ok(());
    }

    let Some(style) = get_comment_style(path, &content) else {
        if args.verbose {
            eprintln!("Skipping (unsupported type): {}", path.display());
        }
        stats.skipped += 1;
        return Ok(());
    };

    let already_has_header = has_header(&content);
    let located = header::locate(&content);
    // Text further down says nothing about this file's own licence or holder,
    // so it is only consulted when there is no header at the top.
    let header_text = match &located {
        Located::Found(header) => header.text.as_str(),
        Located::Unclear { text, .. } => text,
        Located::Absent => content.as_str(),
    };
    let (detected_license, detected_author) = if already_has_header {
        (
            detect_header_license(header_text),
            detect_header_author(header_text),
        )
    } else {
        (None, None)
    };
    let is_license_mismatch =
        already_has_header && detected_license.is_some_and(|d| d != args.license);
    // A header may name several holders. Ours being one of them is enough.
    let names_author = !matches!(located, Located::Absent)
        && header::holders(header_text).any(|holder| holder == args.author);
    let is_author_mismatch = already_has_header
        && !names_author
        && detected_author.as_deref().is_some_and(|a| a != args.author);
    let is_mismatch = is_license_mismatch || is_author_mismatch;

    // --check mode: report missing *and* mismatched headers.
    if args.check {
        if !already_has_header {
            println!("Missing header: {}", path.display());
            stats.missing += 1;
        } else if is_license_mismatch {
            println!(
                "Mismatched license ({} → {}): {}",
                detected_license.unwrap_or("unknown"),
                args.license,
                path.display()
            );
            stats.mismatched += 1;
        } else if is_author_mismatch {
            println!(
                "Mismatched author ({} → {}): {}",
                detected_author.as_deref().unwrap_or("unknown"),
                args.author,
                path.display()
            );
            stats.mismatched += 1;
        }
        return Ok(());
    }

    // A file that already carries a header under a DIFFERENT licence is never
    // rewritten without `--relicense`, and neither `--force` nor an author
    // mismatch is sufficient.
    //
    // This is a correctness guard, not caution. Previously any mismatch —
    // including an author mismatch alone — triggered a rewrite, and when the
    // existing licence was unrecognised the rebuild fell back to
    // `args.license`. Run with no flags at all, that turned
    //
    //     # Copyright (c) 2026 ResQ. All Rights Reserved.   (proprietary)
    //     # Copyright (c) 2019 Some Third Party ... MIT License
    //
    // into Apache-2.0 headers attributed to `--author`, destroying a third
    // party's copyright notice. The tool called it "Migrated".
    //
    // Two distinct refusals, because "a licence I recognise and it is not
    // ours" and "a header I cannot classify" need different reporting:
    //   - recognised and different  -> would relicense
    //   - present but unrecognised  -> cannot prove a rewrite is safe
    // Treating an unclassifiable header as absent is how the second case got
    // silently overwritten.
    if already_has_header && !args.relicense {
        let foreign = match detected_license {
            Some(detected) if detected != args.license => Some(detected),
            None => Some("unrecognised"),
            Some(_) => None,
        };
        if let Some(detected) = foreign {
            println!(
                "Refusing to rewrite ({} header, target {}): {}",
                detected,
                args.license,
                path.display()
            );
            eprintln!("   pass --relicense to change it deliberately");
            stats.skipped += 1;
            return Ok(());
        }
    }

    // An explicit `--relicense` on a header that is not already the target
    // licence is itself a reason to rewrite. Without this the flag could be
    // accepted and then silently do nothing: a proprietary header already
    // naming `--author` has `detected_license == None`, so the licence
    // mismatch is false and the author mismatch is false too, leaving
    // `needs_rewrite` false. The refusal above is bypassed, the command exits
    // 0, and the header is still proprietary.
    let relicense_requested =
        args.relicense && already_has_header && detected_license != Some(args.license.as_str());

    // Decide whether we need to rewrite this file. Reaching here means there is
    // no header, its licence matches the target, or relicensing was asked for
    // explicitly — so an author normalisation cannot change the licence by
    // accident.
    let needs_rewrite = !already_has_header       // no header yet
        || args.force                              // explicit force
        || relicense_requested                     // explicit licence change
        || is_mismatch; // wrong license OR wrong author

    if !needs_rewrite {
        if args.verbose {
            eprintln!("Skipping (correct header): {}", path.display());
        }
        stats.skipped += 1;
        return Ok(());
    }

    // Replace stale license-name mentions in the body when migrating.
    let migrate = |text: &str| match detected_license {
        Some(old) if old != args.license => replace_license_mentions(text, old, &args.license),
        _ => Ok(text.to_string()),
    };
    let new_content = match &located {
        Located::Unclear { reason, .. } => {
            println!(
                "Refusing to rewrite (cannot tell where the header ends, {reason}): {}",
                path.display()
            );
            stats.skipped += 1;
            return Ok(());
        }
        Located::Found(header) if relicense_requested && header.unknown_terms => {
            println!(
                "Refusing to rewrite (licence text below the header is not recognised): {}",
                path.display()
            );
            stats.skipped += 1;
            return Ok(());
        }
        Located::Found(header) => {
            let new_header = header.render(style, license_body);
            let new_header = if content.contains("\r\n") {
                new_header.replace('\n', "\r\n")
            } else {
                new_header
            };
            format!(
                "{}{new_header}{}",
                migrate(header.before)?,
                migrate(header.after)?
            )
        }
        Located::Absent => prepend_header(&migrate(&content)?, &build_header(style, license_body)),
    };

    if args.dry_run {
        if is_mismatch {
            println!(
                "Would migrate ({} → {}): {}",
                detected_license.unwrap_or("unknown"),
                args.license,
                path.display()
            );
        } else {
            println!("Would update: {}", path.display());
        }
        stats.updated += 1;
        return Ok(());
    }

    match fs::write(path, &new_content) {
        Ok(()) => {
            if is_mismatch {
                if args.verbose {
                    eprintln!(
                        "Migrated ({} → {}): {}",
                        detected_license.unwrap_or("unknown"),
                        args.license,
                        path.display()
                    );
                }
                stats.mismatched += 1;
            } else if args.verbose {
                eprintln!("Updated: {}", path.display());
            }
            stats.updated += 1;
        }
        Err(e) => {
            eprintln!("Error writing {}: {e}", path.display());
            stats.errors += 1;
        }
    }
    Ok(())
}

/// Prepend header, below whatever has to stay at the top of the file.
fn prepend_header(content: &str, header: &str) -> String {
    let (top, rest) = content.split_at(header::insertion_point(content));
    if header::shebang_len(content) == 0 {
        return format!("{top}{header}{rest}");
    }
    let rest = rest.trim_start_matches(['\r', '\n']);
    format!("{}\n\n{header}{rest}", top.trim_end())
}

// ── Entry Point ─────────────────────────────────────────────────────────────

/// Run the copyright header management command.
/// Runs the copyright tool with the provided arguments.
///
/// # Errors
/// Returns an error if the license year is invalid, the license file cannot be read,
/// or if processing any of the files fails.
pub fn run(args: &CopyrightArgs) -> Result<()> {
    // Validate license upfront
    if !VALID_LICENSES.contains(&args.license.as_str()) {
        anyhow::bail!(
            "Invalid license type: '{}'. Valid options: {:?}",
            args.license,
            VALID_LICENSES
        );
    }

    let year = args
        .year
        .clone()
        .unwrap_or_else(|| chrono::Utc::now().year().to_string());
    let license_body = get_license_template(&args.license, &args.author, &year)?;

    let files = discover_files(args)?;
    if args.verbose {
        eprintln!("Found {} files to process.", files.len());
    }

    let mut stats = Stats::default();

    for path in &files {
        process_file(path, &license_body, args, &mut stats)?;
    }

    // Report results
    if args.check {
        let problems = stats.missing + stats.mismatched;
        if problems > 0 {
            anyhow::bail!(
                "{} file(s) have issues ({} missing, {} mismatched).",
                problems,
                stats.missing,
                stats.mismatched
            );
        }
        if args.verbose {
            println!("All files have correct copyright headers.");
        }
    } else if stats.updated > 0 || stats.errors > 0 {
        println!(
            "Done. Updated: {}, Migrated: {}, Skipped: {}, Errors: {}",
            stats.updated, stats.mismatched, stats.skipped, stats.errors
        );
    }

    Ok(())
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A trailing period is sentence punctuation unless it abbreviates a legal
    /// suffix.
    ///
    /// `ResQ. All Rights Reserved.` means the holder is `ResQ`. Keeping the
    /// period filed it separately from plain `ResQ`, which split one holder into
    /// two across a whole-org census — 825 files in one repo looked like a
    /// different copyright holder when they were correctly stamped and only
    /// badly read.
    #[test]
    fn a_sentence_period_is_dropped_but_a_legal_suffix_keeps_its_own() {
        assert_eq!(
            detect_header_author("# Copyright 2026 ResQ. All Rights Reserved.\nx = 1"),
            Some("ResQ".to_string())
        );
        assert_eq!(
            detect_header_author("# Copyright 2026 ResQ Systems, Inc. All Rights Reserved.\nx = 1"),
            Some("ResQ Systems, Inc.".to_string())
        );
        assert_eq!(
            detect_header_author("// Copyright 2024 Acme Corp. All rights reserved\nfn f() {}"),
            Some("Acme Corp.".to_string())
        );
    }

    /// Licence prose on the same line must not become the author.
    ///
    /// `AUTHOR_RE` captures to end of line, so a Markdown licence line yielded
    /// `ResQ. Licensed under the [Apache License, Version 2.0](./LICENSE)` as a
    /// holder — and that value is written back into files. It is the more
    /// dangerous of the two capture defects because it reads as almost plausible
    /// in a diff, whereas a stray trailing period looks obviously wrong.
    #[test]
    fn licence_prose_after_the_holder_is_not_captured_as_the_author() {
        assert_eq!(
            detect_header_author(
                "Copyright 2026 ResQ. Licensed under the [Apache License, Version 2.0](./LICENSE)\n"
            ),
            Some("ResQ".to_string())
        );
        assert_eq!(
            detect_header_author("# Copyright 2026 ResQ Software SPDX-License-Identifier: MIT\n"),
            Some("ResQ Software".to_string())
        );
        assert_eq!(
            detect_header_author("# Copyright 2026 ResQ see https://example.invalid/terms\n"),
            Some("ResQ".to_string())
        );
    }

    #[test]
    fn managed_hooks_are_skipped() {
        // Consumer repositories install to `.git-hooks/`; the canonical copies live
        // under `templates/git-hooks/` here. Both are owned elsewhere.
        assert!(is_managed_hook(Path::new(".git-hooks/pre-commit")));
        assert!(is_managed_hook(Path::new("/repo/.git-hooks/commit-msg")));
        assert!(is_managed_hook(Path::new(
            "crates/resq-cli/templates/git-hooks/pre-push"
        )));
    }

    #[test]
    fn ordinary_paths_are_not_managed_hooks() {
        // Component equality, so a name merely containing the word is untouched.
        assert!(!is_managed_hook(Path::new("src/git-hooks.rs")));
        assert!(!is_managed_hook(Path::new("docs/git-hooks-guide.md")));
        assert!(!is_managed_hook(Path::new("src/hooks/use_thing.rs")));
        assert!(!is_managed_hook(Path::new("crates/resq-cli/src/main.rs")));
    }

    #[test]
    fn repo_owned_files_beside_the_hooks_are_still_stamped() {
        // `local-*` and the directory's own README belong to the repository that
        // hosts them. They are not digest-pinned, so normal policy applies.
        assert!(!is_managed_hook(Path::new(".git-hooks/local-pre-commit")));
        assert!(!is_managed_hook(Path::new(".git-hooks/local-pre-push")));
        assert!(!is_managed_hook(Path::new(".git-hooks/README.md")));
    }

    #[test]
    fn a_canonical_name_outside_a_hooks_directory_is_not_exempt() {
        // The exemption is about where the file lives, not what it is called.
        assert!(!is_managed_hook(Path::new("scripts/pre-commit")));
        assert!(!is_managed_hook(Path::new("pre-push")));
    }

    #[test]
    fn test_has_header_positive() {
        assert!(has_header("// Copyright (c) 2024 Acme\nfn main() {}"));
        assert!(has_header("# copyright 2023 Foo\nimport os"));
        assert!(has_header("/* SPDX-License-Identifier: MIT */\n"));
    }

    #[test]
    fn test_has_header_negative() {
        assert!(!has_header("fn main() { println!(\"hello\"); }"));
        assert!(!has_header("#!/usr/bin/env python\nimport sys"));
    }

    #[test]
    fn test_is_binary() {
        assert!(is_binary("\0ELF binary content"));
        assert!(!is_binary("fn main() { println!(\"hello\"); }"));
    }

    #[test]
    fn test_is_binary_char_boundary() {
        // '─' is 3 bytes: [226, 148, 128]
        // We want to place it so it straddles the 1024 byte boundary.
        let mut content = "a".repeat(1023);
        content.push('─'); // bytes 1023, 1024, 1025
        content.push_str(" rest of content");

        // This should not panic
        assert!(!is_binary(&content));
    }

    #[test]
    fn test_build_header_block() {
        let header = build_header(&C_STYLE_BLOCK, "Copyright 2024 Test");
        assert!(header.starts_with("/**\n"));
        assert!(header.contains(" * Copyright 2024 Test"));
        assert!(header.contains(" */\n"));
    }

    #[test]
    fn test_build_header_line() {
        let header = build_header(&HASH_LINE, "Copyright 2024 Test");
        assert!(header.starts_with("# Copyright 2024 Test\n"));
        assert!(!header.contains("/**"));
    }

    #[test]
    fn test_shebang_preserved() {
        let content = "#!/usr/bin/env python\nimport os\n";
        let header = "# Copyright 2024 Test\n\n";
        let result = prepend_header(content, header);
        assert!(result.starts_with("#!/usr/bin/env python\n"));
        assert!(result.contains("# Copyright 2024 Test"));
        assert!(result.contains("import os"));
    }

    #[test]
    fn a_one_line_block_header_is_located_without_its_markers() {
        let Located::Found(header) = header::locate("/** Copyright (c) 2023 Old */\nfn main() {}")
        else {
            panic!("header not found");
        };
        assert_eq!(header.before, "");
        assert_eq!(header.text, "Copyright (c) 2023 Old");
        assert_eq!(header.after, "fn main() {}");
    }

    #[test]
    fn test_get_comment_style() {
        let rs_path = Path::new("main.rs");
        let py_path = Path::new("script.py");
        let html_path = Path::new("index.html");

        assert!(get_comment_style(rs_path, "fn main()")
            .expect("Should return comment style for .rs")
            .open
            .is_some());
        assert!(get_comment_style(py_path, "import os")
            .expect("Should return comment style for .py")
            .open
            .is_none());
        assert!(get_comment_style(html_path, "<html>")
            .expect("Should return comment style for .html")
            .open
            .is_some());
    }

    #[test]
    fn test_license_templates() {
        for license in VALID_LICENSES {
            let result = get_license_template(license, "Test", "2024");
            assert!(result.is_ok(), "Failed for license: {license}");
            assert!(
                result.expect("Should generate theme").contains("2024"),
                "Template should contain year"
            );
        }
        assert!(get_license_template("invalid", "Test", "2024").is_err());
    }

    // ── License Detection Tests ─────────────────────────────────────────

    #[test]
    fn test_detect_apache_header() {
        let content = "/*\n * Copyright 2024 Acme\n *\n * Licensed under the Apache License, Version 2.0\n */\nfn main() {}";
        assert_eq!(detect_header_license(content), Some("apache-2.0"));
    }

    #[test]
    fn test_detect_mit_header() {
        let content = "/*\n * Copyright (c) 2024 Acme\n *\n * Permission is hereby granted, free of charge\n */\nfn main() {}";
        assert_eq!(detect_header_license(content), Some("mit"));
    }

    #[test]
    fn test_detect_gpl_header() {
        let content = "# Copyright (C) 2024 Acme\n# GNU General Public License v3\nimport os";
        assert_eq!(detect_header_license(content), Some("gpl-3.0"));
    }

    #[test]
    fn test_detect_bsd_header() {
        let content = "/*\n * Copyright (c) 2024 Acme\n * Redistribution and use in source and binary forms, with or without modification, are permitted\n */\nint main() {}";
        assert_eq!(detect_header_license(content), Some("bsd-3-clause"));
    }

    #[test]
    fn test_detect_spdx_tag() {
        assert_eq!(
            detect_header_license("// SPDX-License-Identifier: MIT\nfn main() {}"),
            Some("mit")
        );
        assert_eq!(
            detect_header_license("// SPDX-License-Identifier: Apache-2.0\nfn main() {}"),
            Some("apache-2.0")
        );
    }

    #[test]
    fn test_detect_no_license() {
        assert_eq!(
            detect_header_license("// Copyright (c) 2024 Acme\nfn main() {}"),
            None
        );
    }

    // ── Author Detection Tests ──────────────────────────────────────────

    #[test]
    fn test_detect_author_basic() {
        assert_eq!(
            detect_header_author("# Copyright 2026 ResQ Software\nfoo"),
            Some("ResQ Software".to_string())
        );
    }

    #[test]
    fn test_detect_author_with_c_marker_preserves_legal_period() {
        // "Corp." ending must stay — it's part of the legal name.
        assert_eq!(
            detect_header_author("// Copyright (c) 2024 Acme Corp.\nfn main() {}"),
            Some("Acme Corp.".to_string())
        );
    }

    #[test]
    fn test_detect_author_with_capital_c_marker() {
        assert_eq!(
            detect_header_author("# Copyright (C) 2024 Acme\nx = 1"),
            Some("Acme".to_string())
        );
    }

    #[test]
    fn test_detect_author_year_range_preserves_inc_period() {
        // "ResQ Systems, Inc." with trailing legal period must round-trip.
        assert_eq!(
            detect_header_author("// Copyright 2024-2026 ResQ Systems, Inc.\nfn main() {}"),
            Some("ResQ Systems, Inc.".to_string())
        );
    }

    #[test]
    fn test_detect_author_strips_all_rights_reserved() {
        assert_eq!(
            detect_header_author(
                "/*\n * Copyright (c) 2024 Acme Corp. All rights reserved.\n */\nint main() {}"
            ),
            Some("Acme Corp.".to_string())
        );
    }

    #[test]
    fn test_detect_author_bsd_comma() {
        assert_eq!(
            detect_header_author(
                "/*\n * Copyright (c) 2024, Acme\n * All rights reserved.\n */\nint main() {}"
            ),
            Some("Acme".to_string())
        );
    }

    #[test]
    fn test_detect_author_block_comment() {
        let content = "/*\n * Copyright 2026 ResQ Software\n *\n * Licensed under Apache-2.0\n */\nfn main() {}";
        assert_eq!(
            detect_header_author(content),
            Some("ResQ Software".to_string())
        );
    }

    #[test]
    fn test_detect_author_none_when_no_copyright_line() {
        assert_eq!(
            detect_header_author("// SPDX-License-Identifier: Apache-2.0\nfn main() {}"),
            None
        );
    }

    #[test]
    fn test_detect_author_none_on_empty() {
        assert_eq!(detect_header_author(""), None);
    }

    // ── Body License-Name Replacement Tests ─────────────────────────────

    #[test]
    fn test_replace_spdx_identifier() {
        let input = "// SPDX-License-Identifier: MIT\nfn main() {}";
        let result = replace_license_mentions(input, "mit", "apache-2.0").unwrap();
        assert!(result.contains("SPDX-License-Identifier: Apache-2.0"));
        assert!(!result.contains("SPDX-License-Identifier: MIT"));
    }

    #[test]
    fn test_replace_badge_url() {
        let input = "[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)";
        let result = replace_license_mentions(input, "mit", "apache-2.0").unwrap();
        assert!(result.contains("License-Apache%202.0-blue.svg"));
        assert!(result.contains("License: Apache 2.0"));
        assert!(!result.contains("License-MIT-blue.svg"));
    }

    #[test]
    fn test_replace_prose_license_name() {
        let input = "This project is licensed under the **MIT License** - see LICENSE.";
        let result = replace_license_mentions(input, "mit", "apache-2.0").unwrap();
        assert!(result.contains("**Apache License, Version 2.0**"));
        assert!(!result.contains("MIT License"));
    }

    #[test]
    fn test_replace_no_false_positives() {
        // Should not change dependency-level mentions that don't match known patterns.
        let input = "dependencies:\n  some-lib: MIT\n  other-lib: BSD";
        let result = replace_license_mentions(input, "mit", "apache-2.0").unwrap();
        // "MIT" alone without "License" suffix should not be replaced
        // (the prose pattern matches "MIT License", not bare "MIT")
        assert!(result.contains("some-lib: MIT"));
    }

    #[test]
    fn test_lock_yml_is_generated_by_name() {
        // The case that corrupts rather than merely churns: these must open with
        // their own metadata directive, so a header prepended above it breaks the
        // file. Recognised by name, so it does not depend on a marker surviving.
        assert!(is_generated(Path::new(
            ".github/workflows/ai-auditor.lock.yml"
        )));
        assert!(is_generated(Path::new("ci.lock.yml")));
    }

    #[test]
    fn test_ordinary_yaml_is_not_generated_by_name() {
        // `.yml` alone is not a signal; hand-written workflows still get headers.
        assert!(!is_generated(Path::new(".github/workflows/ci.yml")));
        assert!(!is_generated(Path::new("lock.yml")));
    }

    #[test]
    fn test_generated_markers_recognised() {
        assert!(has_generated_marker("# DO NOT EDIT\nfoo: bar\n"));
        assert!(has_generated_marker(
            "// Code generated by foo. DO NOT EDIT.\n"
        ));
        assert!(has_generated_marker("# @generated\n"));
        assert!(has_generated_marker(
            "# This file is automatically generated.\n"
        ));
        assert!(has_generated_marker(
            "# AUTOGENERATED -- changes will be lost\n"
        ));
    }

    #[test]
    fn test_marker_matching_is_case_insensitive() {
        assert!(has_generated_marker("# do not edit\n"));
        assert!(has_generated_marker("# Do Not Edit\n"));
    }

    #[test]
    fn test_marker_only_counts_near_the_top() {
        // Prose far down a hand-written file must not disqualify it. A
        // CONTRIBUTING guide that mentions generated output is not generated.
        let mut content = String::new();
        for i in 0..40 {
            content.push_str(&format!("line {i}\n"));
        }
        content.push_str("Please do not edit the generated output by hand.\n");
        assert!(!has_generated_marker(&content));
    }

    #[test]
    fn test_marker_at_the_scan_boundary() {
        let mut content = String::new();
        for _ in 0..(GENERATED_MARKER_SCAN_LINES - 1) {
            content.push('\n');
        }
        content.push_str("# DO NOT EDIT\n");
        assert!(
            has_generated_marker(&content),
            "a marker on the last scanned line should still count"
        );
    }

    #[test]
    fn test_plain_source_is_not_generated() {
        assert!(!has_generated_marker("fn main() {}\n"));
        assert!(!has_generated_marker(""));
    }

    #[test]
    fn frontmatter_is_detected_only_when_it_closes() {
        assert!(starts_with_frontmatter("---\nname: x\n---\nbody\n"));
        assert!(starts_with_frontmatter("---\nname: x\n...\nbody\n"));
        // A horizontal rule at the top of a document is not frontmatter, and a
        // file that merely opens with one must still be stamped.
        assert!(!starts_with_frontmatter(
            "---\nJust a rule, nothing closes it\n"
        ));
        assert!(!starts_with_frontmatter("# Heading\n---\n"));
        assert!(!starts_with_frontmatter(""));
    }

    #[test]
    fn frontmatter_detection_tolerates_a_bom_and_crlf() {
        assert!(starts_with_frontmatter("\u{feff}---\nname: x\n---\n"));
        assert!(starts_with_frontmatter("---\r\nname: x\r\n---\r\n"));
    }

    #[test]
    fn only_markdown_has_protected_frontmatter() {
        // In YAML a leading `---` starts a document; a comment above it is legal,
        // so those files must keep being stamped. Guarded by extension before the
        // file is ever read, so a missing path is still a clean false here.
        assert!(!has_protected_frontmatter(Path::new("config.yml")));
        assert!(!has_protected_frontmatter(Path::new("config.yaml")));
        assert!(!has_protected_frontmatter(Path::new("main.rs")));
    }
}
