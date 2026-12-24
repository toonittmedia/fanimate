//! A running agent: its process, the threads that read and write it, and the
//! translator between them.
//!
//! The window only ever sends into channels and drains events, so an agent
//! that is slow, silent or gone never holds up a frame.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::Value;

use super::{AgentKind, Answer, Attachment, Event, Launch, Talk, short, talk};

/// The longest line read from an agent, in bytes (a picture can be in it).
const MAX_LINE: u64 = 64 * 1024 * 1024;

/// What an agent leaves in the environment of the programs it starts. An
/// agent Fanimate starts must not think it is part of the one Fanimate itself
/// was started from.
const NOT_INHERITED: [&str; 14] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_AGENT_SDK_VERSION",
    "AI_AGENT",
];

type SharedTalk = Arc<Mutex<Box<dyn Talk>>>;

pub struct Session {
    talk: SharedTalk,
    lines: Sender<Value>,
    pub events: Receiver<Event>,
    child: Arc<Mutex<Child>>,
}

/// The translator, whatever happened to the thread that last had it.
fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A program with no console window of its own.
fn quiet(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

impl Session {
    /// Start the agent. `wake` is called whenever there is something to read.
    pub fn start(
        kind: AgentKind,
        launch: &Launch,
        wake: impl Fn() + Send + Clone + 'static,
    ) -> Result<Self, String> {
        let could_not = |e: std::io::Error| format!("{} could not be started: {e}", kind.label());
        let mut talk = talk(kind, launch);
        std::fs::create_dir_all(&launch.files).map_err(could_not)?;
        std::fs::create_dir_all(&launch.folder).map_err(could_not)?;
        let mut command = quiet(&launch.program.path);
        command
            .args(&launch.program.before)
            .args(talk.arguments(launch).map_err(could_not)?)
            .current_dir(&launch.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in NOT_INHERITED {
            command.env_remove(name);
        }
        command.envs(talk.environment());
        #[cfg(unix)]
        {
            // its own group, so that stopping it stops what it started
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(could_not)?;
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(format!("{} could not be started", kind.label()));
        };
        let child = Arc::new(Mutex::new(child));
        let (lines, outgoing) = mpsc::channel::<Value>();
        let (tell, events) = mpsc::channel::<Event>();
        for line in talk.open() {
            let _ = lines.send(line);
        }
        let talk: SharedTalk = Arc::new(Mutex::new(talk));

        let thread = |name: &str| std::thread::Builder::new().name(format!("fanimate-agent-{name}"));
        thread("write")
            .spawn(move || {
                while let Ok(line) = outgoing.recv() {
                    if writeln!(stdin, "{line}").and_then(|()| stdin.flush()).is_err() {
                        return;
                    }
                }
                // the channel is closed: closing its input asks the agent to end
            })
            .map_err(could_not)?;

        // the last things it complained about, for when it ends by itself
        let complaints = Arc::new(Mutex::new(VecDeque::<String>::new()));
        let complaint_reader = {
            let complaints = complaints.clone();
            thread("errors")
                .spawn(move || {
                    for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                        let mut kept = lock(&complaints);
                        kept.push_back(String::from_utf8_lossy(&line).trim().to_owned());
                        if kept.len() > 8 {
                            kept.pop_front();
                        }
                    }
                })
                .map_err(could_not)?
        };
        {
            let (talk, lines, child) = (talk.clone(), lines.clone(), child.clone());
            thread("read")
                .spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = Vec::new();
                    loop {
                        line.clear();
                        match reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        // anything that is not a message (a banner, a warning) is not for us
                        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                            continue;
                        };
                        let heard = lock(&talk).hear(&message);
                        for reply in heard.send {
                            let _ = lines.send(reply);
                        }
                        let news = !heard.events.is_empty();
                        for event in heard.events {
                            if tell.send(event).is_err() {
                                return;
                            }
                        }
                        if news {
                            wake();
                        }
                    }
                    let _ = lock(&child).wait();
                    let _ = complaint_reader.join();
                    let said = lock(&complaints).iter().cloned().collect::<Vec<_>>().join("\n");
                    let _ = tell.send(Event::Exited(short(&said, 600)));
                    wake();
                })
                .map_err(could_not)?;
        }
        Ok(Self {
            talk,
            lines,
            events,
            child,
        })
    }

    fn send(&self, lines: Vec<Value>) {
        for line in lines {
            let _ = self.lines.send(line);
        }
    }

    pub fn prompt(&self, text: &str, pictures: &[Attachment]) {
        let lines = lock(&self.talk).prompt(text, pictures);
        self.send(lines);
    }

    pub fn answer(&self, id: &str, answer: Answer) {
        let lines = lock(&self.talk).answer(id, answer);
        self.send(lines);
    }

    /// Ask it to stop the message it is working on.
    pub fn stop(&self) {
        let lines = lock(&self.talk).stop();
        self.send(lines);
    }
}

impl Drop for Session {
    /// End the agent and everything it started.
    fn drop(&mut self) {
        // The reader may be waiting on the child with the lock held, in which
        // case it has ended already.
        let Ok(mut child) = self.child.try_lock() else {
            return;
        };
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let id = child.id().to_string();
        // started and left to finish: waiting for it would hold up the window
        #[cfg(windows)]
        let ended = quiet(Path::new("taskkill"))
            .args(["/PID", &id, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        #[cfg(not(windows))]
        let ended = quiet(Path::new("kill"))
            .args(["-TERM", "--", &format!("-{id}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if ended.is_err() {
            let _ = child.kill();
        }
    }
}
