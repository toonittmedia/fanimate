//! The Assistant: a model that works on the open project through the API, in
//! a panel beside the canvas, and the local socket other agents (Claude Code,
//! Codex, Antigravity) use to do the same.
//!
//! Everything funnels into one place. The Assistant is an agent installed on
//! this computer (`agents.rs`) or a model reached with a key, which runs on a
//! thread (`worker.rs`); other programs connect to the socket (`host.rs`). All
//! of them hand their requests to the UI thread as [`Job`]s.
//! [`pump`] runs them each frame through `fanimate_api::rpc` on the live
//! editor, so every call is a transaction (one undo step), is checked against
//! the same permissions a script gets, and labels what it creates as made by
//! a tool in the file. Nothing here edits a project from another thread.

mod agents;
pub(crate) mod calls;
mod chats;
mod coordinate;
mod host;
mod keys;
pub(crate) mod look;
mod message;
mod notify;
mod preview;
mod references;
mod sessions;
pub(crate) use sessions::as_chat;
mod settings;
mod worker;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use eframe::egui;
use fanimate_agent::board::{self, Prints};
use fanimate_agent::cli::{AgentKind, StepState};
use fanimate_agent::describe::{self, Step};
use fanimate_agent::prompt::Context;
use fanimate_agent::provider::{self, ProviderError};
use fanimate_agent::{agent, tools};
use fanimate_api::{Api, Permission, Permissions, rpc};
use fanimate_core::{LayerId, Provenance};
use fanimate_editor::{Editor, TxError};
use fanimate_export::snapshot;
use serde_json::{Value, json};

pub use agents::{ListState, Question, StepKind, StepRow, Work, length, load_models};
pub use calls::{ArtPick, ArtSearch, ArtState, add_artwork, allow_search};
pub use chats::{Chat, Chats};
pub use host::{Job, Origin};
pub use keys::{Keys, Source};
pub use message::{Attached, Choice, From, Kind, Message, What};
pub use preview::{Picture, Preview};
pub use sessions::{
    Open, State, new_chat, open, overall, running_chats, show as show_session, show_saved, stops_of,
};
pub use settings::{AiSettings, Engine, ProviderKind};

use crate::app::Shell;
use crate::markdown;

/// Ollama's address for the OpenAI-style API, the default for the other provider.
pub const OLLAMA_URL: &str = "http://localhost:11434/v1";

/// What the column shows. One at a time, so the earlier chats and the settings
/// never fight over the room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Chat,
    History,
    Settings,
}

/// One thing in the transcript.
pub enum Entry {
    /// What the user asked.
    You(Said),
    /// What the model said.
    Reply(Reply),
    /// How long the answer below took; the rows of its work fold under it.
    Work(Work),
    /// A row of the work: a thought, a look, or a step outside Fanimate.
    Step(StepRow),
    /// What an agent wants to do and may not do by itself.
    Ask(Question),
    /// What was changed, with a way to take it back.
    Changes(Changes),
    /// Artwork found online, to choose from.
    Art(ArtSearch),
    /// A note from Fanimate (stopped, out of steps).
    Notice(String),
    /// Something went wrong, and what to do.
    Problem(String),
}

/// What the user asked, and the pictures that went with it.
#[derive(Default)]
pub struct Said {
    pub text: String,
    /// The names picked from the @ list, to show as pills in the text.
    pub mentions: Vec<String>,
    pub pictures: Vec<Picture>,
    /// Pictures of an earlier conversation, which are not kept.
    pub lost: usize,
}

/// A picture for a row, by the row's id; none when it could not be drawn.
type Thumb = (String, Option<look::Drawn>);

/// Before and after pictures, for the card with this id.
type ForCard = (u32, look::Compared);

/// What the model said, with its layout, which is made again only when more
/// of it arrives.
#[derive(Default)]
pub struct Reply {
    pub text: String,
    pub blocks: Vec<markdown::Block>,
}

/// What a card calls a program that is not the Assistant.
const PROGRAM: &str = "Another program";

/// The changes one request made, as one card.
pub struct Changes {
    /// The agent, "Assistant" or "Another program".
    pub who: String,
    pub lines: Vec<String>,
    /// The layers they were about, to select.
    pub layers: Vec<u32>,
    /// The frames they were about.
    pub frames: Vec<i32>,
    /// The history state before the first change and after the last, so the
    /// whole card is one Undo.
    pub before: usize,
    pub after: usize,
    /// The step that led to `after` (`History::mark`): the card can be undone
    /// only while that is the last thing that happened to the project.
    pub mark: u64,
    pub undone: bool,
    /// The user looked at it and wants it.
    pub kept: bool,
    /// Whether every line shows, in a long card.
    pub open: bool,
    /// From an earlier conversation: only to read.
    pub past: bool,
    /// Set once the pictures are asked for.
    id: Option<u32>,
    /// A frame that changed, before and after.
    pub pictures: Option<Pictures>,
}

impl Changes {
    /// The changes of an earlier conversation.
    fn past(who: String, lines: Vec<String>, undone: bool, kept: bool) -> Self {
        Self {
            who,
            lines,
            layers: Vec::new(),
            frames: Vec::new(),
            before: 0,
            after: 0,
            mark: u64::MAX,
            undone,
            kept,
            open: false,
            past: true,
            id: Some(0),
            pictures: None,
        }
    }
}

pub struct Pictures {
    pub frame: i32,
    pub before: Picture,
    pub after: Picture,
}

