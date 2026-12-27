//! The Assistant column: a conversation about the open project, with what the
//! model changed shown as cards that can be undone as one step.
//!
//! What answers is an agent installed on this computer or a model reached with
//! a key; the picker under the message box chooses. While it works, a line over
//! the box says what it is doing and for how long, and each look, thought and
//! outside step is a row; when it is done they fold under "Worked for 34s".
//! Setup (an agent, a provider, a key, permission to send) is in the panel, not
//! a dialog: it shows by itself until it is done, and the gear brings it back.
//! The chat, the earlier chats and the settings take turns in the column. What
//! is said in the chat can be selected and copied, unlike the rest of the app.
//! The message box runs on `Enter`; `Shift+Enter` is a new line; `@` lists the
//! layers to name one; pictures are pasted, dropped or chosen. What is sent
//! with a message (the project's size, the playhead, the selected layers) is
//! written under the box, so nothing leaves without being visible.

use eframe::egui::{self, Align, Id, Key, Layout, Margin, Modifiers, RichText, Stroke};

use std::path::PathBuf;
use std::time::SystemTime;

use fanimate_agent::cli::{AgentKind, Answer, Mode, StepState};
use fanimate_editor::StatusKind;

use crate::app::Shell;
use crate::assistant::{
    self, ArtPick, ArtState, Chat, Engine, Entry, From, ListState, Message, Picture, Preview, ProviderKind,
    Said, Source, StepKind, StepRow, View, length,
};
use crate::icons::{self, Icon};
use crate::kit;
use crate::markdown;
use crate::menus;
use crate::theme::Palette;
use crate::yourfiles;

const MARGIN: i8 = 10;

pub fn show(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    shell.assistant.place = Some(ui.max_rect());
    // before the message box, so the preview has its keys first
    if let Some(preview) = &mut shell.assistant.preview
        && !preview.show(ui.ctx(), &p)
    {
        shell.assistant.preview = None;
    }
    header(ui, shell);
    if let Some(why) = assistant::unavailable(shell) {
        egui::Frame::NONE
            .inner_margin(Margin::same(MARGIN))
            .show(ui, |ui| {
                kit::note(ui, &p, why);
                if shell.ai.off && ui.button("Turn on AI features").clicked() {
                    shell.ai.off = false;
                }
            });
        return;
    }
    shell.assistant.installed.look(ui.ctx(), false);
    assistant::load_models(ui.ctx(), shell);
    shell.assistant.chats.look(ui.ctx());
    let panel = egui::Frame::NONE.fill(p.panel);
    // the message box is the bottom of the column; the transcript fills what is left
    let chat = shell.assistant.view == View::Chat;
    if chat || shell.assistant.working().is_some() {
        egui::Panel::bottom(Id::new("assistant-composer"))
            .resizable(false)
            .frame(panel.inner_margin(Margin::same(MARGIN)))
            .show(ui, |ui| {
                if chat {
                    composer(ui, shell);
                } else {
                    // work goes on behind the other views, and may be waiting for an answer
                    status(ui, shell);
                    if ui.button("Back to chat").clicked() {
                        shell.assistant.show(View::Chat);
                    }
                }
            });
    }
    egui::CentralPanel::default()
        .frame(panel)
        .show(ui, |ui| body(ui, shell));
}

/// A small picture that opens large when clicked.
fn thumbnail(ui: &mut egui::Ui, picture: &Picture, most: egui::Vec2) -> bool {
    let size = picture.small.size_vec2();
    let scale = (most.x / size.x).min(most.y / size.y).min(1.0);
    let image = egui::Image::new((picture.small.id(), size * scale))
        .corner_radius(4)
        .sense(egui::Sense::click());
    let response = ui.add(image).on_hover_cursor(egui::CursorIcon::PointingHand);
    named(response, "Preview the picture").clicked()
}

/// The preview of picture `at` of a message's pictures.
fn preview_of<'a>(pictures: impl IntoIterator<Item = (String, &'a Picture)>, at: usize) -> Option<Preview> {
    let named = pictures
        .into_iter()
        .map(|(name, picture)| (name, picture.full.clone()));
    Preview::new(named.collect(), at)
}

/// The pictures of a message, under one name: the preview counts them.
fn message_pictures<'a>(
    pictures: impl Iterator<Item = &'a Picture>,
) -> impl Iterator<Item = (String, &'a Picture)> {
    pictures.map(|p| ("Picture".to_string(), p))
}

/// What it looked at while working on the message that row `index` belongs to,
/// and where that row is among them.
fn looks(entries: &[Entry], index: usize) -> Option<Preview> {
    let start = entries[..index]
        .iter()
        .rposition(|e| matches!(e, Entry::Work(_) | Entry::You(_)))
        .map_or(0, |i| i + 1);
    let mut at = 0;
    let mut seen = Vec::new();
    for (i, entry) in entries.iter().enumerate().skip(start) {
        match entry {
            Entry::Work(_) | Entry::You(_) => break,
            Entry::Step(step) => {
                if let Some(picture) = &step.picture {
                    if i == index {
                        at = seen.len();
                    }
                    seen.push((step.title.clone(), picture));
                }
            }
            _ => {}
        }
    }
    preview_of(seen, at)
}

/// Give a button that is only an icon its name, for screen readers.
fn named(button: egui::Response, name: &str) -> egui::Response {
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    button
}

/// An icon button of the header, with what it does.
fn header_button(ui: &mut egui::Ui, icon: Icon, on: bool, name: &str) -> bool {
    named(icons::button(ui, icon, 24.0, on, false), name)
        .on_hover_text(name)
        .clicked()
}

fn header(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let view = shell.assistant.view;
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(MARGIN, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let title = match view {
                    View::Chat => {
                        ui.add(icons::image(ui.ctx(), Icon::Assistant, 16.0, p.accent));
                        "Assistant"
                    }
                    View::History => "Earlier chats",
                    View::Settings => "Settings",
                };
                if view != View::Chat && header_button(ui, Icon::Back, false, "Back to chat") {
                    shell.assistant.show(View::Chat);
                }
                let color = if view == View::Chat { p.accent } else { p.text };
                ui.label(RichText::new(title).strong().size(13.0).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if header_button(ui, Icon::Close, false, "Close the Assistant") {
                        shell.ui.toggle_assistant = true;
                    }
                    if assistant::unavailable(shell).is_some() {
                        return;
                    }
                    if header_button(ui, Icon::Settings, view == View::Settings, "Settings") {
                        shell.assistant.toggle(View::Settings);
                    }
                    if (view == View::History
                        || !shell.assistant.chats.list.is_empty()
                        || !shell.open_chats.is_empty())
                        && header_button(ui, Icon::Chats, view == View::History, "Earlier chats")
                    {
                        shell.assistant.toggle(View::History);
                    }
                    if view != View::Settings
                        && !shell.assistant.entries.is_empty()
                        && ui.small_button("New chat").clicked()
                    {
                        assistant::new_chat(shell);
                    }
                });
            });
        });
}

/// Whether the person still has to install an agent, choose a key or allow sending.
fn needs_setup(shell: &Shell) -> bool {
    let ai = &shell.ai;
    if let Engine::Agent(kind) = assistant::engine(shell) {
        return !ai.agent_allowed(kind) || !shell.assistant.installed.kinds().contains(&kind);
    }
    !ai.is_allowed() || (!ai.is_local() && shell.keys.get(ai.provider).is_none())
}

fn body(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let view = shell.assistant.view;
    // each view keeps its own scroll position
    egui::ScrollArea::vertical()
        .id_salt(("assistant-body", view as u8))
        .auto_shrink(false)
        .stick_to_bottom(view == View::Chat)
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(MARGIN, 0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // agents take a moment to find: do not ask for a key and then take it back
                    let looking = !shell.assistant.installed.known();
                    match view {
                        View::History => chats(ui, shell),
                        _ if looking => kit::note(ui, &p, "Looking for agents on this computer…"),
                        View::Settings => settings(ui, shell),
                        View::Chat => {
                            if needs_setup(shell) {
                                heading(ui, &p, "Get started");
                                connection(ui, shell);
                            } else if shell.assistant.entries.is_empty() {
                                examples(ui, shell);
                            }
                            transcript(ui, shell);
                        }
                    }
                    ui.add_space(8.0);
                });
        });
}

/// A few requests to begin with. One click puts it in the box to change or send.
fn examples(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    kit::note(ui, &p, "Try one of these:");
    for text in [
        "Fade the title in over 12 frames",
        "Make the selected layer bounce",
        "What is in this project?",
    ] {
        ui.add_space(4.0);
        if ui.add(egui::Button::new(text).wrap()).clicked() {
            text.clone_into(&mut shell.assistant.draft.text);
            shell.assistant.focus_input = true;
        }
    }
}

