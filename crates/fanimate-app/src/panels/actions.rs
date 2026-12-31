//! The Actions panel: what the selected rig can reuse, in three parts. Poses
//! are pictures, and a click puts one on the current frame. Actions are
//! movements, placed on the timeline as blocks. Controls (Smart Bones,
//! sliders and pads) make the artwork react. Double-click opens an action: the
//! timeline and every tool then work on it until Done.

use eframe::egui::{self, Align2, FontId, Id, Rect, RichText, Sense, Stroke, vec2};
use fanimate_core::actions::{ControllerKind, RigAction};
use fanimate_core::bones::Placing;
use fanimate_core::{LayerId, LayerKind, Skeleton, Vec2};
use fanimate_editor::{Action, Tool};

use crate::app::Shell;
use crate::icons::{self, Icon};
use crate::menus;

const ROW_HEIGHT: f32 = 26.0;
const TILE: egui::Vec2 = vec2(76.0, 92.0);

/// One entry of the rig's action list, copied out so the rows can change it.
struct Entry {
    index: usize,
    name: String,
    /// Frames it runs.
    length: i32,
    /// The bone that drives it, for a Smart Bone action.
    driver: Option<String>,
    /// A pose's bones as lines, to draw it by.
    figure: Option<Vec<[Vec2; 2]>>,
}

pub fn show(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    let Some(layer) = shell.editor.actions_layer() else {
        ui.add_space(8.0);
        ui.label(RichText::new("Poses, actions and controls").strong());
        ui.label(RichText::new("Select a bone layer to see what it can reuse.").color(p.text_muted));
        return;
    };
    let entries = entries(shell, layer);
    let editing = shell.editor.editing_action();
    egui::ScrollArea::vertical()
        .id_salt("actions-panel")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if editing.is_some() {
                ui.add_space(4.0);
                let done = egui::Button::new(RichText::new("Done editing").color(p.on_button)).fill(p.button);
                if ui.add(done).clicked() {
                    shell.pending.push(Action::FinishAction);
                }
            }
            poses(ui, shell, layer, &entries);
            movements(ui, shell, layer, &entries);
            controls(ui, shell, layer, &entries);
            super::pose_library::section(ui, shell, layer);
        });
}

fn entries(shell: &Shell, layer: LayerId) -> Vec<Entry> {
    let Some(LayerKind::Bone { skeleton, .. }) = shell.editor.doc.find(layer).map(|l| &l.kind) else {
        return Vec::new();
    };
    skeleton
        .actions
        .iter()
        .enumerate()
        .map(|(index, a)| Entry {
            index,
            name: a.name.clone(),
            length: a.length,
            driver: a.driver.map(|d| {
                skeleton
                    .bones
                    .get(d)
                    .map_or_else(|| "a missing bone".to_owned(), |b| b.name.clone())
            }),
            figure: a.is_pose().then(|| figure(skeleton, a)),
        })
        .collect()
}

/// The rig's bones as they stand in pose `act`, as lines from joint to tip.
fn figure(skeleton: &Skeleton, act: &RigAction) -> Vec<[Vec2; 2]> {
    let mut angles: Vec<f32> = skeleton.bones.iter().map(|b| b.angle.base).collect();
    let mut placing = Placing::default();
    skeleton.placing(0.0, &mut placing);
    for keys in &act.bones {
        if let (Some(a), Some(k)) = (angles.get_mut(keys.bone), keys.angle.keys.first()) {
            *a = k.value;
        }
        if let (Some(s), Some(k)) = (placing.shift.get_mut(keys.bone), keys.shift.keys.first()) {
            *s = k.value;
        }
        if let (Some(s), Some(k)) = (placing.stretch.get_mut(keys.bone), keys.stretch.keys.first()) {
            *s = k.value;
        }
    }
    let mut poses = Vec::new();
    skeleton.pose_placed(&angles, &placing, &mut poses);
    poses
        .iter()
        .zip(&skeleton.bones)
        .zip(&placing.stretch)
        .map(|((pose, bone), stretch)| {
            [
                pose.translation,
                pose.transform_point2(Vec2::new(bone.length * stretch, 0.0)),
            ]
        })
        .collect()
}

/// A section's name, with its one button at the right.
fn heading(ui: &mut egui::Ui, shell: &mut Shell, title: &str, buttons: &[(Action, &str, &str)]) {
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(title).strong());
        for (action, label, tip) in buttons {
            let enabled = shell.editor.can_run(*action);
            let why = if *action == Action::NewSmartBoneAction {
                "Pick a bone first"
            } else {
                "Not while playing or editing an action"
            };
            if ui
                .add_enabled(enabled, egui::Button::new(*label))
                .on_hover_text(*tip)
                .on_disabled_hover_text(why)
                .clicked()
            {
                shell.pending.push(*action);
            }
        }
    });
    ui.add_space(2.0);
}

