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

//! Secret scanning command for detecting hardcoded credentials.
//!
//! Scans source files for potential secrets like API keys, passwords, tokens,
//! and other sensitive information using pattern matching and entropy analysis.

use aho_corasick::AhoCorasick;
use anyhow::Result;
use rayon::prelude::*;
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use walkdir::WalkDir;

// ── CLI Args ─────────────────────────────────────────────────────────────────

/// CLI arguments for the secrets scanning command.
#[derive(clap::Args, Debug)]
pub struct SecretsArgs {
    /// Root directory to scan (defaults to project root)
    #[arg(long, default_value = ".")]
    pub root: PathBuf,

    /// Only scan git-tracked files
    #[arg(long, default_value_t = true)]
    pub git_only: bool,

    /// Report progress, and a redacted excerpt of each finding.
    ///
    /// Never the raw match. `Finding::content` is passed through `redact_line`
    /// where it is captured, so what reaches a terminal or a CI log is a prefix
    /// and suffix around `...REDACTED...`. A line of 20 characters or fewer is
    /// hidden whole. On a longer line the prefix or suffix can still show a few
    /// characters of the secret.
    ///
    /// Short form only, and carrying its own arg id. The root `Cli` declares a
    /// `global = true` `--verbose` counter, and clap identifies arguments by id:
    /// a second `verbose` here shadowed it, so the root's own
    /// `remove_one::<u8>("verbose")` then read a `bool` and panicked — aborting
    /// every `resq secrets` invocation before it reached this code. The root
    /// flag's documentation already draws the line this restores: it owns
    /// `--verbose`, subcommands keep `-v`.
    #[arg(short = 'v', id = "secrets_verbose")]
    pub verbose: bool,

    /// Path to allowlist file, one entry per line: `pattern` matches the line or
    /// the file path, `path::pattern` needs both to match
    #[arg(long)]
    pub allowlist: Option<PathBuf>,

    /// Scan staged changes only (for pre-commit hook integration)
    #[arg(long)]
    pub staged: bool,

    /// Also scan git history (every branch, tag and stash); a finding fails the scan
    #[arg(long)]
    pub history: bool,

    /// Limit history to commits after a commit (up to HEAD) or, on every branch, tag and stash, after a date (e.g. "v1.0.0", "30 days ago")
    #[arg(long)]
    pub since: Option<String>,
}

// ── Rules ─────────────────────────────────────────────────────────────────────

/// Charset-specific entropy thresholds.
/// Hex max theoretical entropy = 4.0 bits/char (16 symbols)
/// Base64 max = ~6.0 bits/char (64 symbols)
/// Alphanumeric max = ~5.17 bits/char (62 symbols)
#[derive(Clone, Copy)]
enum EntropyCharset {
    Hex,
    Base64,
    Alphanumeric,
}

impl EntropyCharset {
    fn threshold(self) -> f64 {
        match self {
            EntropyCharset::Hex => 3.5,
            EntropyCharset::Base64 => 4.5,
            EntropyCharset::Alphanumeric => 4.0,
        }
    }

    fn min_len(self) -> usize {
        match self {
            EntropyCharset::Hex => 40,
            EntropyCharset::Base64 => 20,
            EntropyCharset::Alphanumeric => 20,
        }
    }
}

/// A secret pattern rule
struct Rule {
    name: &'static str,
    pattern: Regex,
    /// Optional entropy gate applied to the full regex match.
    /// A match that does not meet the entropy threshold is suppressed.
    entropy_gate: Option<EntropyCharset>,
}

/// A single finding
struct Finding {
    file: String,
    line: usize,
    rule: String,
    content: String,
}

// ── Entropy ───────────────────────────────────────────────────────────────────

/// Shannon entropy of a string, counting only bytes present in `charset`.
/// Bytes outside the charset are ignored so the score reflects the density
/// of the charset-relevant portion, not padding or delimiters.
fn charset_entropy(s: &str, charset: EntropyCharset) -> f64 {
    let is_member: fn(u8) -> bool = match charset {
        EntropyCharset::Hex => |b| b.is_ascii_hexdigit(),
        EntropyCharset::Base64 => {
            |b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' | b'=')
        }
        EntropyCharset::Alphanumeric => |b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9'),
    };

    let mut freq = [0u32; 256];
    let mut count = 0usize;
    for byte in s.bytes() {
        if is_member(byte) {
            freq[byte as usize] += 1;
            count += 1;
        }
    }

    if count == 0 {
        return 0.0;
    }

    let len = count as f64;
    freq.iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = f64::from(c) / len;
            -p * p.log2()
        })
        .sum()
}

fn passes_entropy_gate(matched: &str, gate: EntropyCharset) -> bool {
    matched.len() >= gate.min_len() && charset_entropy(matched, gate) >= gate.threshold()
}

// ── Pattern Registry ──────────────────────────────────────────────────────────