/// Earlier chats: this project's first, then the others.
fn chats(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    open_chats(ui, shell);
    let running = assistant::running_chats(shell);
    let a = &shell.assistant;
    if a.chats.list.is_empty() {
        kit::note(ui, &p, "No earlier chats.");
        return;
    }
    let (path, name) = (shell.editor.path.as_deref(), &shell.editor.doc.name);
    let here = |chat: &Chat| match (chat.path.as_deref(), path) {
        (Some(theirs), Some(ours)) => theirs == ours,
        (None, None) => chat.project == *name,
        _ => false,
    };
    let now = SystemTime::now();
    // what a row shows, so the list is not borrowed while it is drawn
    let row = |chat: &Chat| ChatRow {
        id: chat.id.clone(),
        title: chat.title.clone(),
        note: format!("{}, {}", chat.project, yourfiles::when(chat.when(), now)),
        open: a.is_chat(&chat.id),
        deleting: a.deleting.as_ref() == Some(&chat.id),
    };
    // one listed as running above is not listed again
    let (ours, others): (Vec<&Chat>, Vec<&Chat>) = a
        .chats
        .list
        .iter()
        .filter(|c| !running.contains(&c.id))
        .partition(|c| here(c));
    let groups = [("This project", ours), ("Other projects", others)]
        .map(|(title, list)| (title, list.into_iter().map(row).collect::<Vec<_>>()));
    for (title, rows) in groups {
        if rows.is_empty() {
            continue;
        }
        ui.add_space(4.0);
        ui.label(RichText::new(title).size(11.0).color(p.text_muted));
        for row in rows {
            match chat_row(ui, &p, &row) {
                Some(ChatClick::Open) => {
                    if !row.open && !assistant::show_saved(shell, &row.id) {
                        assistant::new_chat(shell);
                        shell.assistant.open_chat(&row.id);
                    }
                    shell.assistant.show(View::Chat);
                }
                Some(ChatClick::AskDelete) => shell.assistant.deleting = Some(row.id),
                Some(ChatClick::Delete) => {
                    shell.assistant.delete_chat(&row.id);
                    shell.assistant.deleting = None;
                }
                Some(ChatClick::Cancel) => shell.assistant.deleting = None,
                None => {}
            }
        }
    }
}

/// The conversations that are working or waiting, on any project.
fn open_chats(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let busy: Vec<_> = assistant::open(shell)
        .into_iter()
        .filter(|c| c.state != assistant::State::Quiet)
        .collect();
    if busy.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Active").size(11.0).color(p.text_muted));
    let mut chosen = None;
    for chat in busy {
        let project = chat
            .project
            .and_then(|id| shell.docs.tab_of(id))
            .and_then(|tab| shell.docs.info(tab))
            .map_or("Project", |info| info.title.as_str());
        let note = shell.board.of(chat.serial).map_or("", |s| s.note.as_str());
        if running_row(
            ui,
            &p,
            &chat,
            project,
            note,
            chat.serial == shell.assistant.serial,
        ) {
            chosen = Some(chat.serial);
        }
    }
    if let Some(serial) = chosen {
        assistant::show_session(shell, serial);
    }
    ui.add_space(8.0);
}

/// A conversation that is working or has news: its title with a spinner or a
/// dot at the end, then its project and what it last said it is doing. True
/// when it was clicked.
fn running_row(
    ui: &mut egui::Ui,
    p: &Palette,
    chat: &assistant::Open,
    project: &str,
    note: &str,
    shown: bool,
) -> bool {
    let sense = egui::UiBuilder::new()
        .id_salt(("running", chat.serial))
        .sense(egui::Sense::click());
    ui.scope_builder(sense, |ui| {
        let fill = if shown || ui.response().hovered() {
            p.raised
        } else {
            egui::Color32::TRANSPARENT
        };
        egui::Frame::NONE
            .fill(fill)
            .corner_radius(6)
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let size = egui::vec2(ui.available_width(), 18.0);
                ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                    if chat.state == assistant::State::Working {
                        ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                    } else {
                        let colour = if chat.state == assistant::State::Asking {
                            p.keyframe
                        } else {
                            p.success
                        };
                        let (dot, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.0, colour);
                    }
                    if let Some(seconds) = chat.seconds {
                        ui.label(RichText::new(length(seconds)).size(11.0).color(p.text_muted));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&chat.title).color(p.text)).truncate());
                    });
                });
                let (words, colour) = match chat.state {
                    assistant::State::Asking => (format!("{project}: needs your answer"), p.keyframe),
                    assistant::State::Finished => (format!("{project}: finished"), p.text_muted),
                    _ => (project.to_owned(), p.text_muted),
                };
                ui.add(egui::Label::new(RichText::new(words).size(11.0).color(colour)).truncate());
                if !note.is_empty() {
                    ui.add(egui::Label::new(RichText::new(note).size(11.0).color(p.text_muted)).truncate());
                }
            });
    })
    .response
    .clicked()
}

struct ChatRow {
    id: String,
    title: String,
    note: String,
    /// The one on screen.
    open: bool,
    /// Whether it is asked about before it is deleted.
    deleting: bool,
}

enum ChatClick {
    Open,
    AskDelete,
    Delete,
    Cancel,
}

fn chat_row(ui: &mut egui::Ui, p: &Palette, row: &ChatRow) -> Option<ChatClick> {
    let mut clicked = None;
    let sense = egui::UiBuilder::new()
        .id_salt(&row.id)
        .sense(egui::Sense::click());
    let response = ui
        .scope_builder(sense, |ui| {
            let fill = if row.open || ui.response().hovered() {
                p.raised
            } else {
                egui::Color32::TRANSPARENT
            };
            egui::Frame::NONE
                .fill(fill)
                .corner_radius(6)
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if row.deleting {
                        ui.label("Delete this chat?");
                        ui.horizontal(|ui| {
                            if ui.add(kit::primary(p, "Delete")).clicked() {
                                clicked = Some(ChatClick::Delete);
                            }
                            if ui.button("Cancel").clicked() {
                                clicked = Some(ChatClick::Cancel);
                            }
                        });
                        return;
                    }
                    // a row as tall as its two lines, not as the room that is left
                    let size = egui::vec2(ui.available_width(), 34.0);
                    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                        let delete = icons::button(ui, Icon::Delete, 20.0, false, true)
                            .on_hover_text("Delete this chat");
                        delete.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Delete this chat")
                        });
                        if delete.clicked() {
                            clicked = Some(ChatClick::AskDelete);
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.add(egui::Label::new(&row.title).truncate());
                            let note = RichText::new(&row.note).size(11.0).color(p.text_muted);
                            ui.add(egui::Label::new(note).truncate());
                        });
                    });
                });
        })
        .response;
    if row.deleting {
        return clicked;
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.title));
    menus::context_menu(&response, |ui| {
        if ui.button("Open").clicked() {
            clicked = Some(ChatClick::Open);
            ui.close();
        }
        if ui.button("Delete").clicked() {
            clicked = Some(ChatClick::AskDelete);
            ui.close();
        }
    });
    if clicked.is_none() && response.clicked() {
        clicked = Some(ChatClick::Open);
    }
    clicked
}

/// What is happening now and for how long, so a wait never looks like a stall.
/// It sits over the message box, where no scrolling hides it.
fn status(ui: &mut egui::Ui, shell: &Shell) {
    let p = shell.palette;
    let Some(doing) = shell.assistant.working() else {
        return;
    };
    ui.horizontal(|ui| {
        if !shell.assistant.asking() {
            ui.add(egui::Spinner::new().size(13.0).color(p.accent));
        }
        ui.label(RichText::new(doing).color(p.text));
        if let Some(seconds) = shell.assistant.elapsed() {
            ui.label(RichText::new(length(seconds)).color(p.text_muted));
        }
    });
    ui.add_space(4.0);
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
}

/// Whether the work that begins at `index` left any rows to open.
fn has_rows(entries: &[Entry], index: usize) -> bool {
    entries[index + 1..]
        .iter()
        .take_while(|e| !matches!(e, Entry::Work(_)))
        .any(|e| matches!(e, Entry::Step(_)))
}

/// The line over an answer. True when it was clicked to open or fold its rows.
fn worked(ui: &mut egui::Ui, p: &Palette, text: &str, open: bool, rows: bool) -> bool {
    let text = RichText::new(text).size(11.5).color(p.text_muted);
    if !rows {
        ui.label(text);
        return false;
    }
    let icon = if open { Icon::Collapse } else { Icon::Expand };
    let caret = icons::image(ui.ctx(), icon, 12.0, p.text_muted);
    ui.add(egui::Button::new((text, caret)).frame(false)).clicked()
}

