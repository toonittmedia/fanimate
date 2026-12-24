//! What the user chose about the Assistant: which provider and model, which
//! destinations they have allowed Fanimate to send messages to, and the two
//! switches (all AI off; let other programs control the project).
//!
//! Keys are not here: they are in `keys.rs`, never in the settings file that
//! is saved with the window layout, and never in a project.

use std::collections::BTreeMap;

use fanimate_agent::cli::{AgentKind, Mode, Model};
use serde::{Deserialize, Serialize};

/// What answers in the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    /// An agent installed on this computer, with its own account.
    Agent(AgentKind),
    /// A provider reached with a key, or a local model.
    Key,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProviderKind {
    #[default]
    Anthropic,
    OpenRouter,
    /// Any service or local server that speaks the OpenAI chat API: OpenAI
    /// itself, Ollama, LM Studio, a studio's own gateway.
    Custom,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 3] = [Self::Anthropic, Self::OpenRouter, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic (Claude)",
            Self::OpenRouter => "OpenRouter",
            Self::Custom => "Other (OpenAI-compatible)",
        }
    }

    /// The environment variable that supplies a key without saving one.
    pub fn key_variable(self) -> &'static str {
        match self {
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::OpenRouter => "OPENROUTER_API_KEY",
            Self::Custom => "OPENAI_API_KEY",
        }
    }

    /// Where a person gets a key.
    pub fn key_page(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("https://console.anthropic.com/settings/keys"),
            Self::OpenRouter => Some("https://openrouter.ai/keys"),
            Self::Custom => None,
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Anthropic => "claude-sonnet-5-5",
            Self::OpenRouter => "anthropic/claude-sonnet-5-5",
            Self::Custom => "",
        }
    }

    /// A few models worth offering in the drop-down; any name can be typed.
    pub fn suggestions(self) -> &'static [&'static str] {
        match self {
            Self::Anthropic => &[
                "claude-sonnet-5-5",
                "claude-opus-5-5",
                "claude-haiku-5-5",
                "claude-fable-5-1",
            ],
            Self::OpenRouter => &[
                "anthropic/claude-sonnet-5-5",
                "anthropic/claude-opus-5-5",
                "anthropic/claude-haiku-5-5",
            ],
            Self::Custom => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    /// What the user chose to talk to, or nothing yet (see [`AiSettings::engine`]).
    pub chosen: Option<Engine>,
    /// Whether an agent asks before what it does outside Fanimate.
    pub mode: Mode,
    /// The model chosen for each agent (`AgentKind::id`); none is its own default.
    pub agent_models: BTreeMap<String, String>,
    /// The models each agent last said it has, id and name, to choose from
    /// before it is started.
    pub known_models: BTreeMap<String, Vec<(String, String)>>,
    pub provider: ProviderKind,
    pub anthropic_model: String,
    pub openrouter_model: String,
    pub custom_model: String,
    pub custom_name: String,
    /// Everything before `/chat/completions`, for the other provider.
    pub custom_url: String,
    /// The destinations the user has allowed Fanimate to send to
    /// (`target_id`), asked once each.
    pub allowed: Vec<String>,
    /// Turn off every AI feature: the panel, Ctrl+K and the link for other
    /// programs.
    pub off: bool,
    /// Let other programs (Claude Code, Codex, Antigravity) work on the open
    /// project through `fanimate-cli mcp --app`.
    pub programs: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            chosen: None,
            mode: Mode::Ask,
            agent_models: BTreeMap::new(),
            known_models: BTreeMap::new(),
            provider: ProviderKind::Anthropic,
            anthropic_model: ProviderKind::Anthropic.default_model().to_owned(),
            openrouter_model: ProviderKind::OpenRouter.default_model().to_owned(),
            custom_model: String::new(),
            custom_name: "Local model".to_owned(),
            custom_url: super::OLLAMA_URL.to_owned(),
            allowed: Vec::new(),
            off: false,
            programs: false,
        }
    }
}

impl AiSettings {
    pub fn model(&self) -> &str {
        match self.provider {
            ProviderKind::Anthropic => &self.anthropic_model,
            ProviderKind::OpenRouter => &self.openrouter_model,
            ProviderKind::Custom => &self.custom_model,
        }
    }

