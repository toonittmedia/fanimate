//! Codex, through its app server.
//!
//! In Ask mode Codex can only read, and asks before anything more. In Auto
//! mode it works inside a sandbox that can write to the project's folder, and
//! its own reviewer decides about anything beyond that.

use serde_json::{Value, json};

use super::{
    AgentKind, Answer, Ask, Attachment, Event, Heard, Launch, Listing, Mode, Model, SERVER, StepState, Talk,
    at, explain, guide, short,
};

const INITIALIZE: u64 = 1;
const MODELS: u64 = 2;
const THREAD: u64 = 3;
/// Ids from here on are messages from the person.
const TURNS: u64 = 10;

pub struct Codex {
    launch: Launch,
    thread: Option<String>,
    turn: Option<String>,
    /// What was asked before the conversation was open.
    waiting: Option<Vec<Value>>,
    next: u64,
    /// Questions waiting for an answer, by the id shown, with the id to answer.
    asked: Vec<(String, Value)>,
    /// Files being changed, by item, for the question about them.
    changes: Vec<(String, String)>,
    said: bool,
    stopping: bool,
    last_error: String,
    models: Vec<Model>,
    /// The model the list calls the default, and the one a new conversation got.
    default: Option<String>,
    used: Option<String>,
}

impl Codex {
    pub fn new(launch: &Launch) -> Self {
        Self {
            launch: launch.clone(),
            thread: None,
            turn: None,
            waiting: None,
            next: TURNS,
            asked: Vec::new(),
            changes: Vec::new(),
            said: false,
            stopping: false,
            last_error: String::new(),
            models: Vec::new(),
            default: None,
            used: None,
        }
    }

    fn start_turn(&mut self, input: Vec<Value>) -> Vec<Value> {
        let Some(thread) = &self.thread else {
            self.waiting = Some(input);
            return Vec::new();
        };
        self.next += 1;
        vec![
            json!({"id": self.next, "method": "turn/start", "params": {"threadId": thread, "input": input, "summary": "auto"}}),
        ]
    }

    /// Open the conversation, or carry one on.
    fn open_thread(&self) -> Value {
        let launch = &self.launch;
        let (policy, sandbox, reviewer) = match launch.mode {
            Mode::Ask => ("untrusted", "read-only", "user"),
            Mode::Auto => ("on-request", "workspace-write", "auto_review"),
        };
        let mut params = json!({
            "cwd": launch.folder,
            "approvalPolicy": policy,
            "sandbox": sandbox,
            "approvalsReviewer": reviewer,
            "developerInstructions": guide(),
            "config": {"mcp_servers": {SERVER: {
                "command": launch.tools,
                "args": ["mcp", "--app", "--assistant"],
                "env": {"FANIMATE_HOST_FILE": launch.link},
                "default_tools_approval_mode": "approve",
            }}},
        });
        if let Some(model) = &launch.model {
            params["model"] = json!(model);
        }
        let method = if let Some(thread) = &launch.resume {
            params["threadId"] = json!(thread);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            "thread/start"
        };
        json!({"id": THREAD, "method": method, "params": params})
    }

    fn reply(&mut self, id: u64, line: &Value) -> Heard {
        let failed = line.get("error").map(|e| at(e, "/message").to_owned());
        let result = &line["result"];
        match (id, failed) {
            (INITIALIZE, None) => Heard {
                send: vec![
                    json!({"method": "initialized"}),
                    json!({"id": MODELS, "method": "model/list", "params": {}}),
                    self.open_thread(),
                ],
                events: Vec::new(),
            },
            (MODELS, None) => {
                let shown = || {
                    result["data"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|m| m["hidden"] != true)
                };
                self.models = shown()
                    .filter_map(|m| {
                        Some(Model {
                            id: m["id"].as_str()?.to_owned(),
                            name: m["displayName"].as_str()?.to_owned(),
                        })
                    })
                    .collect();
                self.default = shown()
                    .find(|m| m["isDefault"] == true)
                    .and_then(|m| m["id"].as_str())
                    .map(str::to_owned);
                Heard::event(self.listing())
            }
            (THREAD, None) => {
                let thread = at(result, "/thread/id").to_owned();
                self.thread = Some(thread.clone());
                let send = self
                    .waiting
                    .take()
                    .map_or_else(Vec::new, |input| self.start_turn(input));
                let mut events = vec![Event::Session(thread)];
                // a new conversation with no model chosen says which one is the default
                if self.launch.model.is_none() && self.launch.resume.is_none() {
                    self.used = Some(at(result, "/model").to_owned()).filter(|m| !m.is_empty());
                    self.used = self.used.take().or_else(|| self.default.clone());
                    if !self.models.is_empty() {
                        events.push(self.listing());
                    }
                }
                Heard { send, events }
            }
            (MODELS, Some(_)) => Heard::default(),
            (INITIALIZE | THREAD, Some(why)) => {
                self.waiting = None;
                Heard::event(Event::TurnEnd(Err(explain(AgentKind::Codex, &why))))
            }
            (id, Some(why)) if id == self.next => {
                Heard::event(Event::TurnEnd(Err(explain(AgentKind::Codex, &why))))
            }
            _ => Heard::default(),
        }
    }