/// One row of the work: a thought, a look or a step outside Fanimate, one
/// line until it is clicked. True when its picture was clicked.
fn step_row(ui: &mut egui::Ui, p: &Palette, step: &mut StepRow) -> bool {
    let thought = step.kind == StepKind::Thought;
    // what it is thinking now is read as it comes
    let writing = thought && step.state == StepState::Running;
    let first = step.title.lines().next().unwrap_or("");
    let mut short = if thought {
        format!("Thought: {first}")
    } else {
        first.to_owned()
    };
    if step.state == StepState::Failed {
        short.push_str(" (did not work)");
    }
    let icon = match step.kind {
        StepKind::Thought => Icon::Assistant,
        StepKind::Look => Icon::Eye,
        StepKind::Outside => Icon::Terminal,
    };
    let row = ui
        .horizontal(|ui| {
            ui.add(icons::image(ui.ctx(), icon, 12.0, p.text_muted));
            let words = RichText::new(short).size(11.5).color(p.text_muted);
            ui.add(
                egui::Label::new(words)
                    .truncate()
                    .show_tooltip_when_elided(false)
                    .selectable(false)
                    .sense(egui::Sense::click()),
            )
        })
        .inner
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &step.title));
    if row.clicked() {
        step.open = !step.open;
    }
    if step.open || writing {
        egui::Frame::NONE
            .fill(p.bg)
            .corner_radius(4)
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let all = RichText::new(&step.title).size(11.5).color(p.text_muted);
                let all = if thought { all.italics() } else { all.monospace() };
                ui.add(egui::Label::new(all).wrap());
            });
    }
    let Some(picture) = &step.picture else {
        return false;
    };
    ui.add_space(2.0);
    thumbnail(ui, picture, egui::vec2(ui.available_width(), 140.0))
}

/// Let what is drawn from here be selected and copied, as a document can: the
/// rest of the app's labels are interface text and cannot.
fn selectable(ui: &mut egui::Ui) {
    let interaction = &mut ui.style_mut().interaction;
    interaction.selectable_labels = true;
    interaction.multi_widget_text_select = true;
}

/// The text with each picked `@name` coloured, and where those names are (in
/// characters), for the pill painted behind them.
fn mention_job(
    text: &str,
    mentions: &[String],
    size: f32,
    p: &Palette,
) -> (egui::text::LayoutJob, Vec<(usize, usize)>) {
    let mut found: Vec<(usize, usize)> = Vec::new();
    // the longest first, so "@Arm left" is not read as "@Arm"
    let mut names: Vec<&String> = mentions.iter().collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    for name in names {
        let tag = format!("@{name}");
        for (at, _) in text.match_indices(&tag) {
            let end = at + tag.len();
            if found.iter().all(|&(a, b)| end <= a || at >= b) {
                found.push((at, end));
            }
        }
    }
    found.sort_unstable();
    let format = |color: egui::Color32| egui::TextFormat {
        font_id: egui::FontId::proportional(size),
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    let mut done = 0;
    let mut spans = Vec::new();
    for (from, to) in found {
        job.append(&text[done..from], 0.0, format(p.text));
        job.append(&text[from..to], 0.0, format(p.accent_strong));
        let start = text[..from].chars().count();
        spans.push((start, start + text[from..to].chars().count()));
        done = to;
    }
    job.append(&text[done..], 0.0, format(p.text));
    (job, spans)
}

/// What the person typed, with the names they picked as pills.
fn with_pills(ui: &mut egui::Ui, p: &Palette, text: &str, mentions: &[String]) {
    let (mut job, spans) = mention_job(text, mentions, 13.0, p);
    if spans.is_empty() {
        ui.label(text);
        return;
    }
    job.wrap.max_width = ui.available_width();
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    // painted first so the words, and a selection of them, stay on top
    let behind: Vec<_> = spans
        .iter()
        .map(|_| ui.painter().add(egui::Shape::Noop))
        .collect();
    let at = ui.label(galley.clone()).rect.min.to_vec2();
    let cursor = |i: usize| galley.pos_from_cursor(egui::text::CCursor::new(egui::text::CharIndex(i)));
    for ((from, to), slot) in spans.into_iter().zip(behind) {
        let (a, b) = (cursor(from), cursor(to));
        // a name broken over two lines keeps its pill on the first
        let right = if a.top() == b.top() {
            b.left()
        } else {
            galley.rect.right()
        };
        let pill = egui::Rect::from_min_max(a.left_top(), egui::pos2(right, a.bottom()))
            .translate(at)
            .expand2(egui::vec2(3.0, 0.0));
        ui.painter().set(
            slot,
            egui::Shape::rect_filled(pill, pill.height() / 2.0, p.border),
        );
    }
}

/// What the person said. Gives the picture that was clicked.
fn said_message(ui: &mut egui::Ui, p: &Palette, said: &Said) -> Option<usize> {
    let mut clicked = None;
    let response = egui::Frame::NONE
        .fill(p.raised)
        .corner_radius(8)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            clicked = sent_pictures(ui, p, said);
            if !said.text.is_empty() {
                with_pills(ui, p, &said.text, &said.mentions);
            }
        })
        .response;
    copy_menu(&response, "Copy message", said.text.clone());
    clicked
}

/// What was answered.
fn reply_message(ui: &mut egui::Ui, p: &Palette, reply: &assistant::Reply) {
    let response = ui.scope(|ui| markdown::show(ui, p, &reply.blocks)).response;
    copy_menu(&response, "Copy message", reply.text.clone());
}

/// Something that went wrong, set apart so it is not read as an answer.
fn problem(ui: &mut egui::Ui, p: &Palette, text: &str) {
    let response = egui::Frame::NONE
        .stroke(Stroke::new(1.0, p.error))
        .corner_radius(8)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(p.error));
        })
        .response;
    copy_menu(&response, "Copy", text.to_owned());
}

/// The order rows are read in: what one message changed comes after the whole
/// answer to it.
fn reading_order(entries: &[Entry]) -> Vec<usize> {
    let mut order = Vec::with_capacity(entries.len());
    let mut changes = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        match entry {
            Entry::You(_) => {
                order.append(&mut changes);
                order.push(i);
            }
            Entry::Changes(_) => changes.push(i),
            _ => order.push(i),
        }
    }
    order.append(&mut changes);
    order
}

fn transcript(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    selectable(ui);
    let mut folded = false;
    for index in reading_order(&shell.assistant.entries) {
        match &shell.assistant.entries[index] {
            Entry::Work(work) => {
                folded = work.took.is_some() && !work.open;
                if work.took.is_none() {
                    continue;
                }
                ui.add_space(8.0);
            }
            Entry::Step(_) if folded => continue,
            Entry::Step(_) => ui.add_space(4.0),
            _ => ui.add_space(8.0),
        }
        match &shell.assistant.entries[index] {
            Entry::You(said) => {
                if let Some(at) = said_message(ui, &p, said) {
                    let preview = preview_of(message_pictures(said.pictures.iter()), at);
                    shell.assistant.preview = preview;
                }
            }
            Entry::Reply(reply) => reply_message(ui, &p, reply),
            Entry::Work(work) => {
                let Some(seconds) = work.took else {
                    continue;
                };
                let (open, rows) = (work.open, has_rows(&shell.assistant.entries, index));
                if worked(ui, &p, &format!("Worked for {}", length(seconds)), open, rows)
                    && let Entry::Work(work) = &mut shell.assistant.entries[index]
                {
                    work.open = !open;
                }
            }
            Entry::Step(_) => {
                if let Entry::Step(step) = &mut shell.assistant.entries[index]
                    && step_row(ui, &p, step)
                {
                    shell.assistant.preview = looks(&shell.assistant.entries, index);
                }
            }
            Entry::Ask(_) => question(ui, shell, index),
            Entry::Notice(text) => {
                let response = ui.label(RichText::new(text).italics().color(p.text_muted));
                copy_menu(&response, "Copy", text.clone());
            }
            Entry::Problem(text) => problem(ui, &p, text),
            Entry::Changes(_) => card(ui, shell, index),
            Entry::Art(_) => artwork(ui, shell, index),
        }
    }
}

/// The pictures that went with a message. Gives the one that was clicked.
fn sent_pictures(ui: &mut egui::Ui, p: &Palette, said: &Said) -> Option<usize> {
    let mut clicked = None;
    if !said.pictures.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, picture) in said.pictures.iter().enumerate() {
                if thumbnail(ui, picture, egui::vec2(120.0, 90.0)) {
                    clicked = Some(i);
                }
            }
        });
    }
    match said.lost {
        0 => {}
        1 => kit::note(ui, p, "A picture (not kept)"),
        n => kit::note(ui, p, format!("{n} pictures (not kept)")),
    }
    clicked
}

/// What an agent wants to do outside Fanimate, with the three answers.
fn question(ui: &mut egui::Ui, shell: &mut Shell, index: usize) {
    let p = shell.palette;
    let Entry::Ask(question) = &shell.assistant.entries[index] else {
        return;
    };
    let mut answer = None;
    let open = question.answer.is_none() && !question.gone;
    let detail = question.ask.detail.clone();
    let response = egui::Frame::NONE
        .fill(p.raised)
        .stroke(Stroke::new(1.0, if open { p.accent } else { p.border }))
        .corner_radius(8)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&question.ask.title).strong());
            egui::ScrollArea::vertical()
                .id_salt(("assistant-question", index))
                .max_height(140.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&question.ask.detail).monospace().size(11.5)).wrap(),
                    );
                });
            ui.add_space(4.0);
            match question.answer {
                Some(Answer::Once) => kit::note(ui, &p, "Allowed once"),
                Some(Answer::Always) => kit::note(ui, &p, "Allowed for this chat"),
                Some(Answer::No) => kit::note(ui, &p, "Refused"),
                None if question.gone => kit::note(ui, &p, "No longer needed"),
                None => {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(kit::primary(&p, "Allow once")).clicked() {
                            answer = Some(Answer::Once);
                        }
                        if question.ask.always
                            && ui
                                .button("Always allow")
                                .on_hover_text("Allow this, and the same again, until you start a new chat")
                                .clicked()
                        {
                            answer = Some(Answer::Always);
                        }
                        if ui.button("No").clicked() {
                            answer = Some(Answer::No);
                        }
                    });
                }
            }
        })
        .response;
    copy_menu(&response, "Copy", detail);
    if let Some(answer) = answer {
        shell.assistant.answer(index, answer);
    }
}

