//! The Properties panel: layer or project settings, edited in place.
//!
//! Moho edits these in modal dialogs (Layer Settings, Project Settings)
//! that block the canvas. Here they live in a docked panel and update the
//! canvas live. Animated values follow the auto-key rule: if a channel is
//! animated, editing it sets a keyframe on the current frame.

use eframe::egui::{self, RichText};
use fanimate_core::{ChannelId, Color, LayerKind};
use fanimate_editor::Action;

use crate::app::Shell;
use crate::kit::{NUMBER_WIDTH, number, number_sized, prop_row, prop_row_full};

/// A frame number box: six digits at most, so it can be narrower than other numbers.
const FRAME_BOX_WIDTH: f32 = 52.0;
use crate::menus;

/// Call before applying a change from `r`: one undo step per drag or edit.
pub fn begin_edit(shell: &mut Shell, r: &egui::Response, label: &'static str) {
    if shell.ui.active_edit != Some(r.id) {
        shell.editor.checkpoint(label);
        shell.ui.active_edit = Some(r.id);
    }
}

/// Forget the active edit once its widget is no longer dragged or focused.
pub fn end_edits(ui: &egui::Ui, shell: &mut Shell) {
    if let Some(id) = shell.ui.active_edit
        && !ui.ctx().is_being_dragged(id)
        && !ui.ctx().memory(|m| m.has_focus(id))
    {
        shell.ui.active_edit = None;
    }
}

pub fn to_color32(c: Color) -> egui::Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(q(c.r), q(c.g), q(c.b), q(c.a))
}

pub fn from_color32(c: egui::Color32) -> Color {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Color::rgba(
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    )
}

pub fn show(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.add_space(4.0);
    match shell.editor.primary() {
        Some(id) if shell.editor.doc.find(id).is_some() => layer(ui, shell, id),
        _ => project(ui, shell),
    }
    end_edits(ui, shell);
}

/// The keyframe diamond beside a value, as a button (drawn, not a font
/// glyph). Filled, in the colour of how the key moves on, when the property
/// has a key on this frame (click removes it); outlined when it is animated
/// but has none here (click adds one, holding the value); faint when it has
/// no keys at all (click starts animating it). Right-click for the menu.
fn key_button_at(ui: &mut egui::Ui, shell: &mut Shell, cell: egui::Rect, ch: ChannelId) {
    let frame = shell.editor.current_frame();
    let (animated, key_here) = match shell.editor.channel_keys_here(ch) {
        Some(keys) => {
            let mut frames = Vec::new();
            keys.frames_into(&mut frames);
            (!frames.is_empty(), keys.interp_at(frame))
        }
        None => (false, None),
    };
    let p = shell.palette;
    // the cell is the right-hand end of the row; the button is its middle
    let rect = egui::Rect::from_center_size(cell.center(), egui::vec2(18.0, 18.0));
    let r = ui.interact(rect, ui.id().with(("key-button", ch)), egui::Sense::click());
    let (c, d) = (rect.center(), 5.0);
    let diamond = vec![
        c + egui::vec2(0.0, -d),
        c + egui::vec2(d, 0.0),
        c + egui::vec2(0.0, d),
        c + egui::vec2(-d, 0.0),
    ];
    let (fill, stroke) = match key_here {
        Some(interp) => (p.key_color(Some(interp)), egui::Stroke::new(1.0, p.bg)),
        None if animated => (egui::Color32::TRANSPARENT, egui::Stroke::new(1.5, p.keyframe)),
        None => (
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(
                1.0,
                if r.hovered() {
                    p.text
                } else {
                    p.text_muted.gamma_multiply(0.6)
                },
            ),
        ),
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(diamond, fill, stroke));
    let tip = match (key_here, animated) {
        (Some(_), _) => format!("Keyframe on frame {frame}. Click to remove it. Right-click for more."),
        (None, true) => format!("Add a keyframe on frame {frame}, holding this value."),
        (None, false) => format!("Start animating this value: add a keyframe on frame {frame}."),
    };
    let r = r.on_hover_text(tip);
    if r.clicked() {
        shell.pending.push(if key_here.is_some() {
            Action::DeleteChannelKey(ch)
        } else {
            Action::AddChannelKey(ch)
        });
    }
    menus::context_menu(&r, |ui| {
        menus::item(ui, shell, Action::AddChannelKey(ch));
        menus::item(ui, shell, Action::DeleteChannelKey(ch));
        ui.separator();
        for interp in fanimate_core::Interpolation::ALL {
            menus::item(ui, shell, Action::SetChannelInterpolation(ch, interp));
        }
    });
}

