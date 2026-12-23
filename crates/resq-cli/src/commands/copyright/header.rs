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

//! Finds the licence header at the top of a file, down to the exact lines.
//!
//! A rewrite may only touch what this module identifies as header text. Every
//! other line, in the same comment or outside it, is carried over unchanged,
//! and a header whose extent is unclear is reported instead of guessed at.

use super::{
    detect_header_author, get_license_template, license_lines, CommentStyle, HEADER_RE,
    VALID_LICENSES,
};
use regex::Regex;
use std::sync::LazyLock;

/// What the top of a file holds.
pub(super) enum Located<'a> {
    /// No header above the first line of code. The file may still mention a
    /// copyright further down.
    Absent,
    Found(Header<'a>),
    /// A header is there, but where it ends cannot be told.
    Unclear {
        reason: &'static str,
        text: &'a str,
    },
}

/// A located header and the parts of the file around it.
pub(super) struct Header<'a> {
    /// Everything before the header, unchanged.
    pub before: &'a str,
    /// The header text without comment markers.
    pub text: String,
    /// Everything after the header, unchanged.
    pub after: &'a str,
    /// The header's comment goes on with text that talks about licensing but is
    /// not a text this tool knows.
    pub unknown_terms: bool,
    /// Set when the header shares a block comment with other text, so the
    /// comment has to stay open around it.
    shared: Option<SharedBlock>,
}

/// How to put a header back into a block comment that holds other text too.
struct SharedBlock {
    /// Prefix of each line inside the comment.
    line: &'static str,
    /// Opener to write first, when the header came right after it.
    open: Option<&'static str>,
    /// Closer to write last, when the header ran up to it.
    close: Option<&'static str>,
}

impl Header<'_> {
    /// The new header, laid out to go between `before` and `after`.
    pub(super) fn render(&self, style: &CommentStyle, license_text: &str) -> String {
        let Some(shared) = &self.shared else {
            let header = super::build_header(style, license_text);
            // The blank line at the end separates the header from what follows.
            return if self.after.is_empty() {
                format!("{}\n", header.trim_end())
            } else {
                header
            };
        };
        let open = shared.open.map_or_default(|o| format!("{o}\n"));
        let close = shared.close.map_or_default(|c| format!("{c}\n"));
        format!("{open}{}{close}", license_lines(shared.line, license_text))
    }
}

struct Block {
    open: &'static str,
    close: &'static str,
    /// Prefix and closer to use when writing inside such a comment.
    line: &'static str,
    write_close: &'static str,
}

const BLOCKS: &[Block] = &[
    Block {
        open: "/*",
        close: "*/",
        line: " *",
        write_close: " */",
    },
    Block {
        open: "<!--",
        close: "-->",
        line: " ",
        write_close: "-->",
    },
    // Lua and CMake
    Block {
        open: "--[[",
        close: "]]",
        line: "",
        write_close: "]]",
    },
    Block {
        open: "#[[",
        close: "]]",
        line: "",
        write_close: "]]",
    },
];

const LINE_MARKERS: &[&str] = &["//!", "///", "//", "#", "--", ";;"];

/// A copyright notice or SPDX tag at the start of a line. These stand alone:
/// the line after one is header text only if it is recognised itself.
#[allow(clippy::expect_used)]
static NOTICE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\W*(?:(?:c\)\s*)?copyright\s*(?:\(c\)|©)?\s*\d{4}|spdx-(?:license-identifier|filecopyrighttext):|all rights reserved\W*$)")
        .expect("Static regex pattern is valid")
});

#[allow(clippy::expect_used)]
static LICENCE_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^spdx-license-identifier:").expect("Static regex pattern is valid")
});

/// A licence tag with nothing after its expression.
#[allow(clippy::expect_used)]
static WHOLE_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[\w-]+:\s*\(*[\w.+-]+\)*(?:\s+(?:or|and|with)\s+\(*[\w.+-]+\)*)*\W*$")
        .expect("Static regex pattern is valid")
});

/// A licence name on a line of its own, as some headers have above the notice.
#[allow(clippy::expect_used)]
static TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?i:the )?(?i:mit|apache|bsd|gnu|isc|mozilla)(?:[ -][\w.-]+){0,4} ",
        r"(?:Licen[cs]e|LICEN[CS]E)(?i:,? v(?:ersion )?[\d.]+)?(?: ?\([^)]*\))?\W*$",
    ))
    .expect("Static regex pattern is valid")
});

