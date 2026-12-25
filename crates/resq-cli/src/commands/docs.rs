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

use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use clap::Args;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

/// Where the settings are read from, relative to the project root.
const CONFIG_PATH: &str = ".resq/docs.toml";

/// Replaced in a command by the absolute path of the file it must write.
const OUTPUT_PLACEHOLDER: &str = "{output}";

/// Shown when there is no config file, and in the README.
const EXAMPLE: &str = r#"publish_to = "your-org/your-docs"

[[spec]]
name = "orders"
dir = "services/orders"
command = ["npm", "run", "export-openapi", "--", "{output}"]
output = "build/orders.json"
publish_path = "specs/orders.json"
"#;

/// Arguments for the `docs` command.
#[derive(Args)]
pub struct DocsArgs {
    /// Config file that lists the specs [default: .resq/docs.toml at the top of the git repository]
    #[arg(short, long, value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Only export the specs, even when --publish is given
    #[arg(short, long)]
    pub export_only: bool,

    /// Upload the exported specs to the GitHub repository in `publish_to`
    #[arg(short, long)]
    pub publish: bool,

    /// Show what would be run and uploaded, without doing it
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsConfig {
    /// GitHub repository that receives the specs, as `owner/name`.
    publish_to: Option<String>,
    #[serde(default, rename = "spec")]
    specs: Vec<Spec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    /// Name shown in the output.
    name: String,
    /// Folder the command runs in. The project root when left out.
    #[serde(default)]
    dir: PathBuf,
    /// Program and arguments. No shell is involved.
    command: Vec<String>,
    /// File the command writes.
    output: PathBuf,
    /// Path in `publish_to`. The spec stays local when left out.
    publish_path: Option<String>,
}

/// A file to upload: where it is, and where it goes.
struct Upload<'a> {
    file: PathBuf,
    repo: &'a str,
    path: &'a str,
}

/// Export the specs listed in the config file, and upload them if asked to.
///
/// # Errors
/// Returns an error if the config file is missing or invalid, or if an export
/// or an upload fails. Nothing is uploaded unless every export succeeded.
pub fn run(args: DocsArgs) -> Result<()> {
    let root = project_root();
    let config_path = args.config.unwrap_or_else(|| root.join(CONFIG_PATH));
    let config = load_config(&config_path)?;
    check_exports(&config, &root)
        .with_context(|| format!("Invalid settings in {}", config_path.display()))?;
    let uploads = if args.publish && !args.export_only {
        plan_uploads(&config, &root)
            .with_context(|| format!("Invalid settings in {}", config_path.display()))?
    } else {
        Vec::new()
    };

    for spec in &config.specs {
        export(spec, &root, args.dry_run)?;
    }
    for upload in &uploads {
        publish(upload, args.dry_run)?;
    }
    Ok(())
}

/// The top folder of the git repository, so that the command works the same from
/// every subfolder. Without a repository, the nearest folder with a manifest.
fn project_root() -> PathBuf {
    let nearest = crate::utils::find_project_root();
    nearest
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map_or_else(|| nearest.clone(), Path::to_path_buf)
}

fn load_config(path: &Path) -> Result<DocsConfig> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
            "No config file at {}. Add one that lists the specs to export, for example:\n\n{EXAMPLE}",
            path.display()
        ),
        Err(e) => return Err(e).with_context(|| format!("Could not read {}", path.display())),
    };
    toml::from_str(&text).with_context(|| format!("Could not parse {}", path.display()))
}

fn check_exports(config: &DocsConfig, root: &Path) -> Result<()> {
    ensure!(!config.specs.is_empty(), "there is no [[spec]] entry");
    let mut outputs = HashSet::new();
    for spec in &config.specs {
        let name = &spec.name;
        ensure!(
            outputs.insert(root.join(&spec.output)),
            "`output` of spec `{name}` is already used by another spec"
        );
        ensure!(
            spec.command
                .first()
                .is_some_and(|program| !program.is_empty()),
            "`command` of spec `{name}` is empty"
        );
        let dir = root.join(&spec.dir);
        ensure!(
            dir.is_dir(),
            "`dir` of spec `{name}` is not a folder: {}",
            dir.display()
        );
    }
    Ok(())
}

/// Checks the upload settings, so that a mistake stops the run before any export.
fn plan_uploads<'a>(config: &'a DocsConfig, root: &Path) -> Result<Vec<Upload<'a>>> {
    let repo = config
        .publish_to
        .as_deref()
        .context("--publish needs `publish_to`, as \"owner/name\"")?;
    ensure!(
        is_plain_path(repo) && repo.split('/').count() == 2,
        "`publish_to` must be \"owner/name\", not \"{repo}\""
    );

    let mut uploads: Vec<Upload> = Vec::new();
    for spec in &config.specs {
        let Some(path) = spec.publish_path.as_deref() else {
            continue;
        };
        ensure!(
            is_plain_path(path),
            "`publish_path` of spec `{}` must be a relative path made of letters, digits, `.`, `_`, `-` and `/`, not \"{path}\"",
            spec.name
        );
        ensure!(
            uploads.iter().all(|upload| upload.path != path),
            "`publish_path` of spec `{}` is already used by another spec",
            spec.name
        );
        uploads.push(Upload {
            file: root.join(&spec.output),
            repo,
            path,
        });
    }
    ensure!(
        !uploads.is_empty(),
        "--publish needs a `publish_path` in at least one [[spec]]"
    );
    Ok(uploads)
}