/// A line of prose whose numbers (the parts marked `true`) are in the
/// monospace font, so frame numbers look the same in every panel.
fn frame_text(parts: &[(String, bool)], size: f32, color: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (text, mono) in parts {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: if *mono {
                    crate::theme::mono(size)
                } else {
                    egui::FontId::proportional(size)
                },
                color,
                ..Default::default()
            },
        );
    }
    job
}

pub fn heading(ui: &mut egui::Ui, shell: &Shell, text: &str) {
    ui.label(RichText::new(text).strong().color(shell.palette.text));
    ui.add_space(2.0);
}

fn layer(ui: &mut egui::Ui, shell: &mut Shell, id: fanimate_core::LayerId) {
    let Some(l) = shell.editor.doc.find(id) else {
        return;
    };
    let kind = match l.kind {
        LayerKind::Vector { .. } => "Vector layer",
        LayerKind::Group { .. } => "Group",
        LayerKind::Bone { .. } => "Bone layer",
        LayerKind::Image(_) => "Image layer",
        LayerKind::Frames { .. } => "Frame-by-frame layer",
        LayerKind::Switch { .. } => "Switch layer",
        LayerKind::Audio(_) => "Audio layer",
        LayerKind::Text(_) => "Text layer",
        LayerKind::Video(_) => "Video layer",
    };
    let mut name = l.name.clone();
    let mut visible = l.visible;
    let l_no_render = l.no_render;
    // sound has no picture to place or fade
    let drawn = !matches!(l.kind, LayerKind::Audio(_));
    // footage is not artwork: it has no outlines to offset or clean up
    let footage = matches!(l.kind, LayerKind::Video(_));
    let muted = shell.palette.text_muted;

    heading(ui, shell, kind);
    prop_row_full(ui, "Name", |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
        if r.lost_focus() {
            shell.editor.rename(id, &name);
        }
    });
    prop_row_full(ui, if drawn { "Visible" } else { "Audible" }, |ui| {
        if ui.checkbox(&mut visible, "").changed() {
            shell.editor.set_visible(id, visible);
        }
    });
    let mut renders = !l_no_render;
    prop_row_full(ui, "In renders", |ui| {
        if ui
            .checkbox(&mut renders, "")
            .on_hover_text("Untick for a reference: shown here, left out of exports")
            .changed()
        {
            shell.editor.set_render(id, renders);
        }
    });
    let transform = if drawn {
        shell.editor.layer_transform(id)
    } else {
        None
    };
    if let Some(mut t) = transform {
        let mut opacity = shell.editor.layer_opacity(id).unwrap_or(1.0) * 100.0;
        // working out where the pivot is draws the layer; not while playing
        let shown_pivot = if shell.editor.playing {
            None
        } else {
            shell.editor.layer_pivot(id)
        };

        let cell = prop_row(ui, "Opacity", |ui| {
            // the number box keeps one width, so the slider does not change length with the value
            ui.spacing_mut().interact_size.x = NUMBER_WIDTH;
            ui.style_mut().override_font_id = Some(crate::theme::mono(12.5));
            let r = ui.add(
                crate::kit::value_slider(&mut opacity, 0.0..=100.0)
                    .suffix("%")
                    .fixed_decimals(1),
            );
            if r.changed() {
                begin_edit(shell, &r, "Change opacity");
                shell.editor.set_layer_opacity(id, opacity / 100.0);
            }
        });
        key_button_at(ui, shell, cell, ChannelId::Opacity);

        let mut changed = None;
        let cell = prop_row(ui, "Position", |ui| {
            for v in [&mut t.position.x, &mut t.position.y] {
                let r = number(ui, egui::DragValue::new(v).speed(1.0).max_decimals(2));
                if r.changed() {
                    changed = Some(r);
                }
            }
        });
        key_button_at(ui, shell, cell, ChannelId::Position);

        let mut deg = t.rotation.to_degrees();
        let cell = prop_row(ui, "Rotation", |ui| {
            let r = number(
                ui,
                egui::DragValue::new(&mut deg)
                    .speed(0.5)
                    .suffix("°")
                    .max_decimals(1),
            );
            if r.changed() {
                t.rotation = deg.to_radians();
                changed = Some(r);
            }
        });
        key_button_at(ui, shell, cell, ChannelId::Rotation);

        let mut pct = t.scale * 100.0;
        let cell = prop_row(ui, "Scale", |ui| {
            for v in [&mut pct.x, &mut pct.y] {
                let r = number(ui, egui::DragValue::new(v).speed(0.5).suffix("%").max_decimals(1));
                if r.changed() {
                    changed = Some(r);
                }
            }
        });
        t.scale = pct / 100.0;
        key_button_at(ui, shell, cell, ChannelId::Scale);

        if let Some(r) = changed {
            begin_edit(shell, &r, "Transform layer");
            shell.editor.set_layer_transform(id, t);
        }

        // the centre of rotation and scale: one of nine anchors of the
        // layer's box, or any point, by number
        let mut pivot_edit = None;
        let cell = prop_row(ui, "Pivot", |ui| {
            if let Some((fx, fy)) = pivot_grid(ui, shell) {
                shell.editor.move_pivot_to_anchor(fx, fy);
            }
            ui.vertical(|ui| {
                let shown = shown_pivot.unwrap_or(t.pivot);
                let (mut x, mut y) = (shown.x, shown.y);
                let mut edited = None;
                for v in [&mut x, &mut y] {
                    let r = number(ui, egui::DragValue::new(v).speed(1.0).max_decimals(1));
                    if r.changed() {
                        edited = Some(r);
                    }
                }
                if let Some(r) = edited {
                    pivot_edit = Some((r, fanimate_core::Vec2::new(x, y)));
                }
            });
        });
        // click where the pivot should go, on the canvas (in the row's right-hand cell,
        // where the other rows have their keyframe diamond)
        let pick = ui
            .scope_builder(egui::UiBuilder::new().max_rect(cell), |ui| {
                crate::icons::button(
                    ui,
                    crate::icons::Icon::Pivot,
                    24.0,
                    shell.editor.pivot_pick,
                    false,
                )
            })
            .inner
            .on_hover_text("Set pivot by clicking on the canvas");
        if pick.clicked() {
            shell.pending.push(Action::PickPivot);
        }
        if let Some((r, p)) = pivot_edit {
            begin_edit(shell, &r, "Move pivot");
            shell
                .editor
                .set_layer_pivot(id, fanimate_core::Vec2::new(p.x, p.y));
        }
    }
    // a clip's start and trim are what one comes here for, so they go first
    super::video_props::show(ui, shell, id);
    if drawn {
        compositing(ui, shell, id);
    }
    rectangle(ui, shell);
    stroke_exposure(ui, shell);
    if drawn && !footage {
        outline_tools(ui, shell);
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if !drawn {
            return;
        }
        ui.spacing_mut().item_spacing.x = 4.0;
        let frame = shell.editor.current_frame();
        let rest = fanimate_core::REST_FRAME;
        // frame numbers are in the monospace font, here as everywhere
        let parts: Vec<(String, bool)> = if frame <= rest {
            vec![
                ("Frame ".into(), false),
                (rest.to_string(), true),
                (
                    " is the rest pose, for drawing and setting up: edits here change the layer \
                     itself. Click a diamond to key a value."
                        .into(),
                    false,
                ),
            ]
        } else {
            vec![
                ("Edits on frame ".into(), false),
                (frame.to_string(), true),
                (" are animation: they make keyframes, and frame ".into(), false),
                (rest.to_string(), true),
                (
                    " keeps what it had. Click a diamond to key a value without changing it.".into(),
                    false,
                ),
            ]
        };
        ui.label(frame_text(&parts, 11.0, muted));
    });
    if let Some(l) = shell.editor.doc.find(id)
        && let LayerKind::Frames { cels } = &l.kind
    {
        let count = cels.len();
        ui.add_space(8.0);
        heading(ui, shell, "Drawings");
        ui.label(RichText::new(format!("{count} drawing{}", if count == 1 { "" } else { "s" })).color(muted));
        part_picker(ui, shell);
    }
    if let Some(l) = shell.editor.doc.find(id)
        && let LayerKind::Image(img) = &l.kind
    {
        ui.add_space(8.0);
        heading(ui, shell, "Picture");
        let bound = if img.valid_skin().is_some() {
            format!(
                "Bends with the bones on a {}x{} mesh",
                img.cells()[0],
                img.cells()[1]
            )
        } else if img.bone.is_some() {
            "Follows one bone".to_owned()
        } else {
            "Not bound to bones".to_owned()
        };
        ui.label(format!("{:.0} x {:.0} px", img.width, img.height));
        ui.label(RichText::new(bound).color(muted));
        if !shell.editor.doc.media.contains_key(&img.media) {
            ui.label(RichText::new("The picture file is missing.").color(shell.palette.error));
        }
    }
    if let Some(l) = shell.editor.doc.find(id)
        && let LayerKind::Switch { children, switch } = &l.kind
    {
        let names: Vec<String> = children.iter().rev().map(|c| c.name.clone()).collect();
        let count = children.len();
        let shown =
            fanimate_core::scene::switch_choice(children, switch, shell.editor.current_frame() as f32)
                .map(|i| count - 1 - i);
        ui.add_space(8.0);
        heading(ui, shell, "Switch");
        if names.is_empty() {
            ui.label(RichText::new("Put one layer inside for each drawing to switch between.").color(muted));
        }
        // top of stack first, as in the Layers panel
        for (row, n) in names.iter().enumerate() {
            if ui
                .selectable_label(shown == Some(row), n)
                .on_hover_text("Show this layer from the current frame on")
                .clicked()
            {
                shell.pending.push(Action::SetSwitch(count - 1 - row));
            }
        }
        ui.add_space(4.0);
        if ui
            .button(Action::LipSync.label())
            .on_hover_text(
                "Keys this layer from a dialogue sound: name its layers A to H and X, \
                 or MBP, etc, E, AI, O, U, FV, L and rest",
            )
            .clicked()
        {
            shell.pending.push(Action::LipSync);
        }
        if shell.lipsync.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Listening to the sound…").color(muted));
            });
        }
    }
    if let Some(l) = shell.editor.doc.find(id)
        && let LayerKind::Audio(a) = &l.kind
    {
        let (mut start, mut volume) = (a.start, a.volume * 100.0);
        let info = shell
            .editor
            .doc
            .media
            .get(&a.media)
            .map(|f| fanimate_editor::sound_info(&f.bytes));
        ui.add_space(8.0);
        heading(ui, shell, "Sound");
        let mut changed = None;
        prop_row_full(ui, "Start frame", |ui| {
            let r = number_sized(ui, FRAME_BOX_WIDTH, egui::DragValue::new(&mut start).speed(0.2));
            if r.changed() {
                changed = Some(r);
            }
        });
        prop_row_full(ui, "Volume", |ui| {
            ui.spacing_mut().interact_size.x = NUMBER_WIDTH;
            ui.style_mut().override_font_id = Some(crate::theme::mono(12.5));
            let r = ui.add(crate::kit::value_slider(&mut volume, 0.0..=200.0).suffix("%"));
            if r.changed() {
                changed = Some(r);
            }
        });
        if let Some(r) = changed {
            begin_edit(shell, &r, "Change sound");
            shell.editor.set_audio(id, start, volume / 100.0);
        }
        match info {
            Some(Ok(i)) => {
                let fps = shell.editor.doc.fps;
                let frames = ((i.seconds * fps).ceil() as i64).to_string();
                let parts = [
                    (format!("{:.1}", i.seconds), true),
                    (" seconds (".into(), false),
                    (frames, true),
                    (
                        format!(" frames), {}", if i.channels == 1 { "mono" } else { "stereo" }),
                        false,
                    ),
                ];
                ui.label(frame_text(&parts, 13.0, muted));
            }
            Some(Err(_)) => {
                ui.label(RichText::new("The sound file cannot be read.").color(shell.palette.error));
            }
            None => {
                ui.label(RichText::new("The sound file is missing.").color(shell.palette.error));
            }
        }
    }
    if let Some(l) = shell.editor.doc.find(id)
        && matches!(l.kind, LayerKind::Bone { .. })
    {
        ui.add_space(8.0);
        if ui
            .button("Open Bones panel")
            .on_hover_text("The Bones panel shows the full rig and lets you edit each bone")
            .clicked()
        {
            shell.ui.open_tab = Some(crate::panels::Tab::Bones);
        }
    }
    if shell.editor.text(id).is_some() {
        super::text_props::pointer(ui, shell);
    }
}

