//! The models this bridge offers the app, and the backend each one rides on.
//!
//! One file the user owns —
//! `~/.config/gentle-shell-gpui/claude-direct-models.toml`, or wherever
//! `GSG_CLAUDE_MODELS` points — lists providers and their models; adding a
//! model is one entry there, with no rebuild. Without the file the built-in
//! list applies: Claude through the user's own subscription, and NaN models
//! through the local `nanq` proxy.
//!
//! Every provider is still Claude Code: a model that is not Claude's is Claude
//! Code pointed at an Anthropic-compatible endpoint (`ANTHROPIC_BASE_URL`), so
//! its tools, hooks, prompt and `CLAUDE.md` stay Claude Code's.

use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};

/// Where the config file lives: `GSG_CLAUDE_MODELS`, else the app's config
/// folder (`XDG_CONFIG_HOME`, else `~/.config`).
pub fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GSG_CLAUDE_MODELS").filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(std::env::var_os("HOME").filter(|home| !home.is_empty())?).join(".config")
        }
    };
    Some(base.join("gentle-shell-gpui/claude-direct-models.toml"))
}

/// How the key of a non-Claude backend reaches Claude Code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    /// A value written in the config file.
    Value(String),
    /// The content of a file, trimmed (a key file).
    File(PathBuf),
    /// An environment variable.
    Env(String),
}

impl Auth {
    /// The token itself, when the config asks for one.
    fn token(&self) -> Option<String> {
        match self {
            Auth::Value(value) => Some(value.clone()),
            Auth::File(path) => std::fs::read_to_string(path)
                .ok()
                .map(|text| text.lines().next().unwrap_or_default().trim().to_string())
                .filter(|key| !key.is_empty()),
            Auth::Env(name) => std::env::var(name).ok().filter(|key| !key.is_empty()),
        }
    }
}

/// One model: what the picker shows and what `claude` is launched with.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The model id, as `claude --model` wants it.
    pub id: String,
    /// The group the picker draws it under.
    pub provider: String,
    /// The provider's id, the prefix of `provider/id`.
    pub provider_id: String,
    pub name: String,
    pub context: u64,
    pub max_tokens: u64,
    pub reasoning: bool,
    /// Where Claude Code sends its requests, when it is not Anthropic itself.
    pub base_url: Option<String>,
    pub auth: Option<Auth>,
    /// The model Claude Code's own subagents and background tasks use.
    pub subagent_model: Option<String>,
}

impl Entry {
    /// The environment a launch needs to reach this model's backend.
    pub fn env(&self) -> Vec<(String, String)> {
        let Some(base_url) = &self.base_url else {
            return Vec::new();
        };
        let mut env = vec![("ANTHROPIC_BASE_URL".to_string(), base_url.clone())];
        if let Some(token) = self.auth.as_ref().and_then(Auth::token) {
            env.push(("ANTHROPIC_AUTH_TOKEN".to_string(), token));
            // A subscription login would win over the token otherwise.
            env.push(("ANTHROPIC_API_KEY".to_string(), String::new()));
        }
        // Claude Code asks for its internal tiers by name; on another backend
        // they are all this same model, so subagents and quick tasks land here.
        let subagent = self
            .subagent_model
            .clone()
            .unwrap_or_else(|| self.id.clone());
        for name in [
            // The session model and the quick one: a Claude id here would ask
            // the other backend for a model it does not have.
            "ANTHROPIC_MODEL",
            "ANTHROPIC_SMALL_FAST_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
            "CLAUDE_CODE_SUBAGENT_MODEL",
        ] {
            env.push((name.to_string(), subagent.clone()));
        }
        env
    }

    /// Pi's model object for this entry.
    pub fn object(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "api": "anthropic-messages",
            "provider": self.provider,
            "baseUrl": self.base_url.clone().unwrap_or_else(|| "https://api.anthropic.com".to_string()),
            "reasoning": self.reasoning,
            "input": ["text", "image"],
            "contextWindow": self.context,
            "maxTokens": self.max_tokens,
            "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0}
        })
    }
}

/// Every model the app may offer, in the order the picker draws them.
#[derive(Debug, Clone)]
pub struct Catalog {
    pub default: String,
    pub entries: Vec<Entry>,
}

impl Catalog {
    /// The entry `model` means, when it is `id` or `provider/id`.
    pub fn find(&self, model: &str) -> Option<&Entry> {
        let (provider, id) = match model.split_once('/') {
            Some((provider, id)) => (Some(provider), id),
            None => (None, model),
        };
        match provider {
            Some(provider) => self
                .entries
                .iter()
                .find(|entry| entry.provider_id.eq_ignore_ascii_case(provider) && entry.id == id),
            None => self.entries.iter().find(|entry| entry.id == id),
        }
    }

