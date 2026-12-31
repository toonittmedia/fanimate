//! The dockable panels and the status bar.

mod action_blocks;
mod actions;
pub mod assistant;
pub mod bone_bar;
mod bones;
mod camera_tools;
pub mod canvas;
mod controllers;
mod gradient;
pub mod graph;
pub mod handles;
mod history;
mod layers;
pub mod pose_library;
mod properties;
mod range_sticks;
pub mod rulers;
mod selbar;
mod style;
mod text_props;
pub mod text_tool;
pub mod timeline;
mod tools;
mod video_props;
mod video_track;
mod xsheet;

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use fanimate_editor::StatusKind;
use serde::{Deserialize, Serialize};

use crate::app::Shell;
use crate::icons::{self, Icon};

const STATUS_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    Timeline,
    Layers,
    Properties,
    Style,
    Actions,
    History,
    XSheet,
    Bones,
    Graph,
    Text,
}

impl Tab {
    pub const ALL: [Tab; 10] = [
        Self::Layers,
        Self::Timeline,
        Self::Properties,
        Self::Style,
        Self::Actions,
        Self::History,
        Self::XSheet,
        Self::Bones,
        Self::Graph,
        Self::Text,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Timeline => "Timeline",
            Self::Layers => "Layers",
            Self::Properties => "Properties",
            Self::Style => "Style",
            Self::Actions => "Actions",
            Self::History => "History",
            Self::XSheet => "X-Sheet",
            Self::Bones => "Bones",
            Self::Graph => "Graph",
            Self::Text => "Text",
        }
    }
}

/// Room between an inspector panel's contents and the edges of its dock, so
/// nothing sits glued to the border. The panels that are lists of rows
/// (Layers, History, the X-sheet) and the timeline fill their dock instead:
/// their rows' highlights reach the edge, as in a file manager.
const PANEL_MARGIN: egui::Margin = egui::Margin::symmetric(8, 6);

fn padded(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.inner_margin(PANEL_MARGIN).show(ui, add);
}

pub struct TabViewer<'a> {
    pub shell: &'a mut Shell,
}

impl egui_dock::TabViewer for TabViewer<'_> {
    type Tab = Tab;

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        tab.title().into()
    }

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::new(("fanimate-tab", *tab))
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        let shell = &mut *self.shell;
        // While the animation plays nothing is edited, so the panels that
        // edit are greyed (the timeline keeps its transport and scrubbing).
        let editable = !shell.editor.playing;
        match tab {
            Tab::Timeline => timeline::show(ui, shell),
            Tab::Layers => ui.add_enabled_ui(editable, |ui| layers::show(ui, shell)).inner,
            Tab::Properties => padded(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| properties::show(ui, shell));
            }),
            Tab::Style => padded(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| style::show(ui, shell));
            }),
            Tab::History => ui.add_enabled_ui(editable, |ui| history::show(ui, shell)).inner,
            Tab::XSheet => ui.add_enabled_ui(editable, |ui| xsheet::show(ui, shell)).inner,
            Tab::Actions => padded(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| actions::show(ui, shell));
            }),
            Tab::Bones => padded(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| bones::show(ui, shell));
            }),
            Tab::Graph => ui.add_enabled_ui(editable, |ui| graph::show(ui, shell)).inner,
            Tab::Text => padded(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| text_props::show(ui, shell));
            }),
        }
    }

    fn scroll_bars(&self, tab: &Tab) -> [bool; 2] {
        match tab {
            Tab::Timeline | Tab::Layers | Tab::History | Tab::XSheet | Tab::Graph => [false, false],
            _ => [false, true],
        }
    }
}

/// The tools column's contents (not a dock tab: it has no tab bar).
pub fn tools_panel(ui: &mut egui::Ui, shell: &mut Shell, columns: usize, simple: bool) {
    tools::show(ui, shell, columns, simple);
}

/// The canvas, which fills what the other panels leave.
pub fn canvas_panel(ui: &mut egui::Ui, shell: &mut Shell) {
    canvas::show(ui, shell);
}

/// The status bar's update button, while an update waits.
fn update_label(shell: &Shell) -> Option<String> {
    use crate::update::State;
    match shell.updater.state() {
        State::Available(r) if shell.updates.skipped.as_deref() != Some(&r.version.to_string()) => {
            Some(format!("Update to {}", r.version))
        }
        // the progress bar beside it says how far along
        State::Downloading(r) => Some(format!("Updating to {}", r.version)),
        State::Installing(r) | State::Installed(r) => Some(format!("Installing {}", r.version)),
        State::Ready(r, _) => Some(format!("Restart to update to {}", r.version)),
        _ => None,
    }
}

