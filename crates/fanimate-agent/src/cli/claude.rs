//! Claude Code, in its streaming JSON mode.
//!
//! In Ask mode Claude Code sends each thing it may not do by itself as a
//! question. In Auto mode its own safety check decides, and whatever that
//! would still ask about is refused.

use serde_json::{Value, json};

use super::{
    AgentKind, Answer, Ask, Attachment, Event, Heard, Launch, Listing, Mode, Model, SERVER, StepState, Talk,
    at, explain, guide, short,
};

/// Tools that only make sense in Claude Code's own window.
const NOT_HERE: &str = "AskUserQuestion,EnterPlanMode,ExitPlanMode";
/// What it gets besides Fanimate's tools. Everything named here is read by the
/// model before it answers, so the list is short.
const TOOLS: &str = "Bash,PowerShell,Read,Write,Edit,Glob,Grep,WebFetch,WebSearch,ToolSearch";
/// What always asks in Ask mode, whatever its own settings allow and however
/// harmless it looks to Claude Code.
const ALWAYS_ASKS: [&str; 6] = ["Bash", "PowerShell", "Write", "Edit", "NotebookEdit", "WebFetch"];
/// Tools that are its own housekeeping, which a person need not read about.
const QUIET: [&str; 6] = [
    "ToolSearch",
    "TodoWrite",
    "TaskCreate",
    "TaskUpdate",
    "TaskList",
    "TaskGet",
];

pub struct Claude {
    /// Questions waiting for an answer: id, input, what "always" remembers.
    asked: Vec<(String, Value, String)>,
    /// What the person allowed for the rest of the conversation.
    always: Vec<String>,
    /// Steps outside Fanimate that are running: id and title.
    steps: Vec<(String, String)>,
    /// Whether the message being said has arrived in pieces.
    streamed: bool,
    stopping: bool,
    requests: u32,
    /// Whether a model was chosen, so the one in use says nothing about the default.
    chose: bool,
    /// The list, kept while Claude Code is asked which model it applies.
    listed: Option<Listed>,
}

struct Listed {
    request: String,
    models: Vec<Model>,
    /// The model id behind each entry of the list.
    resolved: Vec<String>,
    /// The id behind the entry called the default.
    default: String,
}

impl Listed {
    /// Read the list an `initialize` answer carries. Its "default" entry is
    /// another name for one of the others, so it is not one of the choices.
    fn read(models: &Value) -> Option<Self> {
        let mut listed = Self {
            request: String::new(),
            models: Vec::new(),
            resolved: Vec::new(),
            default: String::new(),
        };
        for m in models.as_array().into_iter().flatten() {
            let (Some(id), Some(name)) = (m["value"].as_str(), m["displayName"].as_str()) else {
                continue;
            };
            let resolved = m["resolvedModel"].as_str().unwrap_or(id);
            if id == "default" {
                resolved.clone_into(&mut listed.default);
                continue;
            }
            listed.models.push(Model {
                id: id.to_owned(),
                name: name.to_owned(),
            });
            listed.resolved.push(resolved.to_owned());
        }
        (!listed.models.is_empty()).then_some(listed)
    }

    /// The list, with the entry for the model in use.
    fn using(mut self, model: &str) -> Listing {
        // "opus" may be written "opus[1m]" once applied
        let base = |id: &str| id.split('[').next().unwrap_or("").to_owned();
        let found = self
            .resolved
            .iter()
            .position(|r| r == model)
            .or_else(|| self.resolved.iter().position(|r| base(r) == base(model)));
        let current = match found {
            Some(i) => Some(self.models[i].id.clone()),
            None if model.is_empty() => None,
            None => {
                self.models.push(Model {
                    id: model.to_owned(),
                    name: model.to_owned(),
                });
                Some(model.to_owned())
            }
        };
        Listing {
            models: self.models,
            current,
        }
    }
}

impl Claude {
    pub fn new(launch: &Launch) -> Self {
        Self {
            asked: Vec::new(),
            always: Vec::new(),
            steps: Vec::new(),
            streamed: false,
            stopping: false,
            requests: 0,
            chose: launch.model.is_some(),
            listed: None,
        }
    }

    fn request(&mut self, request: Value) -> Value {
        self.requests += 1;
        json!({
            "type": "control_request",
            "request_id": format!("fanimate-{}", self.requests),
            "request": request,
        })
    }

