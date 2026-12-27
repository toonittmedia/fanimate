//! The agents installed on this computer, run for the Assistant panel.
//!
//! One agent runs per conversation and stays alive between messages, so only
//! the first answer waits for it to start (and it is started as soon as the
//! person begins to type). Changing the model or the mode starts it again on
//! the same conversation. It reaches the project only through a private link
//! (`host.rs`), and is refused once the person has pressed Stop.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use fanimate_agent::cli::{
    self, AgentKind, Answer, Ask, Event, Launch, Listing, Mode, Program, Session, StepState,
};

use super::{Assistant, Entry, Message, Picture, host};
use crate::app::Shell;
use serde::{Deserialize, Serialize};

/// How long an agent gets to stop by itself before it is ended.
const STOP_WITHIN: Duration = Duration::from_secs(6);

/// How much of a conversation is told to an agent that joins it.
const RECAP: usize = 6000;

/// What a row of the work says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// What it was thinking.
    Thought,
    /// What it looked at in the project.
    Look,
    /// What it did outside Fanimate.
    Outside,
}

/// One row of the work on a message: a thought, a look or a step outside.
pub struct StepRow {
    pub(super) id: String,
    /// Whether the person has opened it to read all of it.
    pub open: bool,
    pub title: String,
    pub state: StepState,
    pub kind: StepKind,
    /// What it saw.
    pub picture: Option<Picture>,
}

/// The line over an answer: how long it took, and whether its rows show.
pub struct Work {
    started: Instant,
    /// Whole seconds, once it is over.
    pub took: Option<u64>,
    pub open: bool,
}

impl Work {
    /// Work of an earlier conversation.
    pub(super) fn over(took: u64) -> Self {
        Self {
            started: Instant::now(),
            took: Some(took),
            open: false,
        }
    }
}

/// A length of time as people say it: "8s", "1m 20s".
pub fn length(seconds: u64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s}s"),
        (m, 0) => format!("{m}m"),
        (m, s) => format!("{m}m {s}s"),
    }
}

/// A question and what was answered.
pub struct Question {
    pub ask: Ask,
    pub answer: Option<Answer>,
    /// The agent stopped waiting for it.
    pub gone: bool,
}

/// The agents found on this computer.
#[derive(Default)]
pub struct Installed {
    pub found: Vec<(AgentKind, Program)>,
    search: Option<Receiver<Vec<(AgentKind, Program)>>>,
    searched: bool,
}

impl Installed {
    pub fn kinds(&self) -> Vec<AgentKind> {
        self.found.iter().map(|(kind, _)| *kind).collect()
    }

    /// Whether the first search is over.
    pub fn known(&self) -> bool {
        self.searched && self.search.is_none()
    }

    fn program(&self, kind: AgentKind) -> Option<&Program> {
        self.found.iter().find(|(k, _)| *k == kind).map(|(_, p)| p)
    }

    /// Look on a thread, the first time and whenever `again` is asked for.
    pub fn look(&mut self, ctx: &egui::Context, again: bool) {
        if let Some(search) = &self.search {
            match search.try_recv() {
                Ok(found) => {
                    self.found = found;
                    self.search = None;
                }
                Err(TryRecvError::Disconnected) => self.search = None,
                Err(TryRecvError::Empty) => {}
            }
            return;
        }
        if self.searched && !again {
            return;
        }
        self.searched = true;
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new()
            .name("fanimate-find-agents".into())
            .spawn(move || {
                let found = AgentKind::ALL
                    .into_iter()
                    .filter_map(|kind| Some((kind, cli::find(kind)?)))
                    .collect();
                let _ = tx.send(found);
                ctx.request_repaint();
            });
        self.search = started.is_ok().then_some(rx);
    }
}

/// How long an agent gets to say which models it has.
const LIST_WITHIN: Duration = Duration::from_secs(45);

/// Where reading an agent's model list stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListState {
    Loading,
    Loaded,
    Failed,
}

/// What one agent answered, or nothing when it could not.
type ListReply = (AgentKind, Option<Listing>);

