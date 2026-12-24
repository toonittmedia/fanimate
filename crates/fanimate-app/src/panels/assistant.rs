//! The Assistant column: a conversation about the open project, with what the
//! model changed shown as cards that can be undone as one step.
//!
//! What answers is an agent installed on this computer or a model reached with
//! a key; the picker under the message box chooses. While it works, a line over
//! the box says what it is doing and for how long, and each look, thought and
//! outside step is a row; when it is done they fold under "Worked for 34s".
//! Setup (an agent, a provider, a key, permission to send) is in the panel, not
//! a dialog: it shows by itself until it is done, and the gear brings it back.
//! The message box runs on `Enter`; `Shift+Enter` is a new line; `@` lists the
//! layers to name one; pictures are pasted, dropped or chosen. What is sent
//! with a message (the project's size, the playhead, the selected layers) is
//! written under the box, so nothing leaves without being visible.

use eframe::egui::{self, Align, Id, Key, Layout, Margin, Modifiers, RichText, Stroke};

use std::path::PathBuf;
use std::time::SystemTime;

use fanimate_agent::cli::{AgentKind, Answer, Mode, StepState};

use crate::app::Shell;
use crate::assistant::{
    self, Chat, Engine, Entry, From, Message, ProviderKind, Said, Source, StepKind, StepRow, length,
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
    shell.assistant.chats.look(ui.ctx());
    // the message box is the bottom of the column; the transcript fills what is left
    egui::Panel::bottom(Id::new("assistant-composer"))
        .resizable(false)
        .frame(egui::Frame::NONE.fill(p.panel).inner_margin(Margin::same(MARGIN)))
        .show(ui, |ui| composer(ui, shell));
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(p.panel))
        .show(ui, |ui| body(ui, shell));
}

/// Give a button that is only an icon its name, for screen readers.
fn named(button: egui::Response, name: &str) -> egui::Response {
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    button
}

fn header(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(MARGIN, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(icons::image(ui.ctx(), Icon::Assistant, 16.0, p.accent));
                ui.label(RichText::new("Assistant").strong().size(13.0).color(p.accent));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if named(
                        icons::button(ui, Icon::Close, 22.0, false, false),
                        "Close the Assistant",
                    )
                    .on_hover_text("Close the Assistant")
                    .clicked()
                    {
                        shell.ui.toggle_assistant = true;
                    }
                    if named(
                        icons::button(ui, Icon::Settings, 22.0, shell.assistant.settings_open, false),
                        "Agents, keys and other programs",
                    )
                    .on_hover_text("Agents, keys and other programs")
                    .clicked()
                    {
                        shell.assistant.settings_open = !shell.assistant.settings_open;
                    }
                    let a = &mut shell.assistant;
                    if (a.chats_open || !a.chats.list.is_empty())
                        && named(
                            icons::button(ui, Icon::Chats, 22.0, a.chats_open, false),
                            "Earlier chats",
                        )
                        .on_hover_text("Earlier chats")
                        .clicked()
                    {
                        a.chats_open = !a.chats_open;
                        a.deleting = None;
                    }
                    if !shell.assistant.entries.is_empty()
                        && ui
                            .small_button("New chat")
                            .on_hover_text("Start the conversation over")
                            .clicked()
                    {
                        shell.assistant.clear();
                        shell.assistant.chats_open = false;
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
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(MARGIN, 0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if shell.assistant.chats_open {
                        chats(ui, shell);
                        return;
                    }
                    // agents take a moment to find: do not ask for a key and then take it back
                    if !shell.assistant.installed.known() {
                        kit::note(ui, &p, "Looking for agents on this computer…");
                        return;
                    }
                    if shell.assistant.settings_open || needs_setup(shell) {
                        setup(ui, shell);
                    }
                    if shell.assistant.entries.is_empty() && !needs_setup(shell) {
                        kit::note(ui, &p, "For example: fade the title in over 12 frames.");
                    }
                    transcript(ui, shell);
                    ui.add_space(8.0);
                });
        });
}

/// Earlier chats: this project's first, then the others.
fn chats(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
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
    let (ours, others): (Vec<&Chat>, Vec<&Chat>) = a.chats.list.iter().partition(|c| here(c));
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
                    if !row.open {
                        shell.assistant.open_chat(&row.id);
                    }
                    shell.assistant.chats_open = false;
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
    ui.add(egui::Button::new((text, caret)).frame(false))
        .on_hover_text(if open { "Hide the steps" } else { "Show the steps" })
        .clicked()
}