    pub fn model_mut(&mut self) -> &mut String {
        match self.provider {
            ProviderKind::Anthropic => &mut self.anthropic_model,
            ProviderKind::OpenRouter => &mut self.openrouter_model,
            ProviderKind::Custom => &mut self.custom_model,
        }
    }

    /// What answers: what the user chose, else the provider they had set up
    /// before agents could be run, else the first agent installed here.
    pub fn engine(&self, installed: &[AgentKind]) -> Engine {
        match self.chosen {
            Some(engine) => engine,
            None if self.is_allowed() => Engine::Key,
            None => installed.first().map_or(Engine::Key, |kind| Engine::Agent(*kind)),
        }
    }

    pub fn agent_model(&self, kind: AgentKind) -> Option<&str> {
        self.agent_models.get(kind.id()).map(String::as_str)
    }

    /// The name of the model chosen for an agent.
    pub fn agent_model_name(&self, kind: AgentKind) -> &str {
        let Some(id) = self.agent_model(kind) else {
            return "Default model";
        };
        self.known_models
            .get(kind.id())
            .and_then(|known| known.iter().find(|(known, _)| known == id))
            .map_or(id, |(_, name)| name)
    }

    pub fn learn_models(&mut self, kind: AgentKind, models: Vec<Model>) {
        self.known_models.insert(
            kind.id().to_owned(),
            models.into_iter().map(|m| (m.id, m.name)).collect(),
        );
    }

    pub fn agent_allowed(&self, kind: AgentKind) -> bool {
        self.allowed.contains(&agent_target(kind))
    }

    pub fn allow_agent(&mut self, kind: AgentKind) {
        if !self.agent_allowed(kind) {
            self.allowed.push(agent_target(kind));
        }
    }

    pub fn stop_allowing_agent(&mut self, kind: AgentKind) {
        self.allowed.retain(|a| *a != agent_target(kind));
    }

    /// What the chosen destination is called in the panel.
    pub fn name(&self) -> String {
        match self.provider {
            ProviderKind::Custom => self.custom_name.trim().to_owned(),
            other => other.label().to_owned(),
        }
    }

    /// Who receives the messages: the host name, for the permission prompt.
    pub fn destination(&self) -> String {
        match self.provider {
            ProviderKind::Anthropic => "api.anthropic.com".to_owned(),
            ProviderKind::OpenRouter => "openrouter.ai".to_owned(),
            ProviderKind::Custom => host_of(&self.custom_url),
        }
    }

    /// The identity a permission is remembered under.
    pub fn target_id(&self) -> String {
        match self.provider {
            ProviderKind::Anthropic => "anthropic".to_owned(),
            ProviderKind::OpenRouter => "openrouter".to_owned(),
            ProviderKind::Custom => format!("custom:{}", self.custom_url.trim().trim_end_matches('/')),
        }
    }

    pub fn is_allowed(&self) -> bool {
        self.allowed.contains(&self.target_id())
    }

    pub fn allow(&mut self) {
        let id = self.target_id();
        if !self.allowed.contains(&id) {
            self.allowed.push(id);
        }
    }

    /// Whether the messages stay on this computer (a loopback address). Local
    /// models need neither a key nor the network.
    pub fn is_local(&self) -> bool {
        self.provider == ProviderKind::Custom && is_loopback(&self.custom_url)
    }
}

/// The identity a permission to use an agent is remembered under.
fn agent_target(kind: AgentKind) -> String {
    format!("agent:{}", kind.id())
}

/// The host part of an address (`example.com` from `https://example.com:8080/v1`).
pub fn host_of(url: &str) -> String {
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if let Some(inner) = authority.strip_prefix('[') {
        return inner.split(']').next().unwrap_or("").to_owned();
    }
    authority.split(':').next().unwrap_or("").to_owned()
}

