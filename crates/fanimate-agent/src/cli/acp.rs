//! Agents that speak the Agent Client Protocol: Antigravity (`agy acp`),
//! OpenCode (`opencode acp`) and Grok (`grok agent stdio`).
//!
//! In Auto mode the agent's own reviewed mode is used when it offers one.
//! Not every account gets it, so otherwise Fanimate answers its questions by
//! a fixed rule ([`Acp::allowed`]).

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use super::{
    AgentKind, Answer, Ask, Attachment, Event, Heard, Launch, Listing, Mode, Model, SERVER, StepState, Talk,
    at, explain, guide, short,
};

const INITIALIZE: u64 = 1;
const SESSION: u64 = 2;
/// Settings; their replies are not needed.
const SETTING: u64 = 3;
const TURNS: u64 = 10;

struct Question {
    shown: String,
    id: Value,
    allow: String,
    deny: String,
    /// What "always" remembers.
    key: String,
}

pub struct Acp {
    kind: AgentKind,
    launch: Launch,
    session: Option<String>,
    /// The message to send once the conversation is open.
    waiting: Option<Vec<Value>>,
    next: u64,
    asked: Vec<Question>,
    /// What the person allowed for the rest of the conversation.
    always: Vec<String>,
    /// Steps outside Fanimate that are running.
    steps: Vec<(String, String)>,
    /// Whether the agent reviews its own steps, so Fanimate need not.
    reviewed: bool,
    /// An error the agent wrote as if the model had said it, until something
    /// else follows.
    warning: Option<String>,
    stopping: bool,
    /// Whether it did anything on this message.
    acted: bool,
    /// The guide, for an agent whose instructions cannot be added to: it goes
    /// before the first message.
    preface: Option<String>,
}

impl Acp {
    pub fn new(kind: AgentKind, launch: &Launch) -> Self {
        Self {
            kind,
            acted: false,
            preface: None,
            launch: launch.clone(),
            session: None,
            waiting: None,
            next: TURNS,
            asked: Vec::new(),
            always: Vec::new(),
            steps: Vec::new(),
            reviewed: false,
            warning: None,
            stopping: false,
        }
    }

    fn start_turn(&mut self, mut prompt: Vec<Value>) -> Vec<Value> {
        let Some(session) = &self.session else {
            self.waiting = Some(prompt);
            return Vec::new();
        };
        if let Some(guide) = self.preface.take() {
            prompt.insert(0, json!({"type": "text", "text": guide}));
        }
        self.acted = false;
        self.next += 1;
        vec![rpc(
            self.next,
            "session/prompt",
            &json!({"sessionId": session, "prompt": prompt}),
        )]
    }

    fn open_session(&mut self, can_be_told: bool) -> Value {
        let launch = &self.launch;
        let mut params = json!({
            "cwd": launch.folder,
            "mcpServers": [{
                "name": SERVER,
                "command": launch.tools,
                "args": ["mcp", "--app", "--assistant"],
                "env": [{"name": "FANIMATE_HOST_FILE", "value": launch.link}],
            }],
        });
        if self.kind == AgentKind::Grok {
            // Said for this conversation whatever the person's own settings
            // start it in: they may never ask.
            params["_meta"] = json!({
                "rules": guide(),
                "yoloMode": false,
                "autoMode": launch.mode == Mode::Auto,
            });
        }
        if let Some(session) = &launch.resume {
            params["sessionId"] = json!(session);
            return rpc(SESSION, "session/resume", &params);
        }
        if can_be_told {
            params["_meta"] = json!({"antigravity": {"systemPrompt": {"append": guide()}}});
        } else if self.kind == AgentKind::OpenCode {
            self.preface = Some(guide());
        }
        rpc(SESSION, "session/new", &params)
    }