/// How a short licence statement starts, as used instead of a full licence
/// text. It is replaced only if the whole line passes [`is_licence_wording`].
#[allow(clippy::expect_used)]
static STATEMENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:",
        r"(?i:(?:dual.)?licen[cs]ed under)|",
        r"(?i:this (?:program|file|software|library|project|(?:source )?code) is ",
        r"(?:licen[cs]ed|released|distributed) under)|",
        r"(?i:licen[cs]e:\s*(?:apache|mit|gpl|bsd|proprietary)\b)|",
        r"(?i:see (?:the )?)(?:LICEN[CS]E|COPYING)\b|",
        r"(?i:(?:proprietary|confidential)(?: and (?:proprietary|confidential)| information)?)",
        r"\.?(?:$| (?i:no licen[cs]e, express|all rights reserved))|",
        r"(?i:no licen[cs]e, express)|",
        r"(?i:permission is hereby granted)|",
        r"(?i:redistribution and use in source and binary)",
        r")",
    ))
    .expect("Static regex pattern is valid")
});

/// Words that suggest a text sets licence terms.
#[allow(clippy::expect_used)]
static TERMS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)licen[cs]e|warrant|redistribut|permission|proprietary|confidential")
        .expect("Static regex pattern is valid")
});

/// The end of a line whose sentence plainly goes on.
#[allow(clippy::expect_used)]
static GOES_ON_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:,|\b(?:the|an?|in|at|of|for|to|and|or|under|see|with|by|from|this|its))$")
        .expect("Static regex pattern is valid")
});

/// Every word a short licence statement may use. One other word, and the line
/// may be about something else, so it is not removed.
const STATEMENT_WORDS: &str = " a all an and any apache applicable are as at binary bsd by charge \
    clause code conditions confidential copy copying details directory distributed dual either \
    express file files folder for found free full general gnu governed gpl granted hereby http \
    https implied in information is lgpl library licence licences license licensed licenses md mit \
    more mozilla no of on opensource option or org permission please program project proprietary \
    public redistribution refer released repo repository reserved rights root see software source \
    terms text that the this to top tree txt under use v version with www you your ";

fn is_licence_wording(line: &str) -> bool {
    let is_number = |word: &str| word.chars().all(|c| c.is_ascii_digit());
    let line = words(line);
    // A separator or a bare number says nothing about a licence.
    line.split_whitespace().any(|word| !is_number(word))
        && line
            .split_whitespace()
            .all(|word| is_number(word) || STATEMENT_WORDS.contains(&format!(" {word} ")))
}

/// The words of every supported licence text, for [`is_licence_text`].
static LICENCE_WORDS: LazyLock<Vec<String>> = LazyLock::new(|| {
    VALID_LICENSES
        .iter()
        .filter_map(|license| get_license_template(license, "", "").ok())
        .map(|text| words(&text))
        .collect()
});

/// Lowercase words of `text`, with one space around each.
fn words(text: &str) -> String {
    let mut out = String::from(" ");
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        out.push_str(&word.to_lowercase());
        out.push(' ');
    }
    out
}

/// Whether `text` is a stretch of a supported licence text, however wrapped.
fn is_stretch(text: &str) -> bool {
    let text = words(text);
    text.len() > 1 && LICENCE_WORDS.iter().any(|licence| licence.contains(&text))
}

/// Whether `line` is licence text: a stretch of a few words, or a shorter one
/// that carries on from `above`, the licence line before it.
fn is_licence_text(line: &str, above: Option<&str>) -> bool {
    const ENOUGH_WORDS: usize = 4;
    (words(line).split_whitespace().count() >= ENOUGH_WORDS && is_stretch(line))
        || above.is_some_and(|above| carries_on(above, line))
}

fn carries_on(above: &str, line: &str) -> bool {
    // A separator has no words and would carry on from anything.
    line.contains(char::is_alphanumeric) && is_stretch(&format!("{above} {line}"))
}

/// Length of the shebang line, with its newline. `#![` opens a Rust attribute.
pub(super) fn shebang_len(content: &str) -> usize {
    if content.starts_with("#!") && !content.starts_with("#![") {
        line_len(content)
    } else {
        0
    }
}