/// How the layer is mixed with the others: a blend mode, a mask role and the
/// switches (see `fanimate_core::compositing`). Each change is an action on
/// the selected layers, so it is one undo step and the menus say the same.
fn compositing(ui: &mut egui::Ui, shell: &mut Shell, id: fanimate_core::LayerId) {
    let Some(layer) = shell.editor.doc.find(id) else {
        return;
    };
    let c = layer.composite;
    let container = matches!(
        layer.kind,
        LayerKind::Group { .. } | LayerKind::Switch { .. } | LayerKind::Bone { .. }
    );
    ui.add_space(8.0);
    heading(ui, shell, "Compositing");
    prop_row_full(ui, "Blend", |ui| {
        egui::ComboBox::from_id_salt("layer-blend")
            .selected_text(c.blend.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for blend in fanimate_core::Blend::ALL {
                    if ui.selectable_label(c.blend == blend, blend.label()).clicked() {
                        shell.pending.push(Action::SetBlend(blend));
                    }
                }
            })
            .response
            .on_hover_text("How this layer's colours mix with what is under it");
    });
    prop_row_full(ui, "Mask", |ui| {
        egui::ComboBox::from_id_salt("layer-mask")
            .selected_text(c.mask.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for role in [
                    fanimate_core::MaskRole::None,
                    fanimate_core::MaskRole::Add,
                    fanimate_core::MaskRole::Subtract,
                ] {
                    if ui.selectable_label(c.mask == role, role.label()).clicked() {
                        shell.pending.push(Action::SetMaskRole(role));
                    }
                }
            })
            .response
            .on_hover_text(
                "A mask layer is not drawn: the mask layers of a group together decide where its \
                 other layers show",
            );
    });
    let mut switch = |ui: &mut egui::Ui, label: &str, on: bool, action: Action, tip: &str| {
        let mut value = on;
        if ui.checkbox(&mut value, label).on_hover_text(tip).changed() {
            shell.pending.push(action);
        }
    };
    switch(
        ui,
        "Not held back by the mask",
        c.unmasked,
        Action::ToggleUnmasked,
        "Show this layer even where its group's mask hides the others",
    );
    switch(
        ui,
        "Clip to the layer below",
        c.clip,
        Action::ToggleClip,
        "Show this layer only where the layer under it is drawn",
    );
    if container {
        switch(
            ui,
            "Flatten",
            c.flatten,
            Action::ToggleFlatten,
            "Draw what is inside as one picture before fading or mixing it, so overlapping shapes do not show through each other",
        );
    }
}

