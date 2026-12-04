//! The agent home's `settings.json` (Pi's own file): the default model a new
//! session starts on, read before its backend answers `get_state`.

use std::fmt;

use serde_json::Value;

/// The model `settings.json` names for new sessions (`defaultProvider`,
/// `defaultModel`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultModel {
    pub provider: Option<String>,
    pub model: String,
}

/// `provider/model`, or the model alone when no provider is named.
impl fmt::Display for DefaultModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.provider {
            Some(provider) => write!(f, "{provider}/{}", self.model),
            None => f.write_str(&self.model),
        }
    }
}

/// The default model in the agent home's parsed `settings.json`: `None` when
/// it names no `defaultModel` (a provider alone picks no model). An empty
/// string names nothing, for the model and the provider alike.
pub fn default_model(settings: &Value) -> Option<DefaultModel> {
    let text = |key: &str| {
        settings[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(DefaultModel {
        model: text("defaultModel")?,
        provider: text("defaultProvider"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_and_model() {
        let settings = json!({"defaultProvider":"anthropic","defaultModel":"claude-opus-4-5","defaultThinkingLevel":"high","theme":"dark"});
        let found = default_model(&settings).unwrap();
        assert_eq!(
            found,
            DefaultModel {
                provider: Some("anthropic".into()),
                model: "claude-opus-4-5".into(),
            }
        );
        assert_eq!(found.to_string(), "anthropic/claude-opus-4-5");
    }

    #[test]
    fn a_model_without_provider_is_kept() {
        for settings in [
            json!({"defaultModel":"gpt-5"}),
            json!({"defaultProvider":"","defaultModel":"gpt-5"}),
        ] {
            let found = default_model(&settings).unwrap();
            assert_eq!(
                found,
                DefaultModel {
                    provider: None,
                    model: "gpt-5".into(),
                }
            );
            assert_eq!(found.to_string(), "gpt-5");
        }
    }

    #[test]
    fn no_default_model_is_none() {
        assert_eq!(default_model(&json!({})), None);
        assert_eq!(default_model(&Value::Null), None);
        assert_eq!(default_model(&json!(["defaultModel"])), None);
        assert_eq!(default_model(&json!({"defaultProvider":"anthropic"})), None);
        assert_eq!(
            default_model(&json!({"defaultProvider":"anthropic","defaultModel":null})),
            None
        );
        assert_eq!(default_model(&json!({"defaultModel":42})), None);
    }

    #[test]
    fn an_empty_model_names_nothing() {
        assert_eq!(
            default_model(&json!({"defaultProvider":"anthropic","defaultModel":""})),
            None
        );
    }
}