/// One row of the work: a thought, a look or a step outside Fanimate.
fn step_row(ui: &mut egui::Ui, p: &Palette, step: &StepRow) {
    if step.kind == StepKind::Thought {
        ui.add(
            egui::Label::new(
                RichText::new(&step.title)
                    .size(11.5)
                    .italics()
                    .color(p.text_muted),
            )
            .wrap(),
        );
        return;
    }
    ui.horizontal(|ui| {
        let title = if step.state == StepState::Failed {
            format!("{} (did not work)", step.title)
        } else {
            step.title.clone()
        };
        let icon = match step.kind {
            StepKind::Look => Icon::Eye,
            _ => Icon::Terminal,
        };
        ui.add(icons::image(ui.ctx(), icon, 12.0, p.text_muted));
        ui.add(egui::Label::new(RichText::new(title).size(11.5).color(p.text_muted)).truncate())
            .on_hover_text(&step.title);
    });
    if let Some(picture) = &step.picture {
        let size = picture.size_vec2();
        let scale = (ui.available_width() / size.x).min(140.0 / size.y).min(1.0);
        ui.add_space(2.0);
        ui.add(egui::Image::new((picture.id(), size * scale)).corner_radius(4));
    }
}

fn transcript(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let mut folded = false;
    for index in 0..shell.assistant.entries.len() {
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
                let text = said.text.clone();
                let response = egui::Frame::NONE
                    .fill(p.raised)
                    .corner_radius(8)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        sent_pictures(ui, &p, said);
                        if !text.is_empty() {
                            ui.label(&text);
                        }
                    })
                    .response;
                copy_menu(&response, text);
            }
            Entry::Reply(reply) => {
                let response = ui
                    .scope(|ui| markdown::show(ui, &p, &reply.blocks))
                    .response
                    .interact(egui::Sense::click());
                copy_menu(&response, reply.text.clone());
            }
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
            Entry::Step(step) => step_row(ui, &p, step),
            Entry::Ask(_) => question(ui, shell, index),
            Entry::Notice(text) => {
                ui.label(RichText::new(text).italics().color(p.text_muted));
            }
            Entry::Problem(text) => {
                ui.label(RichText::new(text).color(p.error));
            }
            Entry::Changes(_) => card(ui, shell, index),
        }
    }
}

/// The pictures that went with a message.
fn sent_pictures(ui: &mut egui::Ui, p: &Palette, said: &Said) {
    if !said.pictures.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for picture in &said.pictures {
                let size = picture.size_vec2();
                let scale = (120.0 / size.x).min(90.0 / size.y).min(1.0);
                ui.add(egui::Image::new((picture.id(), size * scale)).corner_radius(4));
            }
        });
    }
    match said.lost {
        0 => {}
        1 => kit::note(ui, p, "A picture (not kept)"),
        n => kit::note(ui, p, format!("{n} pictures (not kept)")),
    }
}

/// What an agent wants to do outside Fanimate, with the three answers.
fn question(ui: &mut egui::Ui, shell: &mut Shell, index: usize) {
    let p = shell.palette;
    let Entry::Ask(question) = &shell.assistant.entries[index] else {
        return;
    };
    let mut answer = None;
    let open = question.answer.is_none() && !question.gone;
    egui::Frame::NONE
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
        });
    if let Some(answer) = answer {
        shell.assistant.answer(index, answer);
    }
}

fn copy_menu(response: &egui::Response, text: String) {
    menus::context_menu(response, |ui| {
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(text);
            ui.close();
        }
    });
}

/// A card longer than this folds.
const CARD_LINES: usize = 4;