/// A percentage in the monospace font, padded to a fixed width, so the status
/// bar does not shift while it counts.
fn percent_text(fraction: f32, width: usize, color: egui::Color32) -> RichText {
    RichText::new(format!("{:>width$.0}%", fraction * 100.0))
        .font(crate::theme::mono(12.0))
        .color(color)
}

/// Bottom bar: messages or the tool hint on the left, state on the right.
/// The video being prepared, out of the way of the work, with its cancel.
/// Laid out right to left, like the rest of this end of the bar.
fn video_progress(ui: &mut egui::Ui, shell: &mut Shell) {
    let Some((name, at, waiting)) = shell.videos.preparing() else {
        return;
    };
    let p = shell.palette;
    let cancel =
        egui::Button::new(RichText::new("Cancel").size(12.0).color(p.text_muted)).frame_when_inactive(false);
    if ui.add(cancel).clicked() {
        shell.videos.cancel();
    }
    let bar = egui::ProgressBar::new(at)
        .desired_width(90.0)
        .desired_height(6.0)
        .fill(p.accent);
    let mut about = format!("{name}. You can keep working.");
    if waiting > 0 {
        about.push_str(&format!(" {waiting} more waiting."));
    }
    ui.add(bar).on_hover_text(about.clone());
    ui.label(RichText::new("Preparing video").size(12.0).color(p.text_muted))
        .on_hover_text(about);
    ui.separator();
}

/// Why a command could not do its work, over the top of the window as well as
/// in the status bar, where a small line at the bottom is easy to miss.
fn notice(ctx: &egui::Context, shell: &mut Shell) {
    let p = shell.palette;
    let Some((kind @ (StatusKind::Error | StatusKind::Warning), message)) = &shell.editor.status else {
        return;
    };
    let edge = if *kind == StatusKind::Error {
        p.error
    } else {
        p.keyframe
    };
    let mut dismissed = false;
    egui::Area::new(egui::Id::new("notice"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 72.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .stroke(egui::Stroke::new(1.5, edge))
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_max_width(440.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(message).color(p.text)).wrap());
                        dismissed = icons::button(ui, Icon::Close, 18.0, false, true).clicked();
                    });
                });
        });
    if dismissed {
        shell.editor.status = None;
    }
}