fn build_rules() -> Vec<Rule> {
    // (name, pattern, entropy_gate)
    let specs: &[(&str, &str, Option<EntropyCharset>)] = &[
        // ── Cloud: AWS ──────────────────────────────────────────────────────
        ("AWS Access Key ID", r"AKIA[0-9A-Z]{16}", None),
        (
            "AWS Secret Access Key",
            r"(?i)aws_secret_access_key\s*[=:]\s*[A-Za-z0-9/+=]{40}",
            Some(EntropyCharset::Base64),
        ),
        (
            "AWS MWS Key",
            r"amzn\.mws\.[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            None,
        ),
        // ── Cloud: GCP ──────────────────────────────────────────────────────
        ("GCP API Key", r"AIza[0-9A-Za-z\-_]{35}", None),
        (
            "GCP Service Account",
            r#""type":\s*"service_account""#,
            None,
        ),
        // ── Cloud: Azure ────────────────────────────────────────────────────
        (
            "Azure Storage Account Key",
            r"(?i)(?:AccountKey|storageaccountkey|DefaultEndpointsProtocol)[=:\s]+[A-Za-z0-9+/]{86}==",
            Some(EntropyCharset::Base64),
        ),
        (
            "Azure SAS Token",
            r"(?i)sig=[A-Za-z0-9%+/]{43,}={0,2}",
            Some(EntropyCharset::Base64),
        ),
        (
            "Azure APIM Subscription Key",
            r"(?i)(?:ocp-apim-subscription-key|subscription.?key)\s*[=:]\s*[a-f0-9]{32}",
            Some(EntropyCharset::Hex),
        ),
        // ── GitHub ──────────────────────────────────────────────────────────
        ("GitHub PAT (classic)", r"ghp_[a-zA-Z0-9]{36}", None),
        ("GitHub OAuth Token", r"gho_[a-zA-Z0-9]{36}", None),
        (
            "GitHub Fine-Grained PAT",
            r"github_pat_[a-zA-Z0-9_]{82}",
            None,
        ),
        ("GitHub App Token", r"(?:ghu|ghs)_[a-zA-Z0-9]{36}", None),
        ("GitHub Refresh Token", r"ghr_[a-zA-Z0-9]{36}", None),
        // ── API Keys: AI ────────────────────────────────────────────────────
        (
            "OpenAI API Key",
            r"sk-[a-zA-Z0-9]{20}T3BlbkFJ[a-zA-Z0-9]{20}",
            None,
        ),
        (
            "OpenAI Project Key",
            r"sk-proj-[a-zA-Z0-9\-_]{80,}",
            Some(EntropyCharset::Alphanumeric),
        ),
        (
            "Anthropic API Key",
            r"sk-ant-[a-zA-Z0-9\-_]{80,}",
            Some(EntropyCharset::Alphanumeric),
        ),
        // ── API Keys: Payments ───────────────────────────────────────────────
        ("Stripe Live Secret Key", r"sk_live_[a-zA-Z0-9]{24,}", None),
        ("Stripe Test Secret Key", r"sk_test_[a-zA-Z0-9]{24,}", None),
        (
            "Stripe Restricted Key",
            r"rk_(?:live|test)_[a-zA-Z0-9]{24,}",
            None,
        ),
        ("Stripe Publishable Key", r"pk_live_[a-zA-Z0-9]{24,}", None),
        ("Square Access Token", r"sq0atp-[A-Za-z0-9_-]{22}", None),
        ("Square OAuth Token", r"sq0csp-[A-Za-z0-9_-]{43}", None),
        (
            "Braintree Access Token",
            r"access_token\$production\$[a-z0-9]{16}\$[a-f0-9]{32}",
            None,
        ),
        // ── API Keys: Communication ──────────────────────────────────────────
        (
            "Slack Token",
            r"xox[bpors]-[0-9]{10,13}-[0-9]{10,13}[a-zA-Z0-9-]*",
            None,
        ),
        (
            "Slack Webhook",
            r"https://hooks\.slack\.com/services/T[0-9A-Z]{8,}/B[0-9A-Z]{8,}/[a-zA-Z0-9]{24}",
            None,
        ),
        (
            "Twilio API Key",
            r"SK[a-f0-9]{32}",
            Some(EntropyCharset::Hex),
        ),
        (
            "SendGrid API Key",
            r"SG\.[a-zA-Z0-9_\-]{22}\.[a-zA-Z0-9_\-]{43}",
            None,
        ),
        (
            "Mailgun API Key",
            r"key-[a-zA-Z0-9]{32}",
            Some(EntropyCharset::Alphanumeric),
        ),
        // Mailchimp keys always end in -us## (unique format, no entropy gate needed)
        ("Mailchimp API Key", r"[a-f0-9]{32}-us\d{1,2}", None),
        // ── API Keys: Observability ──────────────────────────────────────────
        (
            "Datadog API Key",
            r"(?i)(?:datadog|dd)[_-]?(?:api[_-]?key|token)\s*[=:]\s*[a-f0-9]{32}",
            Some(EntropyCharset::Hex),
        ),
        (
            "Datadog App Key",
            r"(?i)(?:datadog|dd)[_-]?(?:app[_-]?key|application[_-]?key)\s*[=:]\s*[a-f0-9]{40}",
            Some(EntropyCharset::Hex),
        ),
        // ── API Keys: E-commerce ─────────────────────────────────────────────
        ("Shopify Private App Token", r"shppa_[a-fA-F0-9]{32}", None),
        ("Shopify Shared Secret", r"shpss_[a-fA-F0-9]{32}", None),
        ("Shopify Access Token", r"shpat_[a-fA-F0-9]{32}", None),
        ("Shopify Custom App Token", r"shpca_[a-fA-F0-9]{32}", None),
        // ── API Keys: CRM ────────────────────────────────────────────────────
        (
            "HubSpot Private App Token",
            r"pat-(?:na1|eu1)-[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}",
            None,
        ),
        // ── Infrastructure: HashiCorp ────────────────────────────────────────
        (
            "HashiCorp Vault Service Token",
            r"hvs\.[A-Za-z0-9_-]{90,}",
            Some(EntropyCharset::Base64),
        ),
        (
            "HashiCorp Vault Batch Token",
            r"hvb\.[A-Za-z0-9_-]{90,}",
            Some(EntropyCharset::Base64),
        ),
        (
            "Terraform Cloud Token",
            r"[A-Za-z0-9]{14}\.atlasv1\.[A-Za-z0-9_-]{60,}",
            Some(EntropyCharset::Alphanumeric),
        ),
        // ── Infrastructure: CI/CD & Hosting ──────────────────────────────────
        (
            "Heroku API Key",
            r"(?i)heroku[_-]?(?:api[_-]?key|token)\s*[=:]\s*[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}",
            None,
        ),
        (
            "Render API Key",
            r"rnd_[A-Za-z0-9]{32,}",
            Some(EntropyCharset::Alphanumeric),
        ),
        // ── Package Registries ───────────────────────────────────────────────
        (
            "NPM Registry Auth Token (legacy)",
            r"(?i)//registry\.npmjs\.org/:_authToken=[a-zA-Z0-9\-_]+",
            None,
        ),
        ("NPM Access Token", r"npm_[A-Za-z0-9]{36}", None),
        (
            "PyPI API Token",
            r"pypi-AgEIcHlwaS5vcmc[A-Za-z0-9_-]{50,}",
            None,
        ),
        // ── Database / Infrastructure ────────────────────────────────────────
        (
            "Generic Connection String",
            r#"(?i)(?:mongodb|postgres|mysql|redis)://[^\s"']+:[^\s"']+@"#,
            None,
        ),
        (
            "Database URL",
            r#"(?i)database_url\s*[=:]\s*["']?(?:postgres|mysql|mongodb)://[^\s"']+"#,
            None,
        ),
        // ── Private Keys ─────────────────────────────────────────────────────
        ("RSA Private Key", r"-----BEGIN RSA PRIVATE KEY-----", None),
        ("DSA Private Key", r"-----BEGIN DSA PRIVATE KEY-----", None),
        ("EC Private Key", r"-----BEGIN EC PRIVATE KEY-----", None),
        (
            "OpenSSH Private Key",
            r"-----BEGIN OPENSSH PRIVATE KEY-----",
            None,
        ),
        (
            "PGP Private Key",
            r"-----BEGIN PGP PRIVATE KEY BLOCK-----",
            None,
        ),
        ("Generic Private Key", r"-----BEGIN PRIVATE KEY-----", None),
        (
            "Encrypted Private Key",
            r"-----BEGIN ENCRYPTED PRIVATE KEY-----",
            None,
        ),
        // ── Cryptocurrency Keys ──────────────────────────────────────────────
        // WIF format private keys
        (
            "WIF Private Key",
            r"\b[5KLc][1-9A-HJ-NP-Za-km-z]{50,51}\b",
            None,
        ),
        (
            "Ethereum/EVM Private Key",
            r"(?i)(?:private[_-]?key|eth[_-]?key)\s*[=:]\s*(?:0x)?[a-f0-9]{64}",
            Some(EntropyCharset::Hex),
        ),
        // ── Generic Patterns ─────────────────────────────────────────────────
        (
            "JWT Token",
            r"eyJ[a-zA-Z0-9_-]{10,}\.eyJ[a-zA-Z0-9_-]{10,}\.[a-zA-Z0-9_-]{10,}",
            None,
        ),
        (
            "Bearer Token",
            r#"(?i)(?:bearer|authorization)\s*[=:]\s*["']?[a-zA-Z0-9\-_.~+/]{20,}["']?"#,
            Some(EntropyCharset::Alphanumeric),
        ),
        (
            "Generic API Key Assignment",
            r#"(?i)(?:api[_-]?key|apikey|api[_-]?secret)\s*[=:]\s*["'][a-zA-Z0-9\-_.]{16,}["']"#,
            Some(EntropyCharset::Alphanumeric),
        ),
        (
            "Generic Secret Assignment",
            r#"(?i)(?:secret|password|passwd|token)\s*[=:]\s*["'][^\s"']{8,}["']"#,
            Some(EntropyCharset::Alphanumeric),
        ),
        // ── High-Entropy Fallback ─────────────────────────────────────────────
        // Catches secrets that don't match any specific rule above.
        // Entropy is always verified; threshold is 3.5 (hex max is 4.0).
        (
            "High-Entropy Hex (≥40 chars)",
            r"\b[a-f0-9]{40,}\b",
            Some(EntropyCharset::Hex),
        ),
    ];

    specs
        .iter()
        .filter_map(|&(name, pat, entropy_gate)| {
            Regex::new(pat).ok().map(|pattern| Rule {
                name,
                pattern,
                entropy_gate,
            })
        })
        .collect()
}

// ── AhoCorasick Prefilter ─────────────────────────────────────────────────────

/// Known literal prefixes present in at least one rule pattern.
/// Lines containing none of these can skip the full regex battery.
/// Entropy-only lines still need scanning — handled separately.
const KNOWN_PREFIXES: &[&str] = &[
    "AKIA",
    "AIza",
    "ghp_",
    "gho_",
    "github_pat_",
    "ghu_",
    "ghs_",
    "ghr_",
    "sk-",
    "sk_live_",
    "sk_test_",
    "pk_live_",
    "rk_live_",
    "rk_test_",
    "xox",
    "https://hooks.slack.com",
    "SG.",
    "key-",
    "hvs.",
    "hvb.",
    "npm_",
    "pypi-",
    "sq0atp-",
    "sq0csp-",
    "shppa_",
    "shpss_",
    "shpat_",
    "shpca_",
    "pat-na1-",
    "pat-eu1-",
    "rnd_",
    "-----BEGIN",
    "access_token$production$",
    "amzn.mws.",
    "eyJ",
    "AccountKey",
    "DefaultEndpointsProtocol",
    "sig=",
    "atlasv1.",
    "us1",
    "us2",
    "us3",
];

fn build_prefilter() -> AhoCorasick {
    AhoCorasick::new(KNOWN_PREFIXES).expect("prefilter patterns are valid")
}

// ── False-Positive Reduction ──────────────────────────────────────────────────

/// Returns true if the value-part of an assignment is a variable reference or
/// obvious placeholder, meaning the line should not be reported as a finding.
fn is_variable_reference(line: &str) -> bool {
    // Extract value after first = or :
    let value = line.split_once(['=', ':']).map_or(line, |x| x.1);
    let v = value
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`');

    v.starts_with("${")
        || v.starts_with("$(")
        || v.starts_with("#{")  // Ruby interpolation
        || v.starts_with('%')   // Python/Ruby template
        || v.starts_with('<')   // <placeholder>
        || v.starts_with("process.env.")
        || v.starts_with("os.environ")
        || v.starts_with("env(")
        || v.starts_with("vault(")
        || v.starts_with("secret(")
        || v == "null"
        || v == "undefined"
        || v == "None"
        || v == "false"
        || v == "true"
        || v.is_empty()
        // ALL_CAPS with underscores = environment variable name, not a value
        || (v.chars().all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit())
            && v.len() > 2)
}

const TEST_KEYWORDS: &[&str] = &[
    "example",
    "placeholder",
    "changeme",
    "replace_me",
    "insert_",
    "dummy",
    "fake",
    "mock",
    "stub",
    "fixture",
    "demo",
    "invalid",
    "xxx",
    "000000",
    "aaaaaa",
    "test-key",
    "sample",
];

/// Returns true if the line looks like it contains a test/example value
/// rather than a real credential.
fn has_test_marker(line: &str) -> bool {
    let lower = line.to_lowercase();
    TEST_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

/// Returns true if the matched hex string is a well-known non-secret
/// (git SHA context, integrity hashes, checksums).
fn is_known_non_secret_hex(line: &str) -> bool {
    let lower = line.trim().to_lowercase();
    lower.starts_with("commit ")
        || lower.contains("sha256")
        || lower.contains("integrity")
        || lower.contains("checksum")
        || lower.contains("srchash")
        || lower.contains("filehash")
}

/// Returns the commit SHA of a GitHub Actions step or reusable-workflow
/// reference pinned to one — `uses: owner/repo@<40 hex>` — or `None`.
///
/// A 40-char git SHA is indistinguishable from a credential by entropy alone,
/// so without this every SHA-pinned `uses:` trips the high-entropy rule. That
/// penalises exactly the supply-chain practice we want: a repo that pins all
/// its actions would have to allowlist every workflow file wholesale, which
/// blinds the scanner to real secrets in those same files.
///
/// Returns the SHA rather than a bool so the caller can suppress only the
/// finding whose match IS that SHA. Excusing every hex finding on the line
/// would let a pin act as a shield: `uses: o/r@<sha> # token=<40 hex>` would
/// hide the token sitting next to it.
///
/// Deliberately narrow:
/// * the line must be a `uses:` key, optionally behind YAML indentation and a
///   `- ` sequence marker — the dash must be followed by whitespace, since
///   `-uses:` is not valid YAML and should not earn an exemption;
/// * a trailing comment is stripped *before* the `@` is located, so a comment
///   that itself contains `@` (`# see @v3`) cannot be mistaken for the ref
///   separator;
/// * the value may be YAML-quoted, in which case the closing quote sits between
///   the SHA and any comment, so quotes are stripped after the comment;
/// * the ref must be exactly 40 hex characters. A tag or branch (`@v7`,
///   `@main`) is not a pin and is left to the other rules.
fn pinned_action_sha(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let rest = match trimmed.strip_prefix('-') {
        // `- uses:` — a YAML sequence marker must be followed by whitespace.
        Some(after_dash) if after_dash.starts_with(char::is_whitespace) => after_dash.trim_start(),
        // `-uses:` is not valid YAML; do not treat it as a pin.
        Some(_) => return None,
        None => trimmed,
    };
    let value = rest.strip_prefix("uses:")?;
    let without_comment = value.split_once('#').map_or(value, |(before, _)| before);
    let (_, sha) = without_comment
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .rsplit_once('@')?;
    (sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit())).then_some(sha)
}