/// A frame that changed, before and after, side by side. True when a
/// picture was clicked.
fn before_and_after(
    ui: &mut egui::Ui,
    p: &Palette,
    frame: i32,
    before: &egui::TextureHandle,
    after: &egui::TextureHandle,
) -> bool {
    let mut clicked = false;
    let gap = 8.0;
    let width = (ui.available_width() - gap) / 2.0;
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let now = format!("After, frame {frame}");
        for (name, picture) in [("Before", before), (now.as_str(), after)] {
            let size = picture.size_vec2();
            let size = size * (width / size.x).min(170.0 / size.y).min(1.0);
            ui.vertical(|ui| {
                ui.set_width(size.x);
                clicked |= ui
                    .add(
                        egui::Image::new((picture.id(), size))
                            .corner_radius(4)
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text(format!("Go to frame {frame}"))
                    .clicked();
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
    let response = egui::Frame::NONE
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(who).size(11.0).color(p.text_muted));
            let shown = if open || lines.len() <= CARD_LINES + 1 {
                lines.len()
            } else {
                CARD_LINES
            };
            for line in &lines[..shown] {
                ui.label(line);
            }
            if lines.len() > CARD_LINES + 1 {
                let more = if open {
                    "Show fewer".to_owned()
                } else {
                    format!("{} more", lines.len() - shown)
                };
                toggle = ui
                    .add(egui::Button::new(RichText::new(more).size(11.5).color(p.text_muted)).frame(false))
                    .clicked();
            }
            if let Some((frame, before, after)) = &pictures {
                show |= before_and_after(ui, &p, *frame, before, after);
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
                    .on_hover_text("Take back everything in this card")
                    .on_disabled_hover_text("The project has changed since. Use the History panel")
                    .clicked();
                show |= ui
                    .button("Show")
                    .on_hover_text("Select what it changed")
                    .clicked();
            });
        })
        .response;
    if toggle && let Entry::Changes(changes) = &mut shell.assistant.entries[index] {
        changes.open = !open;
    }
    if keep {
        assistant::keep_card(shell, index);
    }
    let text = lines.join("\n");
    menus::context_menu(&response, |ui| {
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

/// Provider, key, permission and the other programs. Shows by itself until
/// there is a key and permission.
fn setup(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let title = if needs_setup(shell) {
        "Get started"
    } else {
        "Settings"
    };
    kit::section(ui, &p, title, |ui| {
        engine_rows(ui, shell);
        ui.add_space(6.0);
        match assistant::engine(shell) {
            Engine::Agent(kind) => agent_rows(ui, shell, kind),
            Engine::Key => {
                provider_rows(ui, shell);
                ui.add_space(6.0);
                permission_rows(ui, shell);
            }
        }
        ui.add_space(8.0);
        programs_rows(ui, shell);
        ui.add_space(8.0);
        if ui
            .checkbox(&mut shell.ai.off, "Turn off all AI features")
            .on_hover_text("Hides the Assistant and Ctrl+K, and closes the link for other programs")
            .changed()
            && shell.ai.off
        {
            shell.ui.toggle_assistant = shell.ui.assistant_shown;
        }
    });
}

/// What can answer: each agent, installed or not, and a key.
fn engine_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let installed = shell.assistant.installed.kinds();
    let now = assistant::engine(shell);
    if installed.is_empty() {
        kit::note(ui, &p, "No agent found. Install one, or use a key.");
    }
    for kind in AgentKind::ALL {
        let here = installed.contains(&kind);
        ui.horizontal(|ui| {
            let chosen = now == Engine::Agent(kind);
            if ui
                .add_enabled(here, egui::RadioButton::new(chosen, kind.label()))
                .clicked()
            {
                shell.ai.chosen = Some(Engine::Agent(kind));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if here {
                    kit::note(ui, &p, "Installed");
                } else if ui
                    .link("Get it")
                    .on_hover_text(format!("Open the {} page", kind.label()))
                    .clicked()
                {
                    crate::links::open(kind.page());
                }
            });
        });
    }
    if ui.radio(now == Engine::Key, "A key or a local model").clicked() {
        shell.ai.chosen = Some(Engine::Key);
    }
    if installed.len() < AgentKind::ALL.len()
        && ui
            .small_button("Look for agents again")
            .on_hover_text("Find one installed since Fanimate started")
            .clicked()
    {
        shell.assistant.installed.look(ui.ctx(), true);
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

fn provider_rows(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    ui.horizontal(|ui| {
        ui.label("Provider");
        egui::ComboBox::from_id_salt("assistant-provider")
            .selected_text(shell.ai.provider.label())
            .show_ui(ui, |ui| {
                for kind in ProviderKind::ALL {
                    ui.selectable_value(&mut shell.ai.provider, kind, kind.label());
                }
            });
    });
    if shell.ai.provider == ProviderKind::Custom {
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut shell.ai.custom_name).desired_width(f32::INFINITY));
        });
        ui.horizontal(|ui| {
            ui.label("Address");
            ui.add(egui::TextEdit::singleline(&mut shell.ai.custom_url).desired_width(f32::INFINITY));
        });
        kit::note(
            ui,
            &p,
            "Works with OpenAI-compatible services, such as Ollama and LM Studio.",
        );
    }
    ui.horizontal(|ui| {
        ui.label("Model");
        let kind = shell.ai.provider;
        // right to left: the list button takes its own width, and the box gets exactly what is
        // left. (A box sized as "the rest minus a guess" overflowed by one item spacing each
        // frame, and the column grew to its widest size by itself.)
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !kind.suggestions().is_empty() {
                egui::ComboBox::from_id_salt("assistant-model")
                    .selected_text("")
                    .width(20.0)
                    .show_ui(ui, |ui| {
                        for suggestion in kind.suggestions() {
                            if ui
                                .selectable_label(shell.ai.model() == *suggestion, *suggestion)
                                .clicked()
                            {
                                *shell.ai.model_mut() = (*suggestion).to_owned();
                            }
                        }
                    });
            }
            ui.add(egui::TextEdit::singleline(shell.ai.model_mut()).desired_width(ui.available_width()));
        });
    });
    key_rows(ui, shell);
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
    ui.checkbox(&mut shell.ai.programs, "Let other programs control Fanimate")
        .on_hover_text("Claude Code, Codex and Antigravity can work on the open project");
    if let Some(error) = &shell.assistant.host_error {
        ui.label(RichText::new(error).color(p.error));
    }
    if !shell.ai.programs {
        return;
    }
    kit::note(ui, &p, "Run one of these once in a terminal:");
    let cli =
        assistant::cli_path().map_or_else(|| "fanimate-cli".to_owned(), |c| c.to_string_lossy().into_owned());
    for (agent, label) in [
        ("claude", "Claude Code"),
        ("codex", "Codex"),
        ("agy", "Antigravity"),
    ] {
        ui.horizontal(|ui| {
            ui.label(label);
            if ui.small_button("Copy command").clicked() {
                ui.ctx().copy_text(assistant::connect_command(agent, &cli));
            }
        });
    }
}