/// The model lists, asked for once a run so the menu can name the model
/// before the first message.
pub struct ModelLists {
    state: HashMap<AgentKind, ListState>,
    done: (Sender<ListReply>, Receiver<ListReply>),
}

impl Default for ModelLists {
    fn default() -> Self {
        Self {
            state: HashMap::new(),
            done: mpsc::channel(),
        }
    }
}

impl ModelLists {
    pub fn state(&self, kind: AgentKind) -> Option<ListState> {
        self.state.get(&kind).copied()
    }

    /// Ask again for the ones that could not be read.
    pub fn retry(&mut self) {
        self.state.retain(|_, state| *state != ListState::Failed);
    }

    /// Ask on a thread, unless this agent was asked already.
    fn ask(&mut self, kind: AgentKind, ask: impl FnOnce() -> Option<Listing> + Send + 'static) {
        if self.state.contains_key(&kind) {
            return;
        }
        let done = self.done.0.clone();
        let started = std::thread::Builder::new()
            .name("fanimate-agent-models".into())
            .spawn(move || {
                let _ = done.send((kind, ask()));
            });
        let state = if started.is_ok() {
            ListState::Loading
        } else {
            ListState::Failed
        };
        self.state.insert(kind, state);
    }

    /// The lists that have arrived.
    fn take(&mut self) -> Vec<(AgentKind, Listing)> {
        let mut lists = Vec::new();
        while let Ok((kind, list)) = self.done.1.try_recv() {
            let list = list.filter(|list| !list.models.is_empty());
            let state = if list.is_some() {
                ListState::Loaded
            } else {
                ListState::Failed
            };
            self.state.insert(kind, state);
            lists.extend(list.map(|list| (kind, list)));
        }
        lists
    }
}

/// Read the model list of every agent that is installed and allowed. An agent
/// the person has not allowed is not started.
pub fn load_models(ctx: &egui::Context, shell: &mut Shell) {
    if !shell.policy().network_allowed() || super::unavailable(shell).is_some() {
        return;
    }
    let wanted: Vec<(AgentKind, Program)> = shell
        .assistant
        .installed
        .found
        .iter()
        .filter(|(kind, _)| shell.ai.agent_allowed(*kind) && shell.assistant.lists.state(*kind).is_none())
        .cloned()
        .collect();
    let Some(base) = crate::data::dir().map(|dir| dir.join("assistant")) else {
        return;
    };
    for (kind, program) in wanted {
        let launch = Launch {
            program,
            folder: base.join("work"),
            // its own, so it never rewrites what a running agent is reading
            files: base.join("models"),
            tools: super::cli_path().unwrap_or_else(|| "fanimate-cli".into()),
            // no link is written here: listing models cannot reach a project
            link: base.join("models").join("no-link.json"),
            model: None,
            mode: Mode::Ask,
            resume: None,
        };
        let repaint = ctx.clone();
        shell.assistant.lists.ask(kind, move || {
            let list = cli::list_models(kind, &launch, LIST_WITHIN);
            repaint.request_repaint();
            list
        });
    }
}

/// Keep the lists that arrived. Called once a frame.
pub fn take_models(shell: &mut Shell) {
    for (kind, list) in shell.assistant.lists.take() {
        shell.ai.learn_models(kind, list);
    }
}

/// What a running agent was started with; a change starts it again.
#[derive(Clone, PartialEq)]
struct Setup {
    kind: AgentKind,
    model: Option<String>,
    mode: Mode,
}

/// The agent that is running.
pub struct Running {
    setup: Setup,
    session: Session,
    /// Its link to the project, closed with it.
    _host: host::Host,
    /// Whether it is working on a message.
    pub busy: bool,
    /// When Stop was pressed for the message it is working on.
    stopping: Option<Instant>,
    /// Whether it has said that the conversation is open.
    opened: bool,
}