/// Which sub-layer of a drawing the tools draw on.
pub fn part_picker(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.horizontal(|ui| {
        ui.label("Draw on");
        for part in fanimate_core::Part::ALL {
            let on = shell.editor.part == part;
            if ui.selectable_label(on, part.label()).clicked() && !on {
                shell.pending.push(fanimate_editor::Action::SetPart(part));
            }
        }
    });
    ui.label(
        RichText::new("Roughs sit under everything and are left out of renders.")
            .size(11.0)
            .color(shell.palette.text_muted),
    );
}

/// Nine anchors of the layer's box (corners, middles of the sides, centre),
/// the one the pivot is on drawn solid. Returns the one clicked, as fractions
/// across and down the box.
fn pivot_grid(ui: &mut egui::Ui, shell: &Shell) -> Option<(f32, f32)> {
    let p = shell.palette;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(46.0, 46.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 3.0, p.bg);
    ui.painter().rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    // working out where the pivot is draws the layer; not while playing
    let at = if shell.editor.playing {
        None
    } else {
        shell.editor.pivot_fraction()
    };
    let mut clicked = None;
    for row in 0..3 {
        for col in 0..3 {
            let (fx, fy) = (col as f32 / 2.0, row as f32 / 2.0);
            let center = rect.min + egui::vec2(8.0 + col as f32 * 15.0, 8.0 + row as f32 * 15.0);
            let spot = egui::Rect::from_center_size(center, egui::vec2(12.0, 12.0));
            let r = ui.interact(
                spot,
                ui.id().with(("pivot-anchor", row, col)),
                egui::Sense::click(),
            );
            let here = at.is_some_and(|a| (a.x - fx).abs() < 0.02 && (a.y - fy).abs() < 0.02);
            if here {
                ui.painter().circle_filled(center, 4.0, p.accent);
            } else {
                let c = if r.hovered() { p.text } else { p.text_muted };
                ui.painter().circle_stroke(center, 3.0, egui::Stroke::new(1.0, c));
            }
            if r.on_hover_text("Put the pivot here").clicked() {
                clicked = Some((fx, fy));
            }
        }
    }
    clicked
}