/// A right-click menu that copies a whole message.
fn copy_menu(response: &egui::Response, label: &str, text: String) {
    menus::area_context_menu(response, |ui| {
        if ui.button(label).clicked() {
            ui.ctx().copy_text(text);
            ui.close();
        }
    });
}

/// Artwork found online: each with its licence and source, and a button that
/// downloads it and places it.
fn artwork(ui: &mut egui::Ui, shell: &mut Shell, index: usize) {
    let p = shell.palette;
    let Entry::Art(search) = &shell.assistant.entries[index] else {
        return;
    };
    let id = search.id;
    let (mut allow, mut add, mut enlarge) = (false, None, None);
    egui::Frame::NONE
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("Artwork for \"{}\"", search.query)).strong());
            match &search.state {
                ArtState::Asking => {
                    kit::note(ui, &p, "Your search words go to Openverse.");
                    allow = ui.add(kit::primary(&p, "Allow searching")).clicked();
                }
                ArtState::Searching => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                        ui.label(RichText::new("Searching").color(p.text_muted));
                    });
                }
                ArtState::Failed(why) => {
                    ui.label(RichText::new(why).color(p.error));
                }
                ArtState::Found(items) if items.is_empty() => {
                    kit::note(ui, &p, "Nothing public domain or CC0 was found.");
                }
                ArtState::Found(items) => {
                    for (i, item) in items.iter().enumerate() {
                        ui.add_space(6.0);
                        ui.horizontal_top(|ui| {
                            if let Some(picture) = &item.picture
                                && thumbnail(ui, picture, egui::vec2(72.0, 60.0))
                            {
                                enlarge = Some(i);
                            }
                            ui.vertical(|ui| {
                                let found = &item.found;
                                ui.add(egui::Label::new(&found.title).truncate())
                                    .on_hover_text(&found.title);
                                let by = format!("{}, {}", found.license, found.creator);
                                ui.add(
                                    egui::Label::new(RichText::new(by).size(11.0).color(p.text_muted))
                                        .truncate(),
                                );
                                ui.horizontal(|ui| {
                                    match &item.pick {
                                        ArtPick::Offered | ArtPick::Failed(_) => {
                                            if ui.small_button("Add to project").clicked() {
                                                add = Some(i);
                                            }
                                        }
                                        ArtPick::Adding => kit::note(ui, &p, "Downloading"),
                                        ArtPick::Added => kit::note(ui, &p, "Added"),
                                    }
                                    if ui
                                        .link(RichText::new("Source").size(11.5))
                                        .on_hover_text(&found.source)
                                        .clicked()
                                    {
                                        crate::links::open(&found.source);
                                    }
                                });
                                if let ArtPick::Failed(why) = &item.pick {
                                    ui.label(RichText::new(why).size(11.0).color(p.error));
                                }
                            });
                        });
                    }
                    ui.add_space(4.0);
                    kit::note(ui, &p, "From Openverse. Check the source before you publish.");
                }
            }
        });
    if let (Some(at), ArtState::Found(items)) = (enlarge, &search.state) {
        // only those with a picture take part, so count the ones before
        let shown = items[..at].iter().filter(|i| i.picture.is_some()).count();
        let pictures = items
            .iter()
            .filter_map(|i| Some((i.found.title.clone(), i.picture.as_ref()?)));
        shell.assistant.preview = preview_of(pictures, shown);
    }
    let ctx = ui.ctx().clone();
    if allow {
        assistant::allow_search(&ctx, shell, id);
    }
    if let Some(at) = add {
        assistant::add_artwork(&ctx, shell, id, at);
    }
}

/// A frame that changed, before and after, side by side. Gives the picture
/// that was clicked: 0 is before.
fn before_and_after(
    ui: &mut egui::Ui,
    p: &Palette,
    frame: i32,
    before: &Picture,
    after: &Picture,
) -> Option<usize> {
    let mut clicked = None;
    let gap = 8.0;
    let width = (ui.available_width() - gap) / 2.0;
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let now = format!("After, frame {frame}");
        for (i, (name, picture)) in [("Before", before), (now.as_str(), after)]
            .into_iter()
            .enumerate()
        {
            ui.vertical(|ui| {
                ui.set_width(width);
                if thumbnail(ui, picture, egui::vec2(width, 170.0)) {
                    clicked = Some(i);
                }
                ui.label(RichText::new(name).size(11.0).color(p.text_muted));
            });
        }
    });
    clicked
}

/// What was changed, with Keep, Undo and Show.
fn card(ui: &mut egui::Ui, shell: &mut Shell, index: usize) {
    let p = shell.palette;
    let Entry::Changes(changes) = &shell.assistant.entries[index] else {
        return;
    };
    let (who, lines) = (changes.who.clone(), changes.lines.clone());
    let past = changes.past;
    let (undone, kept, open) = (changes.undone, changes.kept, changes.open);
    let undoable = assistant::card_undoable(shell, changes);
    let running = shell.assistant.running();
    let pictures = changes
        .pictures
        .as_ref()
        .filter(|_| !undone)
        .map(|p| (p.frame, p.before.clone(), p.after.clone()));
    let (mut undo, mut show, mut keep, mut toggle) = (false, false, false, false);
    let mut enlarge = None;
    let response = egui::Frame::NONE
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let [line] = lines.as_slice() {
                ui.label(RichText::new(who).size(11.0).color(p.text_muted));
                ui.label(line);
            } else {
                let title = format!("{who} made {} changes", lines.len());
                let icon = if open { Icon::Collapse } else { Icon::Expand };
                let caret = icons::image(ui.ctx(), icon, 12.0, p.text_muted);
                toggle = ui
                    .add(egui::Button::new((caret, RichText::new(title).strong())).frame(false))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked();
                if open {
                    for line in &lines {
                        ui.label(line);
                    }
                }
            }
            if let Some((frame, before, after)) = &pictures {
                enlarge = before_and_after(ui, &p, *frame, before, after);
            }
            // while it works there is nothing to decide yet
            if (running || past) && !undone && !kept {
                return;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if undone || kept {
                    let word = if undone { "Undone" } else { "Kept" };
                    ui.label(RichText::new(word).color(p.text_muted));
                    return;
                }
                keep = ui.add(kit::primary(&p, "Keep")).clicked();
                undo = ui
                    .add_enabled(undoable, egui::Button::new("Undo"))
                    .on_disabled_hover_text("The project has changed since. Use the History panel")
                    .clicked();
                show |= ui.button("Show").clicked();
            });
        })
        .response;
    if let (Some(at), Some((frame, before, after))) = (enlarge, &pictures) {
        let names = [
            (format!("Before, frame {frame}"), before),
            (format!("After, frame {frame}"), after),
        ];
        shell.assistant.preview = preview_of(names, at);
    }
    if toggle && let Entry::Changes(changes) = &mut shell.assistant.entries[index] {
        changes.open = !open;
    }
    if keep {
        assistant::keep_card(shell, index);
    }
    let text = lines.join("\n");
    menus::area_context_menu(&response, |ui| {
        if ui
            .add_enabled(undoable && !running, egui::Button::new("Undo these changes"))
            .clicked()
        {
            undo = true;
            ui.close();
        }
        if !undone && !past && ui.button("Show what changed").clicked() {
            show = true;
            ui.close();
        }
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(text);
            ui.close();
        }
    });
    if undo {
        assistant::undo_card(shell, index);
    }
    if show {
        assistant::show_card(shell, index);
    }
}

/// The name of a part of the setup.
fn heading(ui: &mut egui::Ui, p: &Palette, title: &str) {
    ui.label(RichText::new(title).size(12.0).strong().color(p.text));
    ui.add_space(2.0);
}

/// What answers, what may control Fanimate from outside, and the off switch.
fn settings(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    heading(ui, &p, "Answers come from");
    connection(ui, shell);
    ui.add_space(4.0);
    ui.separator();
    heading(ui, &p, "Asset folders");
    folder_rows(ui, shell);
    ui.add_space(4.0);
    ui.separator();
    heading(ui, &p, "Other programs");
    programs_rows(ui, shell);
    ui.add_space(4.0);
    ui.separator();
    if ui
        .checkbox(&mut shell.ai.off, "Turn off all AI features")
        .on_hover_text("Hides the Assistant and Ctrl+K, and closes the link for other programs")
        .changed()
        && shell.ai.off
    {
        shell.ui.toggle_assistant = shell.ui.assistant_shown;
    }
}

