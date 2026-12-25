//! The Transform Bone fields over the top of the canvas: the chosen bone's
//! place, length and angle as numbers.

use eframe::egui::{self, Id, Margin, Rect, Stroke, vec2};
use fanimate_core::Vec2;
use fanimate_editor::Tool;

use super::properties::{begin_edit, end_edits};
use crate::app::Shell;

pub fn show(ctx: &egui::Context, shell: &mut Shell, canvas: Rect) {
    if shell.editor.tool != Tool::TransformBone || shell.editor.playing {
        return;
    }
    let Some(b) = shell.editor.selected_bone() else {
        return;
    };
    let (Some(place), Some(long), Some(angle)) = (
        shell.editor.bone_place(b),
        shell.editor.bone_length(b),
        shell.editor.bone_angle(b),
    ) else {
        return;
    };
    let p = shell.palette;
    egui::Area::new(Id::new("bone-bar"))
        .order(egui::Order::Middle)
        .fixed_pos(canvas.center_top() + vec2(-170.0, 24.0))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(p.panel)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(6.0)
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut origin = place;
                        let mut length = long;
                        let mut degrees = angle.to_degrees();
                        let field = |ui: &mut egui::Ui, label: &str, value: &mut f32| {
                            ui.label(label);
                            ui.add(egui::DragValue::new(value).speed(0.5).max_decimals(1))
                        };
                        let x = field(ui, "X", &mut origin.x);
                        let y = field(ui, "Y", &mut origin.y);
                        let l = field(ui, "Length", &mut length);
                        let a = field(ui, "Angle", &mut degrees);
                        // only what the person changed: a value left between
                        // two keys must not be written back
                        let edited = |r: &egui::Response| {
                            r.changed() && (r.dragged() || r.has_focus() || r.lost_focus())
                        };
                        for r in [&x, &y] {
                            if edited(r) {
                                begin_edit(shell, r, "Transform bone");
                                shell.editor.set_bone_origin(b, Vec2::new(origin.x, origin.y));
                            }
                        }
                        if edited(&l) {
                            begin_edit(shell, &l, "Transform bone");
                            shell.editor.set_bone_length(b, length);
                        }
                        if edited(&a) {
                            begin_edit(shell, &a, "Transform bone");
                            shell.editor.set_bone_angle_now(b, degrees.to_radians());
                        }
                    });
                    end_edits(ui, shell);
                });
        });
}
