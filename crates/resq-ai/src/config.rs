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

//! Config cascade: env vars -> `<project>/.resq/ai.toml` -> `~/.resq/ai.toml`
//!
//! Most-specific wins: project-local config overrides home config.

use crate::provider::Provider;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::PathBuf;
use std::{env, fmt, fs};

/// AI configuration.
pub struct AiConfig {
    /// Selected provider.
    pub provider: Provider,
    /// Model identifier.
    pub model: String,
    /// API key (private — use `api_key()` accessor).
    api_key: String,
    /// The provider `api_key` belongs to. `provider` is public and can be
    /// changed after loading, which must not send the key somewhere else.
    key_provider: Provider,
    /// Base URL override.
    pub base_url: Option<String>,
    /// Max tokens in response.
    pub max_tokens: u32,
    /// HTTP request timeout in seconds.
    pub timeout_secs: u64,
}

impl AiConfig {
    /// Access the API key.
    #[must_use]
    pub fn api_key(&self) -> &str {
        &self.api_key
    }

    /// Fails if the API key belongs to a provider other than the selected one.
    pub(crate) fn ensure_key_matches(&self) -> Result<()> {
        if self.provider == self.key_provider {
            return Ok(());
        }
        bail!(
            "The API key is for {:?}, not {:?}. Load the config with `load_config_for`.",
            self.key_provider,
            self.provider
        );
    }
}

impl fmt::Debug for AiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiConfig")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_key", &"[REDACTED]")
            .field("key_provider", &self.key_provider)
            .field("base_url", &self.base_url)
            .field("max_tokens", &self.max_tokens)
            .field("timeout_secs", &self.timeout_secs)
            .finish()
    }
}

/// TOML file schema.
#[derive(Deserialize, Default)]
struct FileConfig {
    provider: Option<Provider>,
    model: Option<String>,
    base_url: Option<String>,
    max_tokens: Option<u32>,
    timeout_secs: Option<u64>,
}

/// Load config with cascade: env vars -> ~/.resq/ai.toml -> .resq/ai.toml.
///
/// # Errors
///
/// Returns an error if no API key is found for the selected provider.
pub fn load_config() -> Result<AiConfig> {
    load_config_for(None)
}

/// Load config as [`load_config`] does, for `provider` if one is given.
///
/// The selected provider uses its own API key. A model configured for another
/// provider is ignored.
///
/// # Errors
///
/// Returns an error if no API key is found for the selected provider, or if the
/// base URL was set for another provider, which must not get this one's key.
pub fn load_config_for(provider: Option<Provider>) -> Result<AiConfig> {
    resolve_config(
        provider,
        load_toml_config(project_config_path()),
        load_toml_config(home_config_path()),
        |name| env::var(name).ok(),
    )
}

