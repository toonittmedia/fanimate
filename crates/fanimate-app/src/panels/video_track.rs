//! Clips on timeline rows. A video layer is a bar over the frames it shows,
//! with its sound drawn in it: dragging the bar moves the clip, dragging
//! either end trims it. A sound layer's bar is dragged to move its start.

use eframe::egui::{self, CursorIcon, Id, Rect, Sense, Stroke, pos2, vec2};
use fanimate_core::{Frame, LayerId, LayerKind, Video};

use crate::app::Shell;

/// How wide each trimming end is.
const END: f32 = 6.0;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Body,
    Left,
    Right,
}

/// The clip as it was when a drag began, and where the pointer took hold.
#[derive(Clone)]
struct Drag {
    part: Part,
    video: Video,
    from_x: f32,
}

/// `keys` is the visible part of the row's frame area, and `marked` the
/// frames with a key on the row: the clip leaves those to the keys. Returns
/// what answers the pointer, for the row's menu.
pub fn show(
    ui: &mut egui::Ui,
    shell: &mut Shell,
    id: LayerId,
    keys: Rect,
    x_of: &impl Fn(f32) -> f32,
    frame_at: &impl Fn(f32) -> Frame,
    marked: &[Frame],
) -> Vec<egui::Response> {
    let mut answers = Vec::new();
    let Some(layer) = shell.editor.doc.find(id) else {
        return answers;
    };
    let LayerKind::Video(v) = &layer.kind else {
        return answers;
    };
    let v = v.clone();
    let label = crate::theme::label_color(layer.shown_label());
    let locked = shell.editor.is_locked(id);
    let fps = shell.editor.doc.fps.max(1.0);
    let p = shell.palette;
    let half = (x_of(1.0) - x_of(0.0)) / 2.0;
    let bar = Rect::from_min_max(
        pos2(x_of(v.start as f32) - half, keys.top() + 3.0),
        pos2(x_of(v.last_frame(fps) as f32) + half, keys.bottom() - 3.0),
    );
    let painter = ui.painter_at(keys);
    painter.rect_filled(bar, 3.0, label.gamma_multiply(0.55));
    painter.rect_stroke(bar, 3.0, Stroke::new(1.0, label), egui::StrokeKind::Inside);
    if v.sound
        && let Some(peaks) = shell.audio.peaks(&shell.editor.doc, &v.fingerprint)
    {
        // the frame the sound's first sample falls on, before trimming
        let zero = v.start - (v.trim_in * fps).round() as Frame;
        let first = (frame_at(keys.left()) - 1).max(v.start);
        let last = (frame_at(keys.right()) + 1).min(v.last_frame(fps));
        let reach = (bar.height() / 2.0 - 1.0) * v.volume.min(1.0);
        let width = (2.0 * half - 1.0).clamp(1.0, 3.0);
        for f in first..=last {
            if let Some((lo, hi)) = usize::try_from(f - zero).ok().and_then(|i| peaks.get(i)) {
                let mid = bar.center().y;
                let span = egui::Rangef::new(mid - hi * reach, mid - lo * reach + 1.0);
                painter.vline(
                    x_of(f as f32),
                    span,
                    Stroke::new(width, p.text.gamma_multiply(0.7)),
                );
            }
        }
    }
    for x in [bar.left() + 2.0, bar.right() - 2.0] {
        painter.vline(x, bar.y_range().shrink(3.0), Stroke::new(2.0, p.text));
    }
    if locked || shell.editor.playing {
        return answers;
    }
    let drag_id = Id::new(("tl-video", id));
    let dragging = (0..3).any(|i| ui.ctx().is_being_dragged(drag_id.with(i)));
    let on_key = ui.input(|i| i.pointer.interact_pos()).is_some_and(|at| {
        (at.y - keys.center().y).abs() <= 7.0 && marked.iter().any(|f| (x_of(*f as f32) - at.x).abs() <= 6.0)
    });
    if on_key && !dragging {
        return answers;
    }
    let ends = vec2(END.min(bar.width() / 3.0), bar.height());
    let parts = [
        (Part::Body, bar),
        (Part::Left, Rect::from_min_size(bar.min, ends)),
        (
            Part::Right,
            Rect::from_min_size(pos2(bar.right() - ends.x, bar.top()), ends),
        ),
    ];
    // the ends are added after the body, so they win where they overlap
    for (i, (part, area)) in parts.into_iter().enumerate() {
        let area = area.intersect(keys);
        // an end being dragged may leave the panel and must not be let go
        if area.width() <= 0.0 && !ui.ctx().is_being_dragged(drag_id.with(i)) {
            continue;
        }
        let mut r = ui.interact(area, drag_id.with(i), Sense::click_and_drag());
        if part != Part::Body {
            r = r.on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
        }
        if r.clicked() {
            shell.editor.select(id, fanimate_editor::SelectMode::Replace);
        }
        if r.drag_started_by(egui::PointerButton::Primary) {
            let from_x = ui
                .input(|i| i.pointer.press_origin())
                .map_or(area.center().x, |p| p.x);
            shell.editor.checkpoint(if part == Part::Body {
                "Move video"
            } else {
                "Trim video"
            });
            shell.editor.select(id, fanimate_editor::SelectMode::Replace);
            let drag = Drag {
                part,
                video: v.clone(),
                from_x,
            };
            ui.data_mut(|d| d.insert_temp(drag_id, drag));
        }
        if r.dragged_by(egui::PointerButton::Primary)
            && let Some(at) = r.interact_pointer_pos()
            && let Some(drag) = ui.data(|d| d.get_temp::<Drag>(drag_id))
        {
            let moved = ((at.x - drag.from_x) / (2.0 * half).max(0.01)).round() as Frame;
            apply(shell, id, &drag, moved);
        }
        answers.push(r.on_hover_text(match part {
            Part::Body => "Drag to move the clip",
            _ => "Drag to trim",
        }));
    }
    answers
}