/// The folders the Assistant may look in, and whether it may search online.
fn folder_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    kit::note(ui, &p, "The Assistant may look in these, never change them.");
    let mut remove = None;
    for (i, folder) in shell.ai.asset_folders.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let out = icons::button(ui, Icon::Close, 18.0, false, true).on_hover_text("Remove");
                if named(out, "Remove the folder").clicked() {
                    remove = Some(i);
                }
                // the name is what tells folders apart; the path is on hover
                let path = folder.display().to_string();
                let name = folder
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(name).truncate()).on_hover_text(path);
                });
            });
        });
    }
    if let Some(i) = remove {
        shell.ai.asset_folders.remove(i);
    }
    if ui.small_button("Add folder…").clicked()
        && let Some(folder) = rfd::FileDialog::new()
            .set_title("A folder the Assistant may look in")
            .pick_folder()
        && !shell.ai.asset_folders.contains(&folder)
    {
        shell.ai.asset_folders.push(folder);
    }
    if shell.ai.artwork_allowed {
        ui.horizontal(|ui| {
            kit::note(ui, &p, "Online artwork search is allowed.");
            if ui.small_button("Stop allowing").clicked() {
                shell.ai.artwork_allowed = false;
            }
        });
    }
}

/// Choose an agent or a key, and allow it.
fn connection(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let installed = shell.assistant.installed.kinds();
    let now = assistant::engine(shell);
    if installed.is_empty() {
        kit::note(ui, &p, "No agent found. Install one, or use a key.");
    }
    let label = |engine| match engine {
        Engine::Agent(kind) if !installed.contains(&kind) => format!("{} (not installed)", kind.label()),
        Engine::Agent(kind) => kind.label().to_owned(),
        Engine::Key => "A key or a local model".to_owned(),
    };
    egui::ComboBox::from_id_salt("assistant-engine")
        .selected_text(label(now))
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            for engine in installed.iter().map(|k| Engine::Agent(*k)).chain([Engine::Key]) {
                if ui.selectable_label(now == engine, label(engine)).clicked() {
                    shell.ai.chosen = Some(engine);
                }
            }
        });
    ui.add_space(4.0);
    match assistant::engine(shell) {
        Engine::Agent(kind) => {
            if installed.contains(&kind) {
                agent_rows(ui, shell, kind);
            }
        }
        Engine::Key => {
            provider_rows(ui, shell);
            ui.add_space(4.0);
            permission_rows(ui, shell);
        }
    }
    if installed.len() < AgentKind::ALL.len() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            kit::note(ui, &p, "Get:");
            for kind in AgentKind::ALL.into_iter().filter(|k| !installed.contains(k)) {
                if ui
                    .link(RichText::new(kind.label()).size(11.5))
                    .on_hover_text(format!("Open the {} page", kind.label()))
                    .clicked()
                {
                    crate::links::open(kind.page());
                }
            }
            if ui
                .small_button("Look again")
                .on_hover_text("Find an agent installed since Fanimate started")
                .clicked()
            {
                shell.assistant.lists.retry();
                shell.assistant.installed.look(ui.ctx(), true);
            }
        });
    }
}

/// Permission to use an agent, saying who gets what.
fn agent_rows(ui: &mut egui::Ui, shell: &mut Shell, kind: AgentKind) {
    let p = shell.palette;
    let (name, maker) = (kind.label(), kind.maker());
    if shell.ai.agent_allowed(kind) {
        ui.horizontal(|ui| {
            kit::note(ui, &p, format!("{name} is allowed."));
            if ui.small_button("Stop allowing").clicked() {
                shell.ai.stop_allowing_agent(kind);
            }
        });
        return;
    }
    let account = match kind {
        AgentKind::Claude => "Claude",
        AgentKind::Codex => "OpenAI",
        AgentKind::Antigravity => "Google",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Grok => "Grok",
    };
    kit::note(
        ui,
        &p,
        format!("Uses your {account} account. Your messages and what it looks at go to {maker}."),
    );
    if ui.add(kit::primary(&p, &format!("Allow {name}"))).clicked() {
        shell.ai.allow_agent(kind);
        shell.ai.chosen = Some(Engine::Agent(kind));
        shell.assistant.focus_input = true;
    }
}

/// A named row of the setup: the box beside it takes the rest of the width.
fn field(ui: &mut egui::Ui, name: &str, contents: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let size = egui::vec2(56.0, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(size.x);
            ui.label(name);
        });
        // right to left: what stands at the end keeps its width, and the box gets exactly
        // what is left. (A box sized as "the rest minus a guess" overflowed by one item
        // spacing each frame, and the column grew to its widest size by itself.)
        ui.with_layout(Layout::right_to_left(Align::Center), contents);
    });
}

fn text_box(ui: &mut egui::Ui, text: &mut String) {
    ui.add(egui::TextEdit::singleline(text).desired_width(ui.available_width()));
}

fn provider_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    field(ui, "Provider", |ui| {
        egui::ComboBox::from_id_salt("assistant-provider")
            .selected_text(shell.ai.provider.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for kind in ProviderKind::ALL {
                    ui.selectable_value(&mut shell.ai.provider, kind, kind.label());
                }
            });
    });
    if shell.ai.provider == ProviderKind::Custom {
        field(ui, "Name", |ui| text_box(ui, &mut shell.ai.custom_name));
        field(ui, "Address", |ui| text_box(ui, &mut shell.ai.custom_url));
    }
    field(ui, "Model", |ui| model_field(ui, shell));
    key_rows(ui, shell);
}

/// The model for a key: chosen by name from the ones offered, with a box for
/// the id of any other one.
fn model_field(ui: &mut egui::Ui, shell: &mut Shell) {
    let offered = shell.ai.provider.suggestions();
    // the box stays while it is typed in, though what is in it may pass an offered id
    let typing = egui::Id::new("assistant-model-id");
    // one offered before is shown by its name like the others, not as an id in the box
    let unnamed =
        !offered.contains(&shell.ai.model()) && shell.ai.model_name(shell.ai.model()) == shell.ai.model();
    let mut other = unnamed || ui.memory(|m| m.has_focus(typing));
    if !offered.is_empty() {
        // beside the box only the arrow shows
        let (shown, width) = if other {
            (String::new(), 20.0)
        } else {
            let name = shell.ai.model_name(shell.ai.model()).to_owned();
            (name, ui.available_width())
        };
        egui::ComboBox::from_id_salt("assistant-model")
            .selected_text(shown)
            .width(width)
            .show_ui(ui, |ui| {
                for id in offered {
                    let name = shell.ai.model_name(id).to_owned();
                    if ui.selectable_label(shell.ai.model() == *id, name).clicked() {
                        (*id).clone_into(shell.ai.model_mut());
                        other = false;
                    }
                }
                if ui.selectable_label(other, "Another model").clicked() {
                    shell.ai.model_mut().clear();
                    other = true;
                }
            });
    }
    if other {
        ui.add(
            egui::TextEdit::singleline(shell.ai.model_mut())
                .id(typing)
                .hint_text("Model id")
                .desired_width(ui.available_width()),
        );
    }
}

fn key_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let kind = shell.ai.provider;
    if shell.ai.is_local() {
        return;
    }
    match shell.keys.source(kind) {
        Source::Variable => {
            kit::note(ui, &p, format!("Using the key in {}.", kind.key_variable()));
        }
        Source::Saved => {
            ui.horizontal(|ui| {
                ui.label("A key is saved on this computer.");
                if ui.small_button("Forget").clicked() {
                    shell.assistant.key_message = Some(match shell.keys.forget(kind) {
                        Ok(()) => "Key forgotten.".to_owned(),
                        Err(e) => format!("Could not forget the key: {e}"),
                    });
                }
            });
        }
        Source::None => {
            ui.horizontal(|ui| {
                ui.label("Key");
                // right to left, as the Model row: Save keeps its width, the box takes the rest
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let draft = shell.assistant.key_draft.trim().to_owned();
                    if ui
                        .add_enabled(!draft.is_empty(), kit::primary(&p, "Save"))
                        .clicked()
                    {
                        shell.assistant.key_message = Some(match shell.keys.save(kind, &draft) {
                            Ok(()) => "Key saved.".to_owned(),
                            Err(e) => format!("Could not save the key: {e}"),
                        });
                        shell.assistant.key_draft.clear();
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut shell.assistant.key_draft)
                            .password(true)
                            .hint_text("Paste your key")
                            .desired_width(ui.available_width()),
                    );
                });
            });
            if let Some(page) = kind.key_page() {
                ui.horizontal(|ui| {
                    if ui.link("Get a key").clicked() {
                        crate::links::open(page);
                    }
                    kit::note(ui, &p, format!("or set {}", kind.key_variable()));
                });
            }
        }
    }
    if let Some(message) = &shell.assistant.key_message {
        kit::note(ui, &p, message.clone());
    }
}