/// How much of the selected shape's stroke is drawn, with a key button: shown
/// while one shape with a stroke is selected.
fn stroke_exposure(ui: &mut egui::Ui, shell: &mut Shell) {
    let Some((layer, index, trim)) = shell.editor.exposure_target() else {
        return;
    };
    ui.add_space(8.0);
    heading(ui, shell, "Stroke exposure");
    let mut percent = [trim.x * 100.0, trim.y * 100.0];
    let mut edit = None;
    prop_row_full(ui, "Start", |ui| {
        let r = number(
            ui,
            egui::DragValue::new(&mut percent[0])
                .range(0.0..=100.0)
                .speed(0.5)
                .suffix("%")
                .max_decimals(1),
        );
        if r.changed() {
            edit = Some(r);
        }
    });
    let cell = prop_row(ui, "End", |ui| {
        let r = number(
            ui,
            egui::DragValue::new(&mut percent[1])
                .range(0.0..=100.0)
                .speed(0.5)
                .suffix("%")
                .max_decimals(1),
        );
        if r.changed() {
            edit = Some(r);
        }
    });
    key_button_at(ui, shell, cell, ChannelId::Trim(index));
    if let Some(r) = edit {
        begin_edit(shell, &r, "Stroke exposure");
        // the start stays before the end
        let (start, end) = (percent[0] / 100.0, percent[1] / 100.0);
        let moved_start = (start - trim.x).abs() > (end - trim.y).abs();
        let next = if moved_start {
            fanimate_core::Vec2::new(start.min(trim.y), trim.y)
        } else {
            fanimate_core::Vec2::new(trim.x, end.max(trim.x))
        };
        shell.editor.set_stroke_exposure(layer, index, next);
    }
    crate::kit::note(
        ui,
        &shell.palette.clone(),
        "Show only part of the stroke. Do the same on another frame to animate it.",
    );
}