pub fn status_bar(ui: &mut egui::Ui, shell: &mut Shell) {
    // expire messages after a few seconds
    let current = shell.editor.status.as_ref().map(|(_, m)| m.clone());
    match (&current, &shell.ui.status_since) {
        (Some(m), Some((seen, at))) if m == seen => {
            // the pivot picker's hint stays for as long as it is armed
            let stays = match shell.editor.status {
                Some((StatusKind::Error | StatusKind::Warning, _)) => STATUS_TIMEOUT * 2,
                _ => STATUS_TIMEOUT,
            };
            if at.elapsed() > stays && !shell.editor.pivot_pick {
                shell.editor.status = None;
                shell.ui.status_since = None;
            }
        }
        (Some(m), _) => shell.ui.status_since = Some((m.clone(), Instant::now())),
        (None, _) => shell.ui.status_since = None,
    }
    if shell.editor.status.is_some() {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    notice(ui.ctx(), shell);

    let p = shell.palette;
    egui::Panel::bottom("status")
        .exact_size(24.0)
        .frame(
            egui::Frame::NONE
                .fill(p.bg)
                .inner_margin(egui::Margin::symmetric(10, 0)),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                // the Home tab shows no document, so no document state
                let home = shell.docs.home_front();
                let (text, color): (String, egui::Color32) = match &shell.editor.status {
                    Some((StatusKind::Error, m)) => (m.clone(), p.error),
                    Some((StatusKind::Warning, m)) => (m.clone(), p.keyframe),
                    Some((StatusKind::Success, m)) => (m.clone(), p.success),
                    Some((StatusKind::Info, m)) => (m.clone(), p.text),
                    None if home => (String::new(), p.text_muted),
                    None => (
                        format!("{}: {}", shell.editor.tool.label(), shell.editor.tool.hint()),
                        p.text_muted,
                    ),
                };
                // state on the right first, so a long message is cut short
                // with an ellipsis instead of running under it
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let muted = |s: String| RichText::new(s).size(12.0).color(p.text_muted);
                    if let Some(label) = update_label(shell) {
                        let button = egui::Button::new(RichText::new(label).size(12.0).color(p.on_button))
                            .fill(p.button);
                        if ui.add(button).clicked() {
                            shell.ui.show_update = true;
                        }
                        // a download shows how far it is; one with no known
                        // size shows a moving bar
                        if matches!(shell.updater.state(), crate::update::State::Downloading(_)) {
                            let fraction = shell.updater.progress();
                            let bar = match fraction {
                                Some(f) => egui::ProgressBar::new(f),
                                None => egui::ProgressBar::new(0.0).animate(true),
                            }
                            .desired_width(90.0)
                            .desired_height(6.0)
                            .fill(p.accent);
                            ui.add(bar)
                                .on_hover_text("Downloading the update. You can keep working.");
                            if let Some(f) = fraction {
                                ui.label(percent_text(f, 3, p.text_muted));
                            }
                        }
                        ui.separator();
                    }
                    ui.label(muted(shell.gpu_name.clone()));
                    ui.separator();
                    video_progress(ui, shell);
                    let keyboard = icons::image(ui.ctx(), Icon::Keyboard, 14.0, p.text_muted);
                    let keymap =
                        egui::Button::image_and_text(keyboard, muted(shell.keymap.kind.label().into()))
                            .frame_when_inactive(false);
                    if ui
                        .add(keymap)
                        .on_hover_text("Keyboard shortcuts. Click to change.")
                        .clicked()
                    {
                        shell.ui.show_preferences = true;
                    }
                    ui.separator();
                    if !home {
                        let zoom = shell.view.zoom * ui.ctx().pixels_per_point();
                        ui.label(percent_text(zoom, 4, p.text_muted));
                        if shell.view.rotation != 0.0 {
                            let turn = format!("{:.0}°", shell.view.degrees());
                            if ui
                                .add(
                                    egui::Label::new(egui::RichText::new(turn).color(p.accent_strong))
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text("The canvas is turned. Click to turn it upright.")
                                .clicked()
                            {
                                shell.pending.push(fanimate_editor::Action::ResetViewRotation);
                            }
                        }
                        ui.separator();
                    }
                    if let Some(fraction) = shell.lipsync.as_ref().map(crate::lipsync::Job::fraction) {
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .desired_width(70.0)
                                .desired_height(6.0)
                                .fill(p.accent),
                        );
                        ui.label(
                            egui::RichText::new(format!("Lip sync {:>3.0}%", fraction * 100.0))
                                .size(12.0)
                                .color(p.text_muted),
                        );
                        ui.separator();
                    }
                    if let Some((name, fraction)) = shell.renders.active.clone() {
                        let bar = egui::ProgressBar::new(fraction)
                            .desired_width(70.0)
                            .desired_height(6.0)
                            .fill(p.accent);
                        let r = ui
                            .add(bar)
                            .on_hover_text(format!("Rendering {name}. Click to see the render queue."))
                            .interact(egui::Sense::click());
                        if r.clicked() {
                            shell.pending.push(fanimate_editor::Action::RenderQueue);
                        }
                        let mut job = egui::text::LayoutJob::default();
                        job.append(
                            "Rendering ",
                            0.0,
                            egui::TextFormat {
                                font_id: egui::FontId::proportional(12.0),
                                color: p.text_muted,
                                ..Default::default()
                            },
                        );
                        job.append(
                            &format!("{:>3.0}%", fraction * 100.0),
                            0.0,
                            egui::TextFormat {
                                font_id: crate::theme::mono(12.0),
                                color: p.text_muted,
                                ..Default::default()
                            },
                        );
                        ui.label(job);
                        ui.separator();
                    }
                    if !home {
                        let doc = &shell.editor.doc;
                        let frame = shell.editor.current_frame();
                        // Numbers in the monospace font so the text does not jitter while playing.
                        let mut job = egui::text::LayoutJob::default();
                        let mut part = |text: String, font: egui::FontId| {
                            job.append(
                                &text,
                                0.0,
                                egui::TextFormat {
                                    font_id: font,
                                    color: p.text_muted,
                                    ..Default::default()
                                },
                            );
                        };
                        let prose = egui::FontId::proportional(12.0);
                        part("Frame ".into(), prose.clone());
                        part(frame.to_string(), crate::theme::mono(12.0));
                        part(" of ".into(), prose.clone());
                        // an open action is counted by its own length
                        part(shell.editor.play_range().1.to_string(), crate::theme::mono(12.0));
                        part(" | ".into(), prose);
                        part(crate::timecode::clock(frame, doc.fps), crate::theme::mono(12.0));
                        ui.label(job).on_hover_text("Frame, and seconds:frames");
                        ui.separator();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        // a truncated label shows its full text on hover by itself;
                        // adding a tooltip of our own would show it twice
                        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate());
                    });
                });
            });
        });
}