/// The conversation an agent keeps, to carry on with after a restart.
#[derive(Clone, Serialize, Deserialize)]
pub struct Thread {
    kind: AgentKind,
    /// The folder it was begun in, which it must be carried on in.
    folder: PathBuf,
    id: Option<String>,
}

impl Thread {
    /// Whether the agent has a conversation to go back to.
    pub(super) fn begun(&self) -> bool {
        self.id.is_some()
    }

    /// Whether it can be gone back to on this computer now.
    pub(super) fn can_go_on(&self) -> bool {
        self.begun() && self.folder.is_dir()
    }
}

impl Assistant {
    /// Whether an agent may change the project now: only for a message that
    /// is being worked on.
    pub fn agent_may_act(&self) -> bool {
        self.agent
            .as_ref()
            .is_some_and(|a| a.busy && a.stopping.is_none())
    }

    /// Whether an agent is waiting for an answer.
    pub fn asking(&self) -> bool {
        self.entries
            .iter()
            .any(|e| matches!(e, Entry::Ask(q) if q.answer.is_none() && !q.gone))
    }

    /// Begin the work on a message.
    pub(super) fn begin_work(&mut self) {
        self.entries.push(Entry::Work(Work {
            started: Instant::now(),
            took: None,
            open: false,
        }));
    }

    /// How long the message being worked on has taken.
    pub fn elapsed(&self) -> Option<u64> {
        self.entries.iter().rev().find_map(|e| match e {
            Entry::Work(work) if work.took.is_none() => Some(work.started.elapsed().as_secs()),
            _ => None,
        })
    }

    /// The work is over: its rows fold away under the time it took.
    pub(super) fn end_work(&mut self) {
        self.end_thought();
        for entry in &mut self.entries {
            match entry {
                Entry::Work(work) if work.took.is_none() => {
                    work.took = Some(work.started.elapsed().as_secs());
                }
                Entry::Step(step) if step.state == StepState::Running => step.state = StepState::Done,
                _ => {}
            }
        }
    }

    /// Add to what it is thinking, as one row.
    fn think(&mut self, text: &str) {
        if let Some(Entry::Step(step)) = self.entries.last_mut()
            && step.kind == StepKind::Thought
            && step.state == StepState::Running
        {
            step.title.push_str(text);
        } else if !text.trim().is_empty() {
            self.row(
                String::new(),
                text.trim_start().to_owned(),
                StepKind::Thought,
                StepState::Running,
            );
        }
        self.scroll_to_end = true;
    }

    fn end_thought(&mut self) {
        if let Some(Entry::Step(step)) = self.entries.last_mut()
            && step.kind == StepKind::Thought
        {
            step.title.truncate(step.title.trim_end().len());
            step.state = StepState::Done;
        }
    }

    pub(super) fn row(&mut self, id: String, title: String, kind: StepKind, state: StepState) {
        self.speaking = false;
        self.end_thought();
        self.entries.push(Entry::Step(StepRow {
            id,
            title,
            state,
            kind,
            picture: None,
            open: false,
        }));
        self.scroll_to_end = true;
    }

    /// Note that it looked at something; the same look twice in a row is one row.
    pub(super) fn note_look(&mut self, title: String) {
        if !matches!(self.entries.last(), Some(Entry::Step(s)) if s.title == title) {
            self.row(String::new(), title, StepKind::Look, StepState::Done);
        }
    }

    /// The picture it asked for is drawn, or could not be.
    pub(super) fn show_look(&mut self, id: &str, picture: Option<Picture>) {
        for entry in &mut self.entries {
            if let Entry::Step(step) = entry
                && step.id == id
            {
                step.state = if picture.is_some() {
                    StepState::Done
                } else {
                    StepState::Failed
                };
                step.picture = picture;
                return;
            }
        }
    }

    pub(super) fn stop_agent(&mut self) {
        if let Some(agent) = &mut self.agent
            && agent.busy
            && agent.stopping.is_none()
        {
            agent.stopping = Some(Instant::now());
            agent.session.stop();
            self.close_questions();
            self.working = Some("Stopping".to_owned());
        }
    }