/// Where a drag of a sound began: its start frame and the pointer.
#[derive(Clone, Copy)]
struct SoundDrag {
    start: Frame,
    from_x: f32,
    /// The undo step is made on the first frame the sound actually moves.
    moved: bool,
}

/// Drag a sound layer along its row to change the frame it starts on. The
/// row has already drawn the waveform; `frames` is how long it is.
pub fn sound(
    ui: &mut egui::Ui,
    shell: &mut Shell,
    id: LayerId,
    keys: Rect,
    x_of: &impl Fn(f32) -> f32,
    frames: usize,
) {
    let Some(layer) = shell.editor.doc.find(id) else {
        return;
    };
    let LayerKind::Audio(a) = &layer.kind else {
        return;
    };
    let (start, volume) = (a.start, a.volume);
    let label = crate::theme::label_color(layer.shown_label());
    let half = (x_of(1.0) - x_of(0.0)) / 2.0;
    let bar = Rect::from_min_max(
        pos2(x_of(start as f32) - half, keys.top() + 3.0),
        pos2(
            x_of((start as f32) + frames.saturating_sub(1) as f32) + half,
            keys.bottom() - 3.0,
        ),
    );
    ui.painter_at(keys)
        .rect_stroke(bar, 3.0, Stroke::new(1.0, label), egui::StrokeKind::Inside);
    let area = bar.intersect(keys);
    if area.width() <= 0.0 || shell.editor.playing || shell.editor.is_locked(id) {
        return;
    }
    let drag_id = Id::new(("tl-sound", id));
    let r = ui.interact(area, drag_id, Sense::click_and_drag());
    if r.clicked() {
        shell.editor.select(id, fanimate_editor::SelectMode::Replace);
    }
    if r.drag_started_by(egui::PointerButton::Primary) {
        let from_x = ui
            .input(|i| i.pointer.press_origin())
            .map_or(area.center().x, |p| p.x);
        shell.editor.select(id, fanimate_editor::SelectMode::Replace);
        let drag = SoundDrag {
            start,
            from_x,
            moved: false,
        };
        ui.data_mut(|d| d.insert_temp(drag_id, drag));
    }
    if r.dragged_by(egui::PointerButton::Primary)
        && let Some(at) = r.interact_pointer_pos()
        && let Some(mut drag) = ui.data(|d| d.get_temp::<SoundDrag>(drag_id))
    {
        let by = ((at.x - drag.from_x) / (2.0 * half).max(0.01)).round() as Frame;
        let to = drag.start.saturating_add(by);
        if to != start {
            if !drag.moved {
                shell.editor.checkpoint("Move sound");
                drag.moved = true;
                ui.data_mut(|d| d.insert_temp(drag_id, drag));
            }
            shell.editor.set_audio(id, to, volume);
        }
    }
    r.on_hover_text(format!("Starts on frame {start}. Drag to move the sound"));
}

/// The clip `moved` frames from where the drag began.
fn apply(shell: &mut Shell, id: LayerId, drag: &Drag, moved: Frame) {
    let v = &drag.video;
    let fps = shell.editor.doc.fps.max(1.0);
    let seconds = moved as f32 / fps;
    let (start, trim_in, trim_out) = match drag.part {
        Part::Body => (v.start.saturating_add(moved), v.trim_in, v.trim_out),
        Part::Left => {
            // the right end stays where it is
            let trim_in = (v.trim_in + seconds).clamp(0.0, (v.trim_out - 1.0 / fps).max(0.0));
            let start = v.start + ((trim_in - v.trim_in) * fps).round() as Frame;
            (start, trim_in, v.trim_out)
        }
        Part::Right => (v.start, v.trim_in, v.trim_out + seconds),
    };
    shell.editor.set_video(id, start, trim_in, trim_out, v.volume);
}