/// Offset Path and Clean Up Lines with the numbers they use. The numbers are
/// settings of the editor, not of the project, so changing one is no edit.
fn outline_tools(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.add_space(8.0);
    heading(ui, shell, "Outline");
    let can_offset = shell.editor.can_run(Action::OffsetPath);
    prop_row_full(ui, "Offset", |ui| {
        number(
            ui,
            egui::DragValue::new(&mut shell.editor.offset_distance)
                .range(-fanimate_core::boolean::MAX_OFFSET..=fanimate_core::boolean::MAX_OFFSET)
                .speed(0.5)
                .suffix(" px")
                .max_decimals(1),
        );
        if ui
            .add_enabled(can_offset, egui::Button::new("Offset Path"))
            .on_hover_text("Add an outline this far outside the shape, or inside when negative")
            .clicked()
        {
            shell.pending.push(Action::OffsetPath);
        }
    });
    let can_clean = shell.editor.can_run(Action::CleanUpLines);
    prop_row_full(ui, "Tolerance", |ui| {
        number(
            ui,
            egui::DragValue::new(&mut shell.editor.clean_options.tolerance)
                .range(0.05..=50.0)
                .speed(0.05)
                .suffix(" px")
                .max_decimals(2),
        );
        if ui
            .add_enabled(can_clean, egui::Button::new("Clean Up Lines"))
            .on_hover_text("Refit rough lines with fewer, smoother curves that stay this close to them")
            .clicked()
        {
            shell.pending.push(Action::CleanUpLines);
        }
    });
}

/// A drag field for a corner radius, in pixels or as a percentage of the
/// largest that fits.
fn corner_field(ui: &mut egui::Ui, value: &mut f32, relative: bool, max: f32) -> egui::Response {
    let drag = if relative {
        egui::DragValue::new(value)
            .range(0.0..=100.0)
            .speed(0.5)
            .suffix("%")
    } else {
        egui::DragValue::new(value)
            .range(0.0..=max)
            .speed(0.5)
            .suffix(" px")
    };
    number(ui, drag.max_decimals(1))
}