pub struct Assistant {
    /// Tells conversations apart; never used twice.
    pub serial: u32,
    /// The tab this conversation is about, once it has one.
    pub project: Option<u64>,
    /// Set while it takes its turn from behind the screen.
    pub(crate) serving: bool,
    /// It finished while the person was looking elsewhere.
    pub(crate) unseen: bool,
    /// What the person was last told it was doing.
    told: sessions::State,
    /// The work is being cut short to read the next message.
    steering: bool,
    /// Requests from other programs, which are about the project in front.
    socket: (Sender<Job>, Receiver<Job>),
    pub entries: Vec<Entry>,
    /// The message being written.
    pub draft: Message,
    /// Pictures being read for it.
    adding: Vec<Receiver<message::Read>>,
    /// Why a picture could not be added.
    pub add_error: Option<String>,
    /// Where a list of layers was closed with Esc: the byte its `@` is at.
    pub list_closed: Option<usize>,
    /// The row of that list the arrow keys are on.
    pub list_row: usize,
    /// Whether the V key's press was seen, or what it pasted (see the panel).
    pub v_seen: bool,
    /// Where the panel was on the last frame it was drawn, to drop pictures on.
    pub place: Option<egui::Rect>,
    /// Earlier conversations.
    pub chats: Chats,
    /// What the column shows; change it with [`Assistant::show`].
    pub view: View,
    /// The one that is asked about before it is deleted.
    pub deleting: Option<String>,
    /// The saved chat this conversation is, once it is saved.
    chat: Option<String>,
    /// How much had happened when it was last written down.
    kept_at: usize,
    /// Put the cursor in the message box on the next frame.
    pub focus_input: bool,
    /// Another project came to the front: the message box lets go of the
    /// keyboard, so Space plays it.
    pub leave_input: bool,
    /// The picture being looked at large, if any.
    pub preview: Option<Preview>,
    /// Each agent's model list.
    pub lists: agents::ModelLists,
    /// The key being typed. Never saved anywhere but `keys.rs`, and cleared
    /// as soon as it is.
    pub key_draft: String,
    /// What saving or forgetting a key said.
    pub key_message: Option<String>,
    /// Scroll the transcript to its end on the next frame.
    pub scroll_to_end: bool,
    /// What has been attached to this conversation's messages, which the
    /// model names by number.
    pub attached: Vec<Attached>,
    /// The last attachment number given out.
    numbered: u32,
    /// The last artwork search's number.
    searches: u32,
    /// How often Stop has been pressed, so work that finishes late knows.
    pub(crate) stops: u32,
    /// The search whose answer the model waits for.
    art_waiting: Vec<(u32, Value, Sender<Option<String>>)>,
    /// Downloads waiting for their project to come to the front.
    art_held: Vec<calls::ArtNews>,
    art_news: (Sender<calls::ArtNews>, Receiver<calls::ArtNews>),
    /// Messages written while one is being worked on, sent in turn.
    pub queued: Vec<Message>,
    /// The agents on this computer.
    pub installed: agents::Installed,
    agent: Option<agents::Running>,
    thread: Option<agents::Thread>,
    /// Whether the last entry is a reply that more may be added to.
    speaking: bool,
    /// Whether the agent was started for the message being typed.
    warmed: bool,
    painter: look::Painter,
    /// Small pictures from the painter, for the rows that asked for them.
    thumbs: (Sender<Thumb>, Receiver<Thumb>),
    looks: u32,
    /// Before and after pictures from the painter, by the card's id.
    compared: (Sender<ForCard>, Receiver<ForCard>),
    /// The conversation the model has seen.
    history: Vec<provider::Message>,
    run: Option<worker::Run>,
    working: Option<String>,
    jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
    host: Option<host::Host>,
    /// Why the socket for other programs could not start.
    pub host_error: Option<String>,
}

impl Default for Assistant {
    fn default() -> Self {
        static SERIALS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let (jobs_tx, jobs_rx) = mpsc::channel();
        Self {
            serial: SERIALS.fetch_add(1, Ordering::Relaxed),
            project: None,
            serving: false,
            unseen: false,
            told: sessions::State::Quiet,
            steering: false,
            socket: mpsc::channel(),
            entries: Vec::new(),
            draft: Message::default(),
            adding: Vec::new(),
            add_error: None,
            list_closed: None,
            list_row: 0,
            v_seen: false,
            place: None,
            chats: Chats::default(),
            view: View::Chat,
            deleting: None,
            chat: None,
            kept_at: 0,
            focus_input: false,
            leave_input: false,
            preview: None,
            lists: Default::default(),
            key_draft: String::new(),
            key_message: None,
            scroll_to_end: false,
            queued: Vec::new(),
            attached: Vec::new(),
            numbered: 0,
            searches: 0,
            stops: 0,
            art_waiting: Vec::new(),
            art_held: Vec::new(),
            art_news: mpsc::channel(),
            installed: Default::default(),
            agent: None,
            thread: None,
            speaking: false,
            warmed: false,
            painter: Default::default(),
            thumbs: mpsc::channel(),
            looks: 0,
            compared: mpsc::channel(),
            history: Vec::new(),
            run: None,
            working: None,
            jobs_tx,
            jobs_rx,
            host: None,
            host_error: None,
        }
    }
}

impl Assistant {
    /// A fresh conversation about the project in tab `project`.
    fn for_project(project: Option<u64>) -> Self {
        Self {
            project,
            ..Self::default()
        }
    }

    pub fn running(&self) -> bool {
        self.run.is_some() || self.agent.as_ref().is_some_and(|a| a.busy)
    }

    /// What it is doing now, for the line under the transcript.
    pub fn working(&self) -> Option<&str> {
        if self.asking() {
            return Some("Waiting for your answer");
        }
        self.working.as_deref()
    }

    /// Stop the message being worked on. Changes already made stay (and can
    /// be undone from their card); nothing more is made.
    pub fn stop(&mut self) {
        self.queued.clear();
        self.stops += 1;
        self.steering = false;
        self.interrupt();
    }

    /// Send the waiting message at `index` now: end the work in hand, keeping
    /// what it has changed, and go on with that message in the same
    /// conversation.
    pub fn steer(&mut self, index: usize) {
        if index >= self.queued.len() {
            return;
        }
        let message = self.queued.remove(index);
        self.queued.insert(0, message);
        if self.running() {
            self.steering = true;
            self.interrupt();
        }
    }

    fn interrupt(&mut self) {
        if let Some(run) = &self.run {
            run.cancel.store(true, Ordering::Relaxed);
        }
        self.stop_agent();
    }

    /// End the agent at once, keeping the transcript.
    fn clear_agent(&mut self) {
        self.agent = None;
        self.queued.clear();
        self.speaking = false;
        self.working = None;
    }

    /// Start the conversation over.
    pub fn clear(&mut self) {
        self.stop();
        self.agent = None;
        // a model that was told to stop has nothing to add to the next conversation
        self.run = None;
        self.thread = None;
        self.speaking = false;
        self.working = None;
        self.entries.clear();
        self.attached.clear();
        self.art_waiting.clear();
        self.art_held.clear();
        self.history.clear();
        self.chat = None;
        self.kept_at = 0;
    }

    /// Show the chat, the earlier chats or the settings.
    pub fn show(&mut self, view: View) {
        self.view = view;
        self.deleting = None;
        if view == View::Chat {
            self.focus_input = true;
        }
    }

    /// A header button: it opens its view, and closes it when it is open.
    pub fn toggle(&mut self, view: View) {
        self.show(if self.view == view { View::Chat } else { view });
    }

    /// Whether this conversation is the saved chat with this id.
    /// The saved chat this conversation is, once it is saved.
    pub(crate) fn saved_id(&self) -> Option<&str> {
        self.chat.as_deref()
    }

    pub fn is_chat(&self, id: &str) -> bool {
        self.chat.as_deref() == Some(id)
    }

    /// Read attachments into the message being written.
    pub fn add_pictures(&mut self, ctx: &egui::Context, from: From, ffmpeg: Option<PathBuf>) {
        self.add_error = None;
        let Some(base) = crate::data::dir() else {
            self.add_error = Some("There is no folder for the Assistant's files on this computer.".into());
            return;
        };
        let folder: PathBuf = base.join("assistant").join("pictures");
        self.adding.push(message::load(ctx, from, folder, ffmpeg));
    }

