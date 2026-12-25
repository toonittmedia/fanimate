//! The agents a person already has on their computer (Claude Code, Codex,
//! Antigravity, OpenCode, Grok), run by Fanimate as separate programs.
//!
//! Fanimate starts the program the person installed and signed in to, as it
//! is: it never shows a sign-in of its own and never reads, stores or passes
//! on their credentials. The agent gets Fanimate's tools through the same MCP
//! server any other agent uses (`fanimate-cli mcp --app`).
//!
//! Each agent speaks its own protocol over standard input and output, one
//! JSON message per line. A [`Talk`] translates between that and one small
//! set of [`Event`]s, and does no input or output itself, so it is tested
//! with recorded lines. [`session`] owns the process.

pub mod acp;
pub mod claude;
pub mod codex;
pub mod find;
pub mod session;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use find::{Program, find};
pub use session::Session;

/// The name Fanimate's tools have in every agent's configuration.
pub const SERVER: &str = "fanimate";

/// An agent Fanimate knows how to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentKind {
    Claude,
    Codex,
    Antigravity,
    OpenCode,
    Grok,
}

impl AgentKind {
    pub const ALL: [AgentKind; 5] = [
        Self::Claude,
        Self::Codex,
        Self::Antigravity,
        Self::OpenCode,
        Self::Grok,
    ];

    /// What people call it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Grok => "Grok",
        }
    }

    /// Who receives what is sent to it.
    pub fn maker(self) -> &'static str {
        match self {
            Self::Claude => "Anthropic",
            Self::Codex => "OpenAI",
            Self::Antigravity => "Google",
            Self::OpenCode => "the model service you chose in OpenCode",
            Self::Grok => "SpaceXSI",
        }
    }

    /// The command it is started with in a terminal.
    pub fn command(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
            Self::OpenCode => "opencode",
            Self::Grok => "grok",
        }
    }

    /// A stable name for settings.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::OpenCode => "opencode",
            Self::Grok => "grok",
        }
    }

    /// Where a person gets it.
    pub fn page(self) -> &'static str {
        match self {
            Self::Claude => "https://code.claude.com/docs/en/setup",
            Self::Codex => "https://developers.openai.com/codex/cli",
            Self::Antigravity => "https://antigravity.google",
            Self::OpenCode => "https://opencode.ai/docs",
            Self::Grok => "https://grok.com/product/build",
        }
    }
}

/// What an agent may do without asking. Fanimate's own tools never ask,
/// because everything they do can be undone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mode {
    /// Ask before each command or file change outside Fanimate.
    #[default]
    Ask,
    /// Never ask. What the agent's own safety check (or, for an agent with
    /// none, Fanimate's rule) does not allow is refused.
    Auto,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Self::Ask, Self::Auto];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask",
            Self::Auto => "Auto",
        }
    }
}

/// How to start a conversation.
#[derive(Clone, Debug)]
pub struct Launch {
    pub program: Program,
    /// The folder it works in.
    pub folder: PathBuf,
    /// A folder of Fanimate's own for configuration files.
    pub files: PathBuf,
    /// `fanimate-cli`, which serves the tools.
    pub tools: PathBuf,
    /// The link file the tools connect with (`FANIMATE_HOST_FILE`).
    pub link: PathBuf,
    /// The model, or the agent's own default.
    pub model: Option<String>,
    pub mode: Mode,
    /// The conversation to carry on.
    pub resume: Option<String>,
}

/// A picture sent with a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub path: PathBuf,
    pub mime: String,
    /// The file, as base64.
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
}

/// The models an agent has, and the one it uses when none is chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub models: Vec<Model>,
    /// The id of the model used when the person chose none. `None` while it is
    /// not known, which does not mean there is none.
    pub current: Option<String>,
}

/// Ask an installed agent which models it has, without sending it a message:
/// it is started, gets ready and is ended. This can take many seconds, so it
/// is for a thread of its own.
pub fn list_models(kind: AgentKind, launch: &Launch, wait: Duration) -> Option<Listing> {
    let session = Session::start(kind, launch, || {}).ok()?;
    let until = Instant::now() + wait;
    let mut heard: Option<Listing> = None;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match session.events.recv_timeout(left) {
            Ok(Event::Models(list)) => {
                let complete = list.current.is_some();
                heard = Some(list);
                if complete {
                    break;
                }
            }
            Ok(Event::Exited(_) | Event::TurnEnd(Err(_))) | Err(_) => break,
            Ok(_) => {}
        }
    }
    heard
}

/// Something the agent wants to do and may not do by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub id: String,
    /// What it is, in a few words: "Run a command".
    pub title: String,
    /// The command, or the file.
    pub detail: String,
    /// Whether it can be allowed for the rest of the conversation.
    pub always: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Once,
    /// This, and the same again in this conversation.
    Always,
    No,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Running,
    Done,
    Failed,
}

/// Something that happened, for the transcript.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The conversation's id, to carry it on later.
    Session(String),
    /// The models that can be chosen.
    Models(Listing),
    /// More of what it is saying.
    Text(String),
    /// More of what it is thinking, in its own summary.
    Thought(String),
    /// It has finished saying something; what follows is another message.
    TextEnd,
    /// A Fanimate tool it is calling, for the status line.
    Tool(String),
    /// Something it does outside Fanimate, told once when it starts and
    /// again when it ends.
    Step {
        id: String,
        title: String,
        state: StepState,
    },
    Ask(Ask),
    /// A question that no longer needs an answer.
    AskGone(String),
    /// Something the user should know that is not an error.
    Notice(String),
    /// The message is dealt with, or why it is not.
    TurnEnd(Result<(), String>),
    /// The program ended by itself, with what it said last.
    Exited(String),
}

