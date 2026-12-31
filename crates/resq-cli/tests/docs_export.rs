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

//! `resq docs`: every command, path and upload target comes from the config
//! file, and nothing is uploaded unless `--publish` is given.

#![cfg(unix)]
#![allow(missing_docs)]

use base64::Engine;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};
use tempfile::TempDir;

const RESQ_BIN: &str = env!("CARGO_BIN_EXE_resq");
const NOT_FOUND: &str = "Not Found (HTTP 404)";

/// Stands in for the GitHub CLI: logs its arguments, answers a lookup with
/// `GH_SHA` or fails with `GH_ERR`, and stores the body of an upload.
const FAKE_GH: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$GH_DIR/calls"
case "$*" in
*"--method PUT"*) cat > "$GH_DIR/body" ;;
*)
    if [ -n "$GH_SHA" ]; then printf '%s\n' "$GH_SHA"; else
        echo "gh: $GH_ERR" >&2
        exit 1
    fi
    ;;
esac
"#;

const ONE_SPEC: &str = r#"
publish_to = "octo/site"

[[spec]]
name = "orders"
dir = "app"
command = ["sh", "-c", "pwd > ran-in; printf '{\"v\":1}' > \"$0\"", "{output}"]
output = "out/orders.json"
publish_path = "specs/orders.json"
"#;

struct Project {
    root: TempDir,
    gh: TempDir,
}