    /// Whether a picture is still being read.
    pub fn adding(&self) -> bool {
        !self.adding.is_empty()
    }

    fn take_pictures(&mut self, ctx: &egui::Context) {
        let mut read = Vec::new();
        self.adding.retain(|from| match from.try_recv() {
            Ok(pictures) => {
                read.extend(pictures);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for picture in read {
            match picture {
                Ok(_) if self.draft.pictures.len() >= message::MOST => {
                    self.add_error = Some(format!("A message takes {} attachments at most.", message::MOST));
                }
                Ok(picture) => {
                    let small = ctx.load_texture(
                        picture.file.path.to_string_lossy(),
                        picture.small,
                        egui::TextureOptions::LINEAR,
                    );
                    self.numbered += 1;
                    self.draft.pictures.push(Attached {
                        id: self.numbered,
                        name: picture.name,
                        note: picture.note,
                        kind: std::sync::Arc::new(picture.kind),
                        file: picture.file,
                        picture: Picture {
                            small,
                            full: picture.full,
                        },
                    });
                }
                Err(why) => self.add_error = Some(why),
            }
        }
    }

    /// Add to what is being said, or begin a new message.
    fn say(&mut self, text: &str) {
        if !self.speaking || !matches!(self.entries.last(), Some(Entry::Reply(_))) {
            if text.trim().is_empty() {
                return;
            }
            self.entries.push(Entry::Reply(Reply::default()));
            self.speaking = true;
        }
        if let Some(Entry::Reply(reply)) = self.entries.last_mut() {
            reply.text.push_str(text);
            reply.blocks = markdown::parse(&reply.text);
        }
        self.scroll_to_end = true;
    }

    /// Note a change in the transcript, joining the card before it when it
    /// continues it: the same message's work, or for another program the last
    /// thing in the list. A card never joins past an edit by the user.
    fn note(&mut self, origin: Origin, change: Change) {
        let who = match origin {
            Origin::Assistant => "Assistant",
            Origin::Agent(kind) => kind.label(),
            Origin::Program => PROGRAM,
        };
        let joins = |card: &Changes| {
            card.who == who && !card.undone && !card.kept && card.after == change.before && card.id.is_none()
        };
        let mine = origin != Origin::Program;
        let at = self
            .entries
            .iter()
            .enumerate()
            .rev()
            .take(if mine { usize::MAX } else { 1 })
            .take_while(|(_, e)| !matches!(e, Entry::Work(_)))
            .find_map(|(i, e)| matches!(e, Entry::Changes(card) if joins(card)).then_some(i));
        self.speaking = false;
        if let Some(at) = at {
            // it stays under the work, not between two of its rows
            let card = self.entries.remove(at);
            self.entries.push(card);
        }
        if at.is_some()
            && let Some(Entry::Changes(card)) = self.entries.last_mut()
        {
            card.lines.push(change.step.text);
            card.after = change.after;
            card.mark = change.mark;
            card.layers
                .extend(change.step.layer.filter(|id| !card.layers.contains(id)));
            card.frames
                .extend(change.step.frame.filter(|f| !card.frames.contains(f)));
        } else {
            self.entries.push(Entry::Changes(Changes {
                who: who.to_owned(),
                lines: vec![change.step.text],
                layers: change.step.layer.into_iter().collect(),
                frames: change.step.frame.into_iter().collect(),
                before: change.before,
                after: change.after,
                mark: change.mark,
                undone: false,
                kept: false,
                open: false,
                past: false,
                id: None,
                pictures: None,
            }));
        }
        self.scroll_to_end = true;
    }
}

/// A change a request made.
pub struct Change {
    pub step: Step,
    pub before: usize,
    pub after: usize,
    pub mark: u64,
}

/// What running a request did.
pub struct Ran {
    pub answer: Option<String>,
    pub change: Option<Change>,
}

fn refusal(request: &Value, code: &str, message: &str) -> Option<String> {
    let id = request.get("id")?.clone();
    Some(
        json!({"jsonrpc": "2.0", "id": id,
               "error": {"code": -32000, "message": message, "data": {"code": code}}})
        .to_string(),
    )
}

/// The record put on every layer a request creates.
fn stamp(origin: Origin, model: &str) -> Provenance {
    let mut record = Provenance::new(match origin {
        Origin::Assistant | Origin::Agent(_) => "assistant",
        Origin::Program => "external-agent",
    });
    if origin != Origin::Program {
        record.model = model.chars().take(200).collect();
    }
    record.version = env!("CARGO_PKG_VERSION").to_owned();
    record.date = fanimate_core::provenance::today();
    record
}

/// Run one request line on the editor. What it may do is what a script with
/// `read` and `edit` may do: never save, never quit.
#[cfg(test)]
pub fn run_request(editor: &mut Editor, line: &str, origin: Origin, model: &str) -> Ran {
    run_guarded(editor, line, origin, model, &mut |_, _| Ok(()))
}

/// Whether a change from the first state to the second may stand, or why not.
type Guard<'a> = dyn FnMut(&Prints, &Prints) -> Result<(), String> + 'a;

/// [`run_request`], putting the project back when `guard` refuses the change.
fn run_guarded(editor: &mut Editor, line: &str, origin: Origin, model: &str, guard: &mut Guard) -> Ran {
    let request: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let edits = rpc::required(&method) == Some(Permission::Edit);
    // an agent that is working pauses the playback it would otherwise be refused by
    if edits && editor.playing {
        editor.playing = false;
    }
    // a deleted layer has no name afterwards
    let gone = (method == "delete_layer")
        .then(|| params["id"].as_u64())
        .flatten()
        .and_then(|id| editor.doc.find(LayerId(id as u32)))
        .map(|l| l.name.clone());
    let before = editor.history.cursor();
    let permissions = Permissions::NONE.with(Permission::Read).with(Permission::Edit);
    let call = |editor: &mut Editor| {
        rpc::handle_line_as(
            &mut Api::with_provenance(editor, stamp(origin, model)),
            line,
            permissions,
        )
    };
    let answer = if edits && !matches!(method.as_str(), "undo" | "redo") {
        let prints = board::prints(&editor.doc);
        let mut answer = None;
        // a call that failed is put back too: its own transaction is inside
        // this one, which is the one that restores
        let tried = editor.transaction("", |editor| {
            answer = call(editor);
            let failed = answer
                .as_deref()
                .and_then(|a| serde_json::from_str::<Value>(a).ok())
                .is_some_and(|a| a.get("error").is_some());
            if failed {
                return Err(None);
            }
            guard(&prints, &board::prints(&editor.doc)).map_err(Some)
        });
        match tried {
            Err(TxError::Failed(Some(why))) => refusal(&request, "unavailable", &why),
            _ => answer,
        }
    } else {
        call(editor)
    };
    let after = editor.history.cursor();
    let change = (edits && after != before)
        .then(|| {
            let reply: Value = serde_json::from_str(answer.as_deref()?).ok()?;
            let result = reply.get("result")?;
            let doc = &editor.doc;
            let step = describe::step(&method, &params, result, &|id| {
                doc.find(LayerId(id)).map(|l| l.name.clone()).or(gone.clone())
            })?;
            Some(Change {
                step,
                before,
                after,
                mark: editor.history.mark(),
            })
        })
        .flatten();
    Ran { answer, change }
}

/// Why the Assistant cannot be used now, or nothing.
pub fn unavailable(shell: &Shell) -> Option<String> {
    if shell.ai.off {
        return Some("AI features are turned off. Turn them on in Preferences.".to_owned());
    }
    if !shell.policy().ai_allowed() {
        return Some("AI features are turned off by this computer's policy.".to_owned());
    }
    None
}

/// Where the user is, for the model and for the line under the message box.
pub fn context(shell: &Shell) -> Context {
    let doc = &shell.editor.doc;
    let mut layers = 0;
    doc.walk(|_| layers += 1);
    Context {
        project: doc.name.clone(),
        width: doc.width as u32,
        height: doc.height as u32,
        fps: doc.fps,
        start: doc.start,
        end: doc.end,
        layers,
        frame: shell.editor.current_frame(),
        selection: shell
            .editor
            .selection
            .iter()
            .filter_map(|id| doc.find(*id).map(|l| (id.0, l.name.clone())))
            .collect(),
    }
}

/// Everything a message needs, or what is missing, said so a person can fix it.
fn prepare(shell: &Shell) -> Result<worker::Config, String> {
    if let Some(why) = unavailable(shell) {
        return Err(why);
    }
    if no_project(shell) {
        return Err("Open or create a project first.".to_owned());
    }
    let ai = &shell.ai;
    if !ai.is_local() && !shell.policy().network_allowed() {
        return Err(format!(
            "Fanimate is working offline, so it cannot reach {}. Turn off Work offline in Preferences, or use a local model.",
            ai.name()
        ));
    }
    if !ai.is_allowed() {
        return Err(format!(
            "Allow sending to {} first (the button above).",
            ai.destination()
        ));
    }
    if ai.model().trim().is_empty() {
        return Err("Choose a model in the settings.".to_owned());
    }
    let key = shell.keys.get(ai.provider).unwrap_or_default();
    if key.is_empty() && !ai.is_local() {
        return Err(format!("Add your {} key in the settings.", ai.provider.label()));
    }
    Ok(worker::Config {
        kind: ai.provider,
        model: ai.model().trim().to_owned(),
        name: ai.name(),
        url: ai.custom_url.trim().to_owned(),
        key,
    })
}

/// What answers in the panel now.
pub fn engine(shell: &Shell) -> Engine {
    shell.ai.engine(&shell.assistant.installed.kinds())
}

/// The model named in the record of what the Assistant makes.
fn model_label(shell: &Shell, origin: Origin) -> String {
    match origin {
        Origin::Agent(kind) => match shell.ai.agent_model(kind) {
            Some(model) => format!("{} {model}", kind.label()),
            None => kind.label().to_owned(),
        },
        _ => shell.ai.model().to_owned(),
    }
}

/// Get the agent ready while the person is still typing, so the first answer
/// does not wait for it to start. What goes wrong is told when they send.
pub fn warm_up(ctx: &egui::Context, shell: &mut Shell) {
    if let Engine::Agent(kind) = engine(shell)
        && !shell.assistant.running()
        && !shell.assistant.warmed
        && unavailable(shell).is_none()
        && !shell.docs.home_front()
    {
        shell.assistant.warmed = true;
        let _ = agents::ready(ctx, shell, kind);
    }
}

/// What a message says to the model: where the user is, what was said before
/// it joined, the layers named, and the user's own words.
fn words(shell: &Shell, message: &Message, recap: &str) -> String {
    let mut parts = vec![context(shell).to_text()];
    if message.text.contains('@') {
        let names = message::choices(&shell.editor.doc);
        let named = message::named(&message.text, &names, &message.picked);
        parts.extend(message::named_text(&named));
    }
    if !recap.is_empty() {
        parts.push(format!(
            "This conversation began before you joined it. So far:\n{recap}"
        ));
    }
    if !message.pictures.is_empty() {
        let mut told = vec!["Attached to this message, the pictures sent with it in this order:".to_owned()];
        told.extend(message.pictures.iter().map(Attached::told));
        parts.push(told.join("\n"));
    }
    parts.extend(coordinate::told(shell));
    if !message.text.trim().is_empty() {
        parts.push(message.text.trim().to_owned());
    }
    parts.join("\n\n")
}

/// Whether there is no project for the conversation to work on. One that has
/// its own tab goes on working there while Home is showing.
fn no_project(shell: &Shell) -> bool {
    shell.assistant.project.is_none() && shell.docs.home_front()
}

/// Send what is in the message box, or keep it until the message being worked
/// on is done.
pub fn send(ctx: &egui::Context, shell: &mut Shell) {
    let a = &mut shell.assistant;
    if a.draft.is_empty() || a.adding() {
        return;
    }
    a.add_error = None;
    a.scroll_to_end = true;
    let message = std::mem::take(&mut a.draft);
    if a.running() {
        a.queued.push(message);
    } else if let Err(message) = deliver(ctx, shell, message) {
        shell.assistant.draft = message;
    }
}

/// Give a message to what answers. One that cannot be sent comes back, and
/// the transcript says why.
fn deliver(ctx: &egui::Context, shell: &mut Shell, message: Message) -> Result<(), Message> {
    // the model may name them as soon as it is told of them
    let known = shell.assistant.attached.len();
    shell.assistant.attached.extend(message.pictures.iter().cloned());
    let sent = match engine(shell) {
        Engine::Agent(kind) => send_to_agent(ctx, shell, kind, &message),
        Engine::Key => send_with_key(ctx, shell, &message),
    };
    shell.assistant.scroll_to_end = true;
    if let Err(why) = sent {
        shell.assistant.attached.truncate(known);
        shell.assistant.entries.push(Entry::Notice(why));
        return Err(message);
    }
    shell.editor.playing = false;
    let a = &mut shell.assistant;
    a.steering = false;
    if !a.serving {
        a.view = View::Chat;
    }
    let mentions = message
        .picked
        .iter()
        .map(|(_, _, name)| name.clone())
        .filter(|name| !name.is_empty())
        .collect();
    a.entries.push(Entry::You(Said {
        mentions,
        text: message.text.trim().to_owned(),
        pictures: message.pictures.into_iter().map(|p| p.picture).collect(),
        lost: 0,
    }));
    a.begin_work();
    Ok(())
}

fn send_with_key(ctx: &egui::Context, shell: &mut Shell, message: &Message) -> Result<(), String> {
    let config = prepare(shell)?;
    // a chat that was opened again, or that an agent began, is new to this model
    let recap = if shell.assistant.history.is_empty() {
        shell.assistant.recap()
    } else {
        String::new()
    };
    let pictures = message.pictures.iter().map(|p| {
        provider::Block::Picture(fanimate_agent::mcp::Picture {
            mime: p.file.mime.clone(),
            data: p.file.data.clone(),
        })
    });
    let blocks = pictures
        .chain([provider::Block::Text(words(shell, message, &recap))])
        .collect();
    let history = std::mem::take(&mut shell.assistant.history);
    shell.assistant.run = Some(worker::start(
        ctx.clone(),
        config,
        history,
        provider::Message {
            role: provider::Role::User,
            blocks,
        },
        shell.assistant.jobs_tx.clone(),
    ));
    shell.assistant.working = Some("Thinking".to_owned());
    Ok(())
}

fn send_to_agent(
    ctx: &egui::Context,
    shell: &mut Shell,
    kind: AgentKind,
    message: &Message,
) -> Result<(), String> {
    if let Some(why) = unavailable(shell) {
        return Err(why);
    }
    if no_project(shell) {
        return Err("Open or create a project first.".to_owned());
    }
    shell.assistant.warmed = false;
    agents::send(ctx, shell, kind, message)
}

/// The layers to offer for the name being typed at the cursor, and where its
/// `@` is. With nothing typed yet, the selected layers come first.
pub fn offered(shell: &Shell, cursor: usize) -> Option<(usize, Vec<message::Choice>)> {
    let draft = &shell.assistant.draft;
    let (at, typed) = message::being_named(&draft.text, cursor, &draft.picked)?;
    let mut found = message::matching(&typed, &message::choices(&shell.editor.doc));
    if typed.is_empty() {
        found.sort_by_key(|c| c.what != What::Layer || !shell.editor.selection.contains(&LayerId(c.id)));
    }
    (!found.is_empty()).then_some((at, found))
}

/// Files dropped on the panel. True when the panel took them.
pub fn dropped(ctx: &egui::Context, shell: &mut Shell, files: &[PathBuf]) -> bool {
    if unavailable(shell).is_some() || !files.iter().all(|f| message::is_reference(f)) {
        return false;
    }
    let ffmpeg = shell.video.chosen.clone();
    shell
        .assistant
        .add_pictures(ctx, From::Files(files.to_vec()), ffmpeg);
    shell.assistant.show(View::Chat);
    true
}

/// What the status line says while a tool runs.
fn working_label(tool: &str) -> &'static str {
    if tools::tools().iter().any(|t| t.name == tool && !t.edits) {
        "Looking at the project"
    } else {
        "Making changes"
    }
}

/// Take what the model thread has to say.
fn poll_run(shell: &mut Shell) {
    let Some(run) = &shell.assistant.run else {
        return;
    };
    let mut events = Vec::new();
    while let Ok(event) = run.events.try_recv() {
        events.push(event);
    }
    for event in events {
        let a = &mut shell.assistant;
        match event {
            worker::Event::Working(tool) => a.working = Some(working_label(&tool).to_owned()),
            worker::Event::Said(words) => {
                a.speaking = false;
                a.say(&words);
                a.speaking = false;
            }
            worker::Event::Done(result, history) => {
                a.run = None;
                a.working = None;
                a.end_work();
                a.history = history;
                a.scroll_to_end = true;
                match result {
                    Ok(done) => match done.ended {
                        agent::Ended::Done => {
                            if done.text.is_empty() && done.calls == 0 {
                                a.entries
                                    .push(Entry::Notice("The assistant had nothing to say.".into()));
                            }
                        }
                        agent::Ended::TooLong => a.entries.push(Entry::Notice(
                            "The answer ran out of room. Ask it to carry on.".into(),
                        )),
                        agent::Ended::OutOfSteps => a.entries.push(Entry::Notice(format!(
                            "It stopped after {} steps without finishing. Ask it to carry on.",
                            done.calls
                        ))),
                    },
                    // cut short to read the next message: nothing to say about it
                    Err(ProviderError::Cancelled) if a.steering => {}
                    Err(ProviderError::Cancelled) => a.entries.push(Entry::Notice("Stopped.".into())),
                    Err(error) => a.entries.push(Entry::Problem(explain(&error))),
                }
            }
        }
    }
}

/// A provider error in words that say what to do.
fn explain(error: &ProviderError) -> String {
    match error {
        ProviderError::Service {
            status: 401 | 403, ..
        } => "The service did not accept the key. Check it in the settings.".to_owned(),
        ProviderError::Service { status: 402, message } => format!("The account has no credit: {message}"),
        ProviderError::Service { status: 404, message } => {
            format!("The service does not know that model: {message}")
        }
        ProviderError::Service { status: 429, .. } => {
            "The service says too many requests. Wait a moment and try again.".to_owned()
        }
        other => other.to_string(),
    }
}

/// Whether any chat is working or waiting for an answer, on `project` alone
/// when one is named.
pub fn busy(shell: &Shell, project: Option<u64>) -> bool {
    sessions::overall(shell, project) >= sessions::State::Working
}

/// Run the requests that arrived, and start or stop the socket. Called once a frame.
pub fn pump(ctx: &egui::Context, shell: &mut Shell) {
    sessions::follow(shell);
    let was_busy = shell.assistant.running();
    step(ctx, shell);
    // finishing while the panel is closed is news too
    if was_busy && !shell.assistant.running() && !shell.ui.assistant_shown {
        shell.assistant.unseen = true;
    }
    sessions::step_behind(ctx, shell);
    coordinate::tidy(shell);
    notify::watch(ctx, shell);
    while let Ok(job) = shell.assistant.socket.1.try_recv() {
        serve(ctx, shell, job);
    }
    #[cfg(debug_assertions)]
    say_from_file(ctx, shell);
    sync_host(ctx, shell);
}

/// One conversation's turn: what its model or agent said, what it asked for,
/// and the next message when it is free.
fn step(ctx: &egui::Context, shell: &mut Shell) {
    poll_run(shell);
    agents::poll(ctx, shell);
    agents::take_models(shell);
    take_thumbs(ctx, &mut shell.assistant);
    take_compared(ctx, &mut shell.assistant);
    shell.assistant.take_pictures(ctx);
    calls::art_news(ctx, shell);
    if !no_project(shell) {
        let editor = &shell.editor;
        shell
            .assistant
            .keep_chat(&editor.doc.name, editor.path.as_deref());
    }
    compare_cards(ctx, shell);
    // switched off, or not allowed any more: an agent does not stay running
    if shell.assistant.agent.is_some() && unavailable(shell).is_some() {
        shell.assistant.clear_agent();
    }
    if !shell.assistant.running() && !shell.assistant.queued.is_empty() {
        let next = shell.assistant.queued.remove(0);
        // one that could not be sent goes back in the box, before what is there
        if let Err(mut unsent) = deliver(ctx, shell, next) {
            let draft = &mut shell.assistant.draft;
            if !draft.text.is_empty() {
                unsent.text.push('\n');
                unsent.text.push_str(&draft.text);
            }
            unsent.pictures.append(&mut draft.pictures);
            unsent.picked.append(&mut draft.picked);
            *draft = unsent;
        }
    }
    while let Ok(job) = shell.assistant.jobs_rx.try_recv() {
        serve(ctx, shell, job);
    }
}

fn serve(ctx: &egui::Context, shell: &mut Shell, job: Job) {
    if job.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
        let request: Value = serde_json::from_str(&job.line).unwrap_or(Value::Null);
        let _ = job
            .reply
            .send(refusal(&request, "unavailable", "stopped by the user"));
        return;
    }
    let request: Value = serde_json::from_str(&job.line).unwrap_or(Value::Null);
    let answer = if let Some(why) = unavailable(shell) {
        refusal(&request, "permission_denied", &why)
    } else if (job.origin == Origin::Program && shell.docs.home_front()) || no_project(shell) {
        refusal(
            &request,
            "not_found",
            "No project is open in Fanimate. Open or create one first.",
        )
    } else if matches!(job.origin, Origin::Agent(_)) && !shell.assistant.agent_may_act() {
        refusal(&request, "unavailable", "stopped by the user")
    } else if request["method"].as_str().is_some_and(calls::handles) {
        calls::handle(ctx, shell, &request, job.origin, job.reply);
        return;
    } else if request["method"] == "render_frame" {
        look(ctx, shell, &request, job.origin, job.reply);
        return;
    } else {
        let model = model_label(shell, job.origin);
        let ran = coordinate::run(shell, &job.line, job.origin, &model);
        if let Some(change) = ran.change {
            shell.assistant.note(job.origin, change);
        } else if job.origin != Origin::Program
            && let Some(title) = looked(&shell.editor, &request)
        {
            shell.assistant.note_look(title);
        }
        ran.answer
    };
    let _ = job.reply.send(answer);
}

/// Send what is in `assistant/say.txt` of the data folder, once. Developer
/// builds only: it lets the panel be checked in a window that is not in front
/// and so gets no typing.
#[cfg(debug_assertions)]
fn say_from_file(ctx: &egui::Context, shell: &mut Shell) {
    if std::env::var_os("FANIMATE_DATA_DIR").is_none() {
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_secs(1));
    if let Some(file) = crate::data::dir().map(|dir| dir.join("assistant/say.txt"))
        && let Ok(text) = std::fs::read_to_string(&file)
        && std::fs::remove_file(&file).is_ok()
    {
        // a first line "+C:/file.png" goes with it as a picture
        let mut files = Vec::new();
        let mut words = Vec::new();
        for line in text.lines() {
            match line.strip_prefix('+') {
                Some(file) => files.push(PathBuf::from(file)),
                None => words.push(line),
            }
        }
        shell.assistant.draft.text = words.join("\n");
        if files.is_empty() {
            send(ctx, shell);
        } else {
            dropped(ctx, shell, &files);
        }
    }
}

/// The row for a call that only looked, if it is one that worked.
fn looked(editor: &Editor, request: &Value) -> Option<String> {
    let method = request["method"].as_str()?;
    (rpc::required(method) == Some(Permission::Read)).then(|| {
        describe::looked(method, &request["params"], &|id| {
            editor.doc.find(LayerId(id)).map(|l| l.name.clone())
        })
    })
}

/// Put the pictures that are drawn in their rows.
fn take_thumbs(ctx: &egui::Context, a: &mut Assistant) {
    while let Ok((row, small)) = a.thumbs.1.try_recv() {
        let picture = small.map(|drawn| Picture {
            small: ctx.load_texture(&row, drawn.small, egui::TextureOptions::LINEAR),
            full: drawn.full,
        });
        a.show_look(&row, picture);
    }
}

/// Answer `render_frame`: the picture is drawn on the painter's thread, which
/// sends the answer itself.
fn look(
    ctx: &egui::Context,
    shell: &mut Shell,
    request: &Value,
    origin: Origin,
    reply: Sender<Option<String>>,
) {
    let id = request.get("id").cloned();
    let request = request.clone();
    let doc = &shell.editor.doc;
    match snapshot::Request::from_params(&request["params"]) {
        Ok(wanted) => {
            let current = shell.editor.current_frame();
            // another program's looks are not part of this conversation
            let row = (origin != Origin::Program).then(|| {
                let a = &mut shell.assistant;
                a.looks += 1;
                let id = format!("look {}", a.looks);
                let title = describe::looked("render_frame", &request["params"], &|_| None);
                a.row(id.clone(), title, StepKind::Look, StepState::Running);
                (id, a.thumbs.0.clone(), ctx.clone())
            });
            shell.assistant.painter.draw(
                doc.clone(),
                wanted,
                current,
                Box::new(move |picture| {
                    if let Some((row, thumbs, ctx)) = row {
                        let small = picture.as_ref().ok().and_then(look::thumbnail);
                        let _ = thumbs.send((row, small));
                        ctx.request_repaint();
                    }
                    let answer = match picture.and_then(|p| p.to_json()) {
                        Ok(result) => {
                            id.map(|id| json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
                        }
                        Err(why) => refusal(&request, "unavailable", &why),
                    };
                    let _ = reply.send(answer);
                }),
            );
        }
        Err(why) => {
            let _ = reply.send(refusal(&request, "invalid_argument", &why));
        }
    }
}

/// Open the socket for other programs when it is switched on and AI is
/// allowed, close it when not.
fn sync_host(ctx: &egui::Context, shell: &mut Shell) {
    let want = shell.ai.programs && unavailable(shell).is_none();
    match (want, shell.assistant.host.is_some()) {
        (true, false) => match host::Host::start(shell.assistant.socket.0.clone(), ctx.clone()) {
            Ok(host) => {
                shell.assistant.host = Some(host);
                shell.assistant.host_error = None;
            }
            Err(error) => {
                shell.assistant.host_error = Some(error);
                shell.ai.programs = false;
            }
        },
        (false, true) => shell.assistant.host = None,
        _ => {}
    }
}

/// Take a card's changes back: the project goes to the state before them,
/// as long as nothing has been done since.
pub fn undo_card(shell: &mut Shell, index: usize) {
    let Some(Entry::Changes(card)) = shell.assistant.entries.get_mut(index) else {
        return;
    };
    if card.undone || shell.editor.history.mark() != card.mark {
        return;
    }
    card.undone = true;
    shell
        .pending
        .push(fanimate_editor::Action::GoToHistory(card.before));
}

/// Whether a card can still be undone as a whole.
pub fn card_undoable(shell: &Shell, card: &Changes) -> bool {
    !card.undone && shell.editor.history.mark() == card.mark
}

/// The user is happy with a card: its pictures and buttons go.
pub fn keep_card(shell: &mut Shell, index: usize) {
    if let Some(Entry::Changes(card)) = shell.assistant.entries.get_mut(index) {
        card.kept = true;
        card.pictures = None;
    }
}

/// At most this many frames are compared for a card's pictures.
const MOST_COMPARED: usize = 5;

/// The frames to look at for a card's pictures: some of those it was about,
/// spread evenly, and the one on screen. The rest pose is not one people
/// watch, so frame 0 on screen stands for the first frame.
fn frames_to_compare(frames: &[i32], current: i32) -> Vec<i32> {
    let mut sorted = frames.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let most = MOST_COMPARED - 1;
    let mut out: Vec<i32> = if sorted.len() <= most {
        sorted
    } else {
        (0..most)
            .map(|i| sorted[i * (sorted.len() - 1) / (most - 1)])
            .collect()
    };
    if !out.contains(&current) {
        out.push(current);
    }
    out
}

/// Once the work on a message is over, ask for its card's pictures.
fn compare_cards(ctx: &egui::Context, shell: &mut Shell) {
    let a = &mut shell.assistant;
    if a.running() {
        return;
    }
    let editor = &shell.editor;
    let Some(Entry::Changes(card)) = a.entries.iter_mut().rev().find(|e| {
        matches!(e, Entry::Changes(c) if c.id.is_none() && !c.undone && !c.kept
            && c.who != PROGRAM && c.mark == editor.history.mark())
    }) else {
        return;
    };
    a.looks += 1;
    let id = a.looks;
    card.id = Some(id);
    let Some(before) = editor.history.document_at(card.before, &editor.doc) else {
        return;
    };
    let frames = frames_to_compare(&card.frames, editor.current_frame().max(editor.doc.start));
    let (done, ctx) = (a.compared.0.clone(), ctx.clone());
    a.painter.compare(
        before,
        editor.doc.clone(),
        frames,
        Box::new(move |found| {
            if let Some(found) = found {
                let _ = done.send((id, found));
                ctx.request_repaint();
            }
        }),
    );
}

/// Put the pictures that are drawn on their cards.
fn take_compared(ctx: &egui::Context, a: &mut Assistant) {
    while let Ok((id, found)) = a.compared.1.try_recv() {
        for entry in &mut a.entries {
            if let Entry::Changes(card) = entry
                && card.id == Some(id)
                && !card.undone
                && !card.kept
            {
                let load = |name: &str, drawn: &look::Drawn| Picture {
                    small: ctx.load_texture(
                        format!("card {id} {name}"),
                        drawn.small.clone(),
                        egui::TextureOptions::LINEAR,
                    ),
                    full: drawn.full.clone(),
                };
                card.pictures = Some(Pictures {
                    frame: found.frame,
                    before: load("before", &found.before),
                    after: load("after", &found.after),
                });
                a.scroll_to_end = true;
                break;
            }
        }
    }
}

/// Select what a card was about and go to its frame.
pub fn show_card(shell: &mut Shell, index: usize) {
    let Some(Entry::Changes(card)) = shell.assistant.entries.get(index) else {
        return;
    };
    let frame = card
        .pictures
        .as_ref()
        .map(|p| p.frame)
        .or_else(|| card.frames.first().copied());
    let layers = card.layers.clone();
    for (i, id) in layers.into_iter().enumerate() {
        let id = LayerId(id);
        if shell.editor.doc.find(id).is_some() {
            let mode = if i == 0 {
                fanimate_editor::SelectMode::Replace
            } else {
                fanimate_editor::SelectMode::Toggle
            };
            shell.editor.select(id, mode);
        }
    }
    if let Some(frame) = frame {
        shell.editor.go_to(frame as _);
    }
}

/// The path of `fanimate-cli`, which is installed beside Fanimate.
pub fn cli_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        "fanimate-cli.exe"
    } else {
        "fanimate-cli"
    };
    let path = exe.parent()?.join(name);
    path.exists().then_some(path)
}