/// Returns the commit SHA of an entry in a gh-aw `actions-lock.json`, or
/// `None`.
///
/// `gh aw compile` resolves every action it uses to a commit and records it as
/// `"sha": "<40 hex>"`. It is the JSON twin of a `uses:` pin and carries the
/// same supply-chain guarantee, so it earns the same exemption — without it,
/// regenerating the lock file cannot be committed.
///
/// Returns the SHA rather than a bool so the caller can suppress only the
/// finding whose match IS that SHA, for the reasons given on
/// [`pinned_action_sha`].
///
/// Deliberately narrow: the key must be exactly `sha`, and the value exactly
/// 40 hex characters. A longer digest is not a commit and is still reported.
fn actions_lock_sha(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("\"sha\"")?;
    let rest = rest.trim_start().strip_prefix(':')?;
    let rest = rest.trim_start().strip_prefix('"')?;
    let (sha, _) = rest.split_once('"')?;
    (sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit())).then_some(sha)
}

/// Returns the source digests on a gh-aw lock file's metadata line.
///
/// `gh aw compile` writes one `# gh-aw-metadata: {...}` comment into every
/// generated `.lock.yml`. Two of its fields, `frontmatter_hash` and
/// `body_hash`, are SHA-256 digests of the workflow source, used to detect
/// drift between that source and the compiled output. At 64 hex characters
/// they are indistinguishable from a credential by entropy alone, so without
/// this every recompile of an agentic workflow trips the high-entropy rule —
/// and the only way out would be to allowlist the whole generated file, which
/// blinds the scanner to a real secret compiled into it later.
///
/// Returns the values rather than a bool so the caller can suppress only the
/// finding whose match IS one of them, for the reasons given on
/// [`pinned_action_sha`]: excusing the line would let the metadata comment
/// shield anything parked beside it.
///
/// Deliberately narrow:
/// * the line must start with the `# gh-aw-metadata:` marker the compiler
///   writes, after optional whitespace;
/// * only the two digest fields are read. Naming them keeps a field added to
///   the metadata later from being excused without anyone deciding to;
/// * each value must be exactly 64 hex characters. If the compiler changes
///   digest, the exemption lapses and the finding is reported again, which is
///   the safe direction to fail.
fn gh_aw_metadata_hashes(line: &str) -> Vec<&str> {
    let Some(json) = line.trim_start().strip_prefix("# gh-aw-metadata:") else {
        return Vec::new();
    };
    ["\"frontmatter_hash\":\"", "\"body_hash\":\""]
        .iter()
        .filter_map(|key| {
            let (_, after) = json.split_once(key)?;
            let (value, _) = after.split_once('"')?;
            (value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())).then_some(value)
        })
        .collect()
}

/// Returns true if `rel_path` is the action lock file gh-aw generates.
///
/// `"sha"` is an ordinary JSON key, so unlike the `# gh-aw-metadata:` marker —
/// which the compiler writes and nothing hand-authored carries — it needs the
/// path to tell a generated pin from a field that merely shares its name.
fn is_actions_lock_path(rel_path: &str) -> bool {
    let normalised = rel_path.replace('\\', "/");
    normalised == ".github/aw/actions-lock.json"
        || normalised.ends_with("/.github/aw/actions-lock.json")
}

/// Returns true if `matched`, a high-entropy hex span found on `line` of
/// `rel_path`, is a value generated by the toolchain rather than a credential.
///
/// Every arm compares against `matched` rather than excusing the line, so an
/// exempt value never covers for a secret written beside it.
fn is_generated_hex(line: &str, rel_path: &str, matched: &str) -> bool {
    pinned_action_sha(line).is_some_and(|sha| sha.eq_ignore_ascii_case(matched))
        || (is_actions_lock_path(rel_path)
            && actions_lock_sha(line).is_some_and(|sha| sha.eq_ignore_ascii_case(matched)))
        || gh_aw_metadata_hashes(line)
            .iter()
            .any(|hash| hash.eq_ignore_ascii_case(matched))
}

// ── Git File Collection ───────────────────────────────────────────────────────

/// Run git in `root` and return its output. A failure is an error: an empty
/// listing would read as a clean scan. `git --literal-pathspecs commit` exports
/// its setting to hooks, where `:/` would name a file instead of the whole tree.
fn git_stdout(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .env("GIT_LITERAL_PATHSPECS", "0")
        .args(args)
        .current_dir(root)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}

/// The staged regular files, or every tracked and untracked-but-not-ignored
/// file. `-z` keeps a non-ASCII name as it is; without it git quotes the name
/// and the path no longer matches the file.
fn get_git_files(root: &Path, staged: bool) -> Result<Vec<PathBuf>> {
    if staged {
        let not_files = staged_links_and_submodules(root)?;
        let names = crate::utils::staged_paths(root, crate::utils::STAGED_CONTENT)
            .ok_or_else(|| anyhow::anyhow!("git could not list the staged files"))?;
        return Ok(names
            .into_iter()
            // The index mode, not the worktree: a staged symlink's content is
            // a path, and a staged file may since have left the worktree.
            .filter(|p| !not_files.contains(p))
            .map(|l| root.join(l))
            .collect());
    }
    let listing = git_stdout(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    Ok(String::from_utf8_lossy(&listing)
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| root.join(p))
        // Not `is_file`: that follows a symlink to its target, which may be
        // outside the repository.
        .filter(|p| p.symlink_metadata().is_ok_and(|m| m.is_file()))
        .collect())
}

/// Index paths whose mode is a symlink (`120000`) or a submodule (`160000`).
/// These are named rather than the regular files, so that a path missing from
/// this listing is scanned, not skipped.
fn staged_links_and_submodules(root: &Path) -> Result<std::collections::HashSet<String>> {
    let index = git_stdout(root, &["ls-files", "-s", "-z", "--full-name", "--", ":/"])?;
    Ok(String::from_utf8_lossy(&index)
        .split('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .filter(|(meta, _)| meta.starts_with("120") || meta.starts_with("160"))
        .map(|(_, path)| path.to_string())
        .collect())
}

/// The bytes to scan for `file`: for `--staged` the staged blob, which is what
/// the commit will hold, and otherwise the file on disk.
fn read_for_scan(root: &Path, file: &Path, listing: Listing) -> Result<Vec<u8>> {
    if !matches!(listing, Listing::Staged) {
        return Ok(fs::read(file)?);
    }
    let rel = file.strip_prefix(root).unwrap_or(file).to_string_lossy();
    git_stdout(root, &["cat-file", "blob", &format!(":0:{rel}")])
}

/// The `git log` arguments for every branch, tag and stash. `--all` reaches only
/// the newest stash; the older ones are listed in its reflog.
fn every_ref_args(root: &Path) -> Result<Vec<String>> {
    let mut args = vec!["--all".to_string()];
    let has_stash = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "refs/stash"])
        .current_dir(root)
        .output()?
        .status
        .success();
    if has_stash {
        let stashes = git_stdout(root, &["rev-list", "--walk-reflogs", "refs/stash", "--"])?;
        args.extend(String::from_utf8_lossy(&stashes).lines().map(String::from));
    }
    Ok(args)
}

/// The `git log` arguments that limit history to what came after `since`: the
/// range up to HEAD for a commit, every ref for a date. Git reads a date it
/// cannot parse as "now", which would scan nothing, so anything that is
/// neither is refused.
fn since_args(root: &Path, since: &str) -> Result<Vec<String>> {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
        .arg(format!("{since}^{{commit}}"))
        .current_dir(root)
        .output()?;
    if out.status.success() {
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Ok(vec![format!("{sha}..HEAD")]);
    }
    let date = Regex::new(concat!(
        r"(?i)^(\d{4}-\d{2}-\d{2}([ T].*)?",
        r"|\d+[ ._](second|minute|hour|day|week|month|year)s?([ ._]ago)?",
        r"|yesterday|today|midnight|noon",
        r"|last[ ._](week|month|year|monday|tuesday|wednesday|thursday|friday|saturday|sunday))$",
    ))?;
    if date.is_match(since.trim()) {
        let mut args = every_ref_args(root)?;
        args.push(format!("--since={since}"));
        return Ok(args);
    }
    anyhow::bail!("--since '{since}' is neither a commit nor a date")
}