    /// What an answer to one of Fanimate's requests says about models.
    fn models(&mut self, response: &Value) -> Heard {
        if let Some(mut listed) = Listed::read(&response["response"]["models"]) {
            let list = |models| {
                Event::Models(Listing {
                    models,
                    current: None,
                })
            };
            if self.chose {
                return Heard::event(list(listed.models));
            }
            // the person's own settings may name another model than the list's default
            let shown = list(listed.models.clone());
            let ask = self.request(json!({"subtype": "get_settings"}));
            at(&ask, "/request_id").clone_into(&mut listed.request);
            self.listed = Some(listed);
            return Heard {
                send: vec![ask],
                events: vec![shown],
            };
        }
        match self.listed.take() {
            Some(listed) if at(response, "/request_id") == listed.request => {
                // one too old to say is taken at its list's word
                let model = match at(response, "/response/applied/model") {
                    "" => listed.default.clone(),
                    applied => applied.to_owned(),
                };
                Heard::event(Event::Models(listed.using(&model)))
            }
            other => {
                self.listed = other;
                Heard::default()
            }
        }
    }

    /// A whole message: what it calls, and text that was not streamed.
    fn message(&mut self, message: &Value) -> Vec<Event> {
        let mut events = Vec::new();
        let streamed = std::mem::take(&mut self.streamed);
        // a message Claude Code made up itself is an error, told at the end
        let own = at(message, "/model") == "<synthetic>";
        for block in message["content"].as_array().into_iter().flatten() {
            match at(block, "/type") {
                "text" if !streamed && !own => {
                    events.push(Event::Text(at(block, "/text").to_owned()));
                    events.push(Event::TextEnd);
                }
                "tool_use" => {
                    let name = at(block, "/name");
                    if let Some(tool) = fanimate_tool(name) {
                        events.push(Event::Tool(tool.to_owned()));
                    } else if !QUIET.contains(&name) {
                        let (id, title) = (at(block, "/id").to_owned(), step(name, &block["input"]));
                        self.steps.push((id.clone(), title.clone()));
                        events.push(Event::Step {
                            id,
                            title,
                            state: StepState::Running,
                        });
                    }
                }
                _ => {}
            }
        }
        events
    }

    /// The results of what it called.
    fn results(&mut self, message: &Value) -> Vec<Event> {
        let mut events = Vec::new();
        for block in message["content"].as_array().into_iter().flatten() {
            let id = at(block, "/tool_use_id");
            if let Some(i) = self.steps.iter().position(|(step, _)| step == id) {
                let (id, title) = self.steps.remove(i);
                let failed = block["is_error"].as_bool().unwrap_or(false);
                events.push(Event::Step {
                    id,
                    title,
                    state: if failed {
                        StepState::Failed
                    } else {
                        StepState::Done
                    },
                });
            }
        }
        events
    }
}

/// The Fanimate tool behind the name Claude Code gives it.
fn fanimate_tool(name: &str) -> Option<&str> {
    name.strip_prefix("mcp__")?
        .strip_prefix(SERVER)?
        .strip_prefix("__")
}

/// What a tool does, for a person.
fn step(name: &str, input: &Value) -> String {
    let what = |key: &str| short(input[key].as_str().unwrap_or(""), 2000);
    match name {
        "Bash" | "PowerShell" => format!("Run a command: {}", what("command")),
        "Read" => format!("Read {}", what("file_path")),
        "Write" => format!("Write {}", what("file_path")),
        "Edit" | "MultiEdit" => format!("Change {}", what("file_path")),
        "Glob" | "Grep" => format!("Look for {}", what("pattern")),
        "WebFetch" => format!("Open {}", what("url")),
        "WebSearch" => format!("Search the web: {}", what("query")),
        "Agent" | "Task" => format!("Hand over a task: {}", what("description")),
        other => format!("Use {}", other.trim_start_matches("mcp__").replace("__", ": ")),
    }
}

/// The question itself, in two parts.
fn question(name: &str, input: &Value) -> (String, String) {
    let what = |key: &str| short(input[key].as_str().unwrap_or(""), 2000);
    match name {
        "Bash" | "PowerShell" => ("Run a command".into(), what("command")),
        "Read" => ("Read a file".into(), what("file_path")),
        "Write" | "Edit" | "MultiEdit" => ("Change a file".into(), what("file_path")),
        "WebFetch" => ("Open a web page".into(), what("url")),
        "WebSearch" => ("Search the web".into(), what("query")),
        _ => ("Use another tool".into(), step(name, input)),
    }
}