fn resolve_config(
    requested: Option<Provider>,
    project_cfg: FileConfig,
    home_cfg: FileConfig,
    env_var: impl Fn(&str) -> Option<String>,
) -> Result<AiConfig> {
    let env_provider = match env_var("RESQ_AI_PROVIDER") {
        Some(s) => Some(match s.to_lowercase().as_str() {
            "anthropic" => Provider::Anthropic,
            "openai" => Provider::OpenAi,
            "gemini" => Provider::Gemini,
            other => bail!("Unknown RESQ_AI_PROVIDER={other:?}. Use: anthropic, openai, gemini"),
        }),
        None => None,
    };
    let configured = env_provider.or(project_cfg.provider).or(home_cfg.provider);
    let provider = requested.or(configured).unwrap_or(Provider::Anthropic);

    // The first model that is set, and the provider it is for: the one set in the
    // same place, or else the configured one.
    let configured_model = [
        (env_var("RESQ_AI_MODEL"), env_provider),
        (project_cfg.model, project_cfg.provider),
        (home_cfg.model, home_cfg.provider),
    ]
    .into_iter()
    .find_map(|(model, set_for)| Some((model?, set_for.or(configured))));

    let api_key = env_var(provider.api_key_env_var()).with_context(|| {
        format!(
            "No API key found. Set {} environment variable.",
            provider.api_key_env_var()
        )
    })?;

    if api_key.is_empty() {
        bail!(
            "{} is set but empty. Provide a valid API key.",
            provider.api_key_env_var()
        );
    }

    // SECURITY: base_url decides where the credentialed request (and thus the API
    // key) is sent, so it must come only from trusted sources — the environment or
    // the user's home config. The project-local .resq/ai.toml is discovered by
    // walking CWD ancestors, so it is attacker-controlled whenever a user runs an
    // AI command inside a cloned untrusted repo; honoring its base_url would let
    // that repo redirect ANTHROPIC_API_KEY to any HTTPS host. It is therefore not
    // even passed to resolve_trusted_base_url; we only note that one was present
    // so we can warn the user it was ignored.
    let project_base_url_ignored = project_cfg.base_url.is_some();
    let env_base_url = env_var("RESQ_AI_BASE_URL");
    // Whose address it is comes from the same trusted sources, nearest first. The
    // project file may select a provider, but not relabel the user's address.
    let base_url_provider = if env_base_url.is_some() {
        env_provider.or(home_cfg.provider)
    } else {
        home_cfg.provider.or(env_provider)
    }
    .unwrap_or(Provider::Anthropic);
    let base_url = resolve_trusted_base_url(env_base_url, home_cfg.base_url);
    if project_base_url_ignored {
        eprintln!(
            "Warning: ignoring `base_url` from project-local .resq/ai.toml for security. \
             Set it via RESQ_AI_BASE_URL or ~/.resq/ai.toml (trusted sources only)."
        );
    }

    if base_url.is_some() && base_url_provider != provider {
        bail!(
            "The base URL is set for {base_url_provider:?}, so the {provider:?} API key was not \
             sent there. Set RESQ_AI_PROVIDER and RESQ_AI_BASE_URL together, or `provider` and \
             `base_url` together in ~/.resq/ai.toml."
        );
    }

    let model = match configured_model {
        Some((model, Some(other))) if other != provider => {
            eprintln!(
                "Note: ignoring the model {model:?}, which is set for {other:?}. \
                 {provider:?} uses its default."
            );
            provider.default_model().to_string()
        }
        Some((model, _)) => model,
        None => provider.default_model().to_string(),
    };

    if let Some(ref url_str) = base_url {
        let parsed = reqwest::Url::parse(url_str)
            .with_context(|| format!("base_url is not a valid URL: {url_str:?}"))?;
        if parsed.scheme() != "https" {
            bail!(
                "base_url must use HTTPS to protect the API key (got scheme {:?})",
                parsed.scheme()
            );
        }
    }

    let max_tokens = project_cfg
        .max_tokens
        .or(home_cfg.max_tokens)
        .unwrap_or(1024);

    let timeout_secs = project_cfg
        .timeout_secs
        .or(home_cfg.timeout_secs)
        .unwrap_or(30);

    Ok(AiConfig {
        provider,
        model,
        api_key,
        key_provider: provider,
        base_url,
        max_tokens,
        timeout_secs,
    })
}

/// Resolve the effective `base_url` from trusted sources only, in precedence
/// order env > home. The project-local value is intentionally not a parameter:
/// it is attacker-controlled (discovered by walking CWD) and must never be able
/// to route the API key, so it cannot participate in this resolution at all.
/// Pure and side-effect free for testability.
fn resolve_trusted_base_url(env_val: Option<String>, home_val: Option<String>) -> Option<String> {
    env_val.or(home_val)
}

fn home_config_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".resq").join("ai.toml"))
}