fn permission_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let destination = shell.ai.destination();
    if shell.ai.is_allowed() {
        ui.horizontal(|ui| {
            kit::note(ui, &p, format!("Sending to {destination} is allowed."));
            if ui.small_button("Stop allowing").clicked() {
                let id = shell.ai.target_id();
                shell.ai.allowed.retain(|a| *a != id);
            }
        });
        return;
    }
    kit::note(
        ui,
        &p,
        format!("Your messages and what it looks at go to {destination}."),
    );
    if ui
        .add(kit::primary(&p, &format!("Allow sending to {destination}")))
        .clicked()
    {
        shell.ai.allow();
    }
}

fn programs_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    ui.checkbox(&mut shell.ai.programs, "Let them control Fanimate")
        .on_hover_text("Claude Code, Codex and Antigravity can work on the open project");
    if let Some(error) = &shell.assistant.host_error {
        ui.label(RichText::new(error).color(p.error));
    }
    if !shell.ai.programs {
        return;
    }
    kit::note(ui, &p, "Copy a command and run it once in a terminal:");
    let cli =
        assistant::cli_path().map_or_else(|| "fanimate-cli".to_owned(), |c| c.to_string_lossy().into_owned());
    ui.horizontal_wrapped(|ui| {
        for (agent, label) in [
            ("claude", "Claude Code"),
            ("codex", "Codex"),
            ("agy", "Antigravity"),
        ] {
            if ui.small_button(label).clicked() {
                ui.ctx().copy_text(assistant::connect_command(agent, &cli));
                shell
                    .editor
                    .set_status(StatusKind::Info, format!("Copied the command for {label}"));
            }
        }
    });
}

/// A small button that opens a menu, with the arrow that says so.
fn picker(ui: &egui::Ui, p: &crate::theme::Palette, title: &str) -> egui::Button<'static> {
    let arrow = icons::image(ui.ctx(), Icon::Collapse, 11.0, p.text_muted);
    egui::Button::new(RichText::new(title).size(11.5)).right_text(arrow)
}

/// A model's id and the name people see.
type Model = (String, String);

/// A line of an agent's part of the model menu.
#[derive(Debug, PartialEq)]
struct Row {
    /// What choosing it stores: a model's id, or none to follow the agent's own.
    value: Option<String>,
    label: String,
    selected: bool,
}

#[derive(Debug, Default, PartialEq)]
struct ModelRows {
    first: Vec<Row>,
    more: Vec<Row>,
    /// Why there are no models to choose from.
    note: Option<&'static str>,
}

/// An agent's models as the menu shows them: the first few (agents list the
/// newest first), and the rest in a menu of their own, so one agent's long list
/// never hides the next agent. The one in use and the agent's default are always
/// in view. `in_use` is the override of the agent that answers, if this is it.
fn model_rows(
    agent: &str,
    known: &[Model],
    default: Option<&str>,
    in_use: Option<Option<&str>>,
    state: Option<ListState>,
) -> ModelRows {
    const FIRST: usize = 4;
    let mut rows = ModelRows::default();
    if known.is_empty() {
        let row = |label: String| Row {
            value: None,
            label,
            selected: in_use == Some(None),
        };
        match state {
            Some(ListState::Loading) => {
                rows.note = Some("Loading models…");
                rows.first.push(row(format!("Use {agent}")));
            }
            Some(_) => {
                rows.note = Some("Could not load the model list.");
                rows.first.push(row("Default model".to_owned()));
            }
            // not allowed yet, or offline: nothing has been asked
            None => rows.first.push(row(format!("Use {agent}"))),
        }
        return rows;
    }
    let using = in_use.and_then(|chosen| chosen.or(default));
    for (i, (id, name)) in known.iter().enumerate() {
        let is_default = default == Some(id.as_str());
        let row = Row {
            value: (!is_default).then(|| id.clone()),
            label: name.clone(),
            selected: using == Some(id.as_str()),
        };
        if i < FIRST || is_default || row.selected {
            rows.first.push(row);
        } else {
            rows.more.push(row);
        }
    }
    rows
}

/// What the button under the message box says: who answers, with which model.
fn engine_title(shell: &Shell) -> String {
    match assistant::engine(shell) {
        Engine::Agent(kind) => match shell.ai.agent_model_name(kind) {
            Some(model) => format!("{}, {model}", kind.label()),
            None if shell.assistant.lists.state(kind) == Some(ListState::Failed) => {
                format!("{}, default model", kind.label())
            }
            None => kind.label().to_owned(),
        },
        Engine::Key if shell.ai.model().is_empty() => shell.ai.name(),
        Engine::Key => shell.ai.model_name(shell.ai.model()).to_owned(),
    }
}

/// The agent and model that answer, in one menu.
fn engine_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let now = assistant::engine(shell);
    let title = engine_title(shell);
    // a narrow column has room for the model, which is the part that matters; the agent is
    // then in the hint and the menu
    let width = |text: &str| {
        let font = egui::FontId::proportional(11.5);
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, p.text)
            .size()
            .x
    };
    // the arrow and the padding take the rest
    let shown = match title.split_once(", ") {
        Some((_, model)) if width(&title) > ui.available_width() - 30.0 => model,
        _ => &title,
    };
    let button = picker(ui, &p, shown).truncate();
    menus::menu_button(ui, button, |ui| {
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            for kind in shell.assistant.installed.kinds() {
                ui.label(RichText::new(kind.label()).size(11.0).color(p.text_muted));
                let empty = Vec::new();
                let rows = model_rows(
                    kind.label(),
                    shell.ai.known_models.get(kind.id()).unwrap_or(&empty),
                    shell.ai.default_model(kind),
                    (now == Engine::Agent(kind)).then(|| shell.ai.agent_model(kind)),
                    shell.assistant.lists.state(kind),
                );
                let mut pick = None;
                let mut draw = |ui: &mut egui::Ui, row: &Row| {
                    if ui.selectable_label(row.selected, &row.label).clicked() {
                        pick = Some(row.value.clone());
                        ui.close();
                    }
                };
                if let Some(note) = rows.note {
                    kit::note(ui, &p, note);
                }
                for row in &rows.first {
                    draw(ui, row);
                }
                if !rows.more.is_empty() {
                    ui.menu_button("More models", |ui| {
                        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                            for row in &rows.more {
                                draw(ui, row);
                            }
                        });
                    });
                }
                if let Some(value) = pick {
                    shell.ai.chosen = Some(Engine::Agent(kind));
                    match value {
                        None => shell.ai.agent_models.remove(kind.id()),
                        Some(id) => shell.ai.agent_models.insert(kind.id().to_owned(), id),
                    };
                }
                ui.separator();
            }
            ui.label(RichText::new("Key or local model").size(11.0).color(p.text_muted));
            let name = match shell.ai.model() {
                "" => shell.ai.name(),
                model => format!("{}: {}", shell.ai.name(), shell.ai.model_name(model)),
            };
            if ui.selectable_label(now == Engine::Key, name).clicked() {
                shell.ai.chosen = Some(Engine::Key);
                ui.close();
            }
        });
    });
}

/// Whether an agent asks before it does something outside Fanimate.
fn mode_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    // the padlock keeps "Ask" here from reading as the Assistant's own name
    let lock = icons::image(ui.ctx(), Icon::Lock, 11.0, p.text_muted);
    let arrow = icons::image(ui.ctx(), Icon::Collapse, 11.0, p.text_muted);
    let button = egui::Button::new((lock, RichText::new(shell.ai.mode.label()).size(11.5))).right_text(arrow);
    menus::menu_button(ui, button, |ui| {
        kit::note(ui, &p, "Commands and files");
        for mode in Mode::ALL {
            // one button holds the name and what it does, set from the left
            let mut words = egui::text::LayoutJob::default();
            let line = |size: f32, color: egui::Color32| egui::TextFormat {
                font_id: egui::FontId::proportional(size),
                color,
                ..Default::default()
            };
            words.append(mode.label(), 0.0, line(13.0, p.text));
            words.append("\n", 0.0, line(13.0, p.text));
            words.append(explain_mode(mode), 0.0, line(11.5, p.text_muted));
            let chosen = shell.ai.mode == mode;
            let clicked = ui
                .with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.add(egui::Button::selectable(chosen, words).min_size(egui::vec2(260.0, 0.0)))
                        .clicked()
                })
                .inner;
            if clicked {
                shell.ai.mode = mode;
                ui.close();
            }
        }
    });
}

fn explain_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "Asks before commands and file changes.",
        Mode::Auto => "Never asks. Risky actions are refused.",
    }
}

