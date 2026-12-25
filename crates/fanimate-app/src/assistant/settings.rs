//! What the user chose about the Assistant: which provider and model, which
//! destinations they have allowed Fanimate to send messages to, and the two
//! switches (all AI off; let other programs control the project).
//!
//! Keys are not here: they are in `keys.rs`, never in the settings file that
//! is saved with the window layout, and never in a project.

use std::collections::BTreeMap;

use fanimate_agent::cli::{AgentKind, Listing, Mode};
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
            Self::Anthropic => "claude-sonnet-5-6",
            Self::OpenRouter => "anthropic/claude-sonnet-5.6",
            Self::Custom => "",
        }
    }

    /// A few models worth offering in the drop-down; any name can be typed.
    pub fn suggestions(self) -> &'static [&'static str] {
        match self {
            Self::Anthropic => &[
                "claude-sonnet-5-6",
                "claude-opus-5-6",
                "claude-haiku-5-5",
                "claude-fable-5-2",
            ],
            Self::OpenRouter => &[
                "anthropic/claude-sonnet-5.6",
                "anthropic/claude-opus-5.6",
                "anthropic/claude-haiku-5.5",
            ],
            Self::Custom => &[],
        }
    }
}

/// The plain name of a model Fanimate offers by id (`suggestions`) or offered
/// before, as saved settings may still hold one. OpenRouter writes the version
/// with a dot.
fn offered_name(id: &str) -> Option<&'static str> {
    let id = id.strip_prefix("anthropic/").unwrap_or(id).replace('.', "-");
    match id.as_str() {
        "claude-sonnet-5-6" => Some("Sonnet 5.6"),
        "claude-opus-5-6" => Some("Opus 5.6"),
        "claude-fable-5-2" => Some("Fable 5.2"),
        "claude-sonnet-5-5" => Some("Sonnet 5.5"),
        "claude-opus-5-5" => Some("Opus 5.5"),
        "claude-haiku-5-5" => Some("Haiku 5.5"),
        "claude-fable-5-1" => Some("Fable 5.1"),
        _ => None,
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
    /// The model each agent last said it uses when none is chosen.
    pub default_models: BTreeMap<String, String>,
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
    /// Folders the Assistant may list and read, chosen by the person.
    pub asset_folders: Vec<std::path::PathBuf>,
    /// The person allowed searching Openverse for artwork.
    pub artwork_allowed: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            chosen: None,
            mode: Mode::Ask,
            agent_models: BTreeMap::new(),
            known_models: BTreeMap::new(),
            default_models: BTreeMap::new(),
            provider: ProviderKind::Anthropic,
            anthropic_model: ProviderKind::Anthropic.default_model().to_owned(),
            openrouter_model: ProviderKind::OpenRouter.default_model().to_owned(),
            custom_model: String::new(),
            custom_name: "Local model".to_owned(),
            custom_url: super::OLLAMA_URL.to_owned(),
            allowed: Vec::new(),
            off: false,
            programs: false,
            asset_folders: Vec::new(),
            artwork_allowed: false,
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

    /// The id of the model an agent uses when none is chosen, if it has said.
    pub fn default_model(&self, kind: AgentKind) -> Option<&str> {
        self.default_models.get(kind.id()).map(String::as_str)
    }

    /// The name of the model that will answer for an agent: the chosen one,
    /// else its own default. `None` while the agent has not said which that is.
    pub fn agent_model_name(&self, kind: AgentKind) -> Option<&str> {
        let id = self.agent_model(kind).or_else(|| self.default_model(kind))?;
        let named = self
            .known_models
            .get(kind.id())
            .and_then(|known| known.iter().find(|(known, name)| known == id && name != id));
        Some(named.map_or_else(|| offered_name(id).unwrap_or(id), |(_, name)| name))
    }

    /// What a model is called on screen: its name where one is known, from
    /// Fanimate's own list or from an agent that listed it, else the id.
    pub fn model_name<'a>(&'a self, id: &'a str) -> &'a str {
        let listed = || {
            let mut known = self.known_models.values().flatten();
            known.find(|(known, name)| known == id && name != id)
        };
        offered_name(id)
            .or_else(|| listed().map(|(_, name)| name.as_str()))
            .unwrap_or(id)
    }

    pub fn learn_models(&mut self, kind: AgentKind, list: Listing) {
        if list.models.is_empty() {
            return;
        }
        let key = kind.id().to_owned();
        if let Some(current) = list.current {
            self.default_models.insert(key.clone(), current);
        }
        // an agent can give a model it did not list by its id alone
        let named = list.models.into_iter().map(|m| {
            let name = match offered_name(&m.id) {
                Some(plain) if m.name == m.id => plain.to_owned(),
                _ => m.name,
            };
            (m.id, name)
        });
        self.known_models.insert(key, named.collect());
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
        assert_eq!(ai.model(), "claude-sonnet-5-6");
        ai.provider = ProviderKind::OpenRouter;
        assert_eq!(ai.model(), "anthropic/claude-sonnet-5.6");
        *ai.model_mut() = "x/y".into();
        ai.provider = ProviderKind::Anthropic;
        assert_eq!(ai.model(), "claude-sonnet-5-6");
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
    fn the_model_that_will_answer_is_shown_by_name() {
        let model = |id: &str, name: &str| fanimate_agent::cli::Model {
            id: id.into(),
            name: name.into(),
        };
        let mut ai = AiSettings::default();
        assert_eq!(ai.agent_model_name(AgentKind::Claude), None, "nothing is made up");
        let models = vec![model("opus", "Opus"), model("haiku", "Haiku")];
        ai.learn_models(
            AgentKind::Claude,
            Listing {
                models: models.clone(),
                current: Some("opus".into()),
            },
        );
        assert_eq!(ai.agent_model_name(AgentKind::Claude), Some("Opus"));
        ai.agent_models.insert("claude".into(), "haiku".into());
        assert_eq!(ai.agent_model_name(AgentKind::Claude), Some("Haiku"));
        // a later list that does not say the default keeps the one known
        ai.agent_models.clear();
        ai.learn_models(
            AgentKind::Claude,
            Listing {
                models,
                current: None,
            },
        );
        assert_eq!(ai.agent_model_name(AgentKind::Claude), Some("Opus"));
    }

    #[test]
    fn an_id_reaches_the_screen_only_when_it_has_no_name() {
        let mut ai = AiSettings::default();
        for kind in ProviderKind::ALL {
            for id in kind.suggestions() {
                assert_ne!(ai.model_name(id), *id, "every offered model has a name");
            }
        }
        assert_eq!(ai.model_name("claude-sonnet-5-5"), "Sonnet 5.5");
        assert_eq!(ai.model_name("llama3.2"), "llama3.2");
        let model = |id: &str, name: &str| fanimate_agent::cli::Model {
            id: id.into(),
            name: name.into(),
        };
        let list = Listing {
            models: vec![
                model("gpt-x", "GPT X"),
                model("claude-opus-5-5", "claude-opus-5-5"),
            ],
            current: Some("claude-opus-5-5".into()),
        };
        ai.learn_models(AgentKind::Codex, list);
        assert_eq!(ai.model_name("gpt-x"), "GPT X");
        assert_eq!(ai.agent_model_name(AgentKind::Codex), Some("Opus 5.5"));
    }

    #[test]
    fn an_older_model_saved_earlier_is_kept_and_named() {
        let saved = r#"{"anthropic_model": "claude-fable-5-1",
            "openrouter_model": "anthropic/claude-sonnet-5-5"}"#;
        let mut ai: AiSettings = serde_json::from_str(saved).unwrap();
        assert_eq!(ai.model(), "claude-fable-5-1");
        assert_eq!(ai.model_name(ai.model()), "Fable 5.1");
        ai.provider = ProviderKind::OpenRouter;
        assert_eq!(ai.model(), "anthropic/claude-sonnet-5-5");
        assert_eq!(ai.model_name(ai.model()), "Sonnet 5.5");
    }

    #[test]
    fn old_settings_without_ai_read_as_defaults() {
        let ai: AiSettings = serde_json::from_str(r#"{"provider": "OpenRouter"}"#).unwrap();
        assert_eq!(ai.provider, ProviderKind::OpenRouter);
        assert!(!ai.off && !ai.programs && ai.allowed.is_empty());
        assert_eq!(ai.anthropic_model, "claude-sonnet-5-6");
    }
}
