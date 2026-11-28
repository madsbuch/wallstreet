//! Settings: which service reads statements, an API key per service, and the
//! model. They are set on the app's Settings page and nowhere else (no environment
//! variables), and stored in the app's database (`db`), keys included. Keys never go
//! to the interface: it only learns whether one is set.

use serde::{Deserialize, Serialize};

/// The default model on OpenRouter (spec value `statements.model`).
pub const OPENROUTER_DEFAULT_MODEL: &str = "anthropic/claude-opus-5.5";

/// The service that reads statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    #[default]
    OpenRouter,
    Anthropic,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::OpenRouter => "OpenRouter",
            Provider::Anthropic => "Anthropic",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Provider::OpenRouter => OPENROUTER_DEFAULT_MODEL,
            Provider::Anthropic => crate::claude::DEFAULT_MODEL,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub provider: Provider,
    pub openrouter_api_key: Option<String>,
    pub anthropic_api_key: Option<String>,
    /// Model override per service; `None` uses the service's default.
    pub openrouter_model: Option<String>,
    pub anthropic_model: Option<String>,
    /// The model the analyst runs on, chosen from OpenRouter's list; no default.
    pub analyst_model: Option<String>,
    /// OpenRouter no longer offers the analyst's model (found by a models fetch or a
    /// failed answer); cleared when a model is chosen.
    pub analyst_model_missing: bool,
}

/// What the interface may know about the settings: never the keys.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderView {
    pub provider: Provider,
    pub model: String,
    pub default_model: String,
    pub model_override: Option<String>,
    pub openrouter_key_set: bool,
    pub anthropic_key_set: bool,
    /// The last four characters of each saved key, the only part ever shown.
    pub openrouter_key_tail: Option<String>,
    pub anthropic_key_tail: Option<String>,
    /// A key is set for the chosen service, so statements can be read.
    pub ready: bool,
}

/// What the analyst still needs before it can answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Missing {
    Key,
    Model,
}

/// The analyst's settings as the interface may see them.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalystView {
    pub model: Option<String>,
    pub key_tail: Option<String>,
    pub model_missing: bool,
    pub missing: Option<Missing>,
}

/// The last four characters of a key.
// Spec: STM-3
pub fn tail(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

impl Settings {
    fn key_slot(&mut self, p: Provider) -> &mut Option<String> {
        match p {
            Provider::OpenRouter => &mut self.openrouter_api_key,
            Provider::Anthropic => &mut self.anthropic_api_key,
        }
    }

    fn model_slot(&mut self, p: Provider) -> &mut Option<String> {
        match p {
            Provider::OpenRouter => &mut self.openrouter_model,
            Provider::Anthropic => &mut self.anthropic_model,
        }
    }

    pub fn set_key(&mut self, p: Provider, key: Option<String>) {
        *self.key_slot(p) = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    }

    pub fn set_model(&mut self, p: Provider, model: Option<String>) {
        *self.model_slot(p) = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    }

    /// The key saved for a service on the Settings page. Nothing else supplies one.
    // Spec: STM-9
    pub fn api_key(&self, p: Provider) -> Option<String> {
        let saved = match p {
            Provider::OpenRouter => &self.openrouter_api_key,
            Provider::Anthropic => &self.anthropic_api_key,
        };
        saved.clone().filter(|k| !k.trim().is_empty())
    }

    fn model_override(&self) -> Option<String> {
        match self.provider {
            Provider::OpenRouter => self.openrouter_model.clone(),
            Provider::Anthropic => self.anthropic_model.clone(),
        }
    }

    /// The model the chosen service reads statements with.
    pub fn model(&self) -> String {
        self.model_override().unwrap_or_else(|| self.provider.default_model().to_string())
    }

    // Spec: STM-3, STM-9
    pub fn view(&self) -> ReaderView {
        ReaderView {
            provider: self.provider,
            model: self.model(),
            default_model: self.provider.default_model().to_string(),
            model_override: self.model_override(),
            openrouter_key_set: self.api_key(Provider::OpenRouter).is_some(),
            anthropic_key_set: self.api_key(Provider::Anthropic).is_some(),
            openrouter_key_tail: self.api_key(Provider::OpenRouter).map(|k| tail(&k)),
            anthropic_key_tail: self.api_key(Provider::Anthropic).map(|k| tail(&k)),
            ready: self.api_key(self.provider).is_some(),
        }
    }

    /// Choose the analyst's model; a new choice clears the "no longer offered" flag.
    pub fn set_analyst_model(&mut self, model: Option<String>) {
        self.analyst_model = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
        self.analyst_model_missing = false;
    }

    // Spec: counsel.AGT-1, counsel.SET-5
    pub fn analyst_view(&self) -> AnalystView {
        let key = self.api_key(Provider::OpenRouter);
        AnalystView {
            model: self.analyst_model.clone(),
            key_tail: key.as_deref().map(tail),
            model_missing: self.analyst_model_missing && self.analyst_model.is_some(),
            missing: if key.is_none() {
                Some(Missing::Key)
            } else if self.analyst_model.is_none() {
                Some(Missing::Model)
            } else {
                None
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: STM-9
    #[test]
    fn openrouter_is_the_default_and_models_are_per_service() {
        let mut s = Settings::default();
        assert_eq!(s.provider, Provider::OpenRouter);
        assert_eq!(s.model(), OPENROUTER_DEFAULT_MODEL);
        s.set_model(Provider::OpenRouter, Some(" google/gemini-2.5-pro ".into()));
        assert_eq!(s.model(), "google/gemini-2.5-pro");
        s.provider = Provider::Anthropic;
        assert_eq!(s.model(), crate::claude::DEFAULT_MODEL);
        s.set_model(Provider::OpenRouter, Some(String::new()));
        s.provider = Provider::OpenRouter;
        assert_eq!(s.model(), OPENROUTER_DEFAULT_MODEL);
    }

    // Spec: STM-3
    #[test]
    fn the_view_never_carries_a_key() {
        let mut s = Settings::default();
        s.set_key(Provider::OpenRouter, Some("sk-or-secret".into()));
        let json = serde_json::to_string(&s.view()).unwrap();
        assert!(!json.contains("sk-or-secret"));
        assert!(s.view().openrouter_key_set);
        assert_eq!(s.view().openrouter_key_tail.as_deref(), Some("cret"));
        assert!(!serde_json::to_string(&s.analyst_view()).unwrap().contains("sk-or-secret"));
    }

    // Spec: counsel.AGT-1, counsel.SET-5
    #[test]
    fn the_analyst_says_what_is_missing() {
        let mut s = Settings::default();
        assert_eq!(s.analyst_view().missing, Some(Missing::Key));
        s.set_key(Provider::OpenRouter, Some("sk-or-1234".into()));
        assert_eq!(s.analyst_view().missing, Some(Missing::Model));
        s.set_analyst_model(Some("openai/gpt-5".into()));
        assert_eq!(s.analyst_view().missing, None);
        s.analyst_model_missing = true;
        assert!(s.analyst_view().model_missing);
        s.set_analyst_model(Some("anthropic/claude-opus-5.5".into()));
        assert!(!s.analyst_view().model_missing);
        assert_eq!(tail("ab"), "ab");
    }
}