    /// The entry a model's display name means, as Claude Code's `/model`
    /// says it (`Opus 5.5`, `Opus 5.5 (1M context)`): compared without
    /// `Claude`, `context`, spaces or punctuation, so `Claude Opus 5.5 (1M)`
    /// matches.
    pub fn by_name(&self, name: &str) -> Option<&Entry> {
        fn key(name: &str) -> String {
            name.to_lowercase()
                .replace("claude", "")
                .replace("context", "")
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '.')
                .collect()
        }
        let wanted = key(name);
        (!wanted.is_empty())
            .then(|| self.entries.iter().find(|entry| key(&entry.name) == wanted))
            .flatten()
    }

    /// The entry a model id from a transcript means: Claude Code writes the
    /// id without its `[1m]` suffix, so a bare id falls back to its base.
    pub fn find_id(&self, model: &str) -> Option<&Entry> {
        self.find(model)
            .or_else(|| self.find(model.strip_suffix("[1m]").unwrap_or(model)))
    }

    /// A model name as the app may send it (`id` or `provider/id`), turned
    /// into the id `claude` takes. Anything unknown is passed through without
    /// its provider prefix: a model this file does not list is still Claude
    /// Code's to accept or reject.
    pub fn resolve(&self, model: &str) -> String {
        match self.find(model) {
            Some(entry) => entry.id.clone(),
            None => match model.split_once('/') {
                Some((_, id)) if !id.is_empty() => id.to_string(),
                _ => model.to_string(),
            },
        }
    }

    /// The entry for an id, or a plain Anthropic one for a model this file
    /// does not list.
    pub fn entry(&self, model: &str) -> Entry {
        match self.find(model) {
            Some(entry) => entry.clone(),
            None => Entry {
                id: model.to_string(),
                provider: "Anthropic".to_string(),
                provider_id: "anthropic".to_string(),
                name: model.to_string(),
                context: 200_000,
                max_tokens: 32_000,
                reasoning: true,
                base_url: None,
                auth: None,
                subagent_model: None,
            },
        }
    }

    /// Every model as Pi's model object.
    pub fn objects(&self) -> Vec<Value> {
        self.entries.iter().map(Entry::object).collect()
    }
}

/// The config file as written.
#[derive(Debug, Default, Deserialize)]
struct Document {
    /// The model a tab starts with.
    default: Option<String>,
    #[serde(default)]
    provider: Vec<ProviderDoc>,
}

#[derive(Debug, Deserialize)]
struct ProviderDoc {
    /// The id `provider/id` is spelled with; the lowercased name by default.
    id: Option<String>,
    /// What the picker's group header says.
    name: String,
    base_url: Option<String>,
    /// A key written in the file (a local proxy needs none).
    api_key: Option<String>,
    api_key_env: Option<String>,
    api_key_file: Option<String>,
    /// The model Claude Code's subagents use, for every model of this
    /// provider; a model's own `subagent_model` wins.
    subagent_model: Option<String>,
    #[serde(default)]
    model: Vec<ModelDoc>,
}

#[derive(Debug, Deserialize)]
struct ModelDoc {
    id: String,
    name: Option<String>,
    context: Option<u64>,
    max_tokens: Option<u64>,
    reasoning: Option<bool>,
    subagent_model: Option<String>,
}

impl ProviderDoc {
    fn entries(&self) -> Vec<Entry> {
        let provider_id = self.id.clone().unwrap_or_else(|| {
            self.name
                .to_lowercase()
                .chars()
                .map(|c| if c.is_whitespace() { '-' } else { c })
                .collect()
        });
        let auth = match (&self.api_key, &self.api_key_env, &self.api_key_file) {
            (Some(value), _, _) => Some(Auth::Value(value.clone())),
            (_, Some(name), _) => Some(Auth::Env(name.clone())),
            (_, _, Some(path)) => Some(Auth::File(expand(path))),
            _ => None,
        };
        self.model
            .iter()
            .map(|model| Entry {
                id: model.id.clone(),
                provider: self.name.clone(),
                provider_id: provider_id.clone(),
                name: model.name.clone().unwrap_or_else(|| model.id.clone()),
                context: model.context.unwrap_or(200_000),
                max_tokens: model.max_tokens.unwrap_or(32_000),
                reasoning: model.reasoning.unwrap_or(true),
                base_url: self.base_url.clone(),
                auth: auth.clone(),
                subagent_model: model
                    .subagent_model
                    .clone()
                    .or_else(|| self.subagent_model.clone()),
            })
            .collect()
    }
}

