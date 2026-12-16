//! The colour pipette: every colour swatch can copy a colour from the canvas.
//!
//! A swatch opens egui's colour picker, which has no eyedropper of its own, so
//! `colour_button` wraps it and adds a "Pick from the canvas" button at the top
//! of the popup. Pressing it closes the popup and arms the pipette: the canvas
//! then ignores its tools, shows a crosshair and a small swatch with the colour
//! under the pointer, and the next click reads that pixel of the picture on
//! screen (images, blends and masks included) and hands it back to the swatch
//! that asked. Esc, or a press anywhere else, gives the pipette up.
//!
//! The swatches live in many panels that have no `Shell` in reach, so the state
//! is kept in the egui context, keyed by the swatch's widget id.

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2,
};
use egui::color_picker::{Alpha, color_picker_color32, show_color_at};
use fanimate_editor::Tool;

use crate::app::Shell;
use crate::icons::{self, Icon};

/// How many UI passes a pick may go unclaimed, or the canvas unseen, before the
/// pipette gives up. A hidden canvas tab must not leave the shortcuts switched off.
const STALE_PASSES: u64 = 3;

/// The swatch that asked for a colour, and the last pass the canvas saw it armed.
#[derive(Clone, Copy)]
struct Armed {
    button: Id,
    seen: u64,
}

/// A colour read from the canvas, waiting for its swatch to take it.
#[derive(Clone, Copy)]
struct Picked {
    button: Id,
    colour: Color32,
    pass: u64,
}

fn armed_key() -> Id {
    Id::new("fanimate-colour-pipette-armed")
}

fn picked_key() -> Id {
    Id::new("fanimate-colour-pipette-picked")
}

/// The swatch the pipette is armed for, if it still is.
fn armed(ctx: &egui::Context) -> Option<Armed> {
    let a = ctx.data(|d| d.get_temp::<Armed>(armed_key()))?;
    if ctx.cumulative_pass_nr() > a.seen + STALE_PASSES {
        cancel(ctx);
        return None;
    }
    Some(a)
}

/// Whether a swatch is waiting for a colour from the canvas.
pub fn is_armed(ctx: &egui::Context) -> bool {
    armed(ctx).is_some()
}

fn arm(ctx: &egui::Context, button: Id) {
    let seen = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(armed_key(), Armed { button, seen }));
    ctx.request_repaint();
}

/// Give the pipette up.
pub fn cancel(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Armed>(armed_key()));
}

/// The canvas calls this every frame while armed.
fn keep_alive(ctx: &egui::Context) {
    if let Some(a) = ctx.data(|d| d.get_temp::<Armed>(armed_key())) {
        let seen = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(armed_key(), Armed { seen, ..a }));
    }
}

/// Hand `colour` to the swatch that asked, and disarm.
fn deliver(ctx: &egui::Context, colour: Color32) {
    if let Some(a) = armed(ctx) {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| {
            d.insert_temp(
                picked_key(),
                Picked {
                    button: a.button,
                    colour,
                    pass,
                },
            );
        });
    }
    cancel(ctx);
    ctx.request_repaint();
}

/// The colour waiting for swatch `button`, if any (taken: it is given once).
fn take_pick(ctx: &egui::Context, button: Id) -> Option<Color32> {
    let p = ctx.data(|d| d.get_temp::<Picked>(picked_key()))?;
    if p.button == button {
        ctx.data_mut(|d| d.remove::<Picked>(picked_key()));
        return Some(p.colour);
    }
    // the swatch it was for is gone (its panel closed): do not keep it for ever
    if ctx.cumulative_pass_nr() > p.pass + STALE_PASSES {
        ctx.data_mut(|d| d.remove::<Picked>(picked_key()));
    }
    None
}

