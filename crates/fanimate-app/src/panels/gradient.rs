//! The fill of the chosen shapes in the Style panel: one colour, or a
//! gradient edited on a bar of its colours.

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};
use fanimate_core::{Color, Gradient, GradientKind, GradientStop, LayerId, Shape, Vec2};

use fanimate_editor::SelectMode;

use crate::app::Shell;
use crate::icons::{self, Icon};
use crate::kit;
use crate::panels::properties::{begin_edit, from_color32, to_color32};

/// How many slices a bar of colours is drawn with.
const SLICES: usize = 48;
/// The half width of a stop's handle.
const HANDLE: f32 = 5.0;

/// The gradient's colours from left to right in `rect`, over a check pattern
/// where they can be seen through.
pub fn paint_ramp(painter: &egui::Painter, rect: Rect, g: &Gradient) {
    if g.stops.iter().any(|s| s.color.a < 0.999) {
        let side = rect.height() / 2.0;
        painter.rect_filled(rect, 0.0, Color32::from_gray(200));
        for i in 0..(rect.width() / side).ceil() as usize {
            let min = pos2(rect.left() + i as f32 * side, rect.top() + (i % 2) as f32 * side);
            let check = Rect::from_min_size(min, vec2(side, side)).intersect(rect);
            painter.rect_filled(check, 0.0, Color32::from_gray(130));
        }
    }
    // a slice starts and ends on every stop, so hard edges stay hard
    let mut at: Vec<f32> = (0..=SLICES).map(|i| i as f32 / SLICES as f32).collect();
    at.extend(g.stops.iter().map(|s| s.at.clamp(0.0, 1.0)));
    at.sort_by(f32::total_cmp);
    let mut mesh = egui::Mesh::default();
    for w in at.windows(2).filter(|w| w[1] - w[0] > 1.0e-5) {
        let nudge = (w[1] - w[0]) * 1.0e-3;
        let (a, b) = (g.color_at(w[0] + nudge), g.color_at(w[1] - nudge));
        let base = mesh.vertices.len() as u32;
        for (t, c) in [(w[0], a), (w[1], b)] {
            let x = egui::lerp(rect.x_range(), t);
            mesh.colored_vertex(pos2(x, rect.top()), to_color32(c));
            mesh.colored_vertex(pos2(x, rect.bottom()), to_color32(c));
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 2, base + 1, base + 3);
    }
    painter.add(mesh);
}

/// A swatch the size of a colour button that shows a gradient.
pub fn swatch(ui: &mut egui::Ui, g: &Gradient) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(ui.spacing().interact_size, Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Gradient fill"));
    paint_ramp(ui.painter(), rect.shrink(1.0), g);
    let edge = ui.style().interact(&r).bg_fill;
    ui.painter()
        .rect_stroke(rect, 2.0, Stroke::new(1.0, edge), StrokeKind::Inside);
    r.on_hover_text("Gradient. Click to edit it.")
}

/// Pick shape `i` of `layer` and bring its gradient into view in the Style panel.
pub fn open(ctx: &egui::Context, shell: &mut Shell, layer: LayerId, i: usize) {
    shell.editor.select_shape(layer, i, SelectMode::Replace);
    shell.ui.open_tab = Some(super::Tab::Style);
    ctx.data_mut(|d| d.insert_temp(reveal_id(), true));
}

fn reveal_id() -> egui::Id {
    egui::Id::new("reveal-gradient")
}

/// A second colour that shows up against `c`.
fn partner(c: Color) -> Color {
    let light = 0.3 * c.r + 0.6 * c.g + 0.1 * c.b;
    let to = if light > 0.4 { Color::BLACK } else { Color::WHITE };
    Color::lerp(c, to.with_alpha(c.a), 0.6)
}

/// A new gradient for `shape`, from the colour it has on `frame`.
fn starting(shape: &Shape, kind: GradientKind, frame: f32) -> Gradient {
    let first = shape.style_at(frame).fill.unwrap_or(Color::WHITE);
    let stops = vec![
        GradientStop {
            at: 0.0,
            color: first,
        },
        GradientStop {
            at: 1.0,
            color: partner(first),
        },
    ];
    shaped(kind, stops, shape)
}

/// `stops` as a gradient of `kind` that fits `shape`: down it, or out from its middle.
fn shaped(kind: GradientKind, stops: Vec<GradientStop>, shape: &Shape) -> Gradient {
    match kind {
        GradientKind::Radial => Gradient::radial(stops),
        GradientKind::Linear => {
            let mut g = Gradient::linear(Vec2::new(0.5, 0.0), Vec2::new(0.5, 1.0), stops);
            if let Some(b) = shape.path.tight_box() {
                g.set_angle(std::f32::consts::FRAC_PI_2, b);
            }
            g
        }
    }
}