fn project_config_path() -> Option<PathBuf> {
    let cwd = env::current_dir().ok()?;
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join(".resq").join("ai.toml");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn load_toml_config(path: Option<PathBuf>) -> FileConfig {
    let Some(p) = path else {
        return FileConfig::default();
    };
    let content = match fs::read_to_string(&p) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return FileConfig::default(),
        Err(e) => {
            eprintln!("Warning: could not read {}: {e}", p.display());
            return FileConfig::default();
        }
    };
    match toml::from_str(&content) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("Warning: invalid TOML in {}: {e}", p.display());
            FileConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serialize env-mutating tests to prevent races under parallel test harness.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn debug_redacts_api_key() {
        let cfg = AiConfig {
            provider: Provider::Anthropic,
            model: "test".to_string(),
            api_key: "test-placeholder-value".to_string(),
            key_provider: Provider::Anthropic,
            base_url: None,
            max_tokens: 1024,
            timeout_secs: 30,
        };
        let debug_str = format!("{cfg:?}");
        assert!(debug_str.contains("[REDACTED]"));
        assert!(!debug_str.contains("test-placeholder"));
    }

    #[test]
    fn load_config_fails_without_api_key() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Save and clear all possible keys
        let saved: Vec<(&str, Option<String>)> = [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "RESQ_AI_PROVIDER",
            "RESQ_AI_MODEL",
            "RESQ_AI_BASE_URL",
        ]
        .iter()
        .map(|k| (*k, env::var(k).ok()))
        .collect();

        for (k, _) in &saved {
            env::remove_var(k);
        }

        let result = load_config();
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("ANTHROPIC_API_KEY"));

        // Restore
        for (k, v) in saved {
            match v {
                Some(val) => env::set_var(k, val),
                None => env::remove_var(k),
            }
        }
    }

    #[test]
    fn load_config_with_env_vars() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Save originals
        let saved: Vec<(&str, Option<String>)> =
            ["RESQ_AI_PROVIDER", "OPENAI_API_KEY", "RESQ_AI_MODEL"]
                .iter()
                .map(|k| (*k, env::var(k).ok()))
                .collect();

        env::set_var("RESQ_AI_PROVIDER", "openai");
        env::set_var("OPENAI_API_KEY", "test-placeholder-value");
        env::set_var("RESQ_AI_MODEL", "gpt-4o-mini");

        let cfg = load_config().unwrap();
        assert_eq!(cfg.provider, Provider::OpenAi);
        assert_eq!(cfg.model, "gpt-4o-mini");
        assert_eq!(cfg.api_key(), "test-placeholder-value");
        assert_eq!(cfg.max_tokens, 1024);

        // Restore
        for (k, v) in saved {
            match v {
                Some(val) => env::set_var(k, val),
                None => env::remove_var(k),
            }
        }
    }

    /// A key for every provider, plus `extra`.
    fn env_with(extra: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        const KEYS: [(&str, &str); 3] = [
            ("ANTHROPIC_API_KEY", "placeholder-anthropic"),
            ("OPENAI_API_KEY", "placeholder-openai"),
            ("GEMINI_API_KEY", "placeholder-gemini"),
        ];
        move |name| {
            KEYS.iter()
                .chain(extra)
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn a_requested_provider_uses_its_own_key_and_model() {
        let home = || FileConfig {
            provider: Some(Provider::Anthropic),
            model: Some("home-model".to_string()),
            ..FileConfig::default()
        };
        let env = env_with(&[("RESQ_AI_MODEL", "env-model")]);
        for (requested, key) in [
            (Provider::OpenAi, "placeholder-openai"),
            (Provider::Gemini, "placeholder-gemini"),
        ] {
            let cfg = resolve_config(Some(requested), FileConfig::default(), home(), &env).unwrap();
            assert_eq!(cfg.provider, requested);
            assert_eq!(cfg.api_key(), key);
            assert_eq!(cfg.model, requested.default_model());
            assert_eq!(cfg.base_url, None);
            cfg.ensure_key_matches().unwrap();
        }
    }

    #[test]
    fn a_model_set_without_a_provider_is_kept() {
        let cfg = resolve_config(
            Some(Provider::OpenAi),
            FileConfig::default(),
            FileConfig::default(),
            env_with(&[("RESQ_AI_MODEL", "env-model")]),
        )
        .unwrap();
        assert_eq!(cfg.model, "env-model");
    }

    #[test]
    fn a_model_belongs_to_the_provider_next_to_it() {
        use Provider::{Anthropic, OpenAi};
        let (a, o) = (Some(Anthropic), Some(OpenAi));
        // `--provider`, the provider in the environment, then the provider and
        // model in the project file and in the home file.
        let cases = [
            ((o, a), (None, None), (o, Some("home")), Some("home")),
            ((o, o), (None, None), (a, Some("home")), None),
            ((None, o), (None, None), (a, Some("home")), None),
            ((None, o), (None, None), (None, Some("home")), Some("home")),
            ((None, None), (o, None), (a, Some("home")), None),
            ((o, None), (o, Some("project")), (a, None), Some("project")),
            ((o, None), (a, Some("project")), (o, None), None),
        ];
        for case in cases {
            let ((requested, in_env), project, home, expected) = case;
            let keys = env_with(&[]);
            let file = |(provider, model): (Option<Provider>, Option<&str>)| FileConfig {
                provider,
                model: model.map(String::from),
                ..FileConfig::default()
            };
            let cfg = resolve_config(requested, file(project), file(home), |name| match name {
                "RESQ_AI_PROVIDER" => in_env.map(|p| format!("{p:?}")),
                _ => keys(name),
            })
            .unwrap();
            let expected = expected.unwrap_or_else(|| cfg.provider.default_model());
            assert_eq!(cfg.model, expected, "{case:?}");
        }
    }

    #[test]
    fn a_base_url_only_gets_the_key_of_the_provider_it_was_set_for() {
        use Provider::{Anthropic, OpenAi};
        const ENV_URL: &str = "https://env.example.com";
        const HOME_URL: &str = "https://home.example.com";
        let (a, o) = (Some(Anthropic), Some(OpenAi));
        let (env, home) = (Some(ENV_URL), Some(HOME_URL));
        let refused = None;
        // `--provider`, then the provider in the environment, the project file and
        // the home file, then the address in the environment and the home file.
        let cases = [
            (
                (None, None, None, None),
                (env, None),
                Some((Anthropic, ENV_URL)),
            ),
            (
                (None, None, None, a),
                (None, home),
                Some((Anthropic, HOME_URL)),
            ),
            ((o, None, None, None), (env, None), refused),
            ((o, None, None, a), (None, home), refused),
            ((o, o, None, None), (env, None), Some((OpenAi, ENV_URL))),
            ((None, o, None, a), (None, home), refused),
            (
                (None, o, None, None),
                (None, home),
                Some((OpenAi, HOME_URL)),
            ),
            ((None, o, None, a), (env, home), Some((OpenAi, ENV_URL))),
            // A project file can choose the provider, but not whose address it is.
            ((None, None, o, None), (env, None), refused),
            ((None, None, o, a), (None, home), refused),
            ((None, None, o, o), (None, home), Some((OpenAi, HOME_URL))),
            ((a, None, o, None), (env, None), Some((Anthropic, ENV_URL))),
        ];
        for case in cases {
            let ((requested, in_env, in_project, in_home), (env_url, home_url), expected) = case;
            let keys = env_with(&[]);
            let result = resolve_config(
                requested,
                FileConfig {
                    provider: in_project,
                    ..FileConfig::default()
                },
                FileConfig {
                    provider: in_home,
                    base_url: home_url.map(String::from),
                    ..FileConfig::default()
                },
                |name| match name {
                    "RESQ_AI_PROVIDER" => in_env.map(|p| format!("{p:?}")),
                    "RESQ_AI_BASE_URL" => env_url.map(String::from),
                    _ => keys(name),
                },
            );
            match (result, expected) {
                (Ok(cfg), Some((provider, url))) => {
                    assert_eq!(cfg.provider, provider, "{case:?}");
                    assert_eq!(cfg.base_url.as_deref(), Some(url), "{case:?}");
                    cfg.ensure_key_matches().unwrap();
                }
                (Err(err), None) => {
                    assert!(err.to_string().contains("RESQ_AI_BASE_URL"), "{err}");
                }
                (result, _) => panic!("{case:?} gave {result:?}"),
            }
        }
    }

    #[test]
    fn requesting_the_configured_provider_keeps_its_settings() {
        for requested in [None, Some(Provider::OpenAi)] {
            let cfg = resolve_config(
                requested,
                FileConfig {
                    provider: Some(Provider::OpenAi),
                    model: Some("project-model".to_string()),
                    ..FileConfig::default()
                },
                FileConfig {
                    provider: Some(Provider::OpenAi),
                    base_url: Some("https://home.example.com".to_string()),
                    ..FileConfig::default()
                },
                env_with(&[]),
            )
            .unwrap();
            assert_eq!(cfg.api_key(), "placeholder-openai");
            assert_eq!(cfg.model, "project-model");
            assert_eq!(cfg.base_url.as_deref(), Some("https://home.example.com"));
        }
    }

    #[test]
    fn a_requested_provider_without_a_key_is_an_error() {
        let only_anthropic =
            |name: &str| (name == "ANTHROPIC_API_KEY").then(|| "placeholder-anthropic".to_string());
        let err = resolve_config(
            Some(Provider::OpenAi),
            FileConfig::default(),
            FileConfig::default(),
            only_anthropic,
        )
        .unwrap_err();
        assert!(err.to_string().contains("OPENAI_API_KEY"), "{err}");
    }

    #[tokio::test]
    async fn a_key_is_not_sent_to_a_provider_changed_after_loading() {
        let mut cfg = resolve_config(
            None,
            FileConfig::default(),
            FileConfig::default(),
            env_with(&[("RESQ_AI_BASE_URL", "https://127.0.0.1:9")]),
        )
        .unwrap();
        cfg.provider = Provider::OpenAi;
        let err = crate::complete(&cfg, "system", "user").await.unwrap_err();
        assert!(err.to_string().contains("API key is for"), "{err:#}");
    }

    #[test]
    fn resolver_uses_only_env_and_home() {
        // The core exfiltration fix: the resolver takes no project-local input, so
        // an attacker-controlled project base_url cannot possibly route the key.
        // With no trusted source set, the endpoint stays the provider default.
        assert_eq!(resolve_trusted_base_url(None, None), None);
    }

    #[test]
    fn env_base_url_wins_over_home() {
        let resolved = resolve_trusted_base_url(
            Some("https://env.example.com".to_string()),
            Some("https://home.example.com".to_string()),
        );
        assert_eq!(resolved.as_deref(), Some("https://env.example.com"));
    }

    #[test]
    fn home_base_url_used_when_env_absent() {
        let resolved = resolve_trusted_base_url(None, Some("https://home.example.com".to_string()));
        assert_eq!(resolved.as_deref(), Some("https://home.example.com"));
    }

    #[test]
    fn provider_defaults() {
        assert_eq!(
            Provider::Anthropic.default_model(),
            "claude-sonnet-4-20250514"
        );
        assert_eq!(Provider::OpenAi.default_model(), "gpt-4o");
        assert_eq!(Provider::Gemini.default_model(), "gemini-2.0-flash");
    }
}