/// Whether an address is on this computer.
pub fn is_loopback(url: &str) -> bool {
    let host = host_of(url).to_ascii_lowercase();
    let numeric_loopback = host
        .strip_prefix("127.")
        .is_some_and(|rest| rest.split('.').count() == 3 && rest.split('.').all(|p| p.parse::<u8>().is_ok()));
    host == "localhost" || host == "::1" || host == "0.0.0.0" || numeric_loopback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_come_out_of_addresses() {
        assert_eq!(host_of("https://openrouter.ai/api/v1"), "openrouter.ai");
        assert_eq!(host_of("http://localhost:11434/v1"), "localhost");
        assert_eq!(host_of("https://user:pw@example.com:8443/x"), "example.com");
        assert_eq!(host_of("http://[::1]:8080/v1"), "::1");
        assert_eq!(host_of("example.com/v1"), "example.com");
        assert_eq!(host_of(""), "");
    }

    #[test]
    fn only_this_computer_is_local() {
        assert!(is_loopback("http://localhost:11434/v1"));
        assert!(is_loopback("http://127.0.0.1:1234/v1"));
        assert!(is_loopback("http://[::1]/v1"));
        assert!(!is_loopback("https://api.openai.com/v1"));
        // a name that merely starts like localhost is somewhere else
        assert!(!is_loopback("http://localhost.evil.example/v1"));
        assert!(!is_loopback("http://127.example.com/v1"));
    }

    #[test]
    fn permission_is_remembered_per_destination() {
        let mut ai = AiSettings::default();
        assert!(!ai.is_allowed());
        ai.allow();
        ai.allow();
        assert!(ai.is_allowed());
        assert_eq!(ai.allowed.len(), 1);
        ai.provider = ProviderKind::OpenRouter;
        assert!(!ai.is_allowed(), "another destination asks again");
        ai.provider = ProviderKind::Custom;
        ai.custom_url = "https://gateway.studio.example/v1/".into();
        ai.allow();
        ai.custom_url = "https://gateway.studio.example/v1".into();
        assert!(ai.is_allowed(), "a trailing slash is the same place");
        ai.custom_url = "https://other.example/v1".into();
        assert!(!ai.is_allowed());
    }

    #[test]
    fn each_provider_has_its_own_model() {
        let mut ai = AiSettings::default();
        assert_eq!(ai.model(), "claude-sonnet-5-5");
        ai.provider = ProviderKind::OpenRouter;
        assert_eq!(ai.model(), "anthropic/claude-sonnet-5-5");
        *ai.model_mut() = "x/y".into();
        ai.provider = ProviderKind::Anthropic;
        assert_eq!(ai.model(), "claude-sonnet-5-5");
    }

    #[test]
    fn an_installed_agent_answers_unless_a_provider_was_set_up() {
        let mut ai = AiSettings::default();
        let installed = [AgentKind::Codex, AgentKind::Antigravity];
        assert_eq!(ai.engine(&[]), Engine::Key);
        assert_eq!(ai.engine(&installed), Engine::Agent(AgentKind::Codex));
        ai.allow();
        assert_eq!(
            ai.engine(&installed),
            Engine::Key,
            "what worked before still does"
        );
        ai.chosen = Some(Engine::Agent(AgentKind::Claude));
        assert_eq!(ai.engine(&installed), Engine::Agent(AgentKind::Claude));
    }

    #[test]
    fn using_an_agent_is_allowed_one_agent_at_a_time() {
        let mut ai = AiSettings::default();
        ai.allow_agent(AgentKind::Claude);
        assert!(ai.agent_allowed(AgentKind::Claude) && !ai.agent_allowed(AgentKind::Codex));
        assert!(!ai.is_allowed(), "the key's provider is another destination");
        ai.stop_allowing_agent(AgentKind::Claude);
        assert!(!ai.agent_allowed(AgentKind::Claude));
    }

    #[test]
    fn a_chosen_model_is_shown_by_name() {
        let mut ai = AiSettings::default();
        assert_eq!(ai.agent_model_name(AgentKind::Claude), "Default model");
        ai.agent_models.insert("claude".into(), "haiku".into());
        assert_eq!(ai.agent_model_name(AgentKind::Claude), "haiku");
        let haiku = Model {
            id: "haiku".into(),
            name: "Haiku 5.5".into(),
        };
        ai.learn_models(AgentKind::Claude, vec![haiku]);
        assert_eq!(ai.agent_model_name(AgentKind::Claude), "Haiku 5.5");
    }

    #[test]
    fn old_settings_without_ai_read_as_defaults() {
        let ai: AiSettings = serde_json::from_str(r#"{"provider": "OpenRouter"}"#).unwrap();
        assert_eq!(ai.provider, ProviderKind::OpenRouter);
        assert!(!ai.off && !ai.programs && ai.allowed.is_empty());
        assert_eq!(ai.anthropic_model, "claude-sonnet-5-5");
    }
}