/// A line some commit added, and the file it was added to.
#[derive(Debug, PartialEq)]
struct AddedLine {
    path: String,
    /// Line number in the file as of that commit.
    number: usize,
    text: String,
}

/// Collect (`commit_hash`, added lines) pairs from git log -p for history
/// scanning. A git failure is an error: an empty history reads as clean.
fn get_history_diffs(root: &Path, since: Option<&str>) -> Result<Vec<(String, Vec<AddedLine>)>> {
    let range = match since {
        Some(since) => since_args(root, since)?,
        None => every_ref_args(root)?,
    };
    let mut cmd = Command::new("git");
    // The user's config can change what is printed below, and it is parsed.
    cmd.args(["-c", "core.quotePath=false"]);
    cmd.args(["-c", "diff.relative=false", "-c", "log.showRoot=true"]);
    // `-c`: a merge has no diff without it. It shows a merge against all its
    // parents, and `parse_history` keeps the lines that are in none of them; the
    // commits that made the others are scanned anyway. A stash is a merge too.
    // `R`: a rename that also edits the file adds lines too. `T`: so does a
    // file that replaces a symlink.
    cmd.args(["log", "--format=%H", "-p", "-c", "--diff-filter=ACMRT"]);
    cmd.args(["--src-prefix=a/", "--dst-prefix=b/"]);
    cmd.arg("--no-color");
    cmd.args(&range);
    cmd.current_dir(root);

    let output = cmd.output()?;
    anyhow::ensure!(
        output.status.success(),
        "git log failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let prefix = repo_prefix(root)?;
    let history = parse_history(&String::from_utf8_lossy(&output.stdout))
        .into_iter()
        .map(|(hash, lines)| {
            let lines = lines
                .into_iter()
                .map(|line| AddedLine {
                    path: relative_to_prefix(&line.path, &prefix),
                    ..line
                })
                .collect();
            (hash, lines)
        })
        .collect();
    Ok(history)
}

/// Path of `root` below the top of its repository, ending in `/`, or empty.
fn repo_prefix(root: &Path) -> Result<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-prefix"])
        .current_dir(root)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "git rev-parse failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let prefix = String::from_utf8_lossy(&out.stdout);
    Ok(prefix.trim_end_matches(['\r', '\n']).to_string())
}

/// Turns a path from the top of the repository into one from the scanned
/// directory, as the tree scan and the allowlist name files.
fn relative_to_prefix(path: &str, prefix: &str) -> String {
    path.strip_prefix(prefix).map_or_else(
        || format!("{}{path}", "../".repeat(prefix.matches('/').count())),
        ToString::to_string,
    )
}

/// First line of the new file in a hunk header: `@@ -1,2 +3,4 @@`, or for a
/// merge `@@@ -1,2 -1,2 +3,4 @@@`.
fn hunk_start(header: &str) -> usize {
    header
        .split_once(" +")
        .and_then(|(_, new)| new.split([',', ' ']).next())
        .and_then(|start| start.parse().ok())
        .unwrap_or(0)
}

fn parse_history(log: &str) -> Vec<(String, Vec<AddedLine>)> {
    let mut result: Vec<(String, Vec<AddedLine>)> = Vec::new();
    let mut path = String::new();
    // Only the header before the first hunk names files. Inside a hunk, a line
    // that looks like `+++ b/x` is added text.
    let mut in_hunk = false;
    let mut number = 0;
    // Each line of a hunk starts with one mark per parent of the commit.
    let mut parents = 1;

    for line in log.lines() {
        if line.len() == 40 && line.chars().all(|c| c.is_ascii_hexdigit()) {
            result.push((line.to_string(), Vec::new()));
            in_hunk = false;
        } else if line.starts_with("diff --git ") || line.starts_with("diff --combined ") {
            in_hunk = false;
            path.clear();
        } else if line.starts_with("@@") {
            in_hunk = true;
            parents = line.bytes().take_while(|b| *b == b'@').count() - 1;
            number = hunk_start(line);
        } else if !in_hunk {
            if let Some(name) = line.strip_prefix("+++ ") {
                // git quotes names holding a quote or control character, and
                // ends names holding a space with a tab.
                let name = name.trim_end_matches('\t').trim_matches('"');
                path = name.strip_prefix("b/").unwrap_or(name).to_string();
            }
        } else if !line.starts_with('\\') {
            // Git can print an empty line without its marks.
            let (marks, text) = line.split_at_checked(parents).unwrap_or((" ", ""));
            if marks.contains('-') {
                continue;
            }
            if marks.bytes().all(|b| b == b'+') {
                if let Some((_, added)) = result.last_mut() {
                    added.push(AddedLine {
                        path: path.clone(),
                        number,
                        text: text.to_string(),
                    });
                }
            }
            number += 1;
        }
    }
    result.retain(|(_, added)| !added.is_empty());
    result
}

// ── Skip Logic ────────────────────────────────────────────────────────────────

/// Where the files to scan come from.
#[derive(Debug, Clone, Copy)]
enum Listing {
    /// The files staged for the next commit (`--staged`).
    Staged,
    /// Tracked files plus untracked ones git does not ignore (`--git-only`).
    Tracked,
    /// Every file under the root, minus what `.gitignore` names.
    Walk,
}

/// The files to scan for `listing`, after the skip rules.
///
/// `.gitignore` only applies to the directory walk. A file git lists is one git
/// will commit, even when `.gitignore` names it (it was added with `git add -f`
/// or tracked before the rule), so skipping it would hide exactly the leak the
/// scan exists to catch.
fn files_to_scan(
    root: &Path,
    listing: Listing,
    ignore_matcher: &crate::gitignore::Matcher,
) -> Result<Vec<PathBuf>> {
    let files = match listing {
        Listing::Staged => return Ok(keep_scannable(get_git_files(root, true)?)),
        Listing::Tracked => return Ok(keep_scannable(get_git_files(root, false)?)),
        Listing::Walk => WalkDir::new(root)
            .into_iter()
            .filter_map(std::result::Result::ok)
            .filter(|e| e.file_type().is_file())
            .map(walkdir::DirEntry::into_path),
    };
    // Files being scanned are regular files, so `is_dir = false`.
    Ok(keep_scannable(
        files.filter(|p| !ignore_matcher.is_ignored(p, false)),
    ))
}

fn keep_scannable(files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    files.into_iter().filter(|p| !should_skip(p)).collect()
}

fn should_skip(path: &Path) -> bool {
    const SKIP_EXT: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "ico", "svg", "webp", "woff", "woff2", "ttf", "eot", "mp3",
        "mp4", "wav", "avi", "mov", "pdf", "zip", "gz", "tar", "bz2", "7z", "rar", "exe", "dll",
        "so", "dylib", "o", "a", "wasm", "lock",
    ];

    if let Some(ext) = path.extension() {
        let ext = ext.to_string_lossy().to_lowercase();
        if SKIP_EXT.iter().any(|e| ext == *e) {
            return true;
        }
    }

    let path_str = path.to_string_lossy();
    path_str.contains(".env.example") || path_str.contains(".env.sample")
}

fn is_binary(content: &[u8]) -> bool {
    let check_len = content.len().min(512);
    content[..check_len].contains(&0)
}

// ── Allowlist ─────────────────────────────────────────────────────────────────

fn load_allowlist(path: &Path) -> Vec<String> {
    if !path.exists() {
        return vec![];
    }
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// Returns true if a finding on `line` in `file` is allowlisted.
///
/// Matches the RAW line, not `Finding::content`. `content` is passed through
/// `redact_line`, which keeps only the first `min(10, len/4)` and last
/// `min(6, len/6)` characters — so matching against it made a content pattern
/// succeed or fail purely on the length of the line it appeared in. The same
/// pattern would suppress one rule declaration and miss its neighbour two lines
/// away. Callers write patterns against the text they can see in the file, so
/// that is what they are matched against.
///
/// A bare entry matches the line or the path. `path::pattern` needs the path to
/// contain `path` and the line to contain `pattern`, so it excuses one string in
/// one place. An entry with `::` is still tried as a bare one first, because
/// `std::env::var` is also a plain content pattern.
fn is_allowlisted(line: &str, file: &str, allowlist: &[String]) -> bool {
    allowlist.iter().any(|entry| {
        line.contains(entry)
            || file.contains(entry)
            || scoped_entry(entry, file)
                .is_some_and(|(path, pattern)| file.contains(path) && line.contains(pattern))
    })
}

/// Splits a `path::pattern` entry, or returns `None` for a content pattern that
/// happens to hold `::`.
///
/// `crate::dummy` must not excuse every `dummy` below `crates/`, so the path half
/// has to hold a `/` or a `.`, or be the whole name of `file`. An empty half
/// would match everything.
fn scoped_entry<'a>(entry: &'a str, file: &str) -> Option<(&'a str, &'a str)> {
    let (path, pattern) = entry.split_once("::")?;
    let is_path = path.contains(['/', '.']) || file.rsplit('/').next() == Some(path);
    (is_path && !path.is_empty() && !pattern.is_empty()).then_some((path, pattern))
}