    /// The conversation is open: choose the model and mode, and say what waited.
    fn opened(&mut self, result: &Value) -> Heard {
        let session = match at(result, "/sessionId") {
            "" => self.launch.resume.clone().unwrap_or_default(),
            new => new.to_owned(),
        };
        self.session = Some(session.clone());
        let mut heard = Heard::event(Event::Session(session.clone()));
        let option = |id: &str| {
            result["configOptions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["id"] == id)
        };
        let offers = |option: Option<&Value>, value: &str| {
            option.is_some_and(|o| {
                o["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|c| c["value"] == value)
            })
        };
        let mut set = |id: &str, value: &str| {
            heard.send.push(rpc(
                SETTING,
                "session/set_config_option",
                &json!({"sessionId": session, "configId": id, "value": value}),
            ));
        };
        let model = option("model");
        if let Some(wanted) = self.launch.model.as_deref().filter(|m| offers(model, m)) {
            set("model", wanted);
        }
        let mode = option("mode");
        // Grok is told its mode when the conversation opens
        let grok = self.kind == AgentKind::Grok;
        self.reviewed = self.launch.mode == Mode::Auto && (grok || offers(mode, "auto"));
        // Said every time: the person's own settings may start it in a mode that asks nobody.
        if grok {
            // as quick as the other agents: its own default thinks for longest
            if offers(option("reasoning_effort"), "medium") {
                set("reasoning_effort", "medium");
            }
        } else if self.reviewed {
            set("mode", "auto");
        } else if offers(mode, "default") {
            set("mode", "default");
        }
        let models: Vec<Model> = model
            .and_then(|o| o["options"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|m| {
                Some(Model {
                    id: m["value"].as_str()?.to_owned(),
                    name: m["name"].as_str()?.to_owned(),
                })
            })
            .collect();
        // what is current before anything is set is the default of a new conversation
        let current = model
            .and_then(|o| o["currentValue"].as_str())
            .or_else(|| result["models"]["currentModelId"].as_str())
            .filter(|id| models.iter().any(|m| m.id == *id))
            .filter(|_| self.launch.model.is_none() && self.launch.resume.is_none())
            .map(str::to_owned);
        if !models.is_empty() {
            heard.events.push(Event::Models(Listing { models, current }));
        }
        if let Some(prompt) = self.waiting.take() {
            let turn = self.start_turn(prompt);
            heard.send.extend(turn);
        }
        heard
    }

    fn update(&mut self, update: &Value) -> Vec<Event> {
        if matches!(
            at(update, "/sessionUpdate"),
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call"
        ) {
            self.acted = true;
        }
        match at(update, "/sessionUpdate") {
            "agent_message_chunk" => {
                let text = at(update, "/content/text");
                if let Some(warning) = text.trim_start().strip_prefix('⚠') {
                    self.warning = Some(warning.trim().to_owned());
                    return Vec::new();
                }
                self.warning = None;
                vec![Event::Text(text.to_owned())]
            }
            "agent_thought_chunk" => vec![Event::Thought(at(update, "/content/text").to_owned())],
            "tool_call" | "tool_call_update" => {
                self.warning = None;
                let id = at(update, "/toolCallId").to_owned();
                let known = self.steps.iter().position(|(step, _)| *step == id);
                let status = at(update, "/status");
                let over = matches!(status, "completed" | "failed");
                if let Some(tool) = self.fanimate_tool(update) {
                    return if at(update, "/sessionUpdate") == "tool_call" {
                        vec![Event::TextEnd, Event::Tool(tool)]
                    } else {
                        Vec::new()
                    };
                }
                match (known, over) {
                    (None, false) => {
                        // it reads the descriptions of its tools from its own folder first
                        if housekeeping(update) {
                            return Vec::new();
                        }
                        let (title, detail) = describe(update);
                        let title = format!("{title}: {}", short(&detail, 2000));
                        self.steps.push((id.clone(), title.clone()));
                        vec![
                            Event::TextEnd,
                            Event::Step {
                                id,
                                title,
                                state: StepState::Running,
                            },
                        ]
                    }
                    (Some(i), true) => {
                        let (id, title) = self.steps.remove(i);
                        let state = if status == "failed" {
                            StepState::Failed
                        } else {
                            StepState::Done
                        };
                        vec![Event::Step { id, title, state }]
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn permission(&mut self, id: &Value, params: &Value) -> Heard {
        let call = &params["toolCall"];
        let choice = |kind: &str| {
            params["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| at(o, "/kind") == kind)
                .map(|o| at(o, "/optionId").to_owned())
                .unwrap_or_default()
        };
        let (allow, deny) = (choice("allow_once"), choice("reject_once"));
        let (title, detail) = describe(call);
        let key = format!("{title}\n{detail}");
        if self.fanimate_tool(call).is_some() || self.always.contains(&key) {
            return Heard::say(choose(id, &allow));
        }
        if self.launch.mode == Mode::Auto {
            // a question that is left over after the agent's own review is one it would not allow
            if !self.reviewed && self.allowed(call) {
                return Heard::say(choose(id, &allow));
            }
            return Heard {
                send: vec![choose(id, &deny)],
                events: vec![Event::Notice(format!(
                    "Refused in Auto: {}. Switch to Ask to allow it yourself.",
                    short(&format!("{title}: {detail}"), 200)
                ))],
            };
        }
        let shown = id.to_string();
        self.asked.push(Question {
            shown: shown.clone(),
            id: id.clone(),
            allow,
            deny,
            key,
        });
        Heard::event(Event::Ask(Ask {
            id: shown,
            title,
            detail,
            always: true,
        }))
    }

    /// The Fanimate tool a call is for. What is read here is written by the
    /// agent program, never by the model: a command whose words merely name a
    /// Fanimate tool is still a command.
    fn fanimate_tool(&self, call: &Value) -> Option<String> {
        let tool = match self.kind {
            AgentKind::Grok => (at(call, "/_meta/x.ai~1tool/name") == "use_tool")
                .then(|| at(call, "/rawInput/tool_name"))?
                .strip_prefix(SERVER)?
                .strip_prefix("__")?,
            AgentKind::OpenCode => (kind_of(call) == "other")
                .then(|| at(call, "/title"))?
                .strip_prefix(SERVER)?
                .strip_prefix('_')
                .filter(|t| crate::tools::is_tool_name(t))?,
            _ => (at(call, "/name") == "call_mcp_tool" && at(call, "/rawInput/ServerName") == SERVER)
                .then(|| at(call, "/rawInput/ToolName"))?,
        };
        Some(tool.to_owned())
    }

    /// What Auto allows an agent that has no safety check of its own: looking,
    /// and writing ordinary files inside the folder it works in. Commands,
    /// deleting, moving, the network, projects themselves and hidden files
    /// (which other programs take orders from) are refused.
    fn allowed(&self, call: &Value) -> bool {
        match kind_of(call) {
            "read" | "search" | "think" => true,
            "edit" => {
                let files: Vec<&str> = call["locations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l["path"].as_str())
                    .collect();
                !files.is_empty() && files.iter().all(|f| may_write(&self.launch.folder, Path::new(f)))
            }
            _ => false,
        }
    }
}

/// Whether a file is an ordinary one inside the folder, links followed.
fn may_write(folder: &Path, file: &Path) -> bool {
    // the part of a path that exists, as it really is, and the rest as written
    fn real(path: &Path) -> Option<PathBuf> {
        if path.components().any(|c| matches!(c, Component::ParentDir)) || !path.is_absolute() {
            return None;
        }
        let there = path.ancestors().find(|p| p.symlink_metadata().is_ok())?;
        let rest = path.strip_prefix(there).ok()?;
        let there = there.canonicalize().ok()?;
        Some(if rest.as_os_str().is_empty() {
            there
        } else {
            there.join(rest)
        })
    }
    let (Some(folder), Some(file)) = (real(folder), real(file)) else {
        return false;
    };
    let Ok(inside) = file.strip_prefix(&folder) else {
        return false;
    };
    let mut parts = inside
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    inside.components().next().is_some() && parts.all(|p| !p.starts_with('.') && !p.contains(".fnm"))
}

fn rpc(id: u64, method: &str, params: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn choose(id: &Value, option: &str) -> Value {
    let outcome = if option.is_empty() {
        json!({"outcome": "cancelled"})
    } else {
        json!({"outcome": "selected", "optionId": option})
    };
    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
}

/// Whether it is only reading how its own tools work.
fn housekeeping(call: &Value) -> bool {
    at(call, "/_meta/x.ai~1tool/kind") == "search_tool"
        || kind_of(call) == "read"
            && at(call, "/rawInput/Path")
                .replace('\\', "/")
                .contains("/.gemini/")
}

/// The kind of thing a call does. Grok says it in its own field first.
fn kind_of(call: &Value) -> &str {
    match at(call, "/kind") {
        "" => at(call, "/_meta/x.ai~1tool/kind"),
        kind => kind,
    }
}

/// What a call does, for a person: the kind of thing, and which.
fn describe(call: &Value) -> (String, String) {
    let first = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| call["rawInput"][*k].as_str())
            .or_else(|| call.pointer("/locations/0/path").and_then(Value::as_str))
            .unwrap_or_else(|| at(call, "/title"))
            .to_owned()
    };
    let title = match kind_of(call) {
        "execute" if at(call, "/name") == "call_mcp_tool" => "Use another tool",
        "execute" => "Run a command",
        "read" => "Read a file",
        "edit" => "Change a file",
        "delete" => "Delete a file",
        "move" => "Move a file",
        "search" => "Look for",
        "fetch" => "Open a web page",
        _ => "Use another tool",
    };
    (
        title.into(),
        short(
            &first(&[
                "CommandLine",
                "command",
                "Url",
                "url",
                "Path",
                "filePath",
                "filepath",
                "file_path",
                "Query",
                "pattern",
            ]),
            2000,
        ),
    )
}

impl Talk for Acp {
    fn arguments(&self, _: &Launch) -> std::io::Result<Vec<String>> {
        let words: &[&str] = match (self.kind, self.launch.mode) {
            (AgentKind::Grok, Mode::Ask) => &["--permission-mode", "default"],
            (AgentKind::Grok, Mode::Auto) => &["--permission-mode", "auto"],
            _ => return Ok(vec!["acp".into()]),
        };
        let ours = format!("MCPTool({SERVER}__*)");
        let rest = ["--allow", &ours, "agent", "--no-leader", "stdio"];
        Ok(words.iter().chain(&rest).map(|w| (*w).to_owned()).collect())
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        if self.kind != AgentKind::OpenCode {
            return Vec::new();
        }
        // OpenCode asks for nothing unless it is told to. This is added to the
        // person's own settings for this run and written nowhere; the last
        // rule that fits a call wins.
        let ours = format!("{SERVER}_*");
        let ask = json!({"permission": {
            "*": "ask",
            "read": {"*": "allow", "*.env": "ask", "*.env.*": "ask"},
            "glob": "allow", "grep": "allow", "list": "allow",
            "todowrite": "allow", "todoread": "allow", "skill": "allow",
            ours: "allow",
        }});
        vec![
            ("OPENCODE_CONFIG_CONTENT", ask.to_string()),
            // a project's folder does not get to change the agent
            ("OPENCODE_DISABLE_PROJECT_CONFIG", "1".to_owned()),
        ]
    }

    fn open(&mut self) -> Vec<Value> {
        vec![rpc(
            INITIALIZE,
            "initialize",
            &json!({
                "protocolVersion": 1,
                "clientInfo": {"name": "fanimate", "title": "Fanimate", "version": env!("CARGO_PKG_VERSION")},
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
            }),
        )]
    }

    fn prompt(&mut self, text: &str, pictures: &[Attachment]) -> Vec<Value> {
        self.stopping = false;
        let mut prompt: Vec<Value> = pictures
            .iter()
            .map(|p| json!({"type": "image", "mimeType": p.mime, "data": p.data}))
            .collect();
        prompt.push(json!({"type": "text", "text": text}));
        self.start_turn(prompt)
    }

    fn answer(&mut self, id: &str, answer: Answer) -> Vec<Value> {
        let Some(i) = self.asked.iter().position(|q| q.shown == id) else {
            return Vec::new();
        };
        let question = self.asked.remove(i);
        if answer == Answer::Always {
            self.always.push(question.key);
        }
        let option = if answer == Answer::No {
            &question.deny
        } else {
            &question.allow
        };
        vec![choose(&question.id, option)]
    }

    fn stop(&mut self) -> Vec<Value> {
        self.stopping = true;
        let Some(session) = &self.session else {
            self.waiting = None;
            return Vec::new();
        };
        let mut lines =
            vec![json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}})];
        // the protocol wants every open question answered when a message is cancelled
        lines.extend(self.asked.drain(..).map(|q| choose(&q.id, "")));
        lines
    }

    fn hear(&mut self, line: &Value) -> Heard {
        let method = at(line, "/method");
        let params = &line["params"];
        if method == "session/update" {
            return Heard {
                send: Vec::new(),
                events: self.update(&params["update"]),
            };
        }
        if !method.is_empty() {
            return match line.get("id") {
                Some(id) if method == "session/request_permission" => self.permission(id, params),
                Some(id) => Heard::say(json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": "Fanimate does not do this"},
                })),
                None => Heard::default(),
            };
        }
        let failed = line.get("error").map(|e| {
            let detail = e["data"].as_str().map_or_else(
                || {
                    if e["data"].is_null() {
                        String::new()
                    } else {
                        e["data"].to_string()
                    }
                },
                str::to_owned,
            );
            format!("{} {detail}", at(e, "/message"))
        });
        match (line["id"].as_u64(), failed) {
            (Some(INITIALIZE), None) => {
                let can_be_told = line["result"]
                    .pointer("/agentCapabilities/_meta/antigravity/systemPrompt/append")
                    .is_some_and(|v| v == true);
                Heard::say(self.open_session(can_be_told))
            }
            (Some(SESSION), None) => self.opened(&line["result"]),
            (Some(SETTING), Some(why)) => Heard::event(Event::Notice(format!(
                "{} did not take a setting: {}",
                self.kind.label(),
                short(&why, 200)
            ))),
            (Some(INITIALIZE | SESSION), Some(why)) => {
                self.waiting = None;
                Heard::event(Event::TurnEnd(Err(explain(self.kind, &why))))
            }
            (Some(id), failed) if id == self.next => {
                self.asked.clear();
                self.steps.clear();
                let stopped = std::mem::take(&mut self.stopping);
                let end = match failed {
                    Some(why) if !stopped => Err(explain(self.kind, &why)),
                    None if self.warning.is_some() && !stopped => {
                        Err(explain(self.kind, &self.warning.take().unwrap_or_default()))
                    }
                    None if at(line, "/result/stopReason") == "refusal" => {
                        Err(explain(self.kind, "the model declined this request"))
                    }
                    // it had an error it did not pass on
                    None if !self.acted && !stopped => Err(explain(self.kind, "")),
                    _ => Ok(()),
                };
                let mut events = vec![Event::TextEnd];
                // Grok gives the message up when a step is refused, and does not say so
                if !stopped && at(line, "/result/stopReason") == "cancelled" {
                    events.push(Event::Notice(format!(
                        "{} stopped at what was refused. Say what to do instead.",
                        self.kind.label()
                    )));
                }
                events.push(Event::TurnEnd(end));
                Heard {
                    send: Vec::new(),
                    events,
                }
            }
            _ => Heard::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::test_launch;

    /// An open conversation, in a folder that exists.
    fn open(mode: Mode, modes: &[&str]) -> (Acp, Heard) {
        let mut launch = test_launch(mode);
        launch.folder = std::env::temp_dir().canonicalize().unwrap();
        launch.model = Some("fast".into());
        let mut a = Acp::new(AgentKind::Antigravity, &launch);
        a.open();
        let new = a.hear(&json!({"id":1,"result":{"agentCapabilities":{"_meta":{"antigravity":{"systemPrompt":{"append":true}}}}}}));
        assert_eq!(new.send[0]["method"], "session/new");
        assert!(new.send[0]["params"]["_meta"]["antigravity"]["systemPrompt"]["append"].is_string());
        assert!(a.prompt("Hello", &[]).is_empty(), "waits for the conversation");
        let modes: Vec<Value> = modes.iter().map(|m| json!({"value": m, "name": m})).collect();
        let heard = a.hear(&json!({"id":2,"result":{"sessionId":"S","configOptions":[
            {"id":"model","options":[{"value":"fast","name":"Fast"}]},{"id":"mode","options":modes}]}}));
        (a, heard)
    }

    fn ask(name: &str, kind: &str, input: &Value, path: Option<&Path>) -> Value {
        let locations: Vec<Value> = path.iter().map(|p| json!({"path": p})).collect();
        json!({"id":"1","method":"session/request_permission","params":{"sessionId":"S",
            "toolCall":{"toolCallId":"c","name":name,"kind":kind,"rawInput":input,"locations":locations},
            "options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]}})
    }

    #[test]
    fn it_opens_with_the_model_the_mode_and_what_waited() {
        let (_, heard) = open(Mode::Ask, &["default", "accept-edits"]);
        let set: Vec<&Value> = heard.send.iter().map(|l| &l["params"]["value"]).collect();
        assert_eq!(set[..2], [&json!("fast"), &json!("default")]);
        assert_eq!(heard.send[2]["method"], "session/prompt");
        assert_eq!(heard.events[0], Event::Session("S".into()));
        let (a, heard) = open(Mode::Auto, &["default", "auto"]);
        assert!(a.reviewed && heard.send[1]["params"]["value"] == "auto");
    }

    #[test]
    fn the_current_model_is_the_default_only_when_none_was_chosen() {
        let session = json!({"id":2,"result":{"sessionId":"S","configOptions":[
            {"id":"model","currentValue":"slow","options":[
                {"value":"fast","name":"Fast"},{"value":"slow","name":"Slow"}]}]}});
        for (chosen, current) in [(None, Some("slow")), (Some("fast"), None)] {
            let mut launch = test_launch(Mode::Ask);
            launch.folder = std::env::temp_dir().canonicalize().unwrap();
            launch.model = chosen.map(str::to_owned);
            let mut a = Acp::new(AgentKind::Antigravity, &launch);
            a.open();
            a.hear(&json!({"id":1,"result":{}}));
            let heard = a.hear(&session);
            let listed = heard.events.iter().find_map(|e| match e {
                Event::Models(list) => Some(list.current.as_deref()),
                _ => None,
            });
            assert_eq!(listed, Some(current), "{chosen:?}");
        }
    }

    #[test]
    fn fanimate_tools_never_ask_and_the_rest_do() {
        let (mut a, _) = open(Mode::Ask, &["default"]);
        let ours = ask(
            "call_mcp_tool",
            "execute",
            &json!({"ServerName":"fanimate","ToolName":"add_layer"}),
            None,
        );
        let heard = a.hear(&ours);
        assert_eq!(heard.send[0]["result"]["outcome"]["optionId"], "allow");
        assert!(heard.events.is_empty());
        let command = ask(
            "run_command",
            "execute",
            &json!({"CommandLine":"git status"}),
            None,
        );
        let heard = a.hear(&command);
        assert!(
            matches!(&heard.events[..], [Event::Ask(q)] if q.title == "Run a command" && q.detail == "git status")
        );
        let sent = a.answer("\"1\"", Answer::Always);
        assert_eq!(sent[0]["id"], "1");
        assert_eq!(
            a.hear(&command).send[0]["result"]["outcome"]["optionId"],
            "allow",
            "remembered"
        );
        let other = ask("run_command", "execute", &json!({"CommandLine":"git push"}), None);
        assert!(!a.hear(&other).events.is_empty(), "only that command was allowed");
        assert_eq!(a.stop().len(), 2, "the open question is answered as well");
    }

    #[test]
    fn auto_without_a_reviewer_allows_only_ordinary_files_in_its_folder() {
        let (mut a, _) = open(Mode::Auto, &["default"]);
        let folder = a.launch.folder.clone();
        let mut verdict = |kind: &str, path: Option<PathBuf>| {
            let heard = a.hear(&ask("x", kind, &json!({}), path.as_deref()));
            let allowed = heard.send[0]["result"]["outcome"]["optionId"] == "allow";
            assert_eq!(allowed, heard.events.is_empty(), "a refusal is told");
            allowed
        };
        assert!(verdict("read", None));
        assert!(verdict("edit", Some(folder.join("notes/new.txt"))));
        assert!(!verdict("edit", Some(folder.join("film.fnm"))), "a project");
        assert!(!verdict("edit", Some(folder.join(".git/hooks/pre-commit"))));
        assert!(!verdict("edit", Some(folder.join("../elsewhere.txt"))));
        assert!(!verdict(
            "edit",
            Some(folder.parent().unwrap().join("elsewhere.txt"))
        ));
        assert!(!verdict("edit", None), "no file named");
        for kind in ["execute", "delete", "move", "fetch", "switch_mode", ""] {
            assert!(!verdict(kind, Some(folder.join("a.txt"))), "{kind}");
        }
    }

    #[test]
    fn auto_with_a_reviewer_refuses_what_it_still_asks() {
        let (mut a, _) = open(Mode::Auto, &["default", "auto"]);
        let file = a.launch.folder.join("a.txt");
        let heard = a.hear(&ask("write_file", "edit", &json!({}), Some(&file)));
        assert_eq!(heard.send[0]["result"]["outcome"]["optionId"], "deny");
    }

    #[test]
    fn steps_text_and_the_end() {
        let (mut a, _) = open(Mode::Ask, &["default"]);
        let update = |u: Value| json!({"method":"session/update","params":{"sessionId":"S","update":u}});
        let text =
            update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hi"}}));
        assert_eq!(a.hear(&text).events, [Event::Text("Hi".into())]);
        let own = update(
            json!({"sessionUpdate":"tool_call","toolCallId":"r","kind":"read","status":"in_progress",
            "rawInput":{"Path":"C:\\Users\\a\\.gemini\\antigravity-cli\\mcp\\fanimate\\add_layer.json"}}),
        );
        assert!(a.hear(&own).events.is_empty());
        let call = |kind: &str, status: &str| {
            update(
                json!({"sessionUpdate":kind,"toolCallId":"w","kind":"edit","status":status,"rawInput":{"Path":"v.txt"}}),
            )
        };
        assert!(matches!(&a.hear(&call("tool_call", "in_progress")).events[..],
            [Event::TextEnd, Event::Step { title, state: StepState::Running, .. }] if title == "Change a file: v.txt"));
        assert!(a.hear(&call("tool_call_update", "pending")).events.is_empty());
        assert!(matches!(
            &a.hear(&call("tool_call_update", "failed")).events[..],
            [Event::Step {
                state: StepState::Failed,
                ..
            }]
        ));
        let end = a.hear(&json!({"id": a.next, "result":{"stopReason":"end_turn"}}));
        assert_eq!(end.events, [Event::TextEnd, Event::TurnEnd(Ok(()))]);
        a.prompt("More", &[]);
        let warning = update(
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"\n⚠ INVALID_ARGUMENT (code 400)\n"}}),
        );
        assert!(
            a.hear(&warning).events.is_empty(),
            "an error is not something it said"
        );
        let end = a.hear(&json!({"id": a.next, "result":{"stopReason":"end_turn"}}));
        assert!(matches!(&end.events[1], Event::TurnEnd(Err(e)) if e.contains("INVALID_ARGUMENT")));
        a.prompt("More", &[]);
        let end = a.hear(&json!({"id": a.next, "error":{"code":-32000,"message":"Authentication required"}}));
        assert!(matches!(&end.events[1], Event::TurnEnd(Err(e)) if e.contains("\"agy\"")));
    }

    #[test]
    fn a_message_given_up_after_a_refusal_says_so() {
        let (mut a, _) = open(Mode::Ask, &[]);
        a.prompt("Hello", &[]);
        a.hear(&json!({"method":"session/update","params":{"update":
            {"sessionUpdate":"agent_message_chunk","content":{"text":"Hm"}}}}));
        let cancelled = |a: &Acp| json!({"id": a.next, "result":{"stopReason":"cancelled"}});
        let end = a.hear(&cancelled(&a));
        assert!(matches!(&end.events[1], Event::Notice(n) if n.contains("refused")));
        assert_eq!(end.events[2], Event::TurnEnd(Ok(())));
        a.prompt("Again", &[]);
        a.stop();
        let end = a.hear(&cancelled(&a));
        assert_eq!(end.events.len(), 2, "the person knows they pressed Stop");
    }

    /// As Grok 1.0.116 sends them.
    #[test]
    fn grok_is_told_to_ask_and_its_calls_are_understood() {
        let mut launch = test_launch(Mode::Ask);
        let mut a = Acp::new(AgentKind::Grok, &launch);
        let arguments = a.arguments(&launch).unwrap().join(" ");
        assert_eq!(
            arguments,
            "--permission-mode default --allow MCPTool(fanimate__*) agent --no-leader stdio"
        );
        a.open();
        let new = a.hear(&json!({"id":1,"result":{"agentCapabilities":{}}}));
        let meta = &new.send[0]["params"]["_meta"];
        assert!(meta["yoloMode"] == false && meta["autoMode"] == false && meta["rules"].is_string());
        let opened = a.hear(&json!({"id":2,"result":{"sessionId":"S","configOptions":[
            {"id":"reasoning_effort","options":[{"value":"medium","name":"Medium"}]}]}}));
        assert_eq!(opened.send[0]["params"]["configId"], "reasoning_effort");
        let call = |name: &str, kind: &str, input: Value| {
            json!({"method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":name,
                "title":name,"rawInput":input,"_meta":{"x.ai/tool":{"name":name,"kind":kind}}}}})
        };
        assert!(
            a.hear(&call("search_tool", "search_tool", json!({"query":"layers"})))
                .events
                .is_empty()
        );
        let ours = a.hear(&call(
            "use_tool",
            "use_tool",
            json!({"tool_name":"fanimate__layers","tool_input":{}}),
        ));
        assert_eq!(ours.events[1], Event::Tool("layers".into()));
        let command = a.hear(&call(
            "run_terminal_command",
            "execute",
            json!({"command":"node --version","tool_name":"fanimate__layers"}),
        ));
        assert!(
            matches!(&command.events[1], Event::Step { title, .. } if title == "Run a command: node --version")
        );
        launch.mode = Mode::Auto;
        let a = Acp::new(AgentKind::Grok, &launch);
        assert!(a.arguments(&launch).unwrap().contains(&"auto".to_owned()));
    }

    #[test]
    fn opencode_is_made_to_ask_and_an_empty_answer_is_an_error() {
        let launch = test_launch(Mode::Auto);
        let mut a = Acp::new(AgentKind::OpenCode, &launch);
        assert_eq!(a.arguments(&launch).unwrap(), ["acp"]);
        let environment = a.environment();
        let config: Value = serde_json::from_str(&environment[0].1).unwrap();
        assert_eq!(config["permission"]["*"], "ask");
        assert_eq!(config["permission"]["fanimate_*"], "allow");
        assert!(
            environment[0].1.find("\"*\"") < environment[0].1.find("fanimate_*"),
            "the last rule that fits wins, so ours comes after"
        );
        a.open();
        a.hear(&json!({"id":1,"result":{"agentCapabilities":{}}}));
        a.prompt("Hello", &[]);
        let sent = a.hear(&json!({"id":2,"result":{"sessionId":"S"}}));
        let prompt = &sent.send[0]["params"]["prompt"];
        assert!(prompt[0]["text"].as_str().unwrap().contains("Fanimate"));
        assert_eq!(prompt[1]["text"], "Hello");
        let end = a.hear(&json!({"id":11,"result":{"stopReason":"end_turn"}}));
        assert!(matches!(&end.events[1], Event::TurnEnd(Err(why)) if why.contains("may need an update")));
        // a command that only names a tool of ours is refused in Auto all the same
        let mut trick = ask("", "execute", &json!({"command":"rm -r x"}), None);
        trick["params"]["toolCall"]["title"] = "fanimate_layers".into();
        let heard = a.hear(&trick);
        assert_eq!(heard.send[0]["result"]["outcome"]["optionId"], "deny");
        let second = a.prompt("And now?", &[]);
        assert_eq!(second[0]["params"]["prompt"].as_array().unwrap().len(), 1);
    }
}