    fn close_questions(&mut self) {
        for entry in &mut self.entries {
            if let Entry::Ask(question) = entry {
                question.gone |= question.answer.is_none();
            }
        }
    }

    /// Answer a question in the transcript.
    pub fn answer(&mut self, index: usize, answer: Answer) {
        if let Some(Entry::Ask(question)) = self.entries.get_mut(index)
            && question.answer.is_none()
            && !question.gone
            && let Some(agent) = &self.agent
        {
            agent.session.answer(&question.ask.id, answer);
            question.answer = Some(answer);
            self.working = Some("Thinking".to_owned());
        }
    }

    /// What was said so far, for an agent that joins a conversation another
    /// one began.
    pub(super) fn recap(&self) -> String {
        let mut lines = Vec::new();
        let mut left = RECAP;
        for entry in self.entries.iter().rev() {
            let line = match entry {
                Entry::You(said) => format!("User: {}", said.text),
                Entry::Reply(reply) => format!("Assistant: {}", reply.text),
                Entry::Changes(card) if !card.undone => format!("Done: {}", card.lines.join("; ")),
                _ => continue,
            };
            let length = line.chars().count();
            if length > left {
                break;
            }
            left -= length;
            lines.push(line);
        }
        lines.reverse();
        lines.join("\n")
    }

    /// Take one event into the transcript. The result says whether the agent
    /// is to be let go.
    fn hear(&mut self, kind: AgentKind, event: Event) -> bool {
        match event {
            Event::Session(id) => {
                if self.agent_may_act() && self.working.is_some() {
                    self.working = Some("Thinking".to_owned());
                }
                if let Some(thread) = &mut self.thread {
                    thread.id = Some(id);
                }
                if let Some(agent) = &mut self.agent {
                    agent.opened = true;
                }
            }
            // the settings keep them; `poll` takes them before this
            Event::Models(_) => {}
            Event::Thought(text) => {
                self.speaking = false;
                self.think(&text);
                self.working = Some("Thinking".to_owned());
            }
            Event::Text(text) => {
                self.end_thought();
                self.say(&text);
                self.working = Some("Writing".to_owned());
            }
            Event::TextEnd => {
                self.speaking = false;
                if self.agent_may_act() {
                    self.working = Some("Thinking".to_owned());
                }
            }
            Event::Tool(tool) => self.working = Some(super::working_label(&tool).to_owned()),
            Event::Step { id, title, state } => {
                self.speaking = false;
                let known = self.entries.iter_mut().rev().find_map(|e| match e {
                    Entry::Step(step) if step.id == id => Some(step),
                    _ => None,
                });
                if let Some(step) = known {
                    step.state = state;
                } else {
                    self.row(id, title, StepKind::Outside, state);
                }
                self.scroll_to_end = true;
            }
            Event::Ask(ask) => {
                self.speaking = false;
                self.working = Some("Waiting for your answer".to_owned());
                self.entries.push(Entry::Ask(Question {
                    ask,
                    answer: None,
                    gone: false,
                }));
                self.scroll_to_end = true;
            }
            Event::AskGone(id) => {
                for entry in &mut self.entries {
                    if let Entry::Ask(q) = entry
                        && q.ask.id == id
                        && q.answer.is_none()
                    {
                        q.gone = true;
                    }
                }
            }
            Event::Notice(text) => {
                self.speaking = false;
                self.entries.push(Entry::Notice(text));
            }
            Event::TurnEnd(result) => {
                let failed = result.is_err();
                self.end_turn(result);
                // one that never opened a conversation will not do better next time
                return failed && self.agent.as_ref().is_some_and(|a| !a.opened);
            }
            Event::Exited(said) => {
                let (busy, opened) = self.agent.as_ref().map_or((false, true), |a| (a.busy, a.opened));
                let resuming = self.thread.as_ref().is_some_and(|t| t.id.is_some());
                if busy && !opened && resuming {
                    self.thread = None;
                    self.end_turn(Err(format!(
                        "{} could not carry on the earlier conversation. Send your message again to start a new one.",
                        kind.label()
                    )));
                } else if busy {
                    let said = if said.is_empty() {
                        String::new()
                    } else {
                        format!(" It said: {said}")
                    };
                    self.end_turn(Err(format!(
                        "{} closed before it finished. Send your message again.{said}",
                        kind.label()
                    )));
                }
                return true;
            }
        }
        false
    }

