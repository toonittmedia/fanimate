//! The Properties of a video layer: its file, timing, trim and volume.

use eframe::egui::{self, RichText};
use fanimate_core::video::is_unread;
use fanimate_core::{LayerId, LayerKind};
use fanimate_editor::Action;

use super::properties::{begin_edit, heading};
use crate::app::Shell;
use crate::kit::prop_row_full;
use crate::videos::Clip;

pub fn show(ui: &mut egui::Ui, shell: &mut Shell, id: LayerId) {
    let Some(LayerKind::Video(v)) = shell.editor.doc.find(id).map(|l| &l.kind) else {
        return;
    };
    let v = v.clone();
    let (muted, error) = (shell.palette.text_muted, shell.palette.error);
    ui.add_space(8.0);
    heading(ui, shell, "Video");
    let file = v.source.rsplit(['/', '\\']).next().unwrap_or(&v.source);
    ui.add(egui::Label::new(file).truncate()).on_hover_text(&v.source);
    // an imported clip not yet found has only what the other app wrote
    let facts = if is_unread(&v.fingerprint) {
        "Size and length come from the file".to_owned()
    } else {
        format!(
            "{} x {} px, {:.2} fps, {:.1} seconds, {}",
            v.pixels[0],
            v.pixels[1],
            v.source_fps,
            v.duration,
            if v.sound { "with sound" } else { "no sound" }
        )
    };
    ui.label(RichText::new(facts).color(muted));
    match shell.videos.state(&v.fingerprint) {
        Some(Clip::Missing) => {
            ui.label(RichText::new("The video file is missing. Relink it.").color(error));
        }
        Some(Clip::Failed(why)) => {
            ui.label(RichText::new(format!("No preview: {why}.")).color(error));
        }
        Some(Clip::Preparing) => {
            ui.label(RichText::new("Preparing the preview…").color(muted));
        }
        _ if shell.videos.gone(&v.fingerprint) => {
            ui.label(RichText::new("The video file is missing. Relink it.").color(error));
        }
        _ => {}
    }
    if ui.button(Action::RelinkVideo.label()).clicked() {
        shell.pending.push(Action::RelinkVideo);
    }
    ui.add_space(4.0);
    let (mut start, mut trim_in, mut trim_out, mut volume) =
        (v.start, v.trim_in, v.trim_out, v.volume * 100.0);
    let mut changed = None;
    let mut number = |ui: &mut egui::Ui, label: &str, value: egui::DragValue<'_>| {
        prop_row_full(ui, label, |ui| {
            ui.style_mut().override_font_id = Some(crate::theme::mono(12.5));
            let r = ui.add(value);
            if r.changed() {
                changed = Some(r);
            }
        });
    };
    let duration = v.duration;
    number(
        ui,
        "Start frame",
        egui::DragValue::new(&mut start)
            .speed(0.2)
            .update_while_editing(false),
    );
    number(
        ui,
        "Trim start",
        egui::DragValue::new(&mut trim_in)
            .speed(0.05)
            .range(0.0..=duration)
            .fixed_decimals(2)
            .suffix(" s")
            .update_while_editing(false),
    );
    number(
        ui,
        "Trim end",
        egui::DragValue::new(&mut trim_out)
            .speed(0.05)
            .range(0.0..=duration)
            .fixed_decimals(2)
            .suffix(" s")
            .update_while_editing(false),
    );
    if v.sound {
        prop_row_full(ui, "Volume", |ui| {
            ui.style_mut().override_font_id = Some(crate::theme::mono(12.5));
            let r = ui.add(crate::kit::value_slider(&mut volume, 0.0..=200.0).suffix("%"));
            if r.changed() {
                changed = Some(r);
            }
        });
    }
    if let Some(r) = changed {
        begin_edit(shell, &r, "Change video");
        shell
            .editor
            .set_video(id, start, trim_in, trim_out, volume / 100.0);
    }
}
