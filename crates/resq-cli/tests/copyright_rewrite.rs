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

//! What `resq copyright` may change when it rewrites a header: the header's own
//! lines, and nothing else in the file.

#![allow(missing_docs, clippy::format_collect)]

use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const RESQ_BIN: &str = env!("CARGO_BIN_EXE_resq");
const OLD: &str = "ResQ";
const NEW: &str = "ResQ Systems, Inc.";
const APACHE: &str = r#"Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License."#;

/// Header lines with `prefix` before each, without an opener or closer.
fn lines(prefix: &str, author: &str) -> String {
    format!("Copyright 2026 {author}\n\n{APACHE}")
        .lines()
        .map(|l| format!("{}\n", format!("{prefix} {l}").trim_end()))
        .collect()
}

fn repo() -> TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    let out = Command::new("git")
        .args(["init", "-q"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    assert!(out.status.success());
    tmp
}

fn copyright(dir: &Path, args: &[&str]) -> Output {
    Command::new(RESQ_BIN)
        .arg("copyright")
        .args(args)
        .args(["--year", "2026"])
        .current_dir(dir)
        .output()
        .expect("run resq")
}

/// Runs the command on one file and returns its new content and the stdout.
fn rewrite(name: &str, content: &str, args: &[&str]) -> (String, String) {
    let tmp = repo();
    let path = tmp.path().join(name);
    std::fs::write(&path, content).expect("write fixture");
    let mut all = args.to_vec();
    all.push(name);
    let out = copyright(tmp.path(), &all);
    assert!(out.status.success(), "failed: {out:?}");
    let once = std::fs::read_to_string(&path).expect("read back");

    // A second run must find nothing to do.
    assert!(copyright(tmp.path(), &all).status.success());
    let twice = std::fs::read_to_string(&path).expect("read back");
    if !args.contains(&"--relicense") {
        assert_eq!(once, twice, "rewriting is not idempotent");
    }
    (once, String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Asserts that rewriting only swaps the holder: `make(OLD)` becomes `make(NEW)`.
fn assert_only_holder_changes(name: &str, make: impl Fn(&str) -> String) {
    let (after, _) = rewrite(name, &make(OLD), &[]);
    assert_eq!(after, make(NEW), "{name}");
}

#[test]
fn comments_after_a_hash_header_are_kept() {
    let description: String = (1..=12).map(|i| format!("# description {i}\n")).collect();
    for name in ["a.sh", "a.yml", "a.yaml"] {
        assert_only_holder_changes(name, |who| {
            format!(
                "#!/usr/bin/env bash\n{}\n{description}\nkey: value\n",
                lines("#", who)
            )
        });
    }
}

#[test]
fn a_missing_final_newline_stays_missing() {
    assert_only_holder_changes("a.sh", |who| format!("{}\necho hi", lines("#", who)));
}

#[test]
fn comments_before_a_hash_header_are_kept() {
    assert_only_holder_changes("Dockerfile", |who| {
        format!(
            "# syntax=docker/dockerfile:1\n{}\nFROM scratch\n",
            lines("#", who)
        )
    });
}

#[test]
fn a_description_touching_a_short_header_is_kept() {
    let short = "# Copyright 2026 ResQ\n# SPDX-License-Identifier: Apache-2.0\n";
    for gap in ["", "#\n", "\n"] {
        let (after, _) = rewrite(
            "a.sh",
            &format!("{short}{gap}# Installs things.\n# Twice.\necho hi\n"),
            &[],
        );
        assert_eq!(
            after,
            format!(
                "{}\n# Installs things.\n# Twice.\necho hi\n",
                lines("#", NEW)
            ),
            "gap {gap:?}"
        );
    }
}

#[test]
fn text_sharing_a_block_comment_with_the_header_is_kept() {
    assert_only_holder_changes("a.ts", |who| {
        format!(
            "/**\n * @file before\n *\n{} *\n * @fileoverview after\n */\nexport {{}};\n",
            lines(" *", who)
        )
    });
}

#[test]
fn a_block_comment_after_the_header_is_kept() {
    assert_only_holder_changes("a.ts", |who| {
        format!(
            "/**\n{} */\n\n/**\n * @fileoverview keep\n */\nexport {{}};\n",
            lines(" *", who)
        )
    });
}

#[test]
fn a_header_below_a_leading_comment_or_attribute_is_not_duplicated() {
    assert_only_holder_changes("a.ts", |who| {
        format!(
            "/* eslint-disable */\n/**\n{} */\n\nexport {{}};\n",
            lines(" *", who)
        )
    });
    assert_only_holder_changes("a.rs", |who| {
        format!(
            "#![allow(missing_docs)]\n/*\n{} */\n\nfn f() {{}}\n",
            lines(" *", who)
        )
    });
}

#[test]
fn an_unclosed_header_comment_is_refused() {
    let content = format!(
        "/**\n{}\n/**\n * @fileoverview keep\n */\nexport const x = 1;\n",
        lines(" *", OLD)
    );
    for args in [&[][..], &["--force"], &["--relicense"]] {
        let (after, stdout) = rewrite("a.ts", &content, args);
        assert_eq!(after, content, "{args:?}");
        assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
    }
}

#[test]
fn a_header_with_other_text_inside_it_is_refused() {
    let apache: String = APACHE.lines().map(|l| format!("# {l}\n")).collect();
    let content = format!("# Copyright 2026 ResQ\n#\n# Installs things.\n#\n{apache}echo hi\n");
    let (after, stdout) = rewrite("a.sh", &content, &[]);
    assert_eq!(after, content);
    assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
}

#[test]
fn a_shebang_does_not_override_the_extension() {
    for name in ["a.ts", "a.js", "a.mjs"] {
        let (after, _) = rewrite(name, "#!/usr/bin/env bun\nlet x = 1;\n", &[]);
        assert_eq!(
            after,
            format!(
                "#!/usr/bin/env bun\n\n/**\n{} */\n\nlet x = 1;\n",
                lines(" *", NEW)
            ),
            "{name}"
        );
    }
    let (after, _) = rewrite("tool", "#!/bin/sh\necho hi\n", &[]);
    assert_eq!(
        after,
        format!("#!/bin/sh\n\n{}\necho hi\n", lines("#", NEW))
    );
}

#[test]
fn a_licence_named_in_the_body_is_not_the_files_licence() {
    let make = |who: &str| {
        format!(
            "/*\n{} */\n\nconst T: &str = \"SPDX-License-Identifier: MIT\";\n",
            lines(" *", who)
        )
    };
    assert_only_holder_changes("a.rs", make);

    let tmp = repo();
    std::fs::write(tmp.path().join("a.rs"), make(NEW)).expect("write fixture");
    let out = copyright(tmp.path(), &["--check", "a.rs"]);
    assert!(out.status.success(), "{out:?}");

    // Already under the target licence, so there is nothing to relicense.
    let (after, _) = rewrite("a.rs", &make(NEW), &["--relicense"]);
    assert_eq!(after, make(NEW));
}

#[test]
fn a_foreign_licence_in_the_header_is_still_refused() {
    let content = "// Copyright 2019 Someone\n// SPDX-License-Identifier: MIT\n\n\
                   const T: &str = \"Apache License\";\n";
    let (after, stdout) = rewrite("a.rs", content, &[]);
    assert_eq!(after, content);
    assert!(stdout.contains("mit header"), "{stdout}");
}

const SHORT: &str = "# Copyright 2026 ResQ\n# SPDX-License-Identifier: Apache-2.0\n";

#[test]
fn comments_worded_like_a_licence_are_kept() {
    for text in [
        "# Redistribution of shards happens nightly.\n",
        "# This file is provided by the deploy job; edit deploy.yml instead.\n",
        "# Confidential: rows are masked before export.\n",
        "# Proprietary format parser.\n",
        "# License: see table below...\n",
        "# Without warranty checks the job exits early.\n",
        "# Unauthorized use of the API returns 401.\n",
        "# See license table below.\n",
    ] {
        for gap in ["", "#\n", "\n"] {
            let (after, _) = rewrite("a.yml", &format!("{SHORT}{gap}{text}y: 1\n"), &[]);
            assert_eq!(after, format!("{}\n{text}y: 1\n", lines("#", NEW)));
        }
    }
}

#[test]
fn another_holders_notice_is_never_removed() {
    let jane = "# Copyright 2019 Jane Third\n";
    let spdx = "# SPDX-License-Identifier: Apache-2.0\n";
    let ours = "# Copyright 2026 ResQ Systems, Inc.\n";
    for content in [
        format!("{jane}{SHORT}y: 1\n"),
        format!("{SHORT}{jane}y: 1\n"),
        format!("{ours}{jane}{spdx}y: 1\n"),
    ] {
        for args in [&[][..], &["--force"], &["--relicense", "--force"]] {
            let (after, _) = rewrite("a.yml", &content, args);
            assert_eq!(after, content, "{args:?}");
        }
    }
    // In a comment of its own it is not part of our header.
    let (after, _) = rewrite("a.yml", &format!("{SHORT}\n{jane}y: 1\n"), &[]);
    assert_eq!(after, format!("{}\n{jane}y: 1\n", lines("#", NEW)));
}

#[test]
fn a_header_naming_us_among_others_passes_the_check() {
    let tmp = repo();
    let content = "# Copyright 2019 Jane Third\n# Copyright 2026 ResQ Systems, Inc.\n\
                   # SPDX-License-Identifier: Apache-2.0\ny: 1\n";
    std::fs::write(tmp.path().join("a.yml"), content).expect("write fixture");
    let out = copyright(tmp.path(), &["--check", "a.yml"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn a_wrapped_licence_sentence_is_replaced_whole() {
    for sentence in [
        "# Licensed under the Apache License, Version 2.0; see LICENSE in the\n# repository root for details.\n",
        "# Licensed under the Apache License, Version 2.0. See the LICENSE file\n# in the project root.\n",
    ] {
        let (after, _) = rewrite(
            "a.yml",
            &format!("# Copyright 2026 ResQ\n{sentence}y: 1\n"),
            &[],
        );
        assert_eq!(after, format!("{}\ny: 1\n", lines("#", NEW)));
    }
    // Could be a wrapped sentence or a comment of its own: do not guess.
    let unclear = "# Copyright 2026 ResQ\n# Licensed under the Apache License\n# installs things\n";
    let (after, stdout) = rewrite("a.yml", unclear, &[]);
    assert_eq!(after, unclear);
    assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
}

#[test]
fn a_rewrapped_licence_text_is_replaced_whole() {
    let words: Vec<&str> = APACHE.split_whitespace().collect();
    let wrapped: String = words
        .chunks(7)
        .map(|w| format!("# {}\n", w.join(" ")))
        .collect();
    let content = format!("# Copyright 2026 ResQ\n#\n{wrapped}#\n# Installs things.\ny: 1\n");
    let (after, _) = rewrite("a.yml", &content, &[]);
    assert_eq!(
        after,
        format!("{}\n# Installs things.\ny: 1\n", lines("#", NEW))
    );
}

#[test]
fn a_doc_comment_header_is_replaced_and_the_docs_kept() {
    let (after, _) = rewrite(
        "a.rs",
        "//! Copyright 2026 ResQ\n//! SPDX-License-Identifier: Apache-2.0\n//!\n//! Crate docs.\n\nfn f() {}\n",
        &[],
    );
    assert_eq!(
        after,
        format!(
            "/*\n{} */\n\n//! Crate docs.\n\nfn f() {{}}\n",
            lines(" *", NEW)
        )
    );
}

#[test]
fn a_notice_inside_a_sentence_is_refused() {
    let content = "// This file is Copyright 2026 ResQ.\n\
                   // Licensed under the Apache License, Version 2.0.\nfn f() {}\n";
    let (after, stdout) = rewrite("a.rs", content, &[]);
    assert_eq!(after, content);
    assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
}

#[test]
fn a_long_bracket_comment_is_one_comment() {
    for (name, open, marker) in [("a.lua", "--[[", "--"), ("a.cmake", "#[[", "#")] {
        let content = format!(
            "{open} Copyright 2026 ResQ\nLicensed under the Apache License, Version 2.0.\n]]\nset(x)\n"
        );
        let (after, _) = rewrite(name, &content, &[]);
        assert_eq!(after, format!("{}\nset(x)\n", lines(marker, NEW)));
    }
}

#[test]
fn unknown_licence_text_is_not_left_under_a_new_licence() {
    let content = "# Copyright 2019 Someone\n#\n# This Source Code Form is subject to the terms\n\
                   # of the Mozilla Public License, v. 2.0.\ny: 1\n";
    let (after, stdout) = rewrite("a.yml", content, &["--relicense"]);
    assert_eq!(after, content);
    assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
}

#[test]
fn every_supported_licence_round_trips() {
    for licence in ["apache-2.0", "mit", "gpl-3.0", "bsd-3-clause"] {
        for (name, body) in [("a.yml", "# About.\ny: 1\n"), ("a.go", "// About.\nx\n")] {
            let (old, _) = rewrite(name, body, &["-l", licence, "-a", "ResQ"]);
            assert!(old.ends_with(body), "{old}");
            let (new, _) = rewrite(name, &old, &["-l", licence]);
            assert_eq!(new, old.replacen(OLD, NEW, 1), "{licence}");
            // A change of licence replaces all of the old text.
            let (moved, _) = rewrite(name, &old, &["-l", "apache-2.0", "--relicense", "--force"]);
            let (fresh, _) = rewrite(name, body, &[]);
            assert_eq!(moved, fresh, "{licence}");
        }
    }
}

#[test]
fn a_new_header_goes_below_what_must_come_first() {
    let header = format!("<!--\n{}-->\n\n", lines(" ", NEW));
    let (after, _) = rewrite("a.xml", "<?xml version=\"1.0\"?>\n<a/>\n", &[]);
    assert_eq!(after, format!("<?xml version=\"1.0\"?>\n{header}<a/>\n"));
    let (after, _) = rewrite("a.xml", "\u{feff}<a/>\n", &[]);
    assert_eq!(after, format!("\u{feff}{header}<a/>\n"));
    let (after, _) = rewrite("a.php", "<?php\necho 1;\n", &[]);
    assert_eq!(
        after,
        format!("<?php\n/**\n{} */\n\necho 1;\n", lines(" *", NEW))
    );
}

#[test]
fn windows_line_endings_are_kept() {
    let crlf = |who: &str| format!("{}\necho hi\n", lines("#", who)).replace('\n', "\r\n");
    assert_only_holder_changes("a.sh", crlf);
}

#[test]
fn every_way_of_naming_another_holder_counts() {
    for jane in [
        "# Copyright © 2019 Jane Third\n",
        "# SPDX-FileCopyrightText: 2019 Jane Third\n",
        "# SPDX-FileCopyrightText: Jane Third <jane@example.com>\n",
        "# SPDX-FileCopyrightText: © 2019 Jane Third\n",
        "# SPDX-FileContributor: Jane Third\n",
    ] {
        for content in [
            format!("{SHORT}{jane}y: 1\n"),
            format!("# Copyright 2026 ResQ\n{jane}# SPDX-License-Identifier: Apache-2.0\ny: 1\n"),
        ] {
            let (after, _) = rewrite("a.yml", &content, &["--force"]);
            assert!(after.contains(jane), "lost {jane:?}:\n{after}");
        }
    }
}

#[test]
fn a_copyright_sign_is_a_notice() {
    let (after, _) = rewrite(
        "a.yml",
        "# Copyright © 2026 ResQ\n# SPDX-License-Identifier: Apache-2.0\ny: 1\n",
        &[],
    );
    assert_eq!(after, format!("{}\ny: 1\n", lines("#", NEW)));
    let foreign = "# Copyright © 2019 Jane Third\n# Some terms.\ny: 1\n";
    assert_eq!(rewrite("a.yml", foreign, &[]).0, foreign);
}

#[test]
fn sentences_that_open_like_a_statement_are_kept() {
    for text in [
        "# Confidential, never log the values returned here.\n",
        "# Confidential. Never log the values returned here.\n",
        "# Proprietary, vendor-specific opcodes follow.\n",
    ] {
        let (after, _) = rewrite("a.yml", &format!("{SHORT}{text}y: 1\n"), &["--force"]);
        assert!(after.contains(text), "{after}");
    }
    let title = "# Apache license header scanner.\n";
    let (after, _) = rewrite("a.yml", &format!("{title}#\n{SHORT}y: 1\n"), &["--force"]);
    assert!(after.contains(title), "{after}");
}

#[test]
fn a_credit_inside_the_licence_text_is_never_removed() {
    let credit = "# The CRC table below is adapted from zlib by Mark Adler.\n";
    let header = lines("#", OLD);
    let at = header.find("# You may obtain").expect("licence line");
    let content = format!("{}{credit}{}\ny: 1\n", &header[..at], &header[at..]);
    let (after, stdout) = rewrite("a.yml", &content, &["--force"]);
    assert_eq!(after, content);
    assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
}

#[test]
fn a_licence_tag_after_a_blank_line_belongs_to_the_header() {
    let content = "# Copyright 2026 ResQ Systems, Inc.\n\n# SPDX-License-Identifier: MIT\ny: 1\n";
    let tmp = repo();
    std::fs::write(tmp.path().join("a.yml"), content).expect("write fixture");
    let out = copyright(tmp.path(), &["--check", "a.yml"]);
    assert!(!out.status.success(), "an MIT file passed: {out:?}");
    assert_eq!(rewrite("a.yml", content, &["--force"]).0, content);

    let ours = content.replace("MIT", "Apache-2.0").replace(NEW, OLD);
    let (after, _) = rewrite("a.yml", &ours, &[]);
    assert_eq!(after, format!("{}\ny: 1\n", lines("#", NEW)));
}

#[test]
fn an_altered_last_licence_line_is_not_left_behind() {
    let (bsd, _) = rewrite("a.yml", "y: 1\n", &["-l", "bsd-3-clause", "-a", "ResQ"]);
    let altered = bsd.replace("SUCH DAMAGE.", "SUCH DAMAGES.");
    assert_ne!(altered, bsd);
    let (after, stdout) = rewrite("a.yml", &altered, &["--relicense"]);
    assert_eq!(after, altered);
    assert!(stdout.contains("Refusing to rewrite"), "{stdout}");
}

#[test]
fn a_line_is_only_removed_when_all_of_it_is_licence_wording() {
    let head = "# Copyright 2024 ResQ\n";
    let tag = "# SPDX-License-Identifier: Apache-2.0\n";
    let under = "# Licensed under the Apache License, Version 2.0\n";
    for (header, text) in [
        (under, "# to run: make test (needs docker)\n"),
        (under, "# and must be run as root\n"),
        (under, "# with CC=clang\n"),
        (
            tag,
            "# see LICENSE-THIRD-PARTY: the function below is from Bob (MIT)\n",
        ),
        (
            tag,
            "# Licensed under a separate agreement: vendored parser by Bob\n",
        ),
        (tag, "# License: MIT for the parser by Bob\n"),
    ] {
        for args in [&[][..], &["--relicense", "--force"]] {
            let (after, _) = rewrite("a.yml", &format!("{head}{header}{text}y: 1\n"), args);
            assert!(after.contains(text), "{args:?} lost {text:?}:\n{after}");
        }
    }
    let full = lines("#", OLD);
    for word in ["# Software\n", "# Conditions\n"] {
        let (after, _) = rewrite("a.yml", &format!("{full}{word}y: 1\n"), &[]);
        assert!(after.contains(word), "{after}");
    }
}

#[test]
fn a_licence_for_the_code_below_is_kept() {
    let mit = "# SPDX-License-Identifier: MIT\n";
    let (after, _) = rewrite("a.yml", &format!("{SHORT}\n{mit}y: 1\n"), &[]);
    assert_eq!(after, format!("{}\n{mit}y: 1\n", lines("#", NEW)));

    let content = format!("{}\n{mit}y: 1\n", lines("#", NEW));
    let tmp = repo();
    std::fs::write(tmp.path().join("a.yml"), &content).expect("write fixture");
    let out = copyright(tmp.path(), &["--check", "a.yml"]);
    assert!(out.status.success(), "{out:?}");

    let text = "# Permission is hereby granted, free of charge, to any person obtaining a copy\n";
    for args in [&[][..], &["--relicense", "--force"]] {
        let (after, _) = rewrite("a.yml", &format!("{SHORT}\n{text}y: 1\n"), args);
        assert!(after.contains(text), "{args:?}:\n{after}");
    }
}

#[test]
fn licence_paragraphs_split_by_blank_lines_are_one_header() {
    let split = lines("#", OLD).replace("#\n", "\n");
    let (after, _) = rewrite("a.yml", &format!("{split}\n# Keep me.\ny: 1\n"), &[]);
    assert_eq!(after, format!("{}\n# Keep me.\ny: 1\n", lines("#", NEW)));
}

#[test]
fn a_file_copyright_tag_alone_is_a_header() {
    for content in [
        "/*\n * SPDX-FileCopyrightText: 2019 Jane Doe\n */\nfn f() {}\n",
        "// SPDX-FileCopyrightText: 2024 ResQ\nfn f() {}\n",
    ] {
        assert_eq!(rewrite("a.rs", content, &[]).0, content);
    }
}

#[test]
fn a_choice_of_licences_is_not_narrowed() {
    for expression in ["Apache-2.0 OR MIT", "(Apache-2.0 AND MIT)"] {
        let content =
            format!("# Copyright 2024 ResQ\n# SPDX-License-Identifier: {expression}\ny: 1\n");
        assert_eq!(rewrite("a.yml", &content, &["--force"]).0, content);
    }
}

#[test]
fn lines_that_only_start_or_look_like_a_notice_are_kept() {
    let head = "# Copyright 2024 ResQ\n";
    let under = "# Licensed under the Apache License, Version 2.0\n";
    let tag = "# SPDX-License-Identifier: Apache-2.0\n";
    for (header, text) in [
        (under, "# ------------------------\n"),
        (under, "# 8080\n"),
        (tag, "# All rights reserved for the admin role; see ops.\n"),
        (
            "",
            "# SPDX-License-Identifier: Apache-2.0 (parser.sh is MIT, by Bob)\n",
        ),
    ] {
        for args in [&[][..], &["--relicense", "--force"]] {
            let (after, _) = rewrite("a.yml", &format!("{head}{header}{text}y: 1\n"), args);
            assert!(after.contains(text), "{args:?} lost {text:?}:\n{after}");
        }
    }
}