impl Project {
    fn new(config: &str) -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let gh = tempfile::tempdir().expect("tempdir");
        for dir in [".git", ".resq", "app", "out"] {
            fs::create_dir(root.path().join(dir)).expect("mkdir");
        }
        if !config.is_empty() {
            fs::write(root.path().join(".resq/docs.toml"), config).expect("config");
        }
        let bin = gh.path().join("gh");
        fs::write(&bin, FAKE_GH).expect("fake gh");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod");
        Self { root, gh }
    }

    fn run_with(&self, args: &[&str], sha: &str, err: &str) -> Output {
        let path = std::env::var("PATH").unwrap_or_default();
        Command::new(RESQ_BIN)
            .arg("docs")
            .args(args)
            .current_dir(self.root.path())
            .env("PATH", format!("{}:{path}", self.gh.path().display()))
            .env("GH_DIR", self.gh.path())
            .env("GH_SHA", sha)
            .env("GH_ERR", err)
            .output()
            .expect("run resq")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, "", NOT_FOUND)
    }

    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.root.path().join(path)).ok()
    }

    fn gh_calls(&self) -> Vec<String> {
        fs::read_to_string(self.gh.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn uploaded(&self) -> serde_json::Value {
        let body = fs::read_to_string(self.gh.path().join("body")).expect("no upload");
        serde_json::from_str(&body).expect("upload body is not JSON")
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn decoded(body: &serde_json::Value) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(body["content"].as_str().expect("content"))
        .expect("base64")
}

#[test]
fn without_a_config_file_it_says_which_file_to_add() {
    let project = Project::new("");
    let out = project.run(&[]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains(".resq/docs.toml"), "{}", stderr(&out));
    assert!(stderr(&out).contains("[[spec]]"), "{}", stderr(&out));
}

#[test]
fn export_runs_the_configured_command_in_its_folder() {
    let project = Project::new(ONE_SPEC);
    let out = project.run(&[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        project.read("out/orders.json").as_deref(),
        Some("{\"v\":1}")
    );
    let ran_in = project.read("app/ran-in").expect("not run in `dir`");
    assert!(ran_in.trim_end().ends_with("/app"), "{ran_in}");
    assert!(project.gh_calls().is_empty(), "uploaded without --publish");
}

#[test]
fn the_command_runs_at_the_project_root_when_dir_is_left_out() {
    let project = Project::new(
        "[[spec]]\nname = \"a\"\ncommand = [\"touch\", \"a.json\"]\noutput = \"a.json\"\n",
    );
    let out = project.run(&[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.read("a.json").is_some());
}

#[test]
fn another_config_file_can_be_named() {
    let project = Project::new("");
    fs::write(project.root.path().join("app/docs.toml"), ONE_SPEC).expect("config");
    let out = project.run(&["--config", "app/docs.toml"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.read("out/orders.json").is_some());
}

#[test]
fn dry_run_runs_nothing() {
    let project = Project::new(ONE_SPEC);
    let out = project.run(&["--publish", "--dry-run"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.read("out/orders.json").is_none());
    assert_eq!(project.gh_calls(), Vec::<String>::new());
    let shown = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        shown.contains("octo/site") && shown.contains("specs/orders.json"),
        "{shown}"
    );
}

#[test]
fn publish_creates_a_new_file() {
    let project = Project::new(ONE_SPEC);
    let out = project.run(&["--publish"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let calls = project.gh_calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls
        .iter()
        .all(|c| c.contains("repos/octo/site/contents/specs/orders.json")));
    let body = project.uploaded();
    assert_eq!(decoded(&body), b"{\"v\":1}");
    assert_eq!(body["message"], "docs: update specs/orders.json");
    assert!(body.get("sha").is_none(), "{body}");
}

#[test]
fn publish_replaces_an_existing_file() {
    let project = Project::new(ONE_SPEC);
    let out = project.run_with(&["--publish"], "abc123", "");
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(project.uploaded()["sha"], "abc123");
}

#[test]
fn a_failed_lookup_is_not_mistaken_for_a_new_file() {
    let project = Project::new(ONE_SPEC);
    let out = project.run_with(&["--publish"], "", "Forbidden (HTTP 403)");
    assert!(!out.status.success());
    assert!(stderr(&out).contains("HTTP 403"), "{}", stderr(&out));
    assert_eq!(
        project.gh_calls().len(),
        1,
        "uploaded after a failed lookup"
    );
}

#[test]
fn a_file_larger_than_one_argument_may_be_is_uploaded() {
    let config = ONE_SPEC.replace("printf '{\\\"v\\\":1}'", "head -c 300000 /dev/zero");
    assert_ne!(config, ONE_SPEC);
    let project = Project::new(&config);
    let out = project.run(&["--publish"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(decoded(&project.uploaded()).len(), 300_000);
}

#[test]
fn export_only_wins_over_publish() {
    let project = Project::new(ONE_SPEC);
    let out = project.run(&["--publish", "--export-only"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.read("out/orders.json").is_some());
    assert_eq!(project.gh_calls(), Vec::<String>::new());
}

#[test]
fn a_spec_without_a_publish_path_stays_local() {
    let local =
        "\n[[spec]]\nname = \"local\"\ncommand = [\"touch\", \"b.json\"]\noutput = \"b.json\"\n";
    let project = Project::new(&format!("{ONE_SPEC}{local}"));
    let out = project.run(&["--publish"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.read("b.json").is_some());
    assert_eq!(project.gh_calls().len(), 2);
}

#[test]
fn a_failing_export_stops_before_any_upload() {
    let project = Project::new(&format!(
        "{ONE_SPEC}\n[[spec]]\nname = \"broken\"\ncommand = [\"false\"]\noutput = \"x.json\"\n"
    ));
    let out = project.run(&["--publish"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("broken"), "{}", stderr(&out));
    assert_eq!(project.gh_calls(), Vec::<String>::new());
}

#[test]
fn an_export_that_writes_no_file_is_an_error() {
    let project =
        Project::new("[[spec]]\nname = \"a\"\ncommand = [\"true\"]\noutput = \"none.json\"\n");
    let out = project.run(&[]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("none.json"), "{}", stderr(&out));
}

#[test]
fn bad_settings_are_refused_before_anything_runs() {
    let repo = "publish_to = \"octo/site\"";
    let path = "publish_path = \"specs/orders.json\"";
    let cases = [
        (repo, "", "publish_to"),
        (repo, "publish_to = \"octo\"", "publish_to"),
        (repo, "publish_to = \"octo/..\"", "publish_to"),
        (repo, "publish_to = \"octo/site/extra\"", "publish_to"),
        (path, "", "publish_path"),
        (path, "publish_path = \"../orders.json\"", "publish_path"),
        (path, "publish_path = \"/orders.json\"", "publish_path"),
        (path, "publish_path = \"specs/a b.json\"", "publish_path"),
        (
            path,
            "publish_path = \"specs/{owner}.json\"",
            "publish_path",
        ),
        (
            path,
            "publish_path = \"specs/a.json?ref=x\"",
            "publish_path",
        ),
        (path, "publish_pth = \"specs/orders.json\"", "publish_pth"),
        ("dir = \"app\"", "dir = \"missing\"", "missing"),
    ];
    for (from, to, named) in cases {
        let project = Project::new(&ONE_SPEC.replace(from, to));
        let out = project.run(&["--publish"]);
        assert!(!out.status.success(), "accepted `{to}`");
        assert!(stderr(&out).contains(named), "`{to}`: {}", stderr(&out));
        assert!(
            project.read("out/orders.json").is_none(),
            "`{to}` ran the export"
        );
        assert!(project.gh_calls().is_empty(), "`{to}` reached GitHub");
    }
}

#[test]
fn a_config_without_specs_or_with_an_empty_command_is_refused() {
    for config in [
        "publish_to = \"octo/site\"\n",
        "[[spec]]\nname = \"a\"\ncommand = []\noutput = \"a.json\"\n",
    ] {
        let out = Project::new(config).run(&[]);
        assert!(!out.status.success(), "accepted: {config}");
        assert!(stderr(&out).contains(".resq/docs.toml"), "{}", stderr(&out));
    }
}

#[test]
fn an_old_output_file_is_not_uploaded() {
    let project = Project::new(
        "publish_to = \"octo/site\"\n[[spec]]\nname = \"a\"\ncommand = [\"true\"]\noutput = \"a.json\"\npublish_path = \"a.json\"\n",
    );
    fs::write(project.root.path().join("a.json"), "old").expect("old file");
    let out = project.run(&["--publish"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("a.json"), "{}", stderr(&out));
    assert_eq!(project.gh_calls(), Vec::<String>::new());
    assert_eq!(project.read("a.json").as_deref(), Some("old"));
}

#[test]
fn an_old_output_file_can_be_written_again() {
    let project = Project::new(ONE_SPEC);
    fs::write(project.root.path().join("out/orders.json"), "old").expect("old file");
    let out = project.run(&["--publish"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(decoded(&project.uploaded()), b"{\"v\":1}");
}

#[test]
fn two_specs_cannot_share_a_file_or_an_upload_path() {
    let spec = |name: &str, output: &str, path: &str| {
        format!("[[spec]]\nname = \"{name}\"\ncommand = [\"touch\", \"{{output}}\"]\noutput = \"{output}\"\npublish_path = \"{path}\"\n")
    };
    let cases = [
        (spec("b", "out/a.json", "b.json"), "`output`"),
        (spec("b", "out/b.json", "a.json"), "`publish_path`"),
    ];
    for (second, named) in cases {
        let first = spec("a", "out/a.json", "a.json");
        let project = Project::new(&format!("publish_to = \"octo/site\"\n{first}{second}"));
        let out = project.run(&["--publish"]);
        assert!(!out.status.success(), "accepted: {second}");
        assert!(stderr(&out).contains(named), "{}", stderr(&out));
        assert!(project.read("out/a.json").is_none(), "ran an export");
    }
}

#[test]
fn it_works_from_a_subfolder_with_its_own_manifest() {
    let project = Project::new(ONE_SPEC);
    let app = project.root.path().join("app");
    fs::write(app.join("package.json"), "{}").expect("manifest");
    let out = Command::new(RESQ_BIN)
        .arg("docs")
        .current_dir(&app)
        .output()
        .expect("run resq");
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(project.read("out/orders.json").is_some());
}