/// A picked colour keeps the swatch's own transparency; a swatch with none (an
/// empty fill is drawn clear) gets a solid colour so the pick shows.
fn keeping_alpha(picked: Color32, current: Color32) -> Color32 {
    let [r, g, b, _] = picked.to_srgba_unmultiplied();
    let a = match current.a() {
        0 => 255,
        a => a,
    };
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// A colour swatch that opens the colour picker, with a pipette button in it.
/// Drop-in for `Ui::color_edit_button_srgba`: `changed()` is true while the
/// colour is edited or when one is picked from the canvas.
///
/// Blending is normal only: egui's "Additive" option stores a colour with no
/// alpha, which Fanimate would draw as invisible.
pub fn colour_button(ui: &mut Ui, colour: &mut Color32) -> Response {
    let ctx = ui.ctx().clone();
    let popup_id = ui.auto_id_with("popup");
    let open = egui::Popup::is_id_open(&ctx, popup_id);
    let size = ui.spacing().interact_size;
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::new(egui::WidgetType::ColorButton));

    if let Some(picked) = take_pick(&ctx, response.id) {
        *colour = keeping_alpha(picked, *colour);
        response.mark_changed();
    }

    if ui.is_rect_visible(rect) {
        let waiting = armed(&ctx).is_some_and(|a| a.button == response.id);
        let visuals = if open {
            &ui.visuals().widgets.open
        } else {
            ui.style().interact(&response)
        };
        let rect = rect.expand(visuals.expansion);
        show_color_at(ui.painter(), *colour, rect.shrink(1.0));
        let stroke = if waiting {
            ui.visuals().selection.stroke
        } else {
            Stroke::new(1.0, visuals.bg_fill)
        };
        ui.painter()
            .rect_stroke(rect, visuals.corner_radius.at_most(2), stroke, StrokeKind::Inside);
    }

    egui::Popup::menu(&response)
        .id(popup_id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.spacing_mut().slider_width = 275.0;
            if pipette_button(ui).clicked() {
                arm(&ctx, response.id);
                egui::Popup::close_id(&ctx, popup_id);
            }
            ui.add_space(2.0);
            if color_picker_color32(ui, colour, Alpha::OnlyBlend) {
                response.mark_changed();
            }
        });
    response
}

fn pipette_button(ui: &mut Ui) -> Response {
    let icon = icons::image(
        ui.ctx(),
        Icon::Tool(Tool::Eyedropper),
        16.0,
        ui.visuals().text_color(),
    );
    ui.add(egui::Button::image_and_text(icon, "Pick from the canvas"))
        .on_hover_text(
            "Click anywhere on the canvas to copy the colour you see there. Works on pictures too.",
        )
}

/// The colour on screen at `pos` (a point in the canvas panel's `rect`), read
/// from the picture the canvas last drew.
pub fn sample(shell: &Shell, rect: Rect, ppp: f32, pos: Pos2) -> Option<Color32> {
    let (canvas, rs) = (shell.canvas.as_ref()?, shell.render_state.as_ref()?);
    let (x, y) = ((pos.x - rect.min.x) * ppp, (pos.y - rect.min.y) * ppp);
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let [r, g, b, a] = canvas.pixel(rs, x as u32, y as u32)?;
    Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

/// The canvas's part while the pipette is armed: it keeps the pipette alive,
/// reads the click, and handles Esc and a press elsewhere. `rect` is the
/// canvas picture, `response` the whole canvas panel.
pub fn interact(ctx: &egui::Context, response: &Response, shell: &mut Shell, rect: Rect) {
    keep_alive(ctx);
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let pressed_elsewhere = ctx.input(|i| i.pointer.primary_pressed()) && !response.hovered();
    if escape || pressed_elsewhere {
        cancel(ctx);
        return;
    }
    let ppp = ctx.pixels_per_point();
    if response.clicked_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        match sample(shell, rect, ppp, pos) {
            Some(c) => deliver(ctx, c),
            None => {
                cancel(ctx);
                shell.editor.set_status(
                    fanimate_editor::StatusKind::Info,
                    "Could not read the colour there. Try again.",
                );
            }
        }
    }
}

/// Keep the colour under the pointer up to date for the loupe. It reads one
/// pixel back from the GPU, so it only does so when the pointer has moved.
pub fn track(shell: &mut Shell, rect: Rect, ppp: f32, hover: Option<Pos2>) {
    match hover {
        None => shell.ui.pick_probe = None,
        Some(p) => {
            if shell.ui.pick_probe.is_none_or(|(at, _)| at != p) {
                shell.ui.pick_probe = sample(shell, rect, ppp, p).map(|c| (p, c));
            }
        }
    }
}

