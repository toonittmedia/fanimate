//! Action blocks on the timeline: rows under a rig holding the actions placed
//! on it. Drag a block to move it (Alt drags a copy), drag either end to
//! repeat the action, Ctrl-drag an end to play it slower or faster,
//! double-click to open the action, right-click for the rest.

use eframe::egui::{self, CursorIcon, Id, Rect, Sense, Stroke, pos2, vec2};
use fanimate_core::blocks::{ActionBlock, MAX_LANES};
use fanimate_core::{Frame, LayerId};
use fanimate_editor::{Action, BlockDragKind};

use crate::app::Shell;
use crate::icons::{self, Icon};
use crate::menus;

const LANE_HEIGHT: f32 = 28.0;
/// Space above and below a block in its row.
const INSET: f32 = 3.0;
/// The part of each end of a block that lengthens it.
const GRIP: f32 = 8.0;
/// A block is never drawn narrower than this, so all three zones can be taken.
const MIN_WIDTH: f32 = 3.0 * GRIP;

/// Which part of a block the pointer works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Part {
    Body,
    Start,
    End,
}

/// The block rows of the rig `id`, if it has any.
pub fn rows(
    ui: &mut egui::Ui,
    shell: &mut Shell,
    id: LayerId,
    depth: usize,
    keys_clip: Rect,
    x_of: &impl Fn(f32) -> f32,
    frame_at: &impl Fn(f32) -> Frame,
) -> Option<Rect> {
    let blocks: Vec<ActionBlock> = shell.editor.action_blocks(id).to_vec();
    let lanes = blocks.iter().map(|b| b.lane.min(MAX_LANES - 1) + 1).max()?;
    let names: Vec<String> = shell
        .editor
        .rig_actions(id)
        .iter()
        .map(|a| a.name.clone())
        .collect();
    let lengths: Vec<Frame> = shell.editor.rig_actions(id).iter().map(|a| a.length).collect();
    let p = shell.palette;
    let height = f32::from(lanes) * LANE_HEIGHT;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let names_right = rect.left() + shell.ui.timeline_names_width;
    let keys = Rect::from_min_max(pos2(names_right, rect.top()), rect.max);
    let painter = ui.painter_at(rect);
    for lane in 0..lanes {
        let top = rect.top() + f32::from(lane) * LANE_HEIGHT;
        painter.text(
            pos2(
                rect.left() + 14.0 + (depth + 1) as f32 * 12.0,
                top + LANE_HEIGHT / 2.0,
            ),
            egui::Align2::LEFT_CENTER,
            format!("Actions {}", lane + 1),
            egui::FontId::proportional(12.0),
            p.text_muted,
        );
        painter.hline(
            rect.x_range(),
            top + LANE_HEIGHT - 0.5,
            Stroke::new(1.0, p.border),
        );
    }

    let clip = keys.intersect(keys_clip);
    let painter = ui.painter_at(clip);
    let selected = shell.editor.selected_block();
    for (i, block) in blocks.iter().enumerate() {
        let lane = block.lane.min(MAX_LANES - 1);
        let (fill, edge) = (
            p.block_fill[usize::from(lane % 2)],
            p.block_edge[usize::from(lane % 2)],
        );
        let top = rect.top() + f32::from(lane) * LANE_HEIGHT;
        let x0 = x_of(block.start as f32);
        let x1 = x_of(block.end() as f32).max(x0 + MIN_WIDTH);
        let body = Rect::from_min_max(pos2(x0, top + INSET), pos2(x1, top + LANE_HEIGHT - INSET));
        painter.rect(body, 5.0, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);

        // where each pass of the action begins
        let pass = lengths.get(block.action).map_or(0.0, |l| *l as f32 / block.speed);
        let passes = if pass > 0.0 {
            block.length as f32 / pass
        } else {
            1.0
        };
        if pass > 0.0 {
            let mark = Stroke::new(1.0, edge.lerp_to_gamma(p.block_text, 0.45));
            let mut at = pass;
            while at < block.length as f32 - 0.5 && x_of(block.start as f32 + at) < clip.right() {
                let x = x_of(block.start as f32 + at);
                painter.extend(egui::Shape::dashed_line(
                    &[pos2(x, body.top()), pos2(x, body.bottom())],
                    mark,
                    3.0,
                    2.0,
                ));
                at += pass;
            }
        }

        // how often it runs and how fast, at the right
        let mut note = String::new();
        if passes > 1.01 {
            note = format!("{}x", trim_number(passes));
        }
        if (block.speed - 1.0).abs() > 0.005 {
            if !note.is_empty() {
                note.push_str("  ");
            }
            note.push_str(&format!("{}% speed", (block.speed * 100.0).round()));
        }
        let mut right = body.right() - 8.0;
        let repeats = passes > 1.01;
        if !note.is_empty() {
            let galley = painter.layout_no_wrap(note, egui::FontId::proportional(11.5), p.block_text_soft);
            let icon = if repeats { 15.0 } else { 0.0 };
            let width = galley.size().x + icon;
            // only where the name keeps room beside it
            if width + 48.0 < body.width() {
                right -= width;
                if repeats {
                    let at = Rect::from_center_size(pos2(right + 6.0, body.center().y), vec2(12.0, 12.0));
                    icons::paint(&painter, at, Icon::Repeat, p.block_text_soft);
                }
                let pos = pos2(right + icon, body.center().y - galley.size().y / 2.0);
                painter.galley(pos, galley, p.block_text_soft);
                right -= 6.0;
            }
        }
        let name = names.get(block.action).cloned().unwrap_or_default();
        let left = body.left() + 9.0;
        if right - left > 12.0 {
            let mut job = egui::text::LayoutJob::simple_singleline(
                name.clone(),
                egui::FontId::proportional(12.0),
                p.block_text,
            );
            job.wrap = egui::text::TextWrapping {
                max_width: right - left,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('…'),
            };
            let galley = painter.layout_job(job);
            painter.galley(
                pos2(left, body.center().y - galley.size().y / 2.0),
                galley,
                p.block_text,
            );
        }

        let ends = [
            Rect::from_min_max(body.min, pos2(body.left() + GRIP, body.bottom())),
            Rect::from_min_max(pos2(body.right() - GRIP, body.top()), body.max),
        ];
        let mut over = false;
        for (part, area) in [(Part::Body, body), (Part::Start, ends[0]), (Part::End, ends[1])] {
            let area = area.intersect(clip);
            if area.is_negative() {
                continue;
            }
            let salt = Id::new(("action-block", id, i, part));
            let resp = ui.interact(area, salt, Sense::click_and_drag());
            over |= resp.dragged();
            if part != Part::Body && (resp.hovered() || resp.dragged()) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            work(ui, shell, &resp, part, id, i, block, frame_at);
            if part == Part::Body {
                resp.clone().on_hover_text(hint(&name, block));
            }
        }

        // the ring and the handles, last so they lie over the fill
        let picked = selected == Some((id, i));
        if picked {
            painter.rect_stroke(body, 5.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Outside);
        }
        if picked || over || ui.rect_contains_pointer(body.intersect(clip)) {
            for x in [body.left() + 2.0, body.right() - 5.0] {
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, body.top() + 3.0), vec2(3.0, body.height() - 6.0)),
                    2.0,
                    p.block_text,
                );
            }
        }
    }
    Some(rect)
}