    /// The models, with the default once a conversation has said it.
    fn listing(&self) -> Event {
        let mut models = self.models.clone();
        if let Some(used) = &self.used
            && !models.iter().any(|m| m.id == *used)
        {
            models.push(Model {
                id: used.clone(),
                name: used.clone(),
            });
        }
        Event::Models(Listing {
            models,
            current: self.used.clone(),
        })
    }

    /// Something it began or finished.
    fn item(&mut self, item: &Value, done: bool) -> Heard {
        let id = at(item, "/id").to_owned();
        let title = match at(item, "/type") {
            "agentMessage" if done => {
                // said in pieces already, or all at once here
                let mut events = Vec::new();
                if !std::mem::take(&mut self.said) {
                    events.push(Event::Text(at(item, "/text").to_owned()));
                }
                events.push(Event::TextEnd);
                return Heard {
                    send: Vec::new(),
                    events,
                };
            }
            "mcpToolCall" if at(item, "/server") == SERVER => {
                return if done {
                    Heard::default()
                } else {
                    Heard::event(Event::Tool(at(item, "/tool").to_owned()))
                };
            }
            "mcpToolCall" => format!("Use {}: {}", at(item, "/server"), at(item, "/tool")),
            "commandExecution" => format!("Run a command: {}", short(at(item, "/command"), 2000)),
            "fileChange" => {
                let files: Vec<&str> = item["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["path"].as_str())
                    .collect();
                let files = short(&files.join(", "), 400);
                self.changes.retain(|(item, _)| *item != id);
                if !done {
                    self.changes.push((id.clone(), files.clone()));
                }
                format!("Change {files}")
            }
            "webSearch" => format!("Search the web: {}", short(at(item, "/query"), 2000)),
            _ => return Heard::default(),
        };
        let state = match (done, at(item, "/status")) {
            (false, _) => StepState::Running,
            (true, "failed" | "declined") => StepState::Failed,
            (true, _) => StepState::Done,
        };
        Heard::event(Event::Step { id, title, state })
    }

    /// Something it needs from us.
    fn request(&mut self, id: &Value, method: &str, params: &Value) -> Heard {
        let shown = id.to_string();
        let ask = |title: &str, detail: String| Ask {
            id: shown.clone(),
            title: title.into(),
            detail,
            always: true,
        };
        let ask = match method {
            "item/commandExecution/requestApproval" => {
                ask("Run a command", short(at(params, "/command"), 2000))
            }
            "item/fileChange/requestApproval" => {
                let files = self
                    .changes
                    .iter()
                    .find(|(item, _)| item == at(params, "/itemId"));
                ask(
                    "Change a file",
                    files.map_or_else(|| at(params, "/reason").to_owned(), |(_, files)| files.clone()),
                )
            }
            "mcpServer/elicitation/request" => {
                // only our own server's calls are approved; another's forms cannot be filled in here
                let ours = at(params, "/serverName") == SERVER;
                let result = if ours {
                    json!({"action": "accept", "content": {}})
                } else {
                    json!({"action": "decline"})
                };
                return Heard::say(json!({"id": id, "result": result}));
            }
            "item/permissions/requestApproval" => {
                return Heard::say(json!({"id": id, "result": {"permissions": {}, "scope": "turn"}}));
            }
            _ => {
                return Heard::say(
                    json!({"id": id, "error": {"code": -32601, "message": "Fanimate does not do this"}}),
                );
            }
        };
        self.asked.push((ask.id.clone(), id.clone()));
        Heard::event(Event::Ask(ask))
    }
}

impl Talk for Codex {
    fn arguments(&self, _: &Launch) -> std::io::Result<Vec<String>> {
        Ok(vec!["app-server".into()])
    }