/// While the pipette is armed or the Eyedropper tool is in use: a swatch with
/// the colour under the pointer and its hex code, and, when armed, what to do.
pub fn overlay(ui: &Ui, shell: &Shell, rect: Rect) {
    let waiting = is_armed(ui.ctx());
    if !waiting && shell.editor.tool != Tool::Eyedropper {
        return;
    }
    let p = shell.palette;
    let painter = ui.painter_at(rect);
    if waiting {
        painter.text(
            rect.left_top() + vec2(12.0, 10.0),
            Align2::LEFT_TOP,
            "Click the canvas to pick a colour. Esc cancels.",
            FontId::proportional(12.0),
            p.text,
        );
    }
    let Some((at, colour)) = shell.ui.pick_probe else {
        return;
    };
    let hex = fanimate_core::Color::rgb(
        f32::from(colour.r()) / 255.0,
        f32::from(colour.g()) / 255.0,
        f32::from(colour.b()) / 255.0,
    )
    .to_hex();
    let galley = painter.layout_no_wrap(hex, FontId::monospace(12.0), p.text);
    let (swatch, pad) = (24.0, 4.0);
    let size = vec2(swatch + pad + galley.size().x + 2.0 * pad, swatch + 2.0 * pad);
    // below and right of the pointer, flipped when that would leave the canvas
    let mut min = at + vec2(18.0, 18.0);
    if min.x + size.x > rect.max.x {
        min.x = at.x - 18.0 - size.x;
    }
    if min.y + size.y > rect.max.y {
        min.y = at.y - 18.0 - size.y;
    }
    let card = Rect::from_min_size(min, size);
    painter.rect_filled(card, 4.0, p.panel);
    painter.rect_stroke(card, 4.0, Stroke::new(1.0, p.text_muted), StrokeKind::Inside);
    let chip = Rect::from_min_size(card.min + vec2(pad, pad), vec2(swatch, swatch));
    painter.rect_filled(chip, 2.0, colour);
    painter.rect_stroke(chip, 2.0, Stroke::new(1.0, p.text_muted), StrokeKind::Outside);
    painter.galley(
        egui::pos2(chip.max.x + pad, card.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_keeps_the_swatchs_transparency_and_fills_an_empty_one() {
        let seen = Color32::from_rgb(10, 20, 30);
        let half = Color32::from_rgba_unmultiplied(1, 2, 3, 100);
        // egui keeps colours premultiplied, so a see-through one may be a unit off
        let kept = keeping_alpha(seen, half).to_srgba_unmultiplied();
        assert_eq!(kept[3], 100);
        for (got, want) in kept[..3].iter().zip([10u8, 20, 30]) {
            assert!(got.abs_diff(want) <= 1, "{kept:?}");
        }
        assert_eq!(
            keeping_alpha(seen, Color32::TRANSPARENT).to_srgba_unmultiplied(),
            [10, 20, 30, 255]
        );
    }

    #[test]
    fn a_pick_goes_once_to_the_swatch_that_asked() {
        let ctx = egui::Context::default();
        let (asked, other) = (Id::new("asked"), Id::new("other"));
        arm(&ctx, asked);
        assert!(is_armed(&ctx));
        deliver(&ctx, Color32::RED);
        assert!(!is_armed(&ctx), "a pick disarms the pipette");
        assert_eq!(take_pick(&ctx, other), None);
        assert_eq!(take_pick(&ctx, asked), Some(Color32::RED));
        assert_eq!(take_pick(&ctx, asked), None, "it is given once");
    }

    #[test]
    fn delivering_with_nothing_armed_does_nothing() {
        let ctx = egui::Context::default();
        deliver(&ctx, Color32::RED);
        assert_eq!(take_pick(&ctx, Id::new("any")), None);
    }

    #[test]
    fn cancel_disarms() {
        let ctx = egui::Context::default();
        arm(&ctx, Id::new("b"));
        cancel(&ctx);
        assert!(!is_armed(&ctx));
    }

    #[test]
    fn an_armed_pipette_whose_canvas_is_never_seen_gives_up() {
        let ctx = egui::Context::default();
        arm(&ctx, Id::new("b"));
        for _ in 0..=STALE_PASSES + 1 {
            let mut run = ctx.run_ui(Default::default(), |_| {});
            // no renderer to upload the font atlas to
            run.textures_delta.clear();
        }
        assert!(!is_armed(&ctx));
    }
}