/// A small button that opens a menu, with the arrow that says so.
fn picker(ui: &egui::Ui, p: &crate::theme::Palette, title: &str) -> egui::Button<'static> {
    let arrow = icons::image(ui.ctx(), Icon::Collapse, 11.0, p.text_muted);
    egui::Button::new(RichText::new(title).size(11.5)).right_text(arrow)
}

/// A model's id and the name people see.
type Model = (String, String);

/// The models an agent named, as the menu shows them: its own choice and the
/// first few (agents list the newest first), and the rest in a menu of their
/// own, so one agent's long list never hides the next agent. The one in use
/// is always in view.
fn models_shown(known: Vec<Model>, chosen: Option<&str>) -> (Vec<Model>, Vec<Model>) {
    const FIRST: usize = 4;
    let mut first = vec![(String::new(), "Default model".to_owned())];
    let mut more = Vec::new();
    for (i, model) in known.into_iter().filter(|(id, _)| id != "default").enumerate() {
        if i < FIRST || chosen == Some(model.0.as_str()) {
            first.push(model);
        } else {
            more.push(model);
        }
    }
    (first, more)
}

/// The agent and model that answer, in one menu.
fn engine_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let now = assistant::engine(shell);
    let title = match now {
        Engine::Agent(kind) => format!("{}, {}", kind.label(), shell.ai.agent_model_name(kind)),
        Engine::Key if shell.ai.model().is_empty() => shell.ai.name(),
        Engine::Key => shell.ai.model().to_owned(),
    };
    let button = picker(ui, &p, &title).truncate();
    menus::menu_button(ui, button, |ui| {
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            for kind in shell.assistant.installed.kinds() {
                ui.label(RichText::new(kind.label()).size(11.0).color(p.text_muted));
                let known = shell.ai.known_models.get(kind.id()).cloned().unwrap_or_default();
                let now_model = shell.ai.agent_model(kind).unwrap_or_default().to_owned();
                let chosen = (now == Engine::Agent(kind)).then_some(now_model.as_str());
                let (first, more) = models_shown(known, chosen);
                let mut pick = None;
                let mut row = |ui: &mut egui::Ui, (id, name): Model| {
                    if ui.selectable_label(chosen == Some(id.as_str()), name).clicked() {
                        pick = Some(id);
                        ui.close();
                    }
                };
                for model in first {
                    row(ui, model);
                }
                if !more.is_empty() {
                    ui.menu_button("More models", |ui| {
                        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                            for model in more {
                                row(ui, model);
                            }
                        });
                    });
                }
                if let Some(id) = pick {
                    shell.ai.chosen = Some(Engine::Agent(kind));
                    if id.is_empty() {
                        shell.ai.agent_models.remove(kind.id());
                    } else {
                        shell.ai.agent_models.insert(kind.id().to_owned(), id);
                    }
                }
                ui.separator();
            }
            ui.label(RichText::new("Key or local model").size(11.0).color(p.text_muted));
            let name = match shell.ai.model() {
                "" => shell.ai.name(),
                model => format!("{}: {model}", shell.ai.name()),
            };
            if ui.selectable_label(now == Engine::Key, name).clicked() {
                shell.ai.chosen = Some(Engine::Key);
                ui.close();
            }
        });
    })
    .on_hover_text(format!("{title}. Choose what answers"));
}