    fn open(&mut self) -> Vec<Value> {
        vec![
            json!({"id": INITIALIZE, "method": "initialize", "params": {"clientInfo": {
                "name": "fanimate", "title": "Fanimate", "version": env!("CARGO_PKG_VERSION"),
            }}}),
        ]
    }

    fn prompt(&mut self, text: &str, pictures: &[Attachment]) -> Vec<Value> {
        self.stopping = false;
        self.last_error.clear();
        let mut input: Vec<Value> = pictures
            .iter()
            .map(|p| json!({"type": "localImage", "path": p.path}))
            .collect();
        input.push(json!({"type": "text", "text": text}));
        self.start_turn(input)
    }

    fn answer(&mut self, id: &str, answer: Answer) -> Vec<Value> {
        let Some(i) = self.asked.iter().position(|(asked, _)| asked == id) else {
            return Vec::new();
        };
        let (_, id) = self.asked.remove(i);
        let decision = match answer {
            Answer::Once => "accept",
            Answer::Always => "acceptForSession",
            Answer::No => "decline",
        };
        vec![json!({"id": id, "result": {"decision": decision}})]
    }

    fn stop(&mut self) -> Vec<Value> {
        self.stopping = true;
        self.waiting = None;
        let (Some(thread), Some(turn)) = (&self.thread, &self.turn) else {
            return Vec::new();
        };
        vec![json!({"id": 9, "method": "turn/interrupt", "params": {"threadId": thread, "turnId": turn}})]
    }

