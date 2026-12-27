//! Earlier conversations, kept on this computer so they can be read again and
//! carried on: one small file each in `assistant/chats` of the data folder.
//!
//! A chat is written when a message is sent and when its answer is done. What
//! is kept is the words: pictures are not, and the changes in an old chat are
//! undone with the History panel. The agent's own record of the conversation
//! is the agent's; only its id is noted here, to carry it on.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;
use fanimate_agent::cli::{Answer, Ask, StepState};
use serde::{Deserialize, Serialize};

use super::agents::{Question, StepKind, StepRow, Thread, Work};
use super::{Assistant, Changes, Entry, Reply, Said};
use crate::markdown;

/// How many chats are kept; the oldest go first.
const MOST: usize = 50;

/// A file larger than this is not one of ours.
const LARGEST: u64 = 20_000_000;

#[derive(Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    /// The project it was about.
    pub project: String,
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// When it was last added to, in seconds since 1970.
    pub updated: u64,
    lines: Vec<Line>,
    #[serde(default)]
    thread: Option<Thread>,
}

impl Chat {
    pub fn when(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.updated)
    }
}

/// One entry of the transcript, as it is kept.
#[derive(Clone, Serialize, Deserialize)]
enum Line {
    You {
        text: String,
        pictures: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mentions: Vec<String>,
    },
    Reply(String),
    Work(u64),
    Thought(String),
    Look(String),
    Outside {
        title: String,
        failed: bool,
    },
    Asked {
        title: String,
        detail: String,
        answer: Option<bool>,
    },
    Changes {
        who: String,
        lines: Vec<String>,
        undone: bool,
        kept: bool,
    },
    Notice(String),
    Problem(String),
}

/// The chats on this computer, newest first.
#[derive(Default)]
pub struct Chats {
    pub list: Vec<Chat>,
    reading: Option<Receiver<Vec<Chat>>>,
    read: bool,
}

fn folder() -> Option<PathBuf> {
    crate::data::dir().map(|dir| dir.join("assistant").join("chats"))
}

fn read_all(folder: &Path) -> Vec<Chat> {
    let mut chats: Vec<Chat> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() <= LARGEST))
        .filter_map(|e| {
            let chat: Chat = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
            // the name is where it is written again, so it is only ever believed when it is the file's own
            (e.path().file_stem()?.to_str()? == chat.id).then_some(chat)
        })
        .collect();
    chats.sort_by_key(|c| std::cmp::Reverse(c.updated));
    chats
}

fn write(folder: &Path, chat: &Chat) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let part = folder.join(format!("{}.part", chat.id));
    std::fs::write(&part, serde_json::to_vec(chat)?)?;
    std::fs::rename(&part, folder.join(format!("{}.json", chat.id)))
}

impl Chats {
    /// Read the folder on a thread, the first time.
    pub fn look(&mut self, ctx: &egui::Context) {
        if let Some(reading) = &self.reading {
            match reading.try_recv() {
                Ok(found) => {
                    // one written while the folder was being read is newer than what was read
                    for chat in found {
                        if !self.list.iter().any(|c| c.id == chat.id) {
                            self.list.push(chat);
                        }
                    }
                    self.reading = None;
                }
                Err(TryRecvError::Disconnected) => self.reading = None,
                Err(TryRecvError::Empty) => {}
            }
        } else if !self.read {
            self.read = true;
            let Some(folder) = folder() else { return };
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            let started = std::thread::Builder::new()
                .name("fanimate-read-chats".into())
                .spawn(move || {
                    let _ = tx.send(read_all(&folder));
                    ctx.request_repaint();
                });
            self.reading = started.is_ok().then_some(rx);
        }
    }

    /// Whether the folder has been read.
    pub fn known(&self) -> bool {
        self.read && self.reading.is_none()
    }

    fn keep(&mut self, chat: Chat) {
        if let Some(folder) = folder()
            && let Err(e) = write(&folder, &chat)
        {
            log::warn!("could not save the chat: {e}");
        }
        self.list.retain(|c| c.id != chat.id);
        self.list.insert(0, chat);
        if self.known() {
            while self.list.len() > MOST {
                if let Some(oldest) = self.list.last().map(|c| c.id.clone()) {
                    self.remove(&oldest);
                }
            }
        }
    }

