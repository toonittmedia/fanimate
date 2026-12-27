//! Several conversations at once, each with its own project.
//!
//! The one on screen is `shell.assistant`; the rest wait in
//! `shell.open_chats` and go on working. A chat belongs to the tab it was
//! started on: the panel follows the tab in front, and a chat behind does its
//! work with its own project swapped in for the length of one step, so an edit
//! can never land in whichever project happens to be in front.

use eframe::egui;

use super::{Assistant, View, step};
use crate::app::Shell;

/// What a conversation is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Quiet,
    /// Finished while the person was looking elsewhere.
    Finished,
    Working,
    /// Waiting for an answer from the person.
    Asking,
}

impl State {
    /// What it says beside the chat.
    pub fn words(self) -> &'static str {
        match self {
            Self::Quiet => "",
            Self::Finished => "Finished",
            Self::Working => "Working",
            Self::Asking => "Needs your answer",
        }
    }
}

/// One open conversation, for the list and the indicators.
pub struct Open {
    pub serial: u32,
    /// The tab it belongs to.
    pub project: Option<u64>,
    pub title: String,
    pub state: State,
    /// How long the message being worked on has taken.
    pub seconds: Option<u64>,
}

/// Everything the conversations share: it goes to whichever one is current.
fn hand_over(from: &mut Assistant, to: &mut Assistant) {
    use std::mem::swap;
    swap(&mut from.chats, &mut to.chats);
    swap(&mut from.installed, &mut to.installed);
    swap(&mut from.lists, &mut to.lists);
    swap(&mut from.place, &mut to.place);
    swap(&mut from.key_draft, &mut to.key_draft);
    swap(&mut from.key_message, &mut to.key_message);
    swap(&mut from.host, &mut to.host);
    swap(&mut from.host_error, &mut to.host_error);
    // other programs act on the project in front, whichever chat is shown
    swap(&mut from.socket, &mut to.socket);
}

impl Assistant {
    pub fn state(&self) -> State {
        if self.asking() {
            State::Asking
        } else if self.running() || !self.queued.is_empty() {
            State::Working
        } else if self.unseen {
            State::Finished
        } else {
            State::Quiet
        }
    }

    /// Whether there is anything to lose by dropping it.
    fn worth_keeping(&self) -> bool {
        self.running() || !self.queued.is_empty() || !self.entries.is_empty() || !self.draft.is_empty()
    }

    /// The first words the person said in it.
    pub fn first_words(&self) -> String {
        self.entries
            .iter()
            .find_map(|e| match e {
                super::Entry::You(said) => said.text.lines().next().map(str::to_owned),
                _ => None,
            })
            .unwrap_or_else(|| "New chat".to_owned())
    }
}

/// Show `next` and put the chat that was on screen behind, if it is worth it.
fn put_on_screen(shell: &mut Shell, mut next: Assistant) {
    let view = shell.assistant.view;
    hand_over(&mut shell.assistant, &mut next);
    next.view = view;
    next.unseen = false;
    next.scroll_to_end = true;
    let old = std::mem::replace(&mut shell.assistant, next);
    if old.worth_keeping() {
        shell.open_chats.push(old);
    }
}

/// Keep the panel on the project in front, and drop the chats of closed tabs.
pub fn follow(shell: &mut Shell) {
    // dropping one ends its agent
    let docs = &shell.docs;
    shell
        .open_chats
        .retain(|c| c.project.is_none_or(|id| docs.contains_id(id)));
    if shell.assistant.project.is_some_and(|id| !docs.contains_id(id)) {
        shell.assistant.clear();
        shell.assistant.project = None;
    }
    if shell.docs.home_front() {
        return;
    }
    let front = shell.docs.active_id();
    if shell.assistant.project.is_none() {
        shell.assistant.project = front;
    } else if shell.assistant.project != front {
        let next = match shell.open_chats.iter().rposition(|c| c.project == front) {
            Some(i) => shell.open_chats.remove(i),
            None => Assistant::for_project(front),
        };
        put_on_screen(shell, next);
        shell.assistant.leave_input = true;
    }
    if shell.ui.assistant_shown {
        shell.assistant.unseen = false;
    }
}

/// Start another conversation on this project. One that is working carries on
/// behind it.
pub fn new_chat(shell: &mut Shell) {
    if shell.assistant.running() || !shell.assistant.queued.is_empty() {
        let next = Assistant::for_project(shell.assistant.project);
        put_on_screen(shell, next);
    } else {
        shell.assistant.clear();
    }
    shell.assistant.show(View::Chat);
}