/// A rectangle's corner radius, and Expand Shape: shown while one shape that
/// is still a rectangle is selected.
fn rectangle(ui: &mut egui::Ui, shell: &mut Shell) {
    let Some(target) = shell.editor.radius_target() else {
        return;
    };
    ui.add_space(8.0);
    heading(ui, shell, "Rectangle");
    let max = target.rect.max_radius();
    let relative = shell.ui.radius_relative;
    let each = shell.ui.radius_each;
    let radii = target.rect.corner_radii();
    // as a percentage, 100% is the most that fits: half the shorter side
    let show = |r: f32| {
        if relative {
            r / max.max(f32::EPSILON) * 100.0
        } else {
            r
        }
    };
    let mut shown = show(radii[0]);
    let mut shown_each = radii.map(show);
    let mut edit = None;
    let mut edit_corner = None;
    if each {
        prop_row_full(ui, "Radii", |ui| {
            ui.vertical(|ui| {
                // top row is the top corners, as they sit on the shape
                for pair in [[0usize, 1], [3, 2]] {
                    ui.horizontal(|ui| {
                        for corner in pair {
                            let r = corner_field(ui, &mut shown_each[corner], relative, max).on_hover_text(
                                ["Top left", "Top right", "Bottom right", "Bottom left"][corner],
                            );
                            if r.changed() {
                                edit_corner = Some((corner, r));
                            }
                        }
                    });
                }
            });
        });
    } else {
        prop_row_full(ui, "Radius", |ui| {
            let r = corner_field(ui, &mut shown, relative, max);
            if r.changed() {
                edit = Some(r);
            }
        });
    }
    prop_row_full(ui, "Corners", |ui| {
        ui.selectable_value(&mut shell.ui.radius_each, false, "Together");
        ui.selectable_value(&mut shell.ui.radius_each, true, "Each");
    });
    prop_row_full(ui, "Rounding", |ui| {
        ui.selectable_value(&mut shell.ui.radius_relative, false, "Absolute");
        ui.selectable_value(&mut shell.ui.radius_relative, true, "Relative");
    });
    if let Some(r) = edit {
        begin_edit(shell, &r, "Corner radius");
        let radius = if relative { shown / 100.0 * max } else { shown };
        shell.editor.set_corner_radius(radius);
    }
    if let Some((corner, r)) = edit_corner {
        begin_edit(shell, &r, "Corner radius");
        let value = shown_each[corner];
        let radius = if relative { value / 100.0 * max } else { value };
        shell.editor.set_one_corner_radius(corner, radius);
    }
    if ui
        .button("Expand Shape")
        .on_hover_text("Turn the rectangle into a plain path, to edit point by point")
        .clicked()
    {
        shell.pending.push(Action::ExpandShape);
    }
}

fn project(ui: &mut egui::Ui, shell: &mut Shell) {
    heading(ui, shell, "Project");
    let muted = shell.palette.text_muted;
    let doc = &shell.editor.doc;
    let (mut name, mut w, mut h, mut fps, mut start, mut end, mut bg) = (
        doc.name.clone(),
        doc.width,
        doc.height,
        doc.fps,
        doc.start,
        doc.end,
        to_color32(doc.background),
    );
    let mut edits: Vec<(egui::Response, &'static str)> = Vec::new();
    prop_row_full(ui, "Name", |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
        if r.changed() {
            edits.push((r, "Rename project"));
        }
    });
    prop_row_full(ui, "Size", |ui| {
        for v in [&mut w, &mut h] {
            let r = number(
                ui,
                egui::DragValue::new(v)
                    .range(16.0..=16384.0)
                    .speed(1.0)
                    .suffix(" px"),
            );
            if r.changed() {
                edits.push((r, "Resize canvas"));
            }
        }
    });
    prop_row_full(ui, "Frame rate", |ui| {
        let r = number(
            ui,
            egui::DragValue::new(&mut fps)
                .range(1.0..=120.0)
                .speed(0.1)
                .suffix(" fps"),
        );
        if r.changed() {
            edits.push((r, "Change frame rate"));
        }
    });
    prop_row_full(ui, "Frames", |ui| {
        // Frame 0 is the rest pose, so the range starts at 1.
        let first = fanimate_core::REST_FRAME + 1;
        ui.style_mut().override_font_id = Some(crate::theme::mono(13.0));
        let r = number_sized(
            ui,
            FRAME_BOX_WIDTH,
            egui::DragValue::new(&mut start)
                .range(first..=end.max(first))
                .speed(0.2),
        );
        if r.changed() {
            edits.push((r, "Change frame range"));
        }
        ui.label(RichText::new("to").font(egui::FontId::proportional(13.0)));
        let r = number_sized(
            ui,
            FRAME_BOX_WIDTH,
            egui::DragValue::new(&mut end).range(start..=100_000).speed(0.2),
        );
        if r.changed() {
            edits.push((r, "Change frame range"));
        }
        ui.label(
            RichText::new(crate::timecode::clock(end - start + 1, fps))
                .font(crate::theme::mono(12.0))
                .color(muted),
        )
        .on_hover_text("Length in seconds:frames");
    });
    prop_row_full(ui, "Background", |ui| {
        let r = crate::colour_pick::colour_button(ui, &mut bg);
        if r.changed() {
            edits.push((r, "Change background"));
        }
    });
    if let Some((r, label)) = edits.into_iter().next() {
        begin_edit(shell, &r, label);
        let doc = &mut shell.editor.doc;
        doc.name = name;
        doc.width = w;
        doc.height = h;
        doc.fps = fps;
        doc.start = start;
        doc.end = end;
        doc.background = from_color32(bg);
        if label == "Resize canvas" {
            shell.view.fit();
        }
    }
    camera_section(ui, shell);
    ui.add_space(8.0);
    ui.label(
        RichText::new("Select a layer to edit its properties.")
            .size(11.0)
            .color(shell.palette.text_muted),
    );
}