impl Talk for Claude {
    fn arguments(&self, launch: &Launch) -> std::io::Result<Vec<String>> {
        let config = launch.files.join("claude-tools.json");
        let servers = json!({"mcpServers": {SERVER: {
            "command": launch.tools,
            "args": ["mcp", "--app", "--assistant"],
            "env": {"FANIMATE_HOST_FILE": launch.link},
        }}});
        std::fs::write(&config, servers.to_string())?;
        let instructions = launch.files.join("claude-guide.txt");
        std::fs::write(&instructions, guide())?;
        let mut args: Vec<String> = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--strict-mcp-config",
            // The folder of a project someone sent must not bring settings, and so commands, with it.
            "--setting-sources",
            "user",
            "--disallowedTools",
            NOT_HERE,
            "--tools",
            TOOLS,
            "--disable-slash-commands",
            "--effort",
            "medium",
            // what it is thinking, in words a person can follow
            "--thinking-display",
            "summarized",
        ]
        .map(str::to_owned)
        .into();
        args.push(format!("--mcp-config={}", config.display()));
        args.push(format!("--append-system-prompt-file={}", instructions.display()));
        args.push(format!("--allowedTools=mcp__{SERVER}"));
        let mode: &[&str] = match launch.mode {
            Mode::Ask => &[
                "--permission-mode",
                "default",
                "--permission-prompt-tool",
                "stdio",
            ],
            Mode::Auto => &["--permission-mode", "auto", "--permission-prompts", "none"],
        };
        args.extend(mode.iter().map(|a| (*a).to_owned()));
        // Its hooks and notes are about other work, and the person waits while they load.
        let mut settings = json!({
            "disableAllHooks": true,
            "autoMemoryEnabled": false,
            "claudeMdExcludes": ["**/CLAUDE.md", "**/CLAUDE.local.md"],
        });
        if launch.mode == Mode::Ask {
            // a rule that asks wins over any that allows
            settings["permissions"] = json!({"ask": ALWAYS_ASKS});
        }
        let file = launch.files.join("claude-settings.json");
        std::fs::write(&file, settings.to_string())?;
        args.push(format!("--settings={}", file.display()));
        if let Some(model) = &launch.model {
            args.push(format!("--model={model}"));
        }
        if let Some(session) = &launch.resume {
            args.push(format!("--resume={session}"));
        }
        Ok(args)
    }

    fn open(&mut self) -> Vec<Value> {
        vec![self.request(json!({"subtype": "initialize", "hooks": null}))]
    }

    fn prompt(&mut self, text: &str, pictures: &[Attachment]) -> Vec<Value> {
        self.stopping = false;
        let mut content: Vec<Value> = pictures
            .iter()
            .map(|p| {
                json!({"type": "image", "source": {"type": "base64", "media_type": p.mime, "data": p.data}})
            })
            .collect();
        content.push(json!({"type": "text", "text": text}));
        vec![json!({
            "type": "user",
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": null,
            "session_id": "",
        })]
    }

    fn answer(&mut self, id: &str, answer: Answer) -> Vec<Value> {
        let Some(i) = self.asked.iter().position(|(asked, ..)| asked == id) else {
            return Vec::new();
        };
        let (id, input, key) = self.asked.remove(i);
        if answer == Answer::Always {
            self.always.push(key);
        }
        let response = match answer {
            Answer::No => {
                json!({"behavior": "deny", "message": "The user said no. Do not try it another way; go on without it, or say what you need."})
            }
            Answer::Once | Answer::Always => json!({"behavior": "allow", "updatedInput": input}),
        };
        vec![json!({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": id, "response": response},
        })]
    }

    fn stop(&mut self) -> Vec<Value> {
        self.stopping = true;
        vec![self.request(json!({"subtype": "interrupt"}))]
    }

    fn hear(&mut self, line: &Value) -> Heard {
        // what a helper it started says is not said to the person
        let helper = line["parent_tool_use_id"].is_string();
        match at(line, "/type") {
            "control_response" => self.models(&line["response"]),
            "system" if at(line, "/subtype") == "init" => {
                let mut heard = Heard::event(Event::Session(at(line, "/session_id").to_owned()));
                let failed = line["mcp_servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|s| s["name"] == SERVER && s["status"] == "failed");
                if failed {
                    heard.events.push(Event::Notice(
                        "Claude Code could not reach Fanimate's tools, so it cannot change the project."
                            .into(),
                    ));
                }
                heard
            }
            "stream_event" if !helper => match at(line, "/event/type") {
                "content_block_delta" if at(line, "/event/delta/type") == "text_delta" => {
                    self.streamed = true;
                    Heard::event(Event::Text(at(line, "/event/delta/text").to_owned()))
                }
                "content_block_delta" if !at(line, "/event/delta/thinking").is_empty() => {
                    Heard::event(Event::Thought(at(line, "/event/delta/thinking").to_owned()))
                }
                "message_stop" => Heard::event(Event::TextEnd),
                _ => Heard::default(),
            },
            "assistant" if !helper => Heard {
                send: Vec::new(),
                events: self.message(&line["message"]),
            },
            "user" if !helper => Heard {
                send: Vec::new(),
                events: self.results(&line["message"]),
            },
            "control_request" => {
                let id = at(line, "/request_id").to_owned();
                let request = &line["request"];
                if request["subtype"] != "can_use_tool" {
                    return Heard::say(json!({
                        "type": "control_response",
                        "response": {"subtype": "error", "request_id": id, "error": "Fanimate does not do this"},
                    }));
                }
                let (title, detail) = question(at(request, "/tool_name"), &request["input"]);
                // Remembered here and only for this conversation: Fanimate does not
                // write into the person's settings.
                let key = format!("{}\n{title}\n{detail}", at(request, "/tool_name"));
                let input = request["input"].clone();
                self.asked.push((id.clone(), input, key.clone()));
                if self.always.contains(&key) {
                    return Heard {
                        send: self.answer(&id, Answer::Once),
                        events: Vec::new(),
                    };
                }
                Heard::event(Event::Ask(Ask {
                    id,
                    title,
                    detail,
                    always: true,
                }))
            }
            "control_cancel_request" => {
                let id = at(line, "/request_id");
                self.asked.retain(|(asked, ..)| asked != id);
                Heard::event(Event::AskGone(id.to_owned()))
            }
            "result" => {
                self.steps.clear();
                self.asked.clear();
                let failed = line["is_error"].as_bool().unwrap_or(false) || at(line, "/subtype") != "success";
                let stopped = std::mem::take(&mut self.stopping);
                Heard::event(Event::TurnEnd(if failed && !stopped {
                    let said = match at(line, "/result") {
                        "" => at(line, "/errors/0"),
                        said => said,
                    };
                    Err(explain(AgentKind::Claude, said))
                } else {
                    Ok(())
                }))
            }
            _ => Heard::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::test_launch;

    fn claude() -> Claude {
        Claude::new(&test_launch(Mode::Ask))
    }

    fn listed() -> Value {
        json!({"type": "control_response", "response": {"request_id": "fanimate-1", "response": {"models": [
            {"value": "default", "resolvedModel": "m-opus", "displayName": "Default (recommended)"},
            {"value": "opus", "resolvedModel": "m-opus", "displayName": "Opus"},
            {"value": "sonnet", "resolvedModel": "m-sonnet", "displayName": "Sonnet"},
        ]}}})
    }

    fn listing(heard: &Heard) -> &Listing {
        match &heard.events[..] {
            [Event::Models(list)] => list,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_model_in_use_is_the_one_claude_code_applies() {
        let mut a = claude();
        a.open();
        let heard = a.hear(&listed());
        assert_eq!(listing(&heard).models.len(), 2, "no entry that only says default");
        assert_eq!(listing(&heard).current, None, "not known yet");
        let request = &heard.send[0];
        assert_eq!(request["request"]["subtype"], "get_settings");
        let answer = |model: &str| {
            json!({"type": "control_response", "response": {
                "request_id": request["request_id"], "response": {"applied": {"model": model}}}})
        };
        let heard = a.hear(&answer("m-sonnet"));
        assert_eq!(listing(&heard).current.as_deref(), Some("sonnet"));

        // one the list does not have is still named, as Claude Code names it
        let mut a = claude();
        a.open();
        let request = a.hear(&listed()).send[0]["request_id"].clone();
        let heard = a.hear(&json!({"type": "control_response", "response": {
            "request_id": request, "response": {"applied": {"model": "m-own"}}}}));
        assert_eq!(listing(&heard).current.as_deref(), Some("m-own"));

        // one too old to answer: the list's own default
        let mut a = claude();
        a.open();
        let request = a.hear(&listed()).send[0]["request_id"].clone();
        let heard = a.hear(&json!({"type": "control_response", "response": {
            "subtype": "error", "request_id": request, "error": "unknown"}}));
        assert_eq!(listing(&heard).current.as_deref(), Some("opus"));
    }

    #[test]
    fn a_chosen_model_says_nothing_about_the_default() {
        let mut launch = test_launch(Mode::Ask);
        launch.model = Some("sonnet".into());
        let mut a = Claude::new(&launch);
        a.open();
        let heard = a.hear(&listed());
        assert!(heard.send.is_empty());
        assert_eq!(listing(&heard).current, None);
    }

    #[test]
    fn auto_never_asks_and_ask_always_does() {
        let mut launch = test_launch(Mode::Auto);
        launch.model = Some("haiku".into());
        launch.resume = Some("abc".into());
        let args = claude().arguments(&launch).unwrap().join(" ");
        assert!(args.contains("--permission-mode auto --permission-prompts none"));
        assert!(args.contains("--model=haiku --resume=abc"));
        let args = claude().arguments(&test_launch(Mode::Ask)).unwrap().join(" ");
        assert!(args.contains("--permission-mode default --permission-prompt-tool stdio"));
        assert!(
            args.contains("--settings="),
            "commands ask even when its own settings allow them"
        );
        assert!(
            args.contains("--setting-sources user"),
            "a project folder brings no settings"
        );
        assert!(!args.contains("bypass") && !args.contains("dangerously"));
    }

    #[test]
    fn a_reply_streams_and_is_not_said_twice() {
        let mut c = claude();
        let delta = json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}},"parent_tool_use_id":null});
        assert_eq!(c.hear(&delta).events, [Event::Text("Hi".into())]);
        let whole = json!({"type":"assistant","message":{"model":"claude-haiku-5-5","content":[{"type":"text","text":"Hi"}]},"parent_tool_use_id":null});
        assert!(c.hear(&whole).events.is_empty());
        assert_eq!(
            c.hear(&whole).events,
            [Event::Text("Hi".into()), Event::TextEnd],
            "one that was not streamed is"
        );
        let helper = json!({"type":"assistant","message":{"content":[{"type":"text","text":"x"}]},"parent_tool_use_id":"t"});
        assert!(c.hear(&helper).events.is_empty());
        let end = json!({"type":"result","subtype":"success","is_error":false,"result":"Hi"});
        assert_eq!(c.hear(&end).events, [Event::TurnEnd(Ok(()))]);
    }

    #[test]
    fn fanimate_tools_and_other_steps_are_told_apart() {
        let mut c = claude();
        let calls = json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"a","name":"ToolSearch","input":{}},
            {"type":"tool_use","id":"b","name":"mcp__fanimate__add_layer","input":{"kind":"vector"}},
            {"type":"tool_use","id":"c","name":"Bash","input":{"command":"ls"}}]},"parent_tool_use_id":null});
        let step = |state| Event::Step {
            id: "c".into(),
            title: "Run a command: ls".into(),
            state,
        };
        assert_eq!(
            c.hear(&calls).events,
            [Event::Tool("add_layer".into()), step(StepState::Running)]
        );
        let results = json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"b","content":"1"},
            {"type":"tool_result","tool_use_id":"c","is_error":true,"content":"no"}]},"parent_tool_use_id":null});
        assert_eq!(c.hear(&results).events, [step(StepState::Failed)]);
    }

    #[test]
    fn a_question_is_answered_once_for_this_conversation_only() {
        let mut c = claude();
        let ask = |id: &str, command: &str| {
            json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool","tool_name":"Bash",
                "input":{"command":command}}})
        };
        assert_eq!(
            c.hear(&ask("r", "node -v")).events,
            [Event::Ask(Ask {
                id: "r".into(),
                title: "Run a command".into(),
                detail: "node -v".into(),
                always: true
            })]
        );
        let sent = c.answer("r", Answer::Always);
        let response = &sent[0]["response"]["response"];
        assert_eq!(response["behavior"], "allow");
        assert_eq!(response["updatedInput"]["command"], "node -v");
        assert!(
            response["updatedPermissions"].is_null(),
            "nothing goes into Claude Code's settings"
        );
        assert!(c.answer("r", Answer::Once).is_empty(), "answered already");
        let again = c.hear(&ask("s", "node -v"));
        assert!(again.events.is_empty() && again.send[0]["response"]["response"]["behavior"] == "allow");
        assert!(
            !c.hear(&ask("t", "node x.js")).events.is_empty(),
            "another command asks"
        );
        assert_eq!(
            c.answer("t", Answer::No)[0]["response"]["response"]["behavior"],
            "deny"
        );
    }

    #[test]
    fn stopping_is_not_an_error_and_a_failure_is() {
        let mut c = claude();
        let end = json!({"type":"result","subtype":"error_during_execution","is_error":true});
        c.stop();
        assert_eq!(c.hear(&end).events, [Event::TurnEnd(Ok(()))]);
        let login = json!({"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"});
        let events = c.hear(&login).events;
        assert!(
            matches!(&events[..], [Event::TurnEnd(Err(e))] if e.contains("sign in")),
            "{events:?}"
        );
    }
}