/// Messages waiting their turn, each with a way to take it out.
fn queue(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let mut remove = None;
    let mut now = None;
    for (i, message) in shell.assistant.queued.iter().enumerate() {
        let text = match message.text.trim() {
            "" => "a picture",
            text => text,
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::button(ui, Icon::Close, 18.0, false, true)
                    .on_hover_text("Do not send this")
                    .clicked()
                {
                    remove = Some(i);
                }
                if ui.small_button("Send now").clicked() {
                    now = Some(i);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let text = RichText::new(format!("Next: {text}"))
                        .size(11.5)
                        .color(p.text_muted);
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
    }
    if let Some(i) = remove {
        shell.assistant.queued.remove(i);
    }
    if let Some(i) = now {
        shell.assistant.steer(i);
    }
}

/// The pictures that go with the message being written, each with a way to
/// take it out.
fn draft_pictures(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let adding = shell.assistant.adding();
    if adding || !shell.assistant.draft.pictures.is_empty() {
        let mut remove = None;
        let mut enlarge = None;
        ui.horizontal_wrapped(|ui| {
            for (i, attached) in shell.assistant.draft.pictures.iter().enumerate() {
                // a sheet of frames says nothing of which file it is
                let named = !matches!(*attached.kind, assistant::Kind::Picture { .. });
                // one box for each, so a wrap never parts a picture from its button
                let [w, h] = attached.picture.small.size_vec2().into();
                let mut width = (w * (48.0 / h.max(1.0)).min(1.0)).min(90.0) + 30.0;
                if named {
                    width += 90.0 + ui.spacing().item_spacing.x;
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 48.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        if thumbnail(ui, &attached.picture, egui::vec2(90.0, 48.0)) {
                            enlarge = Some(i);
                        }
                        if named {
                            ui.add_sized(
                                egui::vec2(90.0, 16.0),
                                egui::Label::new(
                                    RichText::new(&attached.name).size(11.0).color(p.text_muted),
                                )
                                .truncate()
                                .show_tooltip_when_elided(false),
                            );
                        }
                        let out = icons::button(ui, Icon::Close, 18.0, false, true)
                            .on_hover_text("Do not send this");
                        out.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Remove the attachment")
                        });
                        if out.clicked() {
                            remove = Some(i);
                        }
                    },
                );
            }
            if adding {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                ui.label(RichText::new("Reading the file").color(p.text_muted));
            }
        });
        if let Some(at) = enlarge {
            let pictures = shell.assistant.draft.pictures.iter().map(|a| &a.picture);
            let preview = preview_of(message_pictures(pictures), at);
            shell.assistant.preview = preview;
        }
        if let Some(i) = remove {
            shell.assistant.draft.pictures.remove(i);
        }
        ui.add_space(4.0);
    }
    if let Some(why) = &shell.assistant.add_error {
        ui.label(RichText::new(why).size(11.5).color(p.error));
        ui.add_space(4.0);
    }
}

/// Whether Ctrl+V was pressed and pasted nothing, which is how a picture on
/// the clipboard looks: egui reads only text from it and drops the key press,
/// so what is left to see is a V that is let go and was never pressed.
fn pasted_nothing(ui: &egui::Ui, v_seen: &mut bool) -> bool {
    let mut nothing = false;
    ui.input(|i| {
        for event in &i.events {
            match event {
                egui::Event::Paste(_)
                | egui::Event::Key {
                    key: Key::V,
                    pressed: true,
                    ..
                } => *v_seen = true,
                egui::Event::Key {
                    key: Key::V,
                    pressed: false,
                    ..
                } => nothing |= !std::mem::take(v_seen),
                _ => {}
            }
        }
    });
    nothing
}

/// Take a plain Enter, which sends. `consume_key` alone would take Shift+Enter
/// too, since egui ignores Shift it was not asked about.
fn take_send_key(i: &mut egui::InputState) -> bool {
    let shifted = i.events.iter().any(|e| {
        matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if modifiers.shift)
    });
    !shifted && i.consume_key(Modifiers::NONE, Key::Enter)
}

/// The layers that fit the name being typed after an `@`. Gives the one to
/// put in the message.
fn layer_list(
    ui: &mut egui::Ui,
    p: &Palette,
    layers: &[assistant::Choice],
    row: &mut usize,
) -> Option<usize> {
    let step = |i: &mut egui::InputState, key| i.consume_key(Modifiers::NONE, key);
    let (up, down, enter, tab) = ui.input_mut(|i| {
        (
            step(i, Key::ArrowUp),
            step(i, Key::ArrowDown),
            step(i, Key::Enter),
            step(i, Key::Tab),
        )
    });
    let last = layers.len() - 1;
    *row = (*row).min(last);
    if down {
        *row = if *row == last { 0 } else { *row + 1 };
    }
    if up {
        *row = if *row == 0 { last } else { *row - 1 };
    }
    let mut chosen = (enter || tab).then_some(*row);
    egui::Frame::popup(ui.style())
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(6)
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("assistant-layers")
                .max_height(240.0)
                .show(ui, |ui| {
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        for (i, layer) in layers.iter().enumerate() {
                            let mut button =
                                egui::Button::selectable(i == *row, layer.name.as_str()).truncate();
                            let detail = layer.detail();
                            if !detail.is_empty() {
                                button =
                                    button.right_text(RichText::new(detail).size(11.0).color(p.text_muted));
                            }
                            let response = ui.add(button);
                            if i == *row && (up || down) {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                });
        });
    chosen
}

/// Put a layer's name in the message in place of what was typed of it. Gives
/// where the cursor goes, in characters.
fn put_name(draft: &mut Message, at: usize, cursor: usize, layer: &assistant::Choice) -> usize {
    let end = draft
        .text
        .char_indices()
        .nth(cursor)
        .map_or(draft.text.len(), |(byte, _)| byte);
    let gap = if draft.text[end..].starts_with(' ') {
        ""
    } else {
        " "
    };
    draft
        .text
        .replace_range(at..end, &format!("@{}{gap}", layer.name));
    draft.picked.push((layer.what, layer.id, layer.name.clone()));
    draft.text[..at].chars().count() + layer.name.chars().count() + 2
}

/// The list of layers over the box, while one is being named.
fn name_a_layer(ui: &mut egui::Ui, shell: &mut Shell, id: Id, here: bool) {
    let ctx = ui.ctx().clone();
    let state = egui::TextEdit::load_state(&ctx, id);
    let cursor = state
        .as_ref()
        .and_then(|s| s.cursor.char_range())
        .map(|r| r.primary.index.0);
    let offered = cursor
        .filter(|_| here)
        .and_then(|cursor| Some((cursor, assistant::offered(shell, cursor)?)));
    let Some((cursor, (at, layers))) = offered else {
        shell.assistant.list_closed = None;
        return;
    };
    if shell.assistant.list_closed == Some(at) {
        return;
    }
    // Esc takes the focus from the box before anything sees it
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        shell.assistant.list_closed = Some(at);
        shell.assistant.focus_input = true;
        return;
    }
    let p = shell.palette;
    // a card floating over the chat: it takes no room, so nothing jumps
    let (corner, width) = (ui.cursor().left_top(), ui.available_width());
    let picked = egui::Area::new(Id::new("assistant-names"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(corner - egui::vec2(0.0, 4.0))
        // a new area is invisible for its first frame otherwise
        .fade_in(false)
        .show(&ctx, |ui| {
            ui.set_width(width);
            layer_list(ui, &p, &layers, &mut shell.assistant.list_row)
        })
        .inner;
    if let Some(i) = picked {
        let to = put_name(&mut shell.assistant.draft, at, cursor, &layers[i]);
        if let Some(mut state) = state {
            let to = egui::text::CCursor::new(egui::text::CharIndex(to));
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(to)));
            state.store(&ctx, id);
        }
        shell.assistant.list_row = 0;
        shell.assistant.focus_input = true;
    }
}

fn composer(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let id = Id::new("assistant-input");
    let running = shell.assistant.running();
    let ctx = ui.ctx().clone();
    status(ui, shell);
    queue(ui, shell);
    draft_pictures(ui, shell);

    let (focused, was) = ui.memory(|m| (m.has_focus(id), m.had_focus_last_frame(id)));
    if pasted_nothing(ui, &mut shell.assistant.v_seen) && focused {
        shell.assistant.add_pictures(&ctx, From::Clipboard, None);
    }
    if std::mem::take(&mut shell.assistant.leave_input) {
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    name_a_layer(ui, shell, id, focused || was);
    // Enter sends, Shift+Enter is a new line: take the key before the box sees it
    let mut send = focused && ui.input_mut(take_send_key);

    let naming = shell.assistant.draft.text.contains('@');
    let mentions: Vec<String> = shell
        .assistant
        .draft
        .picked
        .iter()
        .map(|(_, _, name)| name.clone())
        .collect();
    let mut pills = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
        let (mut job, spans) = mention_job(text.as_str(), &mentions, 13.0, &p);
        if !spans.is_empty() {
            for section in &mut job.sections {
                if section.format.color == p.accent_strong {
                    section.format.background = p.border;
                }
            }
        }
        job.wrap.max_width = width;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let response = ui.add(
        egui::TextEdit::multiline(&mut shell.assistant.draft.text)
            .layouter(&mut pills)
            .id(id)
            // Tab chooses from the list of layers
            .lock_focus(naming)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text(if running {
                "Write the next message"
            } else {
                "Describe an edit. Type @ to name something"
            }),
    );
    if response.changed() {
        shell.assistant.list_row = 0;
        shell.assistant.add_error = None;
        assistant::warm_up(&ctx, shell);
    }
    if std::mem::take(&mut shell.assistant.focus_input) {
        ui.memory_mut(|m| m.request_focus(id));
    }

    ui.add_space(4.0);
    if ui.input(|i| !i.raw.hovered_files.is_empty()) {
        ui.label(
            RichText::new("Drop a picture, video or project here")
                .size(11.5)
                .color(p.accent),
        );
    } else {
        kit::note(ui, &p, assistant::context(shell).chip());
    }
    ui.horizontal(|ui| {
        // right to left: the buttons take their own width, and the picker what is left
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                let stop = icons::button(ui, Icon::Stop, 26.0, false, false)
                    .on_hover_text("Stop. Changes already made stay, and can be undone");
                stop.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Stop"));
                if stop.clicked() {
                    shell.assistant.stop();
                }
            } else {
                let ready = !shell.assistant.draft.is_empty() && !shell.assistant.adding();
                let button = ui
                    .add_enabled(
                        ready,
                        egui::Button::image(icons::image(&ctx, Icon::Send, 14.0, p.on_button)).fill(p.button),
                    )
                    .on_hover_text("Send (Enter)");
                button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ready, "Send"));
                send |= button.clicked();
            }
            if matches!(assistant::engine(shell), Engine::Agent(_)) {
                mode_menu(ui, shell);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let attach = icons::button(ui, Icon::Attach, 22.0, false, false)
                    .on_hover_text("Attach a picture, video or project. You can also drop one");
                attach.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Attach a file")
                });
                if attach.clicked()
                    && let Some(files) = choose_files()
                {
                    let ffmpeg = shell.video.chosen.clone();
                    shell.assistant.add_pictures(&ctx, From::Files(files), ffmpeg);
                    shell.assistant.focus_input = true;
                }
                engine_menu(ui, shell);
            });
        });
    });
    if send {
        assistant::send(&ctx, shell);
    }
}