/// The camera: where renders look at the canvas from. Position moves it,
/// Zoom brings it closer (100% sees all of the canvas, 200% half of it) and
/// Roll turns it. Like layers, the first frame sets it up and later frames
/// are keyed; the diamonds key a value on their own.
fn camera_section(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.add_space(10.0);
    heading(ui, shell, "Camera");
    let frame = shell.editor.frame;
    let cam = &shell.editor.doc.camera;
    let (mut position, mut zoom, mut roll) = (
        cam.position.sample(frame),
        cam.zoom.sample(frame) * 100.0,
        cam.roll.sample(frame).to_degrees(),
    );
    let (mut moved, mut zoomed, mut rolled) = (None, None, None);
    let cell = prop_row(ui, "Position", |ui| {
        for v in [&mut position.x, &mut position.y] {
            let r = number(ui, egui::DragValue::new(v).speed(1.0).max_decimals(1));
            if r.changed() {
                moved = Some(r);
            }
        }
    });
    key_button_at(ui, shell, cell, ChannelId::CameraPosition);
    let cell = prop_row(ui, "Zoom", |ui| {
        let r = number(
            ui,
            egui::DragValue::new(&mut zoom)
                .range(5.0..=5000.0)
                .speed(1.0)
                .suffix("%")
                .max_decimals(1),
        );
        if r.changed() {
            zoomed = Some(r);
        }
    });
    key_button_at(ui, shell, cell, ChannelId::CameraZoom);
    let cell = prop_row(ui, "Roll", |ui| {
        let r = number(
            ui,
            egui::DragValue::new(&mut roll)
                .speed(0.5)
                .suffix("°")
                .max_decimals(1),
        );
        if r.changed() {
            rolled = Some(r);
        }
    });
    key_button_at(ui, shell, cell, ChannelId::CameraRoll);
    if let Some(r) = moved {
        begin_edit(shell, &r, "Move camera");
        shell.editor.set_camera_position(position);
    }
    if let Some(r) = zoomed {
        begin_edit(shell, &r, "Zoom camera");
        shell.editor.set_camera_zoom(zoom / 100.0);
    }
    if let Some(r) = rolled {
        begin_edit(shell, &r, "Roll camera");
        shell.editor.set_camera_roll(roll.to_radians());
    }
    ui.horizontal(|ui| {
        let looking = shell.look_through_camera;
        if ui
            .selectable_label(looking, "Look through camera")
            .on_hover_text("Show the canvas as the camera sees it. Editing is off while this is on.")
            .clicked()
        {
            shell.pending.push(Action::LookThroughCamera);
        }
        if ui
            .add_enabled(
                shell.editor.can_run(Action::ResetCamera),
                egui::Button::new("Reset"),
            )
            .on_hover_text("Put the camera back over the whole canvas and remove its keys")
            .clicked()
        {
            shell.pending.push(Action::ResetCamera);
        }
    });
}