/// Looks for a header in the comments above the first line of code.
pub(super) fn locate(content: &str) -> Located<'_> {
    let bom = bom_len(content);
    let mut pos = bom + shebang_len(&content[bom..]);
    // A comment that has a notice in the middle of a line.
    let mut mention = None;

    while pos < content.len() {
        let rest = &content[pos..];
        let line = &rest[..line_len(rest)];
        let text = line.trim_start();

        if text.is_empty() || is_preamble(text) {
            pos += line.len();
        } else {
            let scan = if let Some(block) = BLOCKS.iter().find(|b| text.starts_with(b.open)) {
                scan_block(content, pos + (line.len() - text.len()), block)
            } else if let Some(marker) = LINE_MARKERS.iter().find(|m| is_line_comment(text, m)) {
                scan_line_comments(content, pos, marker)
            } else {
                break;
            };
            match scan {
                Scan::Skip(end) => {
                    let comment = &content[pos..end];
                    if mention.is_none() && HEADER_RE.is_match(comment) {
                        mention = Some(comment);
                    }
                    pos = end;
                }
                Scan::Stop(located) => return located,
            }
        }
    }
    mention.map_or(Located::Absent, |text| Located::Unclear {
        reason: "the notice is part of a sentence",
        text,
    })
}

enum Scan<'a> {
    /// A comment without a header, ending at this offset.
    Skip(usize),
    Stop(Located<'a>),
}

fn scan_block<'a>(content: &'a str, start: usize, block: &Block) -> Scan<'a> {
    let inner_start = start + block.open.len();
    let inner_all = &content[inner_start..];
    let close = inner_all.find(block.close);
    let inner = &inner_all[..close.unwrap_or(inner_all.len())];

    if !inner.lines().any(|l| is_notice(strip_block_line(l))) {
        return close.map_or(Scan::Stop(Located::Absent), |c| {
            Scan::Skip(inner_start + c + block.close.len())
        });
    }

    // A second opener before the closer means the first comment was never
    // closed, and the closer belongs to the comment after it.
    let next_open = line_starts(inner).skip(1).find(|&at| {
        let line = &inner[at..];
        line[..line_len(line)].trim_start().starts_with(block.open)
    });
    let Some(close) = close.filter(|_| next_open.is_none()) else {
        return Scan::Stop(Located::Unclear {
            reason: "its comment is not closed",
            text: &inner[..next_open.unwrap_or(inner.len())],
        });
    };
    let end = inner_start + close + block.close.len();

    let starts: Vec<usize> = line_starts(inner).collect();
    let texts: Vec<&str> = inner.split('\n').map(strip_block_line).collect();
    let Extent { first, last } = match header_extent(&texts, texts.len()) {
        Ok(extent) => extent,
        Err(reason) => {
            return Scan::Stop(Located::Unclear {
                reason,
                text: inner,
            })
        }
    };
    let has_text = |lines: &[&str]| lines.iter().any(|l| !l.is_empty());
    let text_before = has_text(&texts[..first]);
    let text_after = has_text(&texts[last + 1..]);
    let text = texts[first..=last].join("\n");

    if !text_before && !text_after {
        return Scan::Stop(Located::Found(Header {
            before: &content[..start],
            text,
            after: skip_blank_lines(&content[end..], &[]),
            unknown_terms: false,
            shared: None,
        }));
    }
    Scan::Stop(Located::Found(Header {
        before: if text_before {
            &content[..inner_start + starts[first]]
        } else {
            &content[..start]
        },
        text,
        after: if text_after {
            &content[inner_start + starts[last + 1]..]
        } else {
            skip_line_end(&content[end..])
        },
        unknown_terms: has_terms(&texts[last + 1..]),
        shared: Some(SharedBlock {
            line: block.line,
            // Reuse the exact opener: `/**` starts a doc comment, `/*` does not.
            open: (!text_before).then(|| {
                if inner.starts_with('*') {
                    "/**"
                } else {
                    block.open
                }
            }),
            close: (!text_after).then_some(block.write_close),
        }),
    }))
}

fn scan_line_comments<'a>(content: &'a str, start: usize, marker: &str) -> Scan<'a> {
    // The run of comments with this marker, including blank lines between them.
    let mut starts = Vec::new();
    let mut texts = Vec::new();
    let mut end = start;
    while end < content.len() {
        let line = &content[end..end + line_len(&content[end..])];
        let text = line.trim();
        if !text.is_empty() && !is_line_comment(text, marker) {
            break;
        }
        starts.push(end);
        texts.push(text);
        end += line.len();
    }
    let stripped: Vec<&str> = texts
        .iter()
        .map(|t| {
            let text = t.strip_prefix(marker).unwrap_or(t);
            text.trim_start_matches(&marker[..1]).trim()
        })
        .collect();

    let Some(notice) = stripped.iter().position(|t| is_notice(t)) else {
        return Scan::Skip(end);
    };
    // Comments past a blank line are separate from the header's own.
    let own_end = texts[notice..]
        .iter()
        .position(|t| t.is_empty())
        .map_or(texts.len(), |i| notice + i);

    let Extent { first, last } = match header_extent(&stripped, own_end) {
        Ok(extent) => extent,
        Err(reason) => {
            return Scan::Stop(Located::Unclear {
                reason,
                text: &content[starts[notice]..starts.get(own_end).copied().unwrap_or(end)],
            })
        }
    };
    let after = starts.get(last + 1).copied().unwrap_or(end);
    Scan::Stop(Located::Found(Header {
        before: &content[..starts[first]],
        text: stripped[first..=last].join("\n"),
        after: skip_blank_lines(&content[after..], &[marker]),
        unknown_terms: has_terms(&stripped[last + 1..own_end.max(last + 1)]),
        shared: None,
    }))
}