/// What resting the pointer on a block says.
fn hint(name: &str, block: &ActionBlock) -> String {
    let mut text = format!("{name}: frames {} to {}", block.start, block.end());
    if block.ease_in > 0 || block.ease_out > 0 {
        text.push_str(&format!(
            "\nEases in over {} and out over {} frames",
            block.ease_in, block.ease_out
        ));
    }
    text
}

/// A count such as 2 or 2.5, without trailing zeros.
fn trim_number(v: f32) -> String {
    let v = (v * 10.0).round() / 10.0;
    format!("{v}")
}

/// What a press, a drag or a click on a block does.
#[allow(clippy::too_many_arguments)]
fn work(
    ui: &mut egui::Ui,
    shell: &mut Shell,
    resp: &egui::Response,
    part: Part,
    id: LayerId,
    index: usize,
    block: &ActionBlock,
    frame_at: &impl Fn(f32) -> Frame,
) {
    let press = Id::new("action-block-press");
    if resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let (alt, command) = ui.input(|i| (i.modifiers.alt, i.modifiers.command));
        let kind = match (part, command) {
            (Part::Body, _) => BlockDragKind::Move,
            (Part::End, false) => BlockDragKind::Repeat,
            (Part::End, true) => BlockDragKind::Stretch,
            (Part::Start, false) => BlockDragKind::RepeatStart,
            (Part::Start, true) => BlockDragKind::StretchStart,
        };
        if shell.editor.begin_block_drag(id, index, kind, alt) {
            let from = frame_at(origin.x);
            ui.data_mut(|d| d.insert_temp(press, from));
        }
    }
    // the dragged widget keeps reporting even when a copy became the held block
    if resp.dragged()
        && shell.editor.is_dragging_block()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let now = frame_at(pos.x);
        let from: Frame = ui.data_mut(|d| d.get_temp(press)).unwrap_or(now);
        shell.editor.drag_block(now - from);
    }
    if resp.drag_stopped() {
        shell.editor.end_block_drag();
    }
    if resp.clicked() || resp.secondary_clicked() {
        shell.editor.select_block(id, index);
    }
    if resp.double_clicked() {
        shell.pending.push(Action::EditAction(block.action));
    }
    menus::context_menu(resp, |ui| {
        menus::item(ui, shell, Action::EditAction(block.action));
        ui.menu_button("Ease In and Out", |ui| {
            for frames in [0, 4, 12] {
                menus::item_checked(
                    ui,
                    shell,
                    Action::SetBlockEase(index, frames),
                    block.ease_in == frames && block.ease_out == frames,
                );
            }
        });
        menus::item(ui, shell, Action::BakeBlock(index));
        ui.separator();
        menus::item(ui, shell, Action::DeleteBlock(index));
    });
}