/// A leading `~` in a path from the config file.
fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(rest),
            None => PathBuf::from(path),
        },
        None => PathBuf::from(path),
    }
}

impl Catalog {
    /// The file's catalog, else the built-in one.
    fn load() -> Self {
        let Some(path) = config_path() else {
            return builtin();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return builtin();
        };
        match parse(&text) {
            Ok(catalog) => catalog,
            Err(error) => {
                // A broken file must not cost the tab: the built-in list runs.
                eprintln!(
                    "gsg-claude-direct: {}: {error}; using the built-in models",
                    path.display()
                );
                builtin()
            }
        }
    }
}

/// The catalog from a config file's text.
pub fn parse(text: &str) -> Result<Catalog> {
    let document: Document = toml::from_str(text).context("unreadable config")?;
    let entries: Vec<Entry> = document
        .provider
        .iter()
        .flat_map(ProviderDoc::entries)
        .collect();
    if entries.is_empty() {
        anyhow::bail!("no models listed");
    }
    let default = document
        .default
        .filter(|default| entries.iter().any(|entry| &entry.id == default))
        .unwrap_or_else(|| entries[0].id.clone());
    Ok(Catalog { default, entries })
}

/// The models this bridge offers, read once from the config file.
pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(Catalog::load)
}

/// The model a tab starts with.
pub fn default_model() -> String {
    catalog().default.clone()
}

/// The built-in list: Claude through the subscription, NaN through `nanq`.
fn builtin() -> Catalog {
    let text = BUILTIN;
    parse(text).unwrap_or_else(|error| {
        // Only a bug here reaches this; the tab still needs a model.
        eprintln!("gsg-claude-direct: built-in models unreadable: {error}");
        Catalog {
            default: "claude-sonnet-5-5".to_string(),
            entries: vec![Entry {
                id: "claude-sonnet-5-5".to_string(),
                provider: "Anthropic".to_string(),
                provider_id: "anthropic".to_string(),
                name: "Claude Sonnet 5.5".to_string(),
                context: 200_000,
                max_tokens: 32_000,
                reasoning: true,
                base_url: None,
                auth: None,
                subagent_model: None,
            }],
        }
    })
}

/// The list without a config file, in the same shape the file uses.
/// zanagsu: Claude Code lists every 5.x model with a native 1M window
/// (`context:{window:1e6,native_1m:!0}` in 2.1.336); 200k made the desktop
/// meter read ~5x what the terminal shows.
const BUILTIN: &str = r#"
default = "claude-sonnet-5-5"

[[provider]]
id = "anthropic"
name = "Anthropic"

[[provider.model]]
id = "claude-opus-5-5"
name = "Claude Opus 5.5"
context = 1000000

[[provider.model]]
id = "claude-fable-5-2"
name = "Claude Fable 5.2"
context = 1000000

[[provider.model]]
id = "claude-sonnet-5-5"
name = "Claude Sonnet 5.5"
context = 1000000

[[provider.model]]
id = "claude-haiku-5-5"
name = "Claude Haiku 5.5"
context = 1000000

[[provider.model]]
id = "claude-opus-5-5[1m]"
name = "Claude Opus 5.5 (1M)"
context = 1000000

[[provider.model]]
id = "claude-fable-5-2[1m]"
name = "Claude Fable 5.2 (1M)"
context = 1000000

[[provider.model]]
id = "claude-sonnet-5-5[1m]"
name = "Claude Sonnet 5.5 (1M)"
context = 1000000

[[provider]]
id = "nan"
name = "NaN"
base_url = "http://127.0.0.1:7471"
api_key = "nanq"

[[provider.model]]
id = "deepseek-v4-flash"
name = "DeepSeek V4 Flash"
context = 1000000

[[provider.model]]
id = "glm5.3"
name = "GLM 5.3"
context = 1000000

[[provider.model]]
id = "glm5.3-flash"
name = "GLM 5.3 Flash"
context = 1000000

[[provider.model]]
id = "kimi-k3.1-pro"
name = "Kimi K3.1 Pro"
context = 1000000

[[provider.model]]
id = "qwen3.8-max"
name = "Qwen 3.8 Max"
context = 1000000

[[provider.model]]
id = "qwen3.8-flash"
name = "Qwen 3.8 Flash"
context = 1048576

[[provider.model]]
id = "mimo-v2.6-flash"
name = "MiMo V2.6 Flash"
context = 1000000

[[provider.model]]
id = "gemma4"
name = "Gemma 4"
context = 262000

[[provider.model]]
id = "qwen3.6"
name = "Qwen 3.6"
context = 262000