/// What reading a line led to: lines to send back, and events.
#[derive(Debug, Default, PartialEq)]
pub struct Heard {
    pub send: Vec<Value>,
    pub events: Vec<Event>,
}

impl Heard {
    fn event(event: Event) -> Self {
        Self {
            send: Vec::new(),
            events: vec![event],
        }
    }

    fn say(value: Value) -> Self {
        Self {
            send: vec![value],
            events: Vec::new(),
        }
    }
}

/// One agent's protocol. It never blocks and never fails: a line it does not
/// understand is nothing.
pub trait Talk: Send {
    /// The arguments the program is started with, writing any configuration
    /// file it needs first.
    fn arguments(&self, launch: &Launch) -> std::io::Result<Vec<String>>;
    /// What is set in its environment, for this run only.
    fn environment(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// The first lines, sent as soon as it runs.
    fn open(&mut self) -> Vec<Value>;
    /// A message from the person.
    fn prompt(&mut self, text: &str, pictures: &[Attachment]) -> Vec<Value>;
    /// The answer to an [`Ask`].
    fn answer(&mut self, id: &str, answer: Answer) -> Vec<Value>;
    /// Stop the message being worked on.
    fn stop(&mut self) -> Vec<Value>;
    fn hear(&mut self, line: &Value) -> Heard;
}

/// The translator for an agent.
pub fn talk(kind: AgentKind, launch: &Launch) -> Box<dyn Talk> {
    match kind {
        AgentKind::Claude => Box::new(claude::Claude::new(launch)),
        AgentKind::Codex => Box::new(codex::Codex::new(launch)),
        AgentKind::Antigravity | AgentKind::OpenCode | AgentKind::Grok => {
            Box::new(acp::Acp::new(kind, launch))
        }
    }
}

/// What the agent is told besides the guide: where it is, which the tools'
/// descriptions cannot say.
pub fn guide() -> String {
    format!(
        "You are running inside Fanimate, in its Assistant panel, on the user's own computer. The project open in \
         Fanimate is reached only through the tools of the \"{SERVER}\" server. Never edit or save a .fnm file \
         yourself: the window would not show it, and the user saves when they are happy. The person reading is an \
         animator, so answer in short plain sentences without code, tool names or ids. They are waiting while you work: \
         answer a simple question after one look, in two to four sentences, and look again only when you have changed \
         something or could not tell.\n\n{}",
        crate::prompt::GUIDE
    )
}

/// Turn a failure an agent reports into what the person can do about it.
pub(crate) fn explain(kind: AgentKind, message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let name = kind.label();
    if has(&[
        "401",
        "403",
        "unauthorized",
        "not logged in",
        "/login",
        "authenticat",
        "invalid api key",
        "credentials",
    ]) {
        format!(
            "{name} is not signed in, or its sign-in was refused. Run \"{}\" in a terminal, sign in, and try again. It said: {}",
            kind.command(),
            short(message, 300)
        )
    } else if has(&["429", "rate limit", "usage limit", "hit your limit", "quota"]) {
        format!(
            "{name} has reached a usage limit. It said: {}",
            short(message, 300)
        )
    } else if has(&["unknown option", "unexpected argument"]) {
        format!("{name} on this computer is too old for Fanimate. Update it and try again.")
    } else if message.trim().is_empty() {
        format!(
            "{name} ended without an answer. Run \"{}\" in a terminal to see why: it may need an update or a sign-in.",
            kind.command()
        )
    } else {
        format!("{name} could not finish: {}", short(message, 500))
    }
}

/// The start of a text, cut at a character.
pub(crate) fn short(text: &str, most: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(most).collect();
    cut.push('…');
    cut
}

/// A string inside a JSON value, by path.
pub(crate) fn at<'a>(value: &'a Value, path: &str) -> &'a str {
    value.pointer(path).and_then(Value::as_str).unwrap_or("")
}

#[cfg(test)]
pub(crate) fn test_launch(mode: Mode) -> Launch {
    let folder = if cfg!(windows) { "C:/work" } else { "/work" };
    Launch {
        program: Program::new("agent"),
        folder: folder.into(),
        files: std::env::temp_dir(),
        tools: "fanimate-cli".into(),
        link: "host.json".into(),
        model: None,
        mode,
        resume: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_say_what_to_do() {
        let e = explain(
            AgentKind::Codex,
            "unexpected status 403 Forbidden: Unauthorized: No valid credentials provided",
        );
        assert!(e.contains("Run \"codex\" in a terminal") && e.contains("403"));
        assert!(explain(AgentKind::Claude, "You've hit your limit").contains("usage limit"));
        assert!(explain(AgentKind::Claude, " ").contains("ended without an answer"));
        assert!(explain(AgentKind::Antigravity, "boom").ends_with("boom"));
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        assert_eq!(short("abc", 3), "abc");
        assert_eq!(short("₦₦₦₦", 2), "₦₦…");
    }
}