/// The command that connects an agent to Fanimate, to copy and run once.
pub fn connect_command(agent: &str, cli: &str) -> String {
    let quoted = if cli.contains(' ') {
        format!("\"{cli}\"")
    } else {
        cli.to_owned()
    };
    match agent {
        "claude" => format!("claude mcp add --scope user fanimate -- {quoted} mcp --app"),
        "codex" => format!("codex mcp add fanimate -- {quoted} mcp --app"),
        _ => format!("agy mcp add fanimate {quoted} mcp --app"),
    }
}

#[cfg(test)]
mod tests {
    use fanimate_core::Document;

    use super::*;

    fn editor() -> Editor {
        Editor::new(Document::new("Scene", 1920.0, 1080.0, 24.0))
    }

    fn request(id: u32, method: &str, params: Value) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
    }

    #[test]
    fn a_refused_change_leaves_the_project_as_it_was_and_keeps_its_name_otherwise() {
        let mut ed = editor();
        let add = request(1, "add_layer", json!({"kind": "vector", "name": "Ball"}));
        let before = ed.doc.clone();
        let ran = run_guarded(&mut ed, &add, Origin::Assistant, "m", &mut |_, _| {
            Err("held".to_owned())
        });
        assert!(ran.change.is_none() && ran.answer.unwrap().contains("held"));
        assert_eq!(ed.doc, before);
        assert_eq!(ed.history.undo_label(), None);

        let ran = run_guarded(&mut ed, &add, Origin::Assistant, "m", &mut |_, _| Ok(()));
        assert!(ran.change.is_some());
        // the undo step keeps the name the call gave it
        assert_ne!(ed.history.undo_label(), Some(""));
    }

    #[test]
    fn a_change_is_recorded_with_its_history_span_and_the_layer_is_labelled() {
        let mut ed = editor();
        let before = ed.history.cursor();
        let ran = run_request(
            &mut ed,
            &request(1, "add_layer", json!({"kind": "vector", "name": "Ball"})),
            Origin::Assistant,
            "claude-sonnet-5-5",
        );
        let change = ran.change.expect("a change");
        assert_eq!(change.step.text, "Added layer \"Ball\"");
        assert_eq!((change.before, change.after), (before, before + 1));
        let layer = ed.doc.layers.last().unwrap();
        let record = layer.provenance.as_ref().expect("labelled");
        assert_eq!(record.tool, "assistant");
        assert_eq!(record.model, "claude-sonnet-5-5");
        assert!(record.is_sound(), "{record:?}");
        // another program is labelled as such, with no model named
        run_request(
            &mut ed,
            &request(2, "add_layer", json!({"kind": "vector", "name": "Other"})),
            Origin::Program,
            "ignored",
        );
        let other = ed.doc.layers.last().unwrap().provenance.as_ref().unwrap();
        assert_eq!(
            (other.tool.as_str(), other.model.as_str()),
            ("external-agent", "")
        );
    }

    #[test]
    fn looking_at_the_project_is_not_a_change() {
        let mut ed = editor();
        let ran = run_request(&mut ed, &request(1, "layers", json!({})), Origin::Assistant, "m");
        assert!(ran.change.is_none());
        assert!(ran.answer.unwrap().contains("\"result\""));
        assert!(!ed.dirty);
    }

    #[test]
    fn saving_and_quitting_are_not_something_an_agent_can_do() {
        let mut ed = editor();
        for method in ["save", "shutdown", "quit", "format_disk"] {
            let ran = run_request(
                &mut ed,
                &request(1, method, json!({"path": "x.fnm"})),
                Origin::Program,
                "m",
            );
            let reply: Value = serde_json::from_str(&ran.answer.unwrap()).unwrap();
            assert!(reply.get("error").is_some(), "{method}: {reply}");
        }
    }

    #[test]
    fn a_failed_request_changes_nothing_and_leaves_no_card() {
        let mut ed = editor();
        let ran = run_request(
            &mut ed,
            &request(1, "rename_layer", json!({"id": 99, "name": "x"})),
            Origin::Assistant,
            "m",
        );
        assert!(ran.change.is_none());
        let reply: Value = serde_json::from_str(&ran.answer.unwrap()).unwrap();
        assert_eq!(reply["error"]["data"]["code"], "not_found");
    }

    #[test]
    fn an_agent_pauses_playback_instead_of_being_refused() {
        let mut ed = editor();
        ed.playing = true;
        let ran = run_request(
            &mut ed,
            &request(1, "add_layer", json!({"kind": "vector", "name": "A"})),
            Origin::Assistant,
            "m",
        );
        assert!(!ed.playing);
        assert!(ran.change.is_some());
    }

    #[test]
    fn steps_of_one_request_join_one_card_that_is_one_undo() {
        let mut ed = editor();
        let mut a = Assistant::default();
        let start = ed.history.cursor();
        for (i, name) in ["One", "Two", "Three"].into_iter().enumerate() {
            let ran = run_request(
                &mut ed,
                &request(i as u32, "add_layer", json!({"kind": "vector", "name": name})),
                Origin::Assistant,
                "m",
            );
            a.note(Origin::Assistant, ran.change.unwrap());
        }
        assert_eq!(a.entries.len(), 1);
        let Entry::Changes(card) = &a.entries[0] else {
            panic!("a card")
        };
        assert_eq!(card.lines.len(), 3);
        assert_eq!((card.before, card.after), (start, start + 3));
        // going to the card's `before` takes all three away at once
        ed.run(fanimate_editor::Action::GoToHistory(card.before));
        assert!(ed.doc.layers.is_empty());
    }

    #[test]
    fn a_change_by_someone_else_or_after_the_user_edited_starts_a_new_card() {
        let mut ed = editor();
        let mut a = Assistant::default();
        let one = run_request(
            &mut ed,
            &request(1, "add_layer", json!({"kind": "vector", "name": "A"})),
            Origin::Assistant,
            "m",
        );
        a.note(Origin::Assistant, one.change.unwrap());
        // another program's change is its own card
        let two = run_request(
            &mut ed,
            &request(2, "add_layer", json!({"kind": "vector", "name": "B"})),
            Origin::Program,
            "m",
        );
        a.note(Origin::Program, two.change.unwrap());
        assert_eq!(a.entries.len(), 2);
        // the user edits in between: the Assistant's next change is not joined to the older card
        ed.checkpoint("User edit");
        let three = run_request(
            &mut ed,
            &request(3, "add_layer", json!({"kind": "vector", "name": "C"})),
            Origin::Program,
            "m",
        );
        a.note(Origin::Program, three.change.unwrap());
        assert_eq!(a.entries.len(), 3);
    }

    #[test]
    fn looking_between_two_changes_keeps_one_card_and_a_new_message_starts_another() {
        let mut ed = editor();
        let mut a = Assistant::default();
        let mut add = |a: &mut Assistant, name: &str| {
            let ran = run_request(
                &mut ed,
                &request(1, "add_layer", json!({"kind": "vector", "name": name})),
                Origin::Assistant,
                "m",
            );
            a.note(Origin::Assistant, ran.change.unwrap());
        };
        a.begin_work();
        add(&mut a, "One");
        a.note_look("Looked at frame 1".into());
        add(&mut a, "Two");
        assert_eq!(a.entries.len(), 3);
        assert!(matches!(&a.entries[2], Entry::Changes(c) if c.lines.len() == 2));
        a.end_work();
        a.begin_work();
        add(&mut a, "Three");
        assert_eq!(a.entries.len(), 5);
        assert!(matches!(&a.entries[4], Entry::Changes(c) if c.lines.len() == 1));
    }

    #[test]
    fn a_few_frames_are_compared_from_first_to_last() {
        assert_eq!(frames_to_compare(&[], 3), [3]);
        assert_eq!(frames_to_compare(&[24, 1, 1], 1), [1, 24]);
        let many: Vec<i32> = (0..=90).collect();
        assert_eq!(frames_to_compare(&many, 200), [0, 30, 60, 90, 200]);
    }

    #[test]
    fn the_connect_commands_quote_a_path_with_spaces() {
        assert_eq!(
            connect_command("claude", "C:\\Program Files\\Fanimate\\fanimate-cli.exe"),
            "claude mcp add --scope user fanimate -- \"C:\\Program Files\\Fanimate\\fanimate-cli.exe\" mcp --app"
        );
        assert_eq!(
            connect_command("codex", "/opt/fanimate/fanimate-cli"),
            "codex mcp add fanimate -- /opt/fanimate/fanimate-cli mcp --app"
        );
        assert_eq!(
            connect_command("agy", "/opt/f/fanimate-cli"),
            "agy mcp add fanimate /opt/f/fanimate-cli mcp --app"
        );
    }

    #[test]
    fn provider_errors_say_what_to_do() {
        let key = explain(&ProviderError::Service {
            status: 401,
            message: "bad".into(),
        });
        assert!(key.contains("key"));
        assert!(
            explain(&ProviderError::Service {
                status: 429,
                message: String::new()
            })
            .contains("too many")
        );
        assert!(explain(&ProviderError::Transport("no route".into())).contains("no route"));
    }

    #[test]
    fn the_status_line_tells_looking_from_making() {
        assert_eq!(working_label("layers"), "Looking at the project");
        assert_eq!(working_label("add_layer"), "Making changes");
    }
}