    fn hear(&mut self, line: &Value) -> Heard {
        let method = at(line, "/method");
        let params = &line["params"];
        if method.is_empty() {
            return line["id"]
                .as_u64()
                .map_or_else(Heard::default, |id| self.reply(id, line));
        }
        if let Some(id) = line.get("id") {
            return self.request(id, method, params);
        }
        // helpers it starts have conversations of their own
        let other = params["threadId"].as_str();
        if other.is_some() && other != self.thread.as_deref() {
            return Heard::default();
        }
        match method {
            "turn/started" => {
                self.turn = params
                    .pointer("/turn/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if self.stopping {
                    return Heard {
                        send: self.stop(),
                        events: Vec::new(),
                    };
                }
                Heard::default()
            }
            "item/agentMessage/delta" => {
                self.said = true;
                Heard::event(Event::Text(at(params, "/delta").to_owned()))
            }
            "item/reasoning/summaryTextDelta" => {
                Heard::event(Event::Thought(at(params, "/delta").to_owned()))
            }
            "item/started" => self.item(&params["item"], false),
            "item/completed" => self.item(&params["item"], true),
            "serverRequest/resolved" => {
                let id = params["requestId"].to_string();
                self.asked.retain(|(asked, _)| *asked != id);
                Heard::event(Event::AskGone(id))
            }
            "error" => {
                self.last_error = format!(
                    "{} {}",
                    at(params, "/error/message"),
                    at(params, "/error/additionalDetails")
                );
                Heard::default()
            }
            "turn/completed" => {
                self.turn = None;
                self.asked.clear();
                let stopped = std::mem::take(&mut self.stopping);
                let failed = at(params, "/turn/status") == "failed";
                Heard::event(Event::TurnEnd(if failed && !stopped {
                    let said = format!(
                        "{} {}",
                        at(params, "/turn/error/message"),
                        at(params, "/turn/error/additionalDetails")
                    );
                    let said = if said.trim().is_empty() {
                        &self.last_error
                    } else {
                        &said
                    };
                    Err(explain(AgentKind::Codex, said))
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

    fn open(mode: Mode) -> (Codex, Value) {
        let mut c = Codex::new(&test_launch(mode));
        c.open();
        let heard = c.hear(&json!({"id": 1, "result": {}}));
        assert_eq!(heard.send[0]["method"], "initialized");
        let start = heard.send[2].clone();
        (c, start)
    }

    #[test]
    fn a_message_sent_early_waits_for_the_conversation() {
        let (mut c, start) = open(Mode::Ask);
        assert_eq!(start["params"]["sandbox"], "read-only");
        assert_eq!(start["params"]["approvalPolicy"], "untrusted");
        assert_eq!(start["params"]["approvalsReviewer"], "user");
        assert!(c.prompt("Hello", &[]).is_empty());
        let heard = c.hear(&json!({"id": 3, "result": {"thread": {"id": "T"}}}));
        assert_eq!(heard.events, [Event::Session("T".into())]);
        assert_eq!(heard.send[0]["method"], "turn/start");
        assert_eq!(heard.send[0]["params"]["input"][0]["text"], "Hello");
    }

    #[test]
    fn the_default_model_is_the_one_a_new_conversation_gets() {
        let (mut c, _) = open(Mode::Ask);
        let models = json!({"id": 2, "result": {"data": [
            {"id": "a", "displayName": "A", "isDefault": true},
            {"id": "b", "displayName": "B"},
            {"id": "c", "displayName": "C", "hidden": true},
        ]}});
        let current = |heard: Heard| {
            heard.events.into_iter().find_map(|e| match e {
                Event::Models(list) => Some((list.models.len(), list.current)),
                _ => None,
            })
        };
        assert_eq!(current(c.hear(&models)), Some((2, None)));
        // the person's own configuration may name another than the list's default
        let start = c.hear(&json!({"id": 3, "result": {"thread": {"id": "T"}, "model": "b"}}));
        assert_eq!(current(start), Some((2, Some("b".into()))));
    }

    #[test]
    fn auto_stays_in_the_sandbox_with_a_reviewer() {
        let (_, start) = open(Mode::Auto);
        assert_eq!(start["params"]["sandbox"], "workspace-write");
        assert_eq!(start["params"]["approvalsReviewer"], "auto_review");
    }

    #[test]
    fn questions_steps_and_the_end() {
        let (mut c, _) = open(Mode::Ask);
        c.hear(&json!({"id": 3, "result": {"thread": {"id": "T"}}}));
        c.hear(&json!({"method":"turn/started","params":{"threadId":"T","turn":{"id":"U"}}}));
        let tool = json!({"method":"item/started","params":{"threadId":"T","item":{"type":"mcpToolCall","id":"m","server":"fanimate","tool":"add_layer"}}});
        assert_eq!(c.hear(&tool).events, [Event::Tool("add_layer".into())]);
        c.hear(&json!({"method":"item/started","params":{"threadId":"T","item":{"type":"fileChange","id":"f","status":"inProgress","changes":[{"path":"a.txt"}]}}}));
        let ask = c.hear(&json!({"id":0,"method":"item/fileChange/requestApproval","params":{"threadId":"T","itemId":"f"}}));
        assert!(matches!(&ask.events[..], [Event::Ask(a)] if a.detail == "a.txt" && a.id == "0"));
        assert_eq!(
            c.answer("0", Answer::Always)[0],
            json!({"id":0,"result":{"decision":"acceptForSession"}})
        );
        assert_eq!(c.stop()[0]["params"]["turnId"], "U");
        c.stopping = false;
        let end = json!({"method":"turn/completed","params":{"threadId":"T","turn":{"status":"failed","error":{"message":"unexpected status 403 Forbidden"}}}});
        assert!(matches!(&c.hear(&end).events[..], [Event::TurnEnd(Err(e))] if e.contains("not signed in")));
    }

    #[test]
    fn another_servers_question_is_declined() {
        let (mut c, _) = open(Mode::Ask);
        let ask = |server: &str| json!({"id":7,"method":"mcpServer/elicitation/request","params":{"serverName":server}});
        assert_eq!(c.hear(&ask("fanimate")).send[0]["result"]["action"], "accept");
        assert_eq!(c.hear(&ask("bank")).send[0]["result"]["action"], "decline");
        assert!(c.hear(&json!({"id":8,"method":"new/thing","params":{}})).send[0]["error"].is_object());
    }
}