/// Whether `path` can be put in an API address as it is: no part that climbs
/// out of the repository, and no character with a meaning of its own there.
fn is_plain_path(path: &str) -> bool {
    path.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    })
}

fn export(spec: &Spec, root: &Path, dry_run: bool) -> Result<()> {
    let output = std::path::absolute(root.join(&spec.output))
        .with_context(|| format!("Invalid `output` of spec `{}`", spec.name))?;
    let output_arg = output
        .to_str()
        .context("Output path contains invalid UTF-8")?;
    let command: Vec<String> = spec
        .command
        .iter()
        .map(|arg| arg.replace(OUTPUT_PLACEHOLDER, output_arg))
        .collect();
    let dir = root.join(&spec.dir);

    header(&format!("Exporting {}", spec.name));
    if dry_run {
        println!("[Dry Run] Would run in {}: {command:?}", dir.display());
        return Ok(());
    }

    let before = modified(&output);
    let status = Command::new(&command[0])
        .args(&command[1..])
        .current_dir(&dir)
        .status()
        .with_context(|| format!("Could not run `{}` for spec `{}`", command[0], spec.name))?;
    ensure!(
        status.success(),
        "Export of spec `{}` failed ({status})",
        spec.name
    );
    // A file from an earlier run must not pass for this one, or be uploaded.
    ensure!(
        output.is_file() && modified(&output) != before,
        "The command of spec `{}` did not write {}. If it skips a file that is up to date, delete the file and run it again",
        spec.name,
        output.display()
    );
    println!("✓ {} exported to {}", spec.name, output.display());
    Ok(())
}

/// When the file was last written, or `None` when there is no such file.
fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn publish(upload: &Upload, dry_run: bool) -> Result<()> {
    let Upload { file, repo, path } = upload;
    header(&format!("Publishing {path}"));
    if dry_run {
        println!(
            "[Dry Run] Would upload {} to {path} in {repo}",
            file.display()
        );
        return Ok(());
    }

    let content =
        std::fs::read(file).with_context(|| format!("Could not read {}", file.display()))?;
    let endpoint = format!("repos/{repo}/contents/{path}");
    let mut body = serde_json::json!({
        "message": format!("docs: update {path}"),
        "content": base64::engine::general_purpose::STANDARD.encode(content),
    });
    if let Some(sha) = existing_sha(&endpoint)? {
        body["sha"] = sha.into();
    }

    put(&endpoint, &body).with_context(|| format!("Could not upload {path} to {repo}"))?;
    println!("✓ {path} published to {repo}");
    Ok(())
}

/// The version GitHub needs to replace a file, or `None` when there is no file yet.
fn existing_sha(endpoint: &str) -> Result<Option<String>> {
    let output = Command::new("gh")
        .args(["api", endpoint, "--jq", ".sha"])
        .output()
        .context("Could not run `gh`. Uploading needs the GitHub CLI")?;
    if output.status.success() {
        let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok(Some(sha));
    }
    let error = String::from_utf8_lossy(&output.stderr);
    ensure!(
        error.contains("HTTP 404"),
        "Could not look up {endpoint}: {}",
        error.trim()
    );
    Ok(None)
}

/// Sends the body on stdin: a spec can be longer than one argument may be.
fn put(endpoint: &str, body: &serde_json::Value) -> Result<()> {
    let mut child = Command::new("gh")
        .args(["api", "--method", "PUT", endpoint, "--input", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not run `gh`. Uploading needs the GitHub CLI")?;
    let sent = child.stdin.take().map_or(Ok(()), |mut stdin| {
        stdin.write_all(body.to_string().as_bytes())
    });
    let output = child.wait_with_output()?;
    // The answer from `gh` explains more than a pipe that it closed early.
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    sent.context("Could not send the file to `gh`")
}

fn header(title: &str) {
    let bar = "━".repeat(74usize.saturating_sub(title.len() + 1));
    println!("\n━━━ {title} {bar}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_a_valid_config_and_is_the_one_in_the_readme() -> Result<()> {
        let config: DocsConfig = toml::from_str(EXAMPLE)?;
        let uploads = plan_uploads(&config, Path::new("/project"))?;
        assert_eq!(uploads.len(), 1);
        assert!(include_str!("../../README.md").contains(EXAMPLE));
        Ok(())
    }
}