    /// Delete a chat from this computer.
    pub fn remove(&mut self, id: &str) {
        // only ids that came from the list, which are file names in the folder
        if let Some(i) = self.list.iter().position(|c| c.id == id) {
            self.list.remove(i);
            if let Some(folder) = folder() {
                let _ = std::fs::remove_file(folder.join(format!("{id}.json")));
            }
        }
    }
}

/// The first words of a chat, to know it by.
fn title(text: &str, pictures: usize) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if line.is_empty() {
        return if pictures > 1 { "Pictures" } else { "A picture" }.to_owned();
    }
    let mut short: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        short.push('…');
    }
    short
}

fn to_line(entry: &Entry) -> Option<Line> {
    Some(match entry {
        Entry::You(said) => Line::You {
            mentions: said.mentions.clone(),
            text: said.text.clone(),
            pictures: said.pictures.len() + said.lost,
        },
        Entry::Reply(reply) => Line::Reply(reply.text.clone()),
        Entry::Work(work) => Line::Work(work.took?),
        Entry::Step(step) => match step.kind {
            StepKind::Thought => Line::Thought(step.title.clone()),
            StepKind::Look => Line::Look(step.title.clone()),
            StepKind::Outside => Line::Outside {
                title: step.title.clone(),
                failed: step.state == StepState::Failed,
            },
        },
        Entry::Ask(q) => Line::Asked {
            title: q.ask.title.clone(),
            detail: q.ask.detail.clone(),
            answer: q.answer.map(|a| a != Answer::No),
        },
        Entry::Changes(c) => Line::Changes {
            who: c.who.clone(),
            lines: c.lines.clone(),
            undone: c.undone,
            kept: c.kept,
        },
        // its pictures and addresses are not kept
        Entry::Art(search) => Line::Notice(format!("Searched online for \"{}\".", search.query)),
        Entry::Notice(text) => Line::Notice(text.clone()),
        Entry::Problem(text) => Line::Problem(text.clone()),
    })
}

fn to_entry(line: Line) -> Entry {
    let step = |title, kind, state| {
        Entry::Step(StepRow {
            id: String::new(),
            title,
            state,
            kind,
            picture: None,
            open: false,
        })
    };
    match line {
        Line::You {
            text,
            pictures,
            mentions,
        } => Entry::You(Said {
            text,
            mentions,
            pictures: Vec::new(),
            lost: pictures,
        }),
        Line::Reply(text) => Entry::Reply(Reply {
            blocks: markdown::parse(&text),
            text,
        }),
        Line::Work(took) => Entry::Work(Work::over(took)),
        Line::Thought(title) => step(title, StepKind::Thought, StepState::Done),
        Line::Look(title) => step(title, StepKind::Look, StepState::Done),
        Line::Outside { title, failed } => step(
            title,
            StepKind::Outside,
            if failed {
                StepState::Failed
            } else {
                StepState::Done
            },
        ),
        Line::Asked {
            title,
            detail,
            answer,
        } => Entry::Ask(Question {
            ask: Ask {
                id: String::new(),
                title,
                detail,
                always: false,
            },
            answer: answer.map(|yes| if yes { Answer::Once } else { Answer::No }),
            gone: true,
        }),
        Line::Changes {
            who,
            lines,
            undone,
            kept,
        } => Entry::Changes(Changes::past(who, lines, undone, kept)),
        Line::Notice(text) => Entry::Notice(text),
        Line::Problem(text) => Entry::Problem(text),
    }
}