/// The Fill part of the panel for the shapes of `layer` numbered `targets`.
/// The first one is shown, and a change goes to all of them.
pub fn show(ui: &mut egui::Ui, shell: &mut Shell, layer: LayerId, shapes: &[Shape], targets: &[usize]) {
    let Some(shape) = targets.first().and_then(|i| shapes.get(*i)) else {
        return;
    };
    let p = shell.palette;
    let title = match targets.len() {
        1 => format!("Fill of {}", shape.name),
        n => format!("Fill of {n} shapes"),
    };
    let r = ui.add(egui::Label::new(RichText::new(title).strong().color(p.text)).truncate());
    if ui.data_mut(|d| d.remove_temp::<bool>(reveal_id())).is_some() {
        r.scroll_to_me(Some(egui::Align::TOP));
    }
    ui.add_space(2.0);

    let now = shape.gradient().cloned();
    let kind = now.as_ref().map(|g| g.kind);
    ui.horizontal(|ui| {
        for (choice, label) in [
            (None, "Solid"),
            (Some(GradientKind::Linear), "Linear"),
            (Some(GradientKind::Radial), "Radial"),
        ] {
            if ui.selectable_label(kind == choice, label).clicked() && kind != choice {
                shell.editor.checkpoint("Change fill");
                let frame = shell.editor.frame;
                for &i in targets {
                    let Some(s) = shapes.get(i) else { continue };
                    let made = choice.map(|k| match s.gradient() {
                        Some(g) => shaped(k, g.stops.clone(), s),
                        None => starting(s, k, frame),
                    });
                    shell.editor.set_gradient(layer, i, made);
                }
            }
        }
    });
    let Some(mut g) = now else { return };
    let outline = shape.path.tight_box();

    // what is chosen on the bar, kept while the same shape is shown
    let id = egui::Id::new(("gradient-stop", layer, targets[0]));
    let mut chosen = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
    chosen = chosen.min(g.stops.len() - 1);
    // (the change to write, the drag it belongs to when it is one)
    let mut live: Option<egui::Response> = None;
    let mut done: Option<&'static str> = None;

    let dragged = bar(ui, &p, &mut g, &mut chosen);
    match dragged {
        BarEdit::None => {}
        BarEdit::Moved(r) => live = Some(r),
        BarEdit::Added => done = Some("Add gradient colour"),
    }

    kit::prop_row_full(ui, "Colour", |ui| {
        let stop = &mut g.stops[chosen];
        let mut c = to_color32(stop.color);
        let r = crate::colour_pick::colour_button(ui, &mut c);
        if r.changed() {
            stop.color = from_color32(c);
            live = Some(r);
        }
        let (lo, hi) = room(&g.stops, chosen);
        let mut at = g.stops[chosen].at * 100.0;
        let drag = egui::DragValue::new(&mut at)
            .range(lo * 100.0..=hi * 100.0)
            .clamp_existing_to_range(false)
            .max_decimals(0)
            .suffix("%");
        let r = kit::number_sized(ui, 52.0, drag).on_hover_text("Where this colour is on the bar");
        if r.changed() {
            g.stops[chosen].at = (at / 100.0).clamp(lo, hi);
            live = Some(r);
        }
        let can = g.stops.len() > 2;
        let r = ui
            .add_enabled_ui(can, |ui| icons::button(ui, Icon::Delete, 22.0, false, !can))
            .inner
            .on_hover_text("Remove this colour")
            .on_disabled_hover_text("A gradient needs two colours");
        if r.clicked() && can {
            g.stops.remove(chosen);
            chosen = chosen.saturating_sub(1);
            done = Some("Remove gradient colour");
        }
    });
    if let (GradientKind::Linear, Some(b)) = (g.kind, outline) {
        kit::prop_row_full(ui, "Angle", |ui| {
            let mut degrees = g.angle(b).to_degrees();
            let drag = egui::DragValue::new(&mut degrees)
                .speed(1.0)
                .max_decimals(0)
                .suffix("°");
            let r = kit::number_sized(ui, 52.0, drag).on_hover_text("0 runs left to right, 90 top to bottom");
            if r.changed() {
                g.set_angle(degrees.to_radians(), b);
                live = Some(r);
            }
        });
    }
    if ui.button("Reverse").on_hover_text("Swap the ends").clicked() {
        g.stops.reverse();
        g.stops.iter_mut().for_each(|s| s.at = 1.0 - s.at);
        chosen = g.stops.len() - 1 - chosen;
        done = Some("Reverse gradient");
    }
    ui.data_mut(|d| d.insert_temp(id, chosen));

    if let Some(r) = &live {
        begin_edit(shell, r, "Change gradient");
    } else if let Some(label) = done {
        shell.editor.checkpoint(label);
    } else {
        return;
    }
    g.settle();
    for &i in targets {
        shell.editor.set_gradient(layer, i, Some(g.clone()));
    }
}

/// How far stop `i` can go without passing its neighbours.
fn room(stops: &[GradientStop], i: usize) -> (f32, f32) {
    (
        i.checked_sub(1).map_or(0.0, |k| stops[k].at),
        stops.get(i + 1).map_or(1.0, |s| s.at),
    )
}

enum BarEdit {
    None,
    /// A stop is being dragged.
    Moved(egui::Response),
    Added,
}