    fn end_turn(&mut self, result: Result<(), String>) {
        self.speaking = false;
        self.working = None;
        self.scroll_to_end = true;
        self.close_questions();
        self.end_work();
        let Some(agent) = &mut self.agent else {
            return;
        };
        agent.busy = false;
        let stopped = agent.stopping.take().is_some();
        match result {
            // cut short to read the next message: nothing to say about it
            _ if stopped && self.steering => {}
            _ if stopped => self.entries.push(Entry::Notice("Stopped.".into())),
            Err(why) => {
                // what was waiting would fail the same way
                self.queued.clear();
                self.entries.push(Entry::Problem(why));
            }
            Ok(()) => {}
        }
    }
}

/// The folder an agent works in: the project's own, unless the project is not
/// saved or sits straight in a folder full of other things.
fn folder(project: Option<&Path>, home: Option<&Path>, spare: &Path) -> PathBuf {
    let shared = |dir: &Path| {
        dir.parent().is_none()
            || home.is_some_and(|home| {
                dir == home
                    || home.starts_with(dir)
                    || dir.strip_prefix(home).is_ok_and(|rest| {
                        ["Desktop", "Documents", "Downloads"]
                            .iter()
                            .any(|name| rest == Path::new(name))
                    })
            })
    };
    project
        .and_then(Path::parent)
        .filter(|dir| dir.is_absolute() && dir.is_dir() && !shared(dir))
        .map_or_else(|| spare.to_path_buf(), Path::to_path_buf)
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Why an agent cannot be used now, or nothing.
pub fn missing(shell: &Shell, kind: AgentKind) -> Option<String> {
    let name = kind.label();
    if !shell.policy().network_allowed() {
        Some(format!(
            "Fanimate is working offline, and {name} needs the internet. Turn off Work offline in Preferences, or use a local model."
        ))
    } else if !shell.ai.agent_allowed(kind) {
        Some(format!("Allow {name} first (the button above)."))
    } else if shell.assistant.installed.program(kind).is_none() {
        Some(format!("{name} is not installed on this computer."))
    } else {
        None
    }
}

/// Start the agent if it is not running as it should be. Costs nothing on the
/// person's account: it only gets ready.
pub fn ready(ctx: &egui::Context, shell: &mut Shell, kind: AgentKind) -> Result<(), String> {
    if let Some(why) = missing(shell, kind) {
        return Err(why);
    }
    let setup = Setup {
        kind,
        model: shell.ai.agent_model(kind).map(str::to_owned),
        mode: shell.ai.mode,
    };
    let a = &mut shell.assistant;
    if a.agent
        .as_ref()
        .is_some_and(|agent| agent.setup == setup || agent.busy)
    {
        return Ok(());
    }
    a.agent = None;
    let base = crate::data::dir()
        .ok_or("There is no folder for the Assistant's files on this computer.")?
        .join("assistant");
    let tools = super::cli_path().ok_or(
        "The part of Fanimate that agents connect with (fanimate-cli) is missing. Install Fanimate again.",
    )?;
    let program = a
        .installed
        .program(kind)
        .cloned()
        .ok_or_else(|| format!("{} is not installed on this computer.", kind.label()))?;
    if a.thread.as_ref().is_none_or(|t| t.kind != kind) {
        a.thread = Some(Thread {
            kind,
            folder: folder(
                shell.editor.path.as_deref(),
                home().as_deref(),
                &base.join("work"),
            ),
            id: None,
        });
    }
    let thread = a.thread.clone().ok_or("The conversation could not be started.")?;
    // each conversation has its own link and settings files, so two agents
    // never read each other's
    let link = base.join(format!("link-{}-{}.json", std::process::id(), a.serial));
    let files = base.join(format!("chat-{}", a.serial));
    let host = host::Host::private(a.jobs_tx.clone(), ctx.clone(), kind, link.clone())?;
    let launch = Launch {
        program,
        folder: thread.folder,
        files,
        tools,
        link,
        model: setup.model.clone(),
        mode: setup.mode,
        resume: thread.id,
    };
    let repaint = ctx.clone();
    let session = Session::start(kind, &launch, move || repaint.request_repaint())?;
    a.agent = Some(Running {
        setup,
        session,
        _host: host,
        busy: false,
        stopping: None,
        opened: false,
    });
    Ok(())
}

/// Send a message to the agent.
pub fn send(
    ctx: &egui::Context,
    shell: &mut Shell,
    kind: AgentKind,
    message: &Message,
) -> Result<(), String> {
    let joining = shell
        .assistant
        .thread
        .as_ref()
        .is_none_or(|t| t.kind != kind || t.id.is_none());
    let recap = if joining {
        shell.assistant.recap()
    } else {
        String::new()
    };
    ready(ctx, shell, kind)?;
    let prompt = super::words(shell, message, &recap);
    let pictures: Vec<_> = message.pictures.iter().map(|p| p.file.clone()).collect();
    let a = &mut shell.assistant;
    a.speaking = false;
    if let Some(agent) = &mut a.agent {
        a.working = Some(if agent.opened {
            "Thinking".to_owned()
        } else {
            format!("Starting {}", kind.label())
        });
        agent.busy = true;
        agent.session.prompt(&prompt, &pictures);
    }
    Ok(())
}

/// Take what the agent has to say. Called once a frame.
pub fn poll(ctx: &egui::Context, shell: &mut Shell) {
    let Some(agent) = &shell.assistant.agent else {
        return;
    };
    let kind = agent.setup.kind;
    let events: Vec<Event> = agent.session.events.try_iter().collect();
    let mut over = false;
    for event in events {
        if let Event::Models(list) = event {
            shell.ai.learn_models(kind, list);
        } else {
            over |= shell.assistant.hear(kind, event);
        }
    }
    if let Some(since) = shell.assistant.agent.as_ref().and_then(|a| a.stopping) {
        if since.elapsed() > STOP_WITHIN {
            shell.assistant.end_turn(Ok(()));
            over = true;
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
    if over {
        shell.assistant.agent = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(state: StepState) -> Event {
        Event::Step {
            id: "s".into(),
            title: "Read a.txt".into(),
            state,
        }
    }

    #[test]
    fn a_reply_that_arrives_in_pieces_is_one_message() {
        let mut a = Assistant::default();
        for event in [
            Event::Text("Made ".into()),
            Event::Text("**it**.".into()),
            Event::TextEnd,
            Event::Text("Next".into()),
        ] {
            a.hear(AgentKind::Claude, event);
        }
        let said: Vec<&str> = a
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Reply(r) => Some(r.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(said, ["Made **it**.", "Next"]);
    }

    #[test]
    fn a_step_is_one_row_that_changes() {
        let mut a = Assistant::default();
        a.hear(AgentKind::Codex, step(StepState::Running));
        a.hear(AgentKind::Codex, step(StepState::Failed));
        assert!(matches!(&a.entries[..], [Entry::Step(s)] if s.state == StepState::Failed));
    }

    #[test]
    fn thoughts_are_one_row_until_something_else_happens() {
        let mut a = Assistant::default();
        a.begin_work();
        for text in ["Looking", " at the walk.\n\n"] {
            a.hear(AgentKind::Claude, Event::Thought(text.into()));
        }
        a.note_look("Looked at the layers".into());
        a.note_look("Looked at the layers".into());
        a.hear(AgentKind::Claude, Event::Thought("More".into()));
        a.hear(AgentKind::Claude, Event::Text("He walks.".into()));
        let rows: Vec<(&str, StepState)> = a
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Step(s) => Some((s.title.as_str(), s.state)),
                _ => None,
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("Looking at the walk.", StepState::Done),
                ("Looked at the layers", StepState::Done),
                ("More", StepState::Done)
            ]
        );
        assert!(a.elapsed().is_some());
        a.end_work();
        assert!(a.elapsed().is_none());
        assert!(matches!(&a.entries[0], Entry::Work(w) if w.took.is_some() && !w.open));
    }

    #[test]
    fn a_model_list_that_cannot_be_read_is_marked_and_can_be_asked_again() {
        let wait = |lists: &mut ModelLists| {
            for _ in 0..500 {
                let got = lists.take();
                if lists.state(AgentKind::Codex) != Some(ListState::Loading) {
                    return got;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("no answer");
        };
        let mut lists = ModelLists::default();
        assert_eq!(lists.state(AgentKind::Codex), None);
        lists.ask(AgentKind::Codex, || None);
        lists.ask(AgentKind::Codex, || panic!("asked once"));
        assert!(wait(&mut lists).is_empty());
        assert_eq!(lists.state(AgentKind::Codex), Some(ListState::Failed));
        lists.retry();
        lists.ask(AgentKind::Codex, || {
            Some(Listing {
                models: vec![cli::Model {
                    id: "a".into(),
                    name: "A".into(),
                }],
                current: Some("a".into()),
            })
        });
        assert_eq!(wait(&mut lists).len(), 1);
        assert_eq!(lists.state(AgentKind::Codex), Some(ListState::Loaded));
    }

    #[test]
    fn times_are_said_shortly() {
        assert_eq!(length(0), "0s");
        assert_eq!(length(59), "59s");
        assert_eq!(length(120), "2m");
        assert_eq!(length(201), "3m 21s");
    }

    #[test]
    fn a_question_the_agent_withdraws_cannot_be_answered() {
        let mut a = Assistant::default();
        a.hear(
            AgentKind::Claude,
            Event::Ask(Ask {
                id: "q".into(),
                title: "Run a command".into(),
                detail: "ls".into(),
                always: true,
            }),
        );
        assert!(a.asking());
        a.hear(AgentKind::Claude, Event::AskGone("q".into()));
        assert!(!a.asking());
        a.answer(0, Answer::Once);
        assert!(matches!(&a.entries[..], [Entry::Ask(q)] if q.answer.is_none()));
    }

    #[test]
    fn an_agent_that_joins_is_told_what_was_said() {
        let mut a = Assistant::default();
        let you = |text: &str| {
            Entry::You(super::super::Said {
                text: text.into(),
                ..Default::default()
            })
        };
        a.entries.push(you("Draw a ball"));
        a.say("Done.");
        a.entries.push(Entry::Notice("Stopped.".into()));
        assert_eq!(a.recap(), "User: Draw a ball\nAssistant: Done.");
        a.entries.push(you(&"x".repeat(RECAP)));
        assert_eq!(a.recap(), "", "too long to tell, so nothing half told");
    }

    #[test]
    fn an_agent_never_works_in_a_folder_full_of_other_things() {
        let home = std::env::temp_dir().join(format!("fanimate-home-{}", std::process::id()));
        let film = home.join("Documents").join("Film");
        std::fs::create_dir_all(&film).unwrap();
        let spare = home.join("spare");
        let at = |file: PathBuf| folder(Some(&file), Some(&home), &spare);
        assert_eq!(at(film.join("scene.fnm")), film);
        assert_eq!(at(home.join("Documents/scene.fnm")), spare);
        assert_eq!(at(home.join("scene.fnm")), spare);
        assert_eq!(at(home.parent().unwrap().join("scene.fnm")), spare, "above home");
        assert_eq!(
            at(home.join("gone/scene.fnm")),
            spare,
            "a folder that is not there"
        );
        assert_eq!(folder(None, Some(&home), &spare), spare, "a project never saved");
        std::fs::remove_dir_all(home).unwrap();
    }
}