/// First and last header line of a comment.
struct Extent {
    first: usize,
    last: usize,
}

/// What a comment line at or below the notice is.
#[derive(Clone, Copy, PartialEq)]
enum LineKind {
    Notice,
    LicenceText,
    Statement,
    Other,
}

impl LineKind {
    fn is_prose(self) -> bool {
        matches!(self, Self::LicenceText | Self::Statement)
    }
}

/// Finds the header in `lines`, which hold comment text without its markers.
/// `own_end` is where the comment that holds the notice ends.
///
/// Fails when replacing the header would take other text with it, or leave part
/// of the old header behind.
fn header_extent(lines: &[&str], own_end: usize) -> Result<Extent, &'static str> {
    const MIXED: &str = "other text sits inside it";
    const UNFINISHED: &str = "its last sentence may go on";
    const UNSURE: &str = "a line may be part of it or not";
    const SECOND_LICENCE: &str = "more licence text follows it";

    let notice = lines.iter().position(|l| is_notice(l)).unwrap_or(0);
    let mut first = notice;
    while let Some(title) = lines[..first].iter().rposition(|l| !l.is_empty()) {
        if !TITLE_RE.is_match(lines[title]) {
            break;
        }
        first = title;
    }

    let mut last = notice;
    // Kind of the line above in this paragraph, if there is one.
    let mut above: Option<LineKind> = None;
    // Lines that are not header text by themselves. Inside a paragraph of
    // licence text they can be a changed detail, such as a holder's name.
    let mut other_text = false;
    let mut gap_in_licence_text = false;
    let mut unfinished = false;
    let mut has_licence = false;
    let mut last_licence_line = None;
    for (i, line) in lines.iter().enumerate().skip(notice) {
        if line.is_empty() {
            above = None;
            other_text |= gap_in_licence_text;
            gap_in_licence_text = false;
            continue;
        }
        let licence_text = is_licence_text(line, last_licence_line);
        if i >= own_end {
            // Another comment is part of the header only if it holds the licence
            // the header lacks, or the rest of it. Otherwise it is about the code.
            let is_rest = last_licence_line.is_some_and(|above| carries_on(above, line));
            let is_licence = licence_text || LICENCE_TAG_RE.is_match(line);
            if !is_rest && (has_licence || !is_licence) {
                if licence_text {
                    return Err(SECOND_LICENCE);
                }
                break;
            }
        }
        let goes_on = above.is_some_and(LineKind::is_prose) && !ends_sentence(lines[i - 1]);
        let kind = if licence_text {
            LineKind::LicenceText
        } else if NOTICE_RE.is_match(line) {
            if LICENCE_TAG_RE.is_match(line) && !WHOLE_TAG_RE.is_match(line) {
                return Err(UNSURE);
            }
            LineKind::Notice
        } else if STATEMENT_RE.is_match(line) {
            if !is_licence_wording(line) {
                return Err(UNSURE);
            }
            LineKind::Statement
        } else if goes_on && is_licence_wording(line) {
            LineKind::Statement
        } else {
            unfinished |= goes_on
                && (GOES_ON_RE.is_match(lines[i - 1]) || line.starts_with(char::is_lowercase));
            LineKind::Other
        };
        has_licence |= kind.is_prose() || LICENCE_TAG_RE.is_match(line);
        if licence_text {
            last_licence_line = Some(*line);
        }

        if kind == LineKind::Other {
            let in_text = above == Some(LineKind::LicenceText) || gap_in_licence_text;
            if in_text && is_mostly_licence_text(line) {
                gap_in_licence_text = true;
                // Left behind unless more licence text follows.
                unfinished = true;
            } else {
                other_text = true;
            }
        } else {
            if other_text || (gap_in_licence_text && kind != LineKind::LicenceText) {
                return Err(MIXED);
            }
            gap_in_licence_text = false;
            unfinished = false;
            last = i;
        }
        above = Some(kind);
    }

    if unfinished {
        return Err(UNFINISHED);
    }

    let mut holders: Vec<String> = lines[first..=last]
        .iter()
        .filter(|l| NOTICE_RE.is_match(l))
        .filter_map(|l| detect_header_author(l))
        .collect();
    holders.sort_unstable();
    holders.dedup();
    if holders.len() > 1 {
        return Err("it names more than one copyright holder");
    }
    Ok(Extent { first, last })
}