/// The allowlist's path relative to `root`, as findings name it, or `None` when
/// it does not exist or lies outside.
fn allowlist_rel_path(root: &Path, allowlist: &Path) -> Option<String> {
    // Only the directory is resolved: if the allowlist is a link, the file it
    // points to is still scanned.
    let dir = std::path::absolute(allowlist)
        .ok()?
        .parent()?
        .canonicalize()
        .ok()?;
    let allowlist = dir.join(allowlist.file_name()?);
    let rel = allowlist.strip_prefix(root.canonicalize().ok()?).ok()?;
    Some(rel.to_string_lossy().into_owned())
}

// ── Line Scanning ─────────────────────────────────────────────────────────────

/// Scan a single line against all rules. Appends any findings to `out`.
fn scan_line(
    line: &str,
    line_num: usize,
    rel_path: &str,
    rules: &[Rule],
    prefilter: &AhoCorasick,
    allowlist: &[String],
    out: &mut Vec<Finding>,
) {
    let trimmed = line.trim();

    // Skip comment lines that contain obvious example markers
    let is_comment = trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("<!--")
        || trimmed.starts_with('*')
        || trimmed.starts_with("/*");
    if is_comment
        && (trimmed.contains("example")
            || trimmed.contains("EXAMPLE")
            || trimmed.contains("xxx")
            || trimmed.contains("your-")
            || trimmed.contains("placeholder"))
    {
        return;
    }

    // Fast path: skip lines with no known literal prefix AND no assignment context
    let has_known_prefix = prefilter.is_match(line);
    let has_assignment = line.contains('=') || line.contains(':');
    if !has_known_prefix && !has_assignment {
        return;
    }

    for rule in rules {
        if !rule.pattern.is_match(line) {
            continue;
        }

        // Line-level exclusions. These read the surrounding context rather
        // than any one match, so they disqualify the rule for the whole line.
        if rule.name.contains("Hex") && is_known_non_secret_hex(line) {
            continue;
        }
        if (rule.name.contains("Assignment") || rule.name.contains("Generic"))
            && (is_variable_reference(line) || has_test_marker(line))
        {
            continue;
        }
        if is_allowlisted(line, rel_path, allowlist) {
            continue;
        }

        // Per-match gates, applied to every match rather than only the first.
        //
        // This used to call `find`, which stops at the first match, so a value
        // excused here suppressed the rule for the rest of the line: a pinned
        // Action SHA or a generated hash shielded a real secret written after
        // it. The entropy gate had the same shape — a low-entropy first match
        // hid a high-entropy one later on the line. Both are per-match
        // properties, so both are decided per match.
        let reportable = rule.pattern.find_iter(line).any(|mat| {
            let matched = mat.as_str();
            if let Some(charset) = rule.entropy_gate {
                if !passes_entropy_gate(matched, charset) {
                    return false;
                }
            }
            !(rule.name.contains("Hex") && is_generated_hex(line, rel_path, matched))
        });
        if !reportable {
            continue;
        }

        out.push(Finding {
            file: rel_path.to_string(),
            line: line_num + 1,
            rule: rule.name.to_string(),
            content: redact_line(line),
        });
    }
}

// ── Entry Point ───────────────────────────────────────────────────────────────

