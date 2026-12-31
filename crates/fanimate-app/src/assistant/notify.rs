//! Telling the person that an agent has news while Fanimate is not in front:
//! the taskbar button flashes and the system shows a notification.

use std::process::{Command, Stdio};

use eframe::egui;

use super::sessions::State;
use crate::app::Shell;

/// What to say when a chat goes from `before` to `now`, if anything.
fn news(before: State, now: State) -> Option<&'static str> {
    match (before, now) {
        (State::Asking, State::Asking) => None,
        (_, State::Asking) => Some("The Assistant needs your answer"),
        (State::Working | State::Asking, State::Finished | State::Quiet) => {
            Some("The Assistant has finished")
        }
        _ => None,
    }
}

/// Look at every chat once a frame and tell the person what changed, if they
/// are somewhere else.
pub fn watch(ctx: &egui::Context, shell: &mut Shell) {
    let away = ctx.input(|i| i.viewport().focused) == Some(false);
    let mut found = Vec::new();
    for chat in std::iter::once(&mut shell.assistant).chain(&mut shell.open_chats) {
        let now = chat.state();
        let before = std::mem::replace(&mut chat.told, now);
        if let Some(what) = news(before, now) {
            found.push((what, chat.project));
        }
    }
    if !away {
        return;
    }
    for (what, project) in found {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        send(what, project_name(shell, project));
    }
}

/// The name of the project a chat works on. Never the chat's words, which
/// would show on a locked screen.
fn project_name(shell: &Shell, project: Option<u64>) -> String {
    match project.and_then(|id| shell.docs.tab_of(id)) {
        Some(tab) if shell.docs.active() != Some(tab) => {
            shell.docs.info(tab).map_or_else(String::new, |t| t.title.clone())
        }
        _ => crate::docs::project_name(&shell.editor),
    }
}

/// Show a system notification, off the UI thread. One that cannot be shown is
/// left at the taskbar flash.
fn send(title: &'static str, body: String) {
    if cfg!(test) {
        return;
    }
    std::thread::spawn(move || show(title, &body));
}

#[cfg(windows)]
fn show(title: &str, body: &str) {
    use std::os::windows::process::CommandExt;
    use std::sync::Once;

    const APP_ID: &str = "Fanimate.Fanimate";
    // Windows shows nothing from a program it has no name for. The installer
    // writes the same entry, and this covers a copy that was not installed.
    static NAMED: Once = Once::new();
    NAMED.call_once(|| {
        let mut reg = Command::new("reg");
        reg.args([
            "add",
            &format!(r"HKCU\Software\Classes\AppUserModelId\{APP_ID}"),
            "/v",
            "DisplayName",
            "/d",
            "Fanimate",
            "/f",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let _ = reg.status();
    });
    let _ = toast(APP_ID, title, body);
}

#[cfg(windows)]
fn toast(app: &str, title: &str, body: &str) -> windows::core::Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    let xml = format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        escaped(title),
        escaped(body)
    );
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app))?;
    notifier.Show(&ToastNotification::CreateToastNotification(&document)?)
}

/// `text` as it stands inside an XML element. Control characters, which XML
/// cannot hold, are left out.
#[cfg(windows)]
fn escaped(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
fn show(title: &str, body: &str) {
    // the words go in as arguments, so a name is never read as script
    let _ = Command::new("osascript")
        .args(["-e", "on run argv"])
        .args([
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
        ])
        .args(["-e", "end run", title, body])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn show(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["--app-name=Fanimate", "--", title, body])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_is_a_question_or_a_finish_and_is_told_once() {
        assert!(news(State::Working, State::Asking).is_some());
        assert!(news(State::Asking, State::Asking).is_none());
        assert!(news(State::Working, State::Finished).is_some());
        assert!(news(State::Working, State::Quiet).is_some());
        assert!(news(State::Finished, State::Quiet).is_none());
        assert!(news(State::Quiet, State::Working).is_none());
    }
}