fn poses(ui: &mut egui::Ui, shell: &mut Shell, layer: LayerId, entries: &[Entry]) {
    let p = shell.palette;
    heading(
        ui,
        shell,
        "Poses",
        &[(
            Action::SavePose,
            "Save Pose",
            "Keep the rig as it is on this frame",
        )],
    );
    if !entries.iter().any(|e| e.figure.is_some()) {
        ui.label(RichText::new("Pose the rig, then Save Pose.").color(p.text_muted));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for entry in entries {
            let Some(figure) = &entry.figure else { continue };
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 4.0, p.raised);
            if response.hovered() {
                painter.rect_stroke(rect, 4.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
            }
            let picture = Rect::from_min_max(rect.min, rect.max - vec2(0.0, 18.0)).shrink(4.0);
            let key = (shell.docs.active_id().unwrap_or(0), layer, entry.index);
            let revision = shell.editor.revision();
            let drawn = shell
                .pose_thumbs
                .picture(ui.ctx(), key, revision, &shell.editor.doc, p.raised);
            match drawn {
                Some(texture) => {
                    let size = texture.size_vec2();
                    let fit = (picture.width() / size.x).min(picture.height() / size.y);
                    painter.image(
                        texture.id(),
                        Rect::from_center_size(picture.center(), size * fit),
                        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }
                // the bones alone until the picture is ready
                None => draw_figure(&painter, picture, figure, p.bone),
            }
            let mut job = egui::text::LayoutJob::simple_singleline(
                entry.name.clone(),
                FontId::proportional(11.0),
                p.text,
            );
            job.wrap = egui::text::TextWrapping {
                max_width: rect.width() - 8.0,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('…'),
            };
            let galley = painter.layout_job(job);
            painter.galley(
                egui::pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - 16.0),
                galley,
                p.text,
            );
            if response.clicked() {
                shell.pending.push(Action::InsertAction(entry.index));
            }
            let response = response.on_hover_text(format!("{}: click to use on this frame", entry.name));
            entry_menu(&response, shell, layer, entry);
        }
    });
}

/// Draw the bones of a figure as large as fits `area`, keeping its shape.
fn draw_figure(painter: &egui::Painter, area: Rect, figure: &[[Vec2; 2]], colour: egui::Color32) {
    let points = || figure.iter().flatten().copied().filter(|v| v.is_finite());
    let min = points().reduce(Vec2::min).unwrap_or_default();
    let max = points().reduce(Vec2::max).unwrap_or_default();
    let size = (max - min).max(Vec2::splat(1.0));
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let middle = (min + max) / 2.0;
    let at = |v: Vec2| area.center() + vec2((v.x - middle.x) * scale, (v.y - middle.y) * scale);
    for [joint, tip] in figure {
        if joint.is_finite() && tip.is_finite() {
            painter.line_segment([at(*joint), at(*tip)], Stroke::new(2.0, colour));
            painter.circle_filled(at(*joint), 2.0, colour);
        }
    }
}

fn movements(ui: &mut egui::Ui, shell: &mut Shell, layer: LayerId, entries: &[Entry]) {
    let p = shell.palette;
    heading(
        ui,
        shell,
        "Actions",
        &[(
            Action::NewAction,
            "New Action",
            "A movement to place on the timeline",
        )],
    );
    let list: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.driver.is_none() && e.figure.is_none())
        .collect();
    if list.is_empty() {
        ui.label(RichText::new("No actions yet.").color(p.text_muted));
    }
    for entry in list {
        let seconds = entry.length as f32 / shell.editor.doc.fps.max(1.0);
        let detail = format!("{} frames, {seconds:.1} s", entry.length);
        let response = row(
            ui,
            shell,
            layer,
            entry,
            Icon::Action,
            p.text_muted,
            &detail,
            Some("Place"),
        );
        entry_menu(&response, shell, layer, entry);
    }
}

