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
    /// A key is set for the chosen service, so statements can be read.
    pub ready: bool,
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
            ready: self.api_key(self.provider).is_some(),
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
    }
}