/// The bar of colours with a handle under it for each stop. Drag one to move
/// it, click the bar to add one.
fn bar(ui: &mut egui::Ui, p: &crate::theme::Palette, g: &mut Gradient, chosen: &mut usize) -> BarEdit {
    let width = ui.available_width().min(320.0);
    let (rect, r) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click_and_drag());
    let track = Rect::from_min_max(
        rect.min + vec2(HANDLE + 1.0, 2.0),
        pos2(rect.right() - HANDLE - 1.0, rect.top() + 20.0),
    );
    let x_of = |at: f32| egui::lerp(track.x_range(), at);
    let at_of = |x: f32| ((x - track.left()) / track.width()).clamp(0.0, 1.0);
    // the nearest handle, preferring the chosen one where several share a place
    let grabbed = |stops: &[GradientStop], chosen: usize, pos: Pos2| {
        (0..stops.len())
            .map(|i| ((x_of(stops[i].at) - pos.x).abs(), i))
            .filter(|(d, _)| *d <= HANDLE + 2.0)
            .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1 != chosen).cmp(&(b.1 != chosen))))
            .map(|(_, i)| i)
    };
    let mut edit = BarEdit::None;
    let drag_id = r.id.with("stop");
    if r.drag_started()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
    {
        let hit = grabbed(&g.stops, *chosen, pos);
        ui.data_mut(|d| d.insert_temp(drag_id, hit));
        *chosen = hit.unwrap_or(*chosen);
    }
    if r.dragged()
        && let Some(pos) = r.interact_pointer_pos()
        && let Some(i) = ui.data(|d| d.get_temp::<Option<usize>>(drag_id)).flatten()
        && i < g.stops.len()
    {
        let (lo, hi) = room(&g.stops, i);
        let at = at_of(pos.x).clamp(lo, hi);
        if at != g.stops[i].at {
            g.stops[i].at = at;
            edit = BarEdit::Moved(r.clone());
        }
    }
    if r.clicked()
        && let Some(pos) = r.interact_pointer_pos()
    {
        if let Some(i) = grabbed(&g.stops, *chosen, pos) {
            *chosen = i;
        } else if g.stops.len() < fanimate_core::gradient::MAX_STOPS {
            let at = at_of(pos.x);
            let next = g.stops.partition_point(|s| s.at <= at);
            let color = g.color_at(at);
            g.stops.insert(next, GradientStop { at, color });
            *chosen = next;
            edit = BarEdit::Added;
        }
    }
    let painter = ui.painter();
    paint_ramp(painter, track, g);
    painter.rect_stroke(track, 2.0, Stroke::new(1.0, p.border), StrokeKind::Outside);
    // the chosen one last, so it is on top
    let order = (0..g.stops.len()).filter(|i| i != chosen).chain([*chosen]);
    for i in order {
        let s = g.stops[i];
        let x = x_of(s.at);
        let edge = if i == *chosen { p.accent } else { p.text_muted };
        let body = Rect::from_min_max(
            pos2(x - HANDLE, track.bottom() + 3.0),
            pos2(x + HANDLE, rect.bottom()),
        );
        painter.line_segment(
            [pos2(x, track.bottom() - 4.0), pos2(x, body.top())],
            Stroke::new(1.5, edge),
        );
        painter.rect(
            body,
            2.0,
            to_color32(s.color.with_alpha(1.0)),
            Stroke::new(if i == *chosen { 2.0 } else { 1.0 }, edge),
            StrokeKind::Inside,
        );
    }
    r.on_hover_text("Drag a colour to move it. Click the bar to add one.");
    edit
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanimate_core::{Path, Style};

    #[test]
    fn a_new_gradient_starts_from_the_shapes_colour_and_keeps_its_stops_when_the_kind_changes() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let shape = Shape::new(
            "s",
            Path::rect(Vec2::ZERO, Vec2::new(200.0, 50.0), 0.0),
            Style::fill(red),
        );
        let g = starting(&shape, GradientKind::Linear, 1.0);
        assert_eq!(g.stops[0].color, red);
        assert_ne!(g.stops[1].color, red);
        let down = g.angle(shape.path.tight_box().unwrap()).to_degrees();
        assert!((down - 90.0).abs() < 1e-3, "{down}");
        let round = shaped(GradientKind::Radial, g.stops.clone(), &shape);
        assert_eq!((round.kind, &round.stops), (GradientKind::Radial, &g.stops));
        // black and white both get a partner that shows
        for c in [Color::BLACK, Color::WHITE] {
            assert!((partner(c).r - c.r).abs() > 0.5);
        }
    }

    #[test]
    fn a_stop_stays_between_its_neighbours() {
        let stops: Vec<GradientStop> = [0.0, 0.3, 1.0]
            .map(|at| GradientStop {
                at,
                color: Color::BLACK,
            })
            .to_vec();
        assert_eq!(room(&stops, 0), (0.0, 0.3));
        assert_eq!(room(&stops, 1), (0.0, 1.0));
        assert_eq!(room(&stops, 2), (0.3, 1.0));
    }
}