/// Whether at least half of `line` is stretches of a supported licence text, as
/// when only a holder's name in it was changed.
fn is_mostly_licence_text(line: &str) -> bool {
    const STRETCH: usize = 3;
    let line = words(line);
    let line: Vec<&str> = line.split_whitespace().collect();
    let mut known = vec![false; line.len()];
    for (i, stretch) in line.windows(STRETCH).enumerate() {
        let stretch = format!(" {} ", stretch.join(" "));
        if LICENCE_WORDS.iter().any(|text| text.contains(&stretch)) {
            known[i..i + STRETCH].fill(true);
        }
    }
    known.iter().filter(|k| **k).count() * 2 >= line.len()
}

/// Every copyright holder named in `text`, a header's text.
pub(super) fn holders(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(detect_header_author)
}

fn ends_sentence(line: &str) -> bool {
    line.ends_with(['.', ';', ':', '!', '?'])
}

fn has_terms(lines: &[&str]) -> bool {
    lines.iter().any(|l| TERMS_RE.is_match(l))
}

fn is_notice(line: &str) -> bool {
    NOTICE_RE.is_match(line) && HEADER_RE.is_match(line)
}

/// Whether `text` is a comment with this marker, and not one of a longer marker
/// or an attribute that happens to start the same way.
fn is_line_comment(text: &str, marker: &str) -> bool {
    let Some(rest) = text.strip_prefix(marker) else {
        return false;
    };
    match marker {
        // Four or more slashes are a plain comment.
        "///" => !rest.starts_with('/'),
        "//" => !rest.starts_with('!') && (!rest.starts_with('/') || rest.starts_with("//")),
        // `#Copyright` is a comment, `#include` and `#![…]` are not.
        "#" => {
            rest.is_empty()
                || rest.starts_with(|c: char| c.is_whitespace() || c == '#')
                || is_notice(rest)
        }
        "--" => !rest.starts_with("[="),
        _ => true,
    }
}

/// Where a new header goes: below a byte order mark, a shebang, an XML
/// declaration or a PHP opening tag, which all have to come first.
pub(super) fn insertion_point(content: &str) -> usize {
    let mut pos = bom_len(content);
    pos += shebang_len(&content[pos..]);
    let rest = &content[pos..];
    let line = &rest[..line_len(rest)];
    if line.starts_with("<?xml") && line.trim_end().ends_with("?>") || line.trim_end() == "<?php" {
        pos += line.len();
    }
    pos
}

fn bom_len(content: &str) -> usize {
    if content.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    }
}

/// Lines that can sit above a header without being comments.
fn is_preamble(text: &str) -> bool {
    let lower = text.get(..9).unwrap_or(text).to_ascii_lowercase();
    text.starts_with("#![")
        || text.starts_with("#pragma once")
        || lower.starts_with("<?xml")
        || lower.starts_with("<?php")
        || lower.starts_with("<!doctype")
}

/// The text of a line inside a block comment, without its leading `*`.
fn strip_block_line(line: &str) -> &str {
    line.trim().trim_start_matches('*').trim()
}

/// Length of the first line, with its newline.
fn line_len(content: &str) -> usize {
    content.find('\n').map_or(content.len(), |i| i + 1)
}

/// Offset of every line, as `split('\n')` divides them.
fn line_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1))
}

/// Drops leading lines that are blank or hold only one of `markers`.
fn skip_blank_lines<'a>(mut content: &'a str, markers: &[&str]) -> &'a str {
    while !content.is_empty() {
        let len = line_len(content);
        let line = content[..len].trim();
        if !line.is_empty() && !markers.contains(&line) {
            break;
        }
        content = &content[len..];
    }
    content
}

/// Drops the rest of the current line if it is blank.
fn skip_line_end(content: &str) -> &str {
    let len = line_len(content);
    if content[..len].trim().is_empty() {
        &content[len..]
    } else {
        content
    }
}