impl Assistant {
    /// Write the conversation down when there is something new in it.
    pub(super) fn keep_chat(&mut self, project: &str, path: Option<&Path>) {
        let now = self.settled();
        if now == self.kept_at {
            return;
        }
        self.kept_at = now;
        let Some(title) = self.entries.iter().find_map(|e| match e {
            Entry::You(said) => Some(title(&said.text, said.pictures.len() + said.lost)),
            _ => None,
        }) else {
            return;
        };
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let id = self
            .chat
            .get_or_insert_with(|| format!("{}-{}-{}", since.as_millis(), std::process::id(), self.serial))
            .clone();
        // a chat stays with the project it began on
        let before = self.chats.list.iter().find(|c| c.id == id);
        let chat = Chat {
            title,
            project: before.map_or_else(|| project.to_owned(), |c| c.project.clone()),
            path: before
                .and_then(|c| c.path.clone())
                .or_else(|| path.map(Path::to_path_buf)),
            updated: since.as_secs(),
            lines: self.entries.iter().filter_map(to_line).collect(),
            thread: self.thread.clone().filter(Thread::begun),
            id,
        };
        self.chats.keep(chat);
    }

    /// Show an earlier conversation, to read or to carry on.
    pub fn open_chat(&mut self, id: &str) {
        let Some(chat) = self.chats.list.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        self.clear();
        self.entries = chat.lines.into_iter().map(to_entry).collect();
        self.thread = chat.thread.filter(Thread::can_go_on);
        self.kept_at = self.settled();
        self.chat = Some(chat.id);
        self.scroll_to_end = true;
        self.focus_input = true;
    }

    /// How many things have happened that are worth writing the chat down for.
    fn settled(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| match e {
                Entry::You(_) => true,
                Entry::Work(w) => w.took.is_some(),
                Entry::Changes(c) => c.undone || c.kept,
                _ => false,
            })
            .count()
    }

    /// Delete a chat; the one on screen starts over.
    pub fn delete_chat(&mut self, id: &str) {
        self.chats.remove(id);
        if self.chat.as_deref() == Some(id) {
            self.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talked() -> Assistant {
        let mut a = Assistant::default();
        a.entries.push(Entry::You(Said {
            text: "\nMake him wave\nslowly".into(),
            mentions: Default::default(),
            pictures: Vec::new(),
            lost: 1,
        }));
        a.begin_work();
        a.note_look("Looked at the layers".into());
        a.end_work();
        a.say("He **waves**.");
        a.entries.push(Entry::Changes(Changes::past(
            "Claude Code".into(),
            vec!["Set the angle".into()],
            false,
            true,
        )));
        a.entries.push(Entry::Notice("Stopped.".into()));
        a
    }

    #[test]
    fn a_chat_reads_the_same_after_it_was_written() {
        let folder = std::env::temp_dir().join(format!("fanimate-chats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let chat = |id: &str, updated| Chat {
            id: id.into(),
            title: title("\nMake him wave\nslowly", 0),
            project: "Boy".into(),
            path: None,
            updated,
            lines: talked().entries.iter().filter_map(to_line).collect(),
            thread: None,
        };
        write(&folder, &chat("a", 10)).unwrap();
        write(&folder, &chat("b", 20)).unwrap();
        std::fs::write(folder.join("broken.json"), "{").unwrap();
        std::fs::write(
            folder.join("other.json"),
            serde_json::to_vec(&chat("../a", 30)).unwrap(),
        )
        .unwrap();
        let read = read_all(&folder);
        assert_eq!(read.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(read[0].title, "Make him wave");
        let entries: Vec<Entry> = read[0].lines.iter().cloned().map(to_entry).collect();
        assert!(matches!(&entries[0], Entry::You(s) if s.lost == 1 && s.text.contains("slowly")));
        assert!(matches!(&entries[1], Entry::Work(w) if w.took.is_some() && !w.open));
        assert!(matches!(&entries[3], Entry::Reply(r) if r.text == "He **waves**." && !r.blocks.is_empty()));
        assert!(matches!(&entries[4], Entry::Changes(c) if c.kept && c.who == "Claude Code"));
        assert_eq!(entries.len(), 6);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_long_first_message_makes_a_short_title() {
        assert_eq!(title(&"a".repeat(90), 0).chars().count(), 81);
        assert_eq!(title("  ", 1), "A picture");
    }
}