fn choose_files() -> Option<Vec<PathBuf>> {
    let video = fanimate_export::video::VIDEO_EXTENSIONS;
    let pictures = ["png", "jpg", "jpeg", "psd", "ora"];
    let all: Vec<&str> = pictures.into_iter().chain(["fnm"]).chain(video).collect();
    rfd::FileDialog::new()
        .set_title("Attach to the message")
        .add_filter("Pictures, videos and projects", &all)
        .add_filter("Pictures", &pictures)
        .add_filter("Videos", &video)
        .add_filter("Fanimate projects", &["fnm"])
        .pick_files()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::Reply;

    #[test]
    fn a_layer_that_is_chosen_takes_the_place_of_what_was_typed() {
        let layer = assistant::Choice {
            what: assistant::What::Layer,
            id: 7,
            name: "Bras levé".into(),
            group: String::new(),
            about: String::new(),
        };
        let mut draft = Message {
            text: "₦ bend @br".into(),
            ..Default::default()
        };
        let cursor = put_name(&mut draft, "₦ bend ".len(), 10, &layer);
        assert_eq!(draft.text, "₦ bend @Bras levé ");
        assert_eq!(cursor, draft.text.chars().count());
        assert_eq!(
            draft.picked,
            [(assistant::What::Layer, 7, "Bras levé".to_owned())]
        );
        // in the middle of a message no second space is put in
        draft.text = "Bend @br now".into();
        let cursor = put_name(&mut draft, 5, 8, &layer);
        assert_eq!(draft.text, "Bend @Bras levé now");
        assert_eq!(cursor, "Bend @Bras levé ".chars().count());
    }

    #[test]
    fn a_picture_on_the_clipboard_is_a_v_that_was_never_pressed() {
        let key = |pressed| egui::Event::Key {
            key: Key::V,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let ctx = egui::Context::default();
        let mut seen = false;
        let mut run = |events: Vec<egui::Event>| {
            let mut nothing = false;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut run = ctx.run_ui(input, |ui| nothing = pasted_nothing(ui, &mut seen));
            // no renderer to upload the font atlas to
            run.textures_delta.clear();
            nothing
        };
        assert!(!run(vec![key(true)]), "typing a v");
        assert!(!run(vec![key(false)]));
        assert!(!run(vec![egui::Event::Paste("words".into())]));
        assert!(!run(vec![key(false)]));
        assert!(run(vec![key(false)]), "the press was swallowed");
    }

    fn known(ids: &[&str]) -> Vec<Model> {
        ids.iter()
            .map(|id| ((*id).to_owned(), id.to_uppercase()))
            .collect()
    }

    fn labels(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.label.as_str()).collect()
    }

    #[test]
    fn a_long_list_of_models_folds_and_the_ones_that_matter_stay_in_view() {
        let list = known(&["a", "b", "c", "d", "e", "f", "g"]);
        let rows = model_rows(
            "Codex",
            &list,
            Some("g"),
            Some(Some("f")),
            Some(ListState::Loaded),
        );
        assert_eq!(labels(&rows.first), ["A", "B", "C", "D", "F", "G"]);
        assert_eq!(labels(&rows.more), ["E"]);
        assert!(rows.first[4].selected && !rows.first[5].selected);
        // nothing chosen: the default is the one marked, by its name, and picking it follows the agent
        let rows = model_rows("Codex", &list, Some("b"), Some(None), Some(ListState::Loaded));
        assert!(rows.first[1].selected);
        assert_eq!(rows.first[1].value, None);
        assert_eq!(rows.first[0].value.as_deref(), Some("a"));
        assert!(!labels(&rows.first).contains(&"Default model"));
    }

    #[test]
    fn default_model_is_offered_only_when_the_list_could_not_be_read() {
        let failed = model_rows("Codex", &[], None, Some(None), Some(ListState::Failed));
        assert_eq!(labels(&failed.first), ["Default model"]);
        assert_eq!(failed.note, Some("Could not load the model list."));
        let loading = model_rows("Codex", &[], None, None, Some(ListState::Loading));
        assert_eq!(labels(&loading.first), ["Use Codex"]);
        assert_eq!(loading.note, Some("Loading models…"));
        let unasked = model_rows("Codex", &[], None, None, None);
        assert_eq!(labels(&unasked.first), ["Use Codex"]);
        assert_eq!(unasked.note, None);
        // a list kept from an earlier run is used while a new one is read
        let kept = model_rows("Codex", &known(&["a"]), Some("a"), None, Some(ListState::Loading));
        assert_eq!(labels(&kept.first), ["A"]);
        assert_eq!(kept.note, None);
    }

    #[test]
    fn the_settings_and_the_earlier_chats_never_show_together() {
        let mut a = assistant::Assistant::default();
        assert_eq!(a.view, View::Chat);
        a.toggle(View::History);
        a.deleting = Some("x".into());
        a.toggle(View::Settings);
        assert_eq!(a.view, View::Settings, "one replaces the other");
        assert_eq!(a.deleting, None);
        a.toggle(View::Settings);
        assert_eq!(a.view, View::Chat, "its own button closes it");
        assert!(a.focus_input);
    }

    /// Draw the chat's messages and give back what was put on the clipboard.
    fn chat_frame(ctx: &egui::Context, events: Vec<egui::Event>) -> (egui::Rect, Vec<String>) {
        let p = Palette::of(crate::theme::Theme::StudioGrey);
        let reply = Reply {
            text: "Faded the title.".into(),
            blocks: markdown::parse("Faded the title."),
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let mut rect = egui::Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            selectable(ui);
            rect = ui.scope(|ui| reply_message(ui, &p, &reply)).response.rect;
        });
        out.textures_delta.clear();
        let copied = out
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        (rect, copied)
    }

    #[test]
    fn selected_chat_text_is_copied_and_ctrl_c_is_not_the_canvas_s_then() {
        let ctx = egui::Context::default();
        let (rect, _) = chat_frame(&ctx, Vec::new());
        assert!(!crate::app::text_is_selected(&ctx));
        let at = |x: f32| egui::pos2(x, rect.top() + 6.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        chat_frame(&ctx, vec![egui::Event::PointerMoved(at(rect.left() + 1.0))]);
        chat_frame(&ctx, vec![button(at(rect.left() + 1.0), true)]);
        chat_frame(&ctx, vec![egui::Event::PointerMoved(at(300.0))]);
        chat_frame(&ctx, vec![button(at(300.0), false)]);
        assert!(
            crate::app::text_is_selected(&ctx),
            "dragging over a reply selects it"
        );
        let (_, copied) = chat_frame(&ctx, vec![egui::Event::Copy]);
        assert_eq!(copied, ["Faded the title."]);
        // a click somewhere else gives the clipboard keys back to the app
        let away = egui::pos2(10.0, 390.0);
        chat_frame(&ctx, vec![egui::Event::PointerMoved(away), button(away, true)]);
        chat_frame(&ctx, vec![button(away, false)]);
        assert!(!crate::app::text_is_selected(&ctx));
    }
}

#[cfg(test)]
mod send_key_tests {
    use super::*;

    fn sends(modifiers: Modifiers) -> bool {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let mut sent = false;
        let mut out = ctx.run_ui(input, |ui| sent = ui.input_mut(take_send_key));
        out.textures_delta.clear();
        sent
    }

    #[test]
    fn enter_sends_and_shift_enter_does_not() {
        assert!(sends(Modifiers::NONE));
        assert!(!sends(Modifiers::SHIFT));
    }
}