fn controls(ui: &mut egui::Ui, shell: &mut Shell, layer: LayerId, entries: &[Entry]) {
    let p = shell.palette;
    heading(
        ui,
        shell,
        "Controls",
        &[
            (
                Action::NewSmartBoneAction,
                "Smart Bone",
                "Artwork that changes as the picked bone turns",
            ),
            (
                Action::NewController(ControllerKind::Slider),
                "Slider",
                "A slider that plays actions",
            ),
            (
                Action::NewController(ControllerKind::Pad),
                "Pad",
                "A square pad that plays actions two ways",
            ),
        ],
    );
    let smart: Vec<&Entry> = entries.iter().filter(|e| e.driver.is_some()).collect();
    if smart.is_empty() && shell.editor.controllers(layer).is_empty() {
        ui.label(RichText::new("Pick a bone, then Smart Bone.").color(p.text_muted));
    }
    for entry in smart {
        let detail = format!("turns with {}", entry.driver.as_deref().unwrap_or_default());
        let icon = Icon::Tool(Tool::ManipulateBones);
        let response = row(ui, shell, layer, entry, icon, p.bone, &detail, Some("Edit"));
        entry_menu(&response, shell, layer, entry);
    }
    super::controllers::section(ui, shell, layer);
}

/// A list row: icon, name, a few words about it and a button that does the
/// usual thing with it. Double-click opens the action.
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut egui::Ui,
    shell: &mut Shell,
    layer: LayerId,
    entry: &Entry,
    icon: Icon,
    tint: egui::Color32,
    detail: &str,
    button: Option<&str>,
) -> egui::Response {
    let p = shell.palette;
    let open = shell.editor.editing_action() == Some((layer, entry.index));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let response = ui.interact(rect, Id::new(("action-row", layer, entry.index)), Sense::click());
    let button_width = if button.is_some() { 54.0 } else { 0.0 };
    let painter = ui.painter_at(rect);
    if open {
        painter.rect_filled(rect, 3.0, p.accent.gamma_multiply(0.35));
    } else if ui.rect_contains_pointer(rect) {
        painter.rect_filled(rect, 3.0, p.raised);
    }
    icons::paint(
        &painter,
        Rect::from_center_size(rect.left_center() + vec2(14.0, 0.0), vec2(16.0, 16.0)),
        icon,
        tint,
    );
    let text = ui.painter_at(Rect::from_min_max(rect.min, rect.max - vec2(button_width, 0.0)));
    let name = text.text(
        rect.left_center() + vec2(30.0, 0.0),
        Align2::LEFT_CENTER,
        &entry.name,
        FontId::proportional(13.0),
        p.text,
    );
    text.text(
        egui::pos2(name.right() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        detail,
        FontId::proportional(11.0),
        p.text_muted,
    );
    if let Some(label) = button {
        let area = Rect::from_min_max(
            egui::pos2(rect.right() - button_width + 2.0, rect.top() + 2.0),
            rect.max - vec2(2.0, 2.0),
        );
        let action = if label == "Edit" {
            Action::EditAction(entry.index)
        } else {
            Action::InsertAction(entry.index)
        };
        let enabled = shell.editor.can_run(action) && !(open && label == "Edit");
        let tip = if label == "Edit" {
            "Open it on the timeline"
        } else {
            "Put it on the timeline at the current frame"
        };
        if ui
            .add_enabled_ui(enabled, |ui| ui.put(area, egui::Button::new(label)))
            .inner
            .on_hover_text(tip)
            .clicked()
        {
            shell.pending.push(action);
        }
    }
    if response.double_clicked() && !open {
        shell.pending.push(Action::EditAction(entry.index));
    }
    response
}

fn entry_menu(response: &egui::Response, shell: &mut Shell, layer: LayerId, entry: &Entry) {
    let (i, smart) = (entry.index, entry.driver.is_some());
    let open = shell.editor.editing_action() == Some((layer, i));
    menus::context_menu(response, |ui| {
        if !smart {
            menus::item(ui, shell, Action::InsertAction(i));
        }
        if open {
            menus::item(ui, shell, Action::FinishAction);
        } else {
            menus::item(ui, shell, Action::EditAction(i));
        }
        if shell.editor.can_run(Action::MirrorPose(i)) {
            menus::item(ui, shell, Action::MirrorPose(i));
        }
        let rigs = shell.editor.other_bone_layers(layer);
        if !rigs.is_empty() {
            ui.menu_button("Copy to Rig", |ui| {
                ui.set_min_width(menus::MENU_MIN_WIDTH);
                for (id, _) in &rigs {
                    menus::item(ui, shell, Action::RetargetAction(i, id.0));
                }
            });
        }
        if !smart && ui.button("Save to My Poses").clicked() {
            super::pose_library::keep(shell, layer, i);
            ui.close();
        }
        ui.separator();
        menus::item(ui, shell, Action::DeleteAction(i));
    });
}