/// Whether an agent asks before it does something outside Fanimate.
fn mode_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let button = picker(ui, &p, shell.ai.mode.label());
    menus::menu_button(ui, button, |ui| {
        for mode in Mode::ALL {
            if ui.selectable_label(shell.ai.mode == mode, mode.label()).clicked() {
                shell.ai.mode = mode;
                ui.close();
            }
            // a menu stretches its text to both edges: words are set from the left
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(ui.spacing().button_padding.x);
                    kit::note(ui, &p, explain_mode(mode));
                });
            });
        }
    })
    .on_hover_text(explain_mode(shell.ai.mode));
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
}

/// The pictures that go with the message being written, each with a way to
/// take it out.
fn draft_pictures(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let adding = shell.assistant.adding();
    if adding || !shell.assistant.draft.pictures.is_empty() {
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            for (i, picture) in shell.assistant.draft.pictures.iter().enumerate() {
                let size = picture.small.size_vec2();
                let scale = (90.0 / size.x).min(48.0 / size.y).min(1.0);
                ui.add(egui::Image::new((picture.small.id(), size * scale)).corner_radius(4));
                let out = icons::button(ui, Icon::Close, 18.0, false, true).on_hover_text("Do not send this");
                out.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Remove the picture")
                });
                if out.clicked() {
                    remove = Some(i);
                }
            }
            if adding {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                ui.label(RichText::new("Adding the picture").color(p.text_muted));
            }
        });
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
    egui::Frame::NONE
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(6)
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("assistant-layers")
                .max_height(150.0)
                .show(ui, |ui| {
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        for (i, layer) in layers.iter().enumerate() {
                            let mut button =
                                egui::Button::selectable(i == *row, layer.name.as_str()).truncate();
                            if !layer.group.is_empty() {
                                button = button
                                    .right_text(RichText::new(&layer.group).size(11.0).color(p.text_muted));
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
    ui.add_space(4.0);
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
    draft.picked.push((layer.id, layer.name.clone()));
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
    if let Some(i) = layer_list(ui, &p, &layers, &mut shell.assistant.list_row) {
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
        shell.assistant.add_pictures(&ctx, From::Clipboard);
    }
    name_a_layer(ui, shell, id, focused || was);
    // Enter sends, Shift+Enter is a new line: take the key before the box sees it
    let mut send = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));

    let naming = shell.assistant.draft.text.contains('@');
    let response = ui.add(
        egui::TextEdit::multiline(&mut shell.assistant.draft.text)
            .id(id)
            // Tab chooses from the list of layers
            .lock_focus(naming)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text(if running {
                "Write the next message"
            } else {
                "Ask for an edit. Type @ to name a layer"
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
            RichText::new("Drop a PNG or JPEG here to send it")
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
                    .on_hover_text("Add a picture. You can also paste or drop one");
                attach.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Add a picture")
                });
                if attach.clicked()
                    && let Some(files) = choose_pictures()
                {
                    shell.assistant.add_pictures(&ctx, From::Files(files));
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

fn choose_pictures() -> Option<Vec<PathBuf>> {
    rfd::FileDialog::new()
        .set_title("Add a picture to the message")
        .add_filter("Pictures", &["png", "jpg", "jpeg"])
        .pick_files()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_that_is_chosen_takes_the_place_of_what_was_typed() {
        let layer = assistant::Choice {
            id: 7,
            name: "Bras levé".into(),
            group: String::new(),
        };
        let mut draft = Message {
            text: "₦ bend @br".into(),
            ..Default::default()
        };
        let cursor = put_name(&mut draft, "₦ bend ".len(), 10, &layer);
        assert_eq!(draft.text, "₦ bend @Bras levé ");
        assert_eq!(cursor, draft.text.chars().count());
        assert_eq!(draft.picked, [(7, "Bras levé".to_owned())]);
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

    #[test]
    fn a_long_list_of_models_folds_and_the_one_in_use_stays_in_view() {
        let known: Vec<Model> = ["default", "a", "b", "c", "d", "e", "f"]
            .map(|id| (id.to_owned(), id.to_uppercase()))
            .to_vec();
        let ids = |list: &[Model]| list.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        let (first, more) = models_shown(known.clone(), Some("f"));
        assert_eq!(ids(&first), ["", "a", "b", "c", "d", "f"]);
        assert_eq!(ids(&more), ["e"]);
        let (first, more) = models_shown(known[..3].to_vec(), None);
        assert_eq!(ids(&first), ["", "a", "b"]);
        assert!(more.is_empty());
    }
}