/// Every conversation that is open, the one on screen first.
pub fn open(shell: &Shell) -> Vec<Open> {
    std::iter::once(&shell.assistant)
        .chain(shell.open_chats.iter().rev())
        .filter(|c| c.worth_keeping())
        .map(|c| Open {
            serial: c.serial,
            project: c.project,
            title: c.first_words(),
            state: c.state(),
            seconds: c.elapsed(),
        })
        .collect()
}

/// The saved chats that are working or have news.
pub fn running_chats(shell: &Shell) -> Vec<String> {
    std::iter::once(&shell.assistant)
        .chain(&shell.open_chats)
        .filter(|c| c.state() != State::Quiet)
        .filter_map(|c| c.saved_id().map(str::to_owned))
        .collect()
}

/// The most pressing thing any conversation is doing, `project`'s alone when
/// one is named.
pub fn overall(shell: &Shell, project: Option<u64>) -> State {
    std::iter::once(&shell.assistant)
        .chain(&shell.open_chats)
        .filter(|c| project.is_none() || c.project == project)
        .map(Assistant::state)
        .max()
        .unwrap_or(State::Quiet)
}

/// Bring a conversation to the screen, with its project.
pub fn show(shell: &mut Shell, serial: u32) {
    if shell.assistant.serial == serial {
        shell.assistant.show(View::Chat);
    } else if let Some(i) = shell.open_chats.iter().position(|c| c.serial == serial) {
        let next = shell.open_chats.remove(i);
        let project = next.project;
        put_on_screen(shell, next);
        shell.assistant.show(View::Chat);
        if let Some(tab) = project.and_then(|id| shell.docs.tab_of(id)) {
            shell.switch_tab(tab);
        }
    }
}

/// The saved chat with this id is open already: show it rather than a copy.
pub fn show_saved(shell: &mut Shell, id: &str) -> bool {
    let serial = std::iter::once(&shell.assistant)
        .chain(&shell.open_chats)
        .find(|c| c.is_chat(id))
        .map(|c| c.serial);
    if let Some(serial) = serial {
        show(shell, serial);
    }
    serial.is_some()
}

/// How often Stop has been pressed in the conversation with this number, for
/// work of its that finishes late. None when it is gone.
pub fn stops_of(shell: &Shell, serial: u32) -> Option<u32> {
    std::iter::once(&shell.assistant)
        .chain(&shell.open_chats)
        .find(|c| c.serial == serial)
        .map(|c| c.stops)
}

/// Run `f` as the conversation with this number, with its own project as the
/// live editor. False when the conversation is gone.
pub fn as_chat(shell: &mut Shell, serial: u32, f: impl FnOnce(&mut Shell)) -> bool {
    if shell.assistant.serial == serial {
        with_its_project(shell, f);
        return true;
    }
    let Some(i) = shell.open_chats.iter().position(|c| c.serial == serial) else {
        return false;
    };
    behind(shell, i, |shell| with_its_project(shell, f));
    true
}

/// Put the chat at `i` where the one on screen is for as long as `f` runs.
fn behind(shell: &mut Shell, i: usize, f: impl FnOnce(&mut Shell)) {
    // taken out, so `f` sees a whole Shell
    let mut chat = shell.open_chats.remove(i);
    std::mem::swap(&mut shell.assistant, &mut chat);
    hand_over(&mut chat, &mut shell.assistant);
    f(shell);
    hand_over(&mut shell.assistant, &mut chat);
    std::mem::swap(&mut shell.assistant, &mut chat);
    shell.open_chats.insert(i, chat);
}

/// Give every conversation behind the screen its turn.
pub(super) fn step_behind(ctx: &egui::Context, shell: &mut Shell) {
    for i in 0..shell.open_chats.len() {
        behind(shell, i, |shell| {
            let was_busy = shell.assistant.running();
            with_its_project(shell, |shell| step(ctx, shell));
            if was_busy && !shell.assistant.running() {
                shell.assistant.unseen = true;
            }
        });
    }
}

/// Run `f` with the current conversation's project as the live editor. The
/// editor and its crash journal are swapped in from its tab and back.
fn with_its_project(shell: &mut Shell, f: impl FnOnce(&mut Shell)) {
    let project = shell.assistant.project;
    shell.assistant.serving = true;
    let parked = project
        .filter(|id| shell.docs.active_id() != Some(*id))
        .and_then(|id| shell.docs.tab_of(id));
    match parked {
        None => f(shell),
        Some(tab) => {
            if let Some(mut parked) = shell.docs.take_parked_state(tab) {
                parked.swap(&mut shell.editor, &mut shell.recovery.session);
                f(shell);
                crate::recovery::tick_parked(shell);
                parked.swap(&mut shell.editor, &mut shell.recovery.session);
                let info = parked.info();
                shell.docs.put_parked_state(tab, parked, info);
            }
        }
    }
    shell.assistant.serving = false;
}
