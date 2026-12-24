//! Try an installed agent without Fanimate's window, printing what it does:
//!
//! `cargo run -p fanimate-agent --example agent -- claude auto "Add a layer" PATH_TO_CLI [LINK_FILE]`
//!
//! It uses the person's own account, so it is run by hand, never by a test.
//! Every question the agent asks is answered no.

use std::time::{Duration, Instant};

use fanimate_agent::cli::{AgentKind, Answer, Event, Launch, Mode, Session, find};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [agent, mode, prompt, tools, rest @ ..] = args.as_slice() else {
        eprintln!("agent, ask or auto, a message, and the path of fanimate-cli");
        return;
    };
    let Some(kind) = AgentKind::ALL.into_iter().find(|k| k.command() == agent) else {
        eprintln!("no agent called {agent}");
        return;
    };
    let Some(program) = find(kind) else {
        eprintln!("{} is not installed", kind.label());
        return;
    };
    println!("{}", program.path.display());
    let base = std::env::temp_dir().join("fanimate-agent-example");
    let launch = Launch {
        program,
        folder: base.join("work"),
        files: base.clone(),
        tools: tools.into(),
        link: rest.first().map_or_else(|| base.join("link.json"), Into::into),
        model: rest.get(1).cloned(),
        mode: if mode == "auto" { Mode::Auto } else { Mode::Ask },
        resume: rest.get(2).cloned(),
    };
    let start = Instant::now();
    let session = match Session::start(kind, &launch, || {}) {
        Ok(session) => session,
        Err(why) => return eprintln!("{why}"),
    };
    session.prompt(prompt, &[]);
    while let Ok(event) = session.events.recv_timeout(Duration::from_secs(100)) {
        println!("{:>6} ms {event:?}", start.elapsed().as_millis());
        match event {
            Event::Ask(ask) => session.answer(&ask.id, Answer::No),
            Event::TurnEnd(_) | Event::Exited(_) => return,
            _ => {}
        }
    }
    println!("nothing more came");
}