[[provider.model]]
id = "deepseek-v4-pro"
name = "DeepSeek V4 Pro"
context = 1000000

[[provider.model]]
id = "hy4"
name = "Hy4"
context = 1000000
"#;

/// zanagsu: what Claude Code's composer says as «N% until auto-compact»:
/// the percent left before the auto-compact threshold, `None` while it
/// says nothing (more than 20k tokens to go). Claude Code 2.1.335
/// (`cvt`/`Q0`/`Fue`): the effective window is the model's minus its
/// output reserve (`min(maxOutputTokens, 20k)`, 20k for the Claude models),
/// the threshold that minus 13k, and the warning starts 20k before it.
pub fn auto_compact_left(tokens: u64, window: u64) -> Option<u64> {
    const OUTPUT_RESERVE: u64 = 20_000;
    const SUMMARY_BUFFER: u64 = 13_000;
    const WARNING: u64 = 20_000;
    let threshold = window.checked_sub(OUTPUT_RESERVE + SUMMARY_BUFFER)?;
    if tokens == 0 || threshold == 0 || tokens + WARNING < threshold {
        return None;
    }
    let left = threshold.saturating_sub(tokens) as f64 * 100.0 / threshold as f64;
    Some(left.round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_compact_left_counts_down_near_the_threshold() {
        // 200k window: threshold 167k, the warning from 147k.
        assert_eq!(auto_compact_left(100_000, 200_000), None);
        assert_eq!(auto_compact_left(147_000, 200_000), Some(12));
        assert_eq!(auto_compact_left(170_000, 200_000), Some(0));
        assert_eq!(auto_compact_left(0, 200_000), None);
    }

    #[test]
    fn a_file_lists_providers_and_their_models() {
        let catalog = parse(
            r#"
default = "m-b"

[[provider]]
id = "acme"
name = "Acme"
base_url = "http://127.0.0.1:9"
api_key_env = "ACME_KEY"

[[provider.model]]
id = "m-a"
name = "Model A"
context = 1000
reasoning = false

[[provider.model]]
id = "m-b"
subagent_model = "m-a"
"#,
        )
        .expect("parses");
        assert_eq!(catalog.default, "m-b");
        assert_eq!(catalog.entries.len(), 2);
        let b = catalog.find("acme/m-b").expect("found by provider");
        assert_eq!(b.provider, "Acme");
        assert_eq!(b.name, "m-b");
        assert_eq!(b.context, 200_000);
        assert!(b.reasoning);
        assert_eq!(b.subagent_model.as_deref(), Some("m-a"));
        assert_eq!(catalog.find("m-a").map(|entry| entry.context), Some(1000));
        assert!(!catalog.find("m-a").expect("found").reasoning);
        // An unknown model still launches, under Claude Code's own decision.
        assert_eq!(catalog.resolve("anthropic/whatever"), "whatever");
        assert_eq!(catalog.resolve("whatever"), "whatever");
        assert_eq!(catalog.resolve("acme/m-b"), "m-b");
    }

    #[test]
    fn a_non_claude_backend_sends_claude_code_to_its_own_base_url() {
        let catalog = parse(
            r#"
[[provider]]
id = "nan"
name = "NaN"
base_url = "http://127.0.0.1:7471"
api_key = "local"

[[provider.model]]
id = "deepseek-v4-flash"
"#,
        )
        .expect("parses");
        let entry = catalog.entry("nan/deepseek-v4-flash");
        let env: Vec<(String, String)> = entry.env();
        assert!(env.contains(&("ANTHROPIC_BASE_URL".into(), "http://127.0.0.1:7471".into())));
        assert!(env.contains(&("ANTHROPIC_AUTH_TOKEN".into(), "local".into())));
        assert!(env.contains(&(
            "CLAUDE_CODE_SUBAGENT_MODEL".into(),
            "deepseek-v4-flash".into()
        )));
        // Anthropic's own models get no environment: the login is the auth.
        assert!(catalog.entry("claude-sonnet-5-5").env().is_empty());
    }

    #[test]
    fn the_built_in_list_has_claude_and_nan() {
        let catalog = builtin();
        assert!(catalog.find("claude-haiku-5-5").is_some());
        assert!(catalog.find("claude-fable-5-2").is_some());
        assert!(catalog.find("nan/deepseek-v4-flash").is_some());
        assert!(catalog.find("deepseek-v4-flash").is_some());
        assert_eq!(catalog.default, "claude-sonnet-5-5");
    }

    #[test]
    fn a_broken_file_is_an_error_and_never_a_crash() {
        assert!(parse("[[provider]]\nname = 1\n").is_err());
        assert!(parse("default = \"nothing\"\n").is_err());
    }
}