/// Run the secrets scan.
pub async fn run(args: SecretsArgs) -> Result<()> {
    let root = if args.root == std::path::Path::new(".") {
        crate::utils::find_project_root()
    } else {
        args.root
    };

    let rules = build_rules();
    let prefilter = build_prefilter();
    let allowlist_path = args
        .allowlist
        .unwrap_or_else(|| root.join(".secretsignore"));
    let allowlist = load_allowlist(&allowlist_path);
    // The allowlist quotes what it excuses, so scanning it reports itself.
    let allowlist_file = allowlist_rel_path(&root, &allowlist_path);
    let ignore_matcher = crate::gitignore::load(&root);

    if args.verbose {
        println!("🔍 Scanning for secrets in: {}", root.display());
        if !allowlist.is_empty() {
            println!("📋 Loaded {} allowlist entries", allowlist.len());
        }
    }

    // ── History scanning ──────────────────────────────────────────────────────
    // A finding in history fails the scan even when the current files are clean.
    let mut history_dirty = false;
    if args.history {
        println!("📜 Scanning git history{}...", {
            args.since
                .as_deref()
                .map_or_default(|s| format!(" since {s}"))
        });

        let diffs = get_history_diffs(&root, args.since.as_deref())?;
        println!("   {} commits to check", diffs.len());

        let all_findings: Mutex<Vec<(String, Finding)>> = Mutex::new(Vec::new());

        diffs.par_iter().for_each(|(hash, lines)| {
            let mut local: Vec<(String, Finding)> = Vec::new();
            for line in lines {
                if allowlist_file.as_ref() == Some(&line.path) {
                    continue;
                }
                let mut findings: Vec<Finding> = Vec::new();
                scan_line(
                    &line.text,
                    line.number.saturating_sub(1),
                    // Ends in the path, so path rules work as on the tree.
                    &format!("commit:{}/{}", &hash[..8], line.path),
                    &rules,
                    &prefilter,
                    &allowlist,
                    &mut findings,
                );
                for f in findings {
                    local.push((hash.clone(), f));
                }
            }
            if !local.is_empty() {
                all_findings.lock().unwrap().extend(local);
            }
        });

        let history_findings = all_findings.into_inner().unwrap();
        history_dirty = !history_findings.is_empty();
        if history_findings.is_empty() {
            println!("✅ No secrets found in git history.");
        } else {
            println!("\n🚨 History findings:");
            for (hash, f) in &history_findings {
                let path = f.file.split_once('/').map_or("", |(_, path)| path);
                println!("   {} {path} L{}: [{}]", &hash[..8], f.line, f.rule);
                if args.verbose {
                    println!("      {}", f.content);
                }
            }
            println!(
                "\n⚠️  {} secret(s) found in git history. Rotate exposed credentials and consider a history rewrite.",
                history_findings.len()
            );
        }
        println!();
    }

    // ── Current tree scanning ─────────────────────────────────────────────────
    let listing = if args.staged {
        Listing::Staged
    } else if args.git_only {
        Listing::Tracked
    } else {
        Listing::Walk
    };
    let files = files_to_scan(&root, listing, &ignore_matcher)?;

    if args.verbose {
        println!("📂 Scanning {} files...", files.len());
    }

    let all_findings: Mutex<Vec<Finding>> = Mutex::new(Vec::new());
    let unread: Mutex<Vec<String>> = Mutex::new(Vec::new());

    files.par_iter().for_each(|file_path| {
        let content_bytes = match read_for_scan(&root, file_path, listing) {
            Ok(c) => c,
            // A staged file that is skipped would read as a clean commit.
            Err(e) if matches!(listing, Listing::Staged) => {
                let rel = file_path.strip_prefix(&root).unwrap_or(file_path);
                unread
                    .lock()
                    .unwrap()
                    .push(format!("{}: {e}", rel.display()));
                return;
            }
            Err(_) => return,
        };

        if is_binary(&content_bytes) {
            return;
        }

        let content = match std::str::from_utf8(&content_bytes) {
            Ok(s) => s,
            Err(_) => return,
        };

        let rel_path = file_path
            .strip_prefix(&root)
            .unwrap_or(file_path)
            .to_string_lossy()
            .to_string();
        if allowlist_file.as_ref() == Some(&rel_path) {
            return;
        }

        let mut local: Vec<Finding> = Vec::new();
        for (line_num, line) in content.lines().enumerate() {
            scan_line(
                line, line_num, &rel_path, &rules, &prefilter, &allowlist, &mut local,
            );
        }

        if !local.is_empty() {
            all_findings.lock().unwrap().extend(local);
        }
    });

    let mut all_findings = all_findings.into_inner().unwrap();
    let unread = unread.into_inner().unwrap();

    if !unread.is_empty() {
        eprintln!(
            "❌ Could not read {} staged file(s), so the scan is incomplete:",
            unread.len()
        );
        for entry in &unread {
            eprintln!("   {entry}");
        }
    }

    if all_findings.is_empty() {
        if !unread.is_empty() {
            std::process::exit(1);
        }
        if history_dirty {
            println!("✅ No secrets detected in the current files");
            std::process::exit(1);
        }
        println!("✅ No secrets detected");
        return Ok(());
    }

    // Group by file, sorted
    all_findings.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    let mut current_file = String::new();
    for finding in &all_findings {
        if finding.file != current_file {
            current_file = finding.file.clone();
            println!("❌ {current_file}");
        }
        print!("   L{}: [{}]", finding.line, finding.rule);
        if args.verbose {
            print!("  {}", finding.content);
        }
        println!();
    }

    let file_count = {
        let mut seen: Vec<&str> = all_findings.iter().map(|f| f.file.as_str()).collect();
        seen.dedup();
        seen.len()
    };

    println!(
        "\n🚨 Found {} potential secret(s) across {} file(s)",
        all_findings.len(),
        file_count
    );
    println!("   Rotate any exposed credentials immediately.");
    println!("   Add false positives to .secretsignore, as path::pattern");

    std::process::exit(1);
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// An excerpt of `line` that is safe enough to print. A short line is hidden
/// whole, because the few characters around the gap could be most of the secret.
fn redact_line(line: &str) -> String {
    const HIDDEN: &str = "...REDACTED...";
    const MAX_HIDDEN_WHOLE: usize = 20;

    let trimmed = line.trim();
    // Measure and slice by chars, never bytes: a matched line can contain
    // arbitrary UTF-8 (a trailing `€`, CJK, emoji), and byte-offset slicing at a
    // multibyte boundary panics inside the parallel scan. For ASCII input (the
    // common case) char count equals byte length, so behaviour is unchanged.
    let char_count = trimmed.chars().count();
    if char_count <= MAX_HIDDEN_WHOLE {
        return HIDDEN.to_string();
    }
    let visible_prefix = 10.min(char_count / 4);
    let visible_suffix = 6.min(char_count / 6);
    let prefix: String = trimmed.chars().take(visible_prefix).collect();
    let suffix: String = trimmed.chars().skip(char_count - visible_suffix).collect();
    format!("{prefix}{HIDDEN}{suffix}")
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // ── Renamed files ─────────────────────────────────────────────────────────

    #[test]
    fn staged_scan_sees_an_edited_rename() -> anyhow::Result<()> {
        use crate::utils::test_git;
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        std::fs::write(root.join("old.txt"), test_git::body())?;
        test_git::run(root, &["add", "--", "old.txt"])?;
        test_git::run(root, &["commit", "-q", "-m", "seed"])?;
        test_git::run(root, &["mv", "old.txt", "new.txt"])?;
        std::fs::write(root.join("new.txt"), format!("{}added\n", test_git::body()))?;
        test_git::run(root, &["add", "--", "new.txt"])?;

        let files = get_git_files(root, true)?;
        assert!(
            files.iter().any(|p| p.ends_with("new.txt")),
            "edited rename not scanned: {files:?}"
        );
        Ok(())
    }

    #[test]
    fn staged_scan_sees_a_force_added_ignored_file() -> anyhow::Result<()> {
        use crate::utils::test_git;
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        std::fs::write(root.join(".gitignore"), ".env\n")?;
        std::fs::write(root.join(".env"), "TOKEN=x\n")?;
        test_git::run(root, &["add", "--", ".gitignore"])?;
        test_git::run(root, &["add", "-f", "--", ".env"])?;
        let matcher = crate::gitignore::load(root);

        for listing in [Listing::Staged, Listing::Tracked] {
            let files = files_to_scan(root, listing, &matcher)?;
            assert!(
                files.iter().any(|p| p.ends_with(".env")),
                "{listing:?} skipped a file git tracks: {files:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn staged_scan_reads_what_the_commit_will_hold() -> anyhow::Result<()> {
        use crate::utils::test_git;
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        // Staged, then changed in the worktree without staging again.
        std::fs::write(root.join("edited.txt"), "staged\n")?;
        // Staged, then removed from the worktree.
        std::fs::write(root.join("removed.txt"), "removed\n")?;
        test_git::run(root, &["add", "--", "edited.txt", "removed.txt"])?;
        std::fs::write(root.join("edited.txt"), "worktree\n")?;
        std::fs::remove_file(root.join("removed.txt"))?;
        let matcher = crate::gitignore::load(root);

        let files = files_to_scan(root, Listing::Staged, &matcher)?;
        for name in ["edited.txt", "removed.txt"] {
            assert!(files.iter().any(|p| p.ends_with(name)), "{name}: {files:?}");
        }
        let edited = read_for_scan(root, &root.join("edited.txt"), Listing::Staged)?;
        assert_eq!(edited, b"staged\n");
        let removed = read_for_scan(root, &root.join("removed.txt"), Listing::Staged)?;
        assert_eq!(removed, b"removed\n");
        Ok(())
    }

    #[test]
    fn a_directory_walk_still_skips_ignored_files() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), ".env\n")?;
        std::fs::write(root.join(".env"), "TOKEN=x\n")?;
        std::fs::write(root.join("app.txt"), "a\n")?;
        let matcher = crate::gitignore::load(root);

        let files = files_to_scan(root, Listing::Walk, &matcher)?;
        assert!(files.iter().any(|p| p.ends_with("app.txt")), "{files:?}");
        assert!(!files.iter().any(|p| p.ends_with(".env")), "{files:?}");
        Ok(())
    }

    #[test]
    fn git_listings_keep_a_non_ascii_name() -> anyhow::Result<()> {
        use crate::utils::test_git;
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        std::fs::write(root.join("café.txt"), "a\n")?;
        test_git::run(root, &["add", "--", "café.txt"])?;
        let matcher = crate::gitignore::load(root);

        for listing in [Listing::Staged, Listing::Tracked] {
            let files = files_to_scan(root, listing, &matcher)?;
            assert!(
                files.iter().any(|p| p.ends_with("café.txt")),
                "{listing:?}: {files:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_git_listing_git_cannot_make_is_an_error() -> anyhow::Result<()> {
        if crate::utils::test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        // Not a repository: an empty listing would read as a clean scan.
        let dir = tempfile::tempdir()?;
        let matcher = crate::gitignore::load(dir.path());
        for listing in [Listing::Staged, Listing::Tracked] {
            assert!(
                files_to_scan(dir.path(), listing, &matcher).is_err(),
                "{listing:?} read as clean"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn staged_scan_does_not_follow_a_staged_symlink() -> anyhow::Result<()> {
        use crate::utils::test_git;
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

        let files = get_git_files(root, true)?;
        assert_eq!(files, vec![root.join("a.txt")]);
        Ok(())
    }

    #[test]
    fn history_keeps_only_the_lines_a_merge_added_itself() {
        let hash = "a".repeat(40);
        let log = format!(
            "{hash}\n\n\
             diff --combined f\nindex 1,2..3\n--- a/f\n+++ b/f\n\
             @@@ -1,3 -1,3 +10,5 @@@\n  same\n+ from two\n -gone\n++merged\n +from one\n- old\n++last\n\
             diff --combined g\nnew file mode 100644\n--- /dev/null\n+++ b/g\n\
             @@@@ -1,0 -1,0 -1,0 +1,2 @@@@\n++ in the third parent\n++++in none\n"
        );
        let added = |path: &str, number, text: &str| AddedLine {
            path: path.to_string(),
            number,
            text: text.to_string(),
        };
        assert_eq!(
            parse_history(&log),
            vec![(
                hash,
                vec![
                    added("f", 12, "merged"),
                    added("f", 14, "last"),
                    added("g", 2, "+in none"),
                ]
            )]
        );
    }

    #[test]
    fn history_scan_sees_lines_added_in_an_edited_rename() -> anyhow::Result<()> {
        use crate::utils::test_git;
        if test_git::runs_under_a_git_hook() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        test_git::init(root)?;
        std::fs::write(root.join("old.txt"), test_git::body())?;
        test_git::run(root, &["add", "--", "old.txt"])?;
        test_git::run(root, &["commit", "-q", "-m", "seed"])?;
        test_git::run(root, &["mv", "old.txt", "new.txt"])?;
        std::fs::write(
            root.join("new.txt"),
            format!("{}added in the rename\n", test_git::body()),
        )?;
        test_git::run(root, &["add", "--", "new.txt"])?;
        test_git::run(root, &["commit", "-q", "-m", "move"])?;

        let added: Vec<AddedLine> = get_history_diffs(root, None)?
            .into_iter()
            .flat_map(|(_, lines)| lines)
            .collect();
        assert!(
            added
                .iter()
                .any(|l| l.text == "added in the rename" && l.path == "new.txt"),
            "line added in the rename not scanned: {added:?}"
        );
        Ok(())
    }

    // ── charset_entropy ───────────────────────────────────────────────────────

    #[test]
    fn entropy_single_char_is_zero() {
        // Repeating same char → zero entropy
        assert_eq!(
            charset_entropy("aaaaaaaaaa", EntropyCharset::Alphanumeric),
            0.0
        );
    }

    #[test]
    fn entropy_empty_string_is_zero() {
        assert_eq!(charset_entropy("", EntropyCharset::Hex), 0.0);
    }

    #[test]
    fn entropy_no_matching_chars_is_zero() {
        // No hex chars in string of special chars
        assert_eq!(charset_entropy("!@#$%^&*()", EntropyCharset::Hex), 0.0);
    }

    #[test]
    fn entropy_uniform_hex_is_high() {
        // All 16 hex symbols used equally → max entropy ~4.0
        let s = "0123456789abcdef";
        let e = charset_entropy(s, EntropyCharset::Hex);
        assert!(e > 3.9, "Expected entropy > 3.9, got {e}");
    }

    #[test]
    fn entropy_uniform_base64_is_high() {
        let s = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let e = charset_entropy(s, EntropyCharset::Base64);
        assert!(e > 5.0, "Expected entropy > 5.0, got {e}");
    }

    #[test]
    fn entropy_hex_ignores_non_hex() {
        // 'xyz' chars are not hex, only 'aabb' counted
        let e = charset_entropy("aabbxyz", EntropyCharset::Hex);
        let e_pure = charset_entropy("aabb", EntropyCharset::Hex);
        assert!((e - e_pure).abs() < f64::EPSILON);
    }

    // ── passes_entropy_gate ───────────────────────────────────────────────────

    #[test]
    fn entropy_gate_too_short_fails() {
        // Hex min_len is 40, this is only 10
        assert!(!passes_entropy_gate("0123456789", EntropyCharset::Hex));
    }

    #[test]
    fn entropy_gate_low_entropy_fails() {
        // Long but all same char — entropy = 0
        let s = "a".repeat(50);
        assert!(!passes_entropy_gate(&s, EntropyCharset::Hex));
    }

    #[test]
    fn entropy_gate_high_entropy_passes() {
        // 40+ chars, repeating full hex alphabet → high entropy
        let s = "0123456789abcdef".repeat(3); // 48 chars
        assert!(passes_entropy_gate(&s, EntropyCharset::Hex));
    }

    // ── is_variable_reference ────────────────────────────────────────────────

    #[test]
    fn variable_ref_shell_expansion() {
        assert!(is_variable_reference("API_KEY=${SECRET_VALUE}"));
    }

    #[test]
    fn variable_ref_command_substitution() {
        assert!(is_variable_reference("TOKEN=$(vault read secret/key)"));
    }

    #[test]
    fn variable_ref_process_env() {
        assert!(is_variable_reference("key = process.env.API_KEY"));
    }

    #[test]
    fn variable_ref_null_values() {
        assert!(is_variable_reference("secret = null"));
        assert!(is_variable_reference("secret = undefined"));
        assert!(is_variable_reference("secret = None"));
    }

    #[test]
    fn variable_ref_boolean_values() {
        assert!(is_variable_reference("debug = true"));
        assert!(is_variable_reference("debug = false"));
    }

    #[test]
    fn variable_ref_empty_value() {
        assert!(is_variable_reference("key = "));
        assert!(is_variable_reference("key = \"\""));
    }

    #[test]
    fn variable_ref_env_var_name() {
        // ALL_CAPS_ENV is an environment variable name, not a value
        assert!(is_variable_reference("key = MY_SECRET_KEY"));
    }

    #[test]
    fn variable_ref_ruby_interpolation() {
        assert!(is_variable_reference("secret = #{ENV['KEY']}"));
    }

    #[test]
    fn variable_ref_vault_function() {
        assert!(is_variable_reference("token: vault(secret/data/key)"));
    }

    #[test]
    fn variable_ref_real_secret_is_not_ref() {
        assert!(!is_variable_reference(
            "api_key = sk_live_<YOUR-STRIPE-KEY>"
        ));
    }

    // ── has_test_marker ──────────────────────────────────────────────────────

    #[test]
    fn test_marker_example() {
        assert!(has_test_marker("api_key = 'example_key_12345'"));
    }

    #[test]
    fn test_marker_placeholder() {
        assert!(has_test_marker("token: placeholder-token"));
    }

    #[test]
    fn test_marker_changeme() {
        assert!(has_test_marker("password = changeme"));
    }

    #[test]
    fn test_marker_dummy() {
        assert!(has_test_marker("SECRET=dummy_secret_value"));
    }

    #[test]
    fn test_marker_real_secret_no_match() {
        assert!(!has_test_marker("sk_live_<YOUR-STRIPE-KEY>"));
    }

    #[test]
    fn test_marker_case_insensitive() {
        assert!(has_test_marker("API_KEY=EXAMPLE_VALUE"));
    }

    // ── is_known_non_secret_hex ──────────────────────────────────────────────

    #[test]
    fn non_secret_git_commit() {
        assert!(is_known_non_secret_hex(
            "commit abc123def456789012345678901234567890abcd"
        ));
    }

    #[test]
    fn non_secret_sha256() {
        assert!(is_known_non_secret_hex("sha256-abc123def456"));
    }

    #[test]
    fn non_secret_integrity() {
        assert!(is_known_non_secret_hex("integrity: sha384-abc123"));
    }

    #[test]
    fn non_secret_checksum() {
        assert!(is_known_non_secret_hex("checksum = abc123def456"));
    }

    #[test]
    fn non_secret_plain_hex_is_secret() {
        assert!(!is_known_non_secret_hex(
            "abc123def456789012345678901234567890abcd"
        ));
    }

    // ── pinned_action_sha ────────────────────────────────────────────────────
    //
    // Fixture SHAs are deliberately zero-entropy repeats rather than real
    // commit hashes. They exercise the same code path — 40 hex characters —
    // without being secret-shaped, so the scanner does not flag its own tests.

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn action_pin_plain() {
        assert_eq!(
            pinned_action_sha(
                "      - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ),
            Some(SHA_A)
        );
    }

    #[test]
    fn action_pin_with_version_comment() {
        assert_eq!(
            pinned_action_sha(
                "      - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa # v7.0.1"
            ),
            Some(SHA_A)
        );
    }

    #[test]
    fn action_pin_reusable_workflow() {
        // No `- ` sequence marker, and the path itself contains dots and slashes.
        assert_eq!(
            pinned_action_sha(
                "    uses: resq-software/.github/.github/workflows/security-scan.yml@bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb # main"
            ),
            Some(SHA_B)
        );
    }

    #[test]
    fn action_pin_quoted_reusable_workflow() {
        // YAML-quoted value with the version comment OUTSIDE the closing quote,
        // so the quote sits between the SHA and the comment.
        assert_eq!(
            pinned_action_sha(
                r#"    uses: "google/osv-scanner-action/.github/workflows/osv-scanner-reusable.yml@bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" # v2.3.8"#
            ),
            Some(SHA_B)
        );
    }

    #[test]
    fn action_pin_single_quoted() {
        assert_eq!(
            pinned_action_sha(
                "      - uses: 'actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'"
            ),
            Some(SHA_A)
        );
    }

    #[test]
    fn action_pin_comment_containing_at_sign() {
        // The comment holds its own `@`. Right-splitting on `@` BEFORE stripping
        // the comment would pick `v3` here and fail to recognise a valid pin.
        assert_eq!(
            pinned_action_sha(
                "      - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa # see @v3"
            ),
            Some(SHA_A)
        );
    }

    #[test]
    fn action_pin_does_not_excuse_a_second_hex_on_the_line() {
        // A pin must excuse only its own SHA. `scan_line` compares this span
        // against the regex match, so a token parked in the trailing comment is
        // a different value and is still reported.
        let line = "      - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa # token=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let sha = pinned_action_sha(line).expect("pin should parse");
        assert_eq!(sha, SHA_A);
        assert_ne!(sha, SHA_B);
    }

    #[test]
    fn action_pin_rejects_missing_space_after_dash() {
        // `-uses:` is not valid YAML and must not earn an exemption.
        assert_eq!(
            pinned_action_sha(
                "      -uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ),
            None
        );
    }

    #[test]
    fn action_pin_requires_uses_key() {
        // Same shape, but not a `uses:` line — must still be reported.
        assert_eq!(
            pinned_action_sha(
                "    token: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ),
            None
        );
    }

    #[test]
    fn action_pin_requires_forty_hex_chars() {
        // A tag ref is not a pin, and 39 hex chars is not a SHA.
        assert_eq!(pinned_action_sha("      - uses: actions/checkout@v7"), None);
        assert_eq!(
            pinned_action_sha(
                "      - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ),
            None
        );
    }

    #[test]
    fn non_secret_hex_no_longer_covers_pins() {
        // The pin path moved out of is_known_non_secret_hex so the caller can
        // compare spans. This guards against it drifting back in.
        assert!(!is_known_non_secret_hex(
            "      - uses: actions/checkout@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        ));
    }

    // ── actions_lock_sha ────────────────────────────────────────────

    #[test]
    fn lock_entry_sha_parses() {
        let line = format!("      \"sha\": \"{SHA_A}\"");
        assert_eq!(actions_lock_sha(&line), Some(SHA_A));
    }

    #[test]
    fn lock_entry_sha_tolerates_trailing_comma() {
        let line = format!("  \"sha\": \"{SHA_A}\",");
        assert_eq!(actions_lock_sha(&line), Some(SHA_A));
    }

    #[test]
    fn lock_entry_sha_requires_the_sha_key() {
        // Same shape under a different key is not a pin and must be reported.
        let line = format!("  \"token\": \"{SHA_A}\"");
        assert_eq!(actions_lock_sha(&line), None);
    }

    #[test]
    fn lock_entry_sha_requires_forty_hex_chars() {
        // A 64-char digest is not a commit, so the exemption must not apply.
        let line = format!("  \"sha\": \"{HASH_C}\"");
        assert_eq!(actions_lock_sha(&line), None);
        assert_eq!(actions_lock_sha("  \"sha\": \"v1.4.8\""), None);
    }

    // ── gh_aw_metadata_hashes ─────────────────────────────────────
    //
    // Fixture digests are zero-entropy repeats for the same reason the pin
    // fixtures above are: 64 hex characters exercise the path without being
    // secret-shaped, so the scanner does not flag its own tests.

    const HASH_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const HASH_D: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

    fn metadata_line() -> String {
        format!(
            "# gh-aw-metadata: {{\"schema_version\":\"v4\",\"frontmatter_hash\":\"{HASH_C}\",\"body_hash\":\"{HASH_D}\",\"compiler_version\":\"v1.4.8\"}}"
        )
    }

    #[test]
    fn metadata_returns_both_digests() {
        assert_eq!(
            gh_aw_metadata_hashes(&metadata_line()),
            vec![HASH_C, HASH_D]
        );
    }

    #[test]
    fn metadata_requires_the_compiler_marker() {
        // The same JSON without the marker is ordinary content and stays
        // scanned: only the line gh-aw generates earns the exemption.
        let line = metadata_line().replace("# gh-aw-metadata:", "# notes:");
        assert_eq!(gh_aw_metadata_hashes(&line), [] as [&str; 0]);
    }

    #[test]
    fn metadata_requires_sixty_four_hex_chars() {
        // If the compiler switches digest, the exemption lapses and the
        // finding is reported again — the safe direction to fail.
        let line = metadata_line().replace(HASH_C, SHA_A);
        assert_eq!(gh_aw_metadata_hashes(&line), vec![HASH_D]);
    }

    #[test]
    fn metadata_does_not_excuse_a_token_beside_it() {
        // Helper-level only: it shows the digests are the sole values
        // returned. That a token beside them is actually REPORTED is a
        // property of scan_line, covered by the scan_line tests below.
        let line = format!("{} token=BBBB", metadata_line()).replace("BBBB", SHA_B);
        let hashes = gh_aw_metadata_hashes(&line);
        assert_eq!(hashes, vec![HASH_C, HASH_D]);
        assert!(!hashes.contains(&SHA_B));
    }

    #[test]
    fn non_secret_hex_does_not_cover_generated_hashes() {
        // These paths live in scan_line so the caller can compare spans.
        // Guard against them drifting into the line-level helper.
        assert!(!is_known_non_secret_hex(&metadata_line()));
        assert!(!is_known_non_secret_hex(&format!("  \"sha\": \"{SHA_A}\"")));
    }

    // ── scan_line: an exempt value must not shield a secret ─────────────
    //
    // These go through scan_line rather than the helpers. The helpers only say
    // which value is exempt; whether a SECOND value on the same line still
    // gets reported is a property of the scanning loop, and that is where the
    // shielding bug lived.

    /// A hex run with enough entropy to clear the gate (hex maxes out at 4.0,
    /// the threshold is 3.5), assembled at runtime so no secret-shaped literal
    /// sits in this file for the scanner to flag.
    fn hex_run(seed: &str, len: usize) -> String {
        seed.repeat(len / seed.len() + 1)[..len].to_string()
    }

    fn findings_for(line: &str, rel_path: &str) -> Vec<Finding> {
        let rules = build_rules();
        let prefilter = build_prefilter();
        let mut out = Vec::new();
        scan_line(line, 0, rel_path, &rules, &prefilter, &[], &mut out);
        out
    }

    fn hex_findings(line: &str, rel_path: &str) -> usize {
        findings_for(line, rel_path)
            .iter()
            .filter(|f| f.rule.contains("Hex"))
            .count()
    }

    #[test]
    fn exempt_metadata_hash_does_not_shield_a_later_token() {
        let digest = hex_run("0123456789abcdef", 64);
        let token = hex_run("fedcba9876543210", 40);
        let line = format!("# gh-aw-metadata: {{\"frontmatter_hash\":\"{digest}\"}} token={token}");
        assert_eq!(
            hex_findings(&line, ".github/workflows/ai-auditor.lock.yml"),
            1,
            "a token after an exempt digest must still be reported"
        );
    }

    #[test]
    fn exempt_lock_sha_does_not_shield_a_later_token() {
        let sha = hex_run("0123456789abcdef", 40);
        let token = hex_run("fedcba9876543210", 40);
        let line = format!("  \"sha\": \"{sha}\", token={token}");
        assert_eq!(
            hex_findings(&line, ".github/aw/actions-lock.json"),
            1,
            "a token after an exempt lock sha must still be reported"
        );
    }

    #[test]
    fn exempt_action_pin_does_not_shield_a_later_token() {
        // The same hazard for the pin exemption, which predates these two.
        let sha = hex_run("0123456789abcdef", 40);
        let token = hex_run("fedcba9876543210", 40);
        let line = format!("      - uses: actions/checkout@{sha} # token={token}");
        assert_eq!(
            hex_findings(&line, ".github/workflows/ci.yml"),
            1,
            "a token beside a pin must still be reported"
        );
    }

    #[test]
    fn exempt_values_alone_are_not_reported() {
        // The exemptions must still do their job when nothing else is present.
        let digest = hex_run("0123456789abcdef", 64);
        let sha = hex_run("0123456789abcdef", 40);
        assert_eq!(
            hex_findings(
                &format!("# gh-aw-metadata: {{\"frontmatter_hash\":\"{digest}\"}}"),
                ".github/workflows/ai-auditor.lock.yml"
            ),
            0
        );
        assert_eq!(
            hex_findings(
                &format!("  \"sha\": \"{sha}\""),
                ".github/aw/actions-lock.json"
            ),
            0
        );
    }

    #[test]
    fn lock_sha_exemption_applies_only_in_the_lock_file() {
        // `sha` is an ordinary JSON key. Outside the generated lock file the
        // same shape earns no exemption.
        let sha = hex_run("0123456789abcdef", 40);
        let line = format!("  \"sha\": \"{sha}\"");
        assert_eq!(hex_findings(&line, ".github/aw/actions-lock.json"), 0);
        assert_eq!(hex_findings(&line, "src/payload.json"), 1);
    }

    #[test]
    fn low_entropy_first_match_does_not_hide_a_later_secret() {
        // The entropy gate is a per-match property too: a zero-entropy run
        // first on the line used to skip the rule entirely.
        let flat = "a".repeat(40);
        let token = hex_run("fedcba9876543210", 40);
        let line = format!("placeholder={flat} token={token}");
        assert_eq!(hex_findings(&line, "src/config.rs"), 1);
    }

    // ── is_binary ────────────────────────────────────────────────────────────

    #[test]
    fn binary_null_byte() {
        assert!(is_binary(b"\x00ELF binary content"));
    }

    #[test]
    fn binary_text_is_not_binary() {
        assert!(!is_binary(b"fn main() { println!(\"hello\"); }"));
    }

    #[test]
    fn test_charset_entropy() {
        // Use a small epsilon for float comparisons to satisfy clippy
        let epsilon = 1e-10;

        assert!(
            (charset_entropy("aaaaaaaaaa", EntropyCharset::Alphanumeric) - 0.0).abs() < epsilon
        );
        assert!(
            (charset_entropy("abcde", EntropyCharset::Hex) - 2.321928094887362).abs() < epsilon
        );
        assert!((charset_entropy("", EntropyCharset::Hex) - 0.0).abs() < epsilon);

        // Mix of valid and invalid chars
        assert!((charset_entropy("!@#$%^&*()", EntropyCharset::Hex) - 0.0).abs() < epsilon);
    }

    #[test]
    fn test_load_allowlist() {
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        let path = dir.path().join(".secretsignore");
        let mut f = std::fs::File::create(&path).expect("failed to create temp file");
        writeln!(f, "# This is a comment").expect("failed to write");
        writeln!(f).expect("failed to write");
        writeln!(f, "some-pattern").expect("failed to write");
        writeln!(f, "  another-pattern  ").expect("failed to write");
        writeln!(f, "# another comment").expect("failed to write");

        let allowlist = load_allowlist(&path);
        assert_eq!(allowlist.len(), 2);
        assert_eq!(allowlist[0], "some-pattern");
        assert_eq!(allowlist[1], "another-pattern");
    }

    // ── is_allowlisted ───────────────────────────────────────────────────────

    #[test]
    fn allowlisted_content_match() {
        let allowlist = vec!["AKIA1234567890ABCDEF".to_string()];
        assert!(is_allowlisted(
            "api_key = AKIA1234567890ABCDEF",
            "src/config.rs",
            &allowlist
        ));
    }

    #[test]
    fn allowlisted_file_match() {
        let allowlist = vec!["tests/fixtures".to_string()];
        assert!(is_allowlisted(
            "secret here",
            "tests/fixtures/secrets.txt",
            &allowlist
        ));
    }

    #[test]
    fn allowlisted_no_match() {
        let allowlist = vec!["unrelated-pattern".to_string()];
        assert!(!is_allowlisted(
            "ghp_abcdef1234567890abcdef1234567890abcd",
            "src/main.rs",
            &allowlist
        ));
    }

    #[test]
    fn allowlist_matches_mid_line_text_that_redaction_would_hide() {
        // Regression: matching used to run against `redact_line(line)`, which
        // keeps only the first min(10, len/4) and last min(6, len/6) chars. A
        // pattern sitting in the middle of a long line was therefore invisible,
        // and whether an entry worked depended on the line's length rather than
        // its content.
        let line = "            some_prefix_padding_here = \"MARKER_IN_THE_MIDDLE\", // trailing padding text";
        assert!(redact_line(line).contains("REDACTED"), "line must redact");
        assert!(!redact_line(line).contains("MARKER_IN_THE_MIDDLE"));
        assert!(is_allowlisted(
            line,
            "src/whatever.rs",
            &["MARKER_IN_THE_MIDDLE".to_string()]
        ));
    }

    // ── redact_line ──────────────────────────────────────────────────────────

    #[test]
    fn redact_short_line_hides_all_of_it() {
        // Any excerpt of a line this short could be most of the secret.
        let twenty = "pw=abcdefghijklmnopq";
        assert_eq!(twenty.chars().count(), 20);
        for line in ["short", "  key=hunter2  ", twenty] {
            assert_eq!(redact_line(line), "...REDACTED...", "{line}");
        }
        assert!(redact_line("pw=abcdefghijklmnopqr").starts_with("pw=ab..."));
    }

    #[test]
    fn redact_long_line_is_redacted() {
        let line = "api_key = sk_live_<YOUR-STRIPE-KEY>_very_long_secret";
        let result = redact_line(line);
        assert!(result.contains("REDACTED"));
        assert!(result.len() < line.len());
    }

    #[test]
    fn redact_multibyte_line_does_not_panic() {
        // A long line whose byte offsets for prefix/suffix land mid-codepoint.
        // Byte slicing panicked here; char slicing must not.
        let line = "配置_secret_key = 'très_long_valeur_secrète_€_日本語_🔑'";
        let result = redact_line(line);
        assert!(result.contains("REDACTED"));
        // Output must be valid UTF-8 (guaranteed by String) and shorter char-wise.
        assert!(result.chars().count() < line.chars().count());
    }

    #[test]
    fn redact_multibyte_boundary_prefix_and_suffix() {
        // Suffix cut point falls exactly on a multibyte char; must stay whole.
        let line = "0123456789ABCDEFGHIJ_last_chars_are_€€€€€€";
        let result = redact_line(line);
        assert!(result.starts_with("0123456789"));
        assert!(result.ends_with("€€€€€€"));
    }
}
