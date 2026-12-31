//! The canvas: the GPU-rendered document, plus navigation, the drawing
//! and Transform Layer tools, click-to-select and overlays.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke};
use fanimate_core::{Color, LayerId, LayerKind, Vec2, evaluate};
use fanimate_editor::{Action, SelectMode, Tool};
use fanimate_render::View;

use crate::app::Shell;
use crate::menus;
use crate::panels::handles::{self, Hit, Screen};

/// Apply snapping to a document-space point. Stores the hint line in
/// `shell.ui.snap_hint` so the overlay can draw it. Returns the snapped point.
pub(super) fn do_snap(shell: &mut Shell, p: Vec2) -> Vec2 {
    // other shapes' lines are worked out once per gesture (the document, the
    // selection and the frame decide them), not on every pointer move
    let key = (
        shell.editor.revision(),
        shell.editor.selection.clone(),
        shell.editor.current_frame(),
    );
    if shell.snap.shapes && shell.ui.snap_lines.as_ref().is_none_or(|(k, _)| *k != key) {
        let lines = shell.editor.snap_lines();
        shell.ui.snap_lines = Some((key, lines));
    }
    let none = fanimate_editor::snap::ShapeLines::default();
    let lines = shell.ui.snap_lines.as_ref().map_or(&none, |(_, l)| l);
    let result = fanimate_editor::snap::snap(
        p,
        &shell.snap,
        &shell.grid,
        &shell.editor.doc.guides,
        shell.editor.doc.size(),
        shell.view.zoom,
        lines,
    );
    shell.ui.snap_hint = result.hints;
    result.position
}

const FIT_MARGIN: f32 = 32.0;

/// `v` turned by `angle` radians (clockwise on screen, y down).
pub fn turned(v: Vec2, angle: f32) -> Vec2 {
    if angle == 0.0 {
        return v;
    }
    let (s, c) = angle.sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

pub fn show(ui: &mut egui::Ui, shell: &mut Shell) {
    // Clear the snap hint from the previous frame; tool gestures set it again
    // during this frame if a drag is active.
    shell.ui.snap_hint.clear();
    // looking through the camera, the canvas is a picture, not a place to
    // edit: the tools are off (the view still pans and zooms)
    let looking = shell.look_through_camera;
    if looking && shell.editor.tool != Tool::Pan {
        shell.editor.set_tool(Tool::Pan);
    } else if !looking {
        // a layer that has no use for the active tool takes it away
        shell.editor.fit_tool_to_layer();
    }

    let full_rect = ui.available_rect_before_wrap();
    // a press here makes Cut, Copy and Paste act on points and shapes
    if ui.rect_contains_pointer(full_rect) {
        shell.ui.pointer_region = Some(fanimate_editor::Focus::Canvas);
    }

    // Reserve ruler strips along the top and left.
    let ruler_size = if shell.show_rulers {
        crate::panels::rulers::RULER_SIZE
    } else {
        0.0
    };
    let rect = egui::Rect::from_min_max(full_rect.min + egui::vec2(ruler_size, ruler_size), full_rect.max);

    let response = ui.allocate_rect(full_rect, Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    let ppp = ctx.pixels_per_point();
    let doc_size = shell.editor.doc.size();

    if shell.view.fit_pending && rect.width() > 1.0 {
        let avail = (Vec2::new(rect.width(), rect.height()) - Vec2::splat(2.0 * FIT_MARGIN)).max(Vec2::ONE);
        shell.view.zoom = (avail / doc_size.max(Vec2::ONE)).min_element();
        shell.view.center = doc_size / 2.0;
        shell.view.fit_pending = false;
    }

    // the view may be turned about its centre: the artwork is not, only how it is shown
    let turn = shell.view.rotation;
    let to_screen = |center: Vec2, zoom: f32, p: Vec2| -> Pos2 {
        let s = turned(p - center, turn) * zoom;
        rect.center() + egui::vec2(s.x, s.y)
    };
    let to_doc = |center: Vec2, zoom: f32, p: Pos2| -> Vec2 {
        let d = p - rect.center();
        center + turned(Vec2::new(d.x, d.y) / zoom, -turn)
    };

    navigate(&ctx, &response, shell, rect, &to_doc);

    // The selection frame and the corner radius handles come first: a handle
    // takes the pointer before the tool does. They are found where they were
    // drawn last frame, so what you click is what you see.
    let screen = Screen {
        origin: rect.center(),
        center: shell.view.center,
        zoom: shell.view.zoom,
        turn: shell.view.rotation,
    };
    let tool = shell.editor.tool;
    let on_canvas = matches!(tool, Tool::TransformLayer | Tool::SelectPoints);
    let frame_seen = shell.ui.frame.clone();
    let radius_seen = if on_canvas {
        shell.editor.radius_target()
    } else {
        None
    };
    // While the animation plays nothing is edited: a click at a moving
    // playhead would key a different frame each time. The view still pans
    // and zooms (`navigate`, above).
    let playing = shell.editor.playing;
    // A colour swatch's pipette is armed: the next click reads a colour and
    // nothing else on the canvas acts (nothing is edited, so playing is fine).
    let colour_pick = crate::colour_pick::is_armed(&ctx);
    if colour_pick {
        crate::colour_pick::interact(&ctx, &response, shell, rect);
    }
    if colour_pick || tool == Tool::Eyedropper {
        crate::colour_pick::track(shell, rect, ppp, response.hover_pos());
    }
    if playing
        && !colour_pick
        && !matches!(tool, Tool::Pan | Tool::Zoom)
        && (response.clicked_by(egui::PointerButton::Primary)
            || response.drag_started_by(egui::PointerButton::Primary))
    {
        shell.editor.editing_blocked();
    }
    // armed, the pivot picker takes the next click and nothing else acts
    let picking = colour_pick || (!playing && handles::pick_pivot(&ctx, &response, shell, &screen));
    let handle_busy = !playing
        && on_canvas
        && !picking
        && handles::interact(&ctx, &response, shell, &screen, frame_seen.as_ref());
    let on_handle = !playing
        && response.clicked_by(egui::PointerButton::Primary)
        && response.interact_pointer_pos().is_some_and(|p| {
            handles::hit_test(&screen, frame_seen.as_ref(), radius_seen.as_ref(), p).is_some()
        });
    let tools_free = !handle_busy && !on_handle && !picking;

    let (mut shape_preview, mut shape_e_preview) = (None, None);
    if !playing && !colour_pick {
        if tools_free {
            transform_tool(&ctx, &response, shell, &to_doc);
        }
        freehand_tool(&ctx, &response, shell, &to_doc);
        eraser_tool(&ctx, &response, shell, &to_doc);
        shape_preview = shape_tools(&ctx, &response, shell, &to_doc);
        shape_e_preview = shape_tools_e(&ctx, &response, shell, &to_doc);
        click_tools(&response, shell, &to_doc, rect, ppp);
        super::text_tool::interact(&response, shell, &to_doc);
        if tools_free {
            point_tools(&ctx, &response, shell, &to_doc);
        }
        editing_tools_e(&ctx, &response, shell, &to_doc);
        add_point_tool(&response, shell, &to_doc);
        bone_tools(&ctx, &response, shell, &to_doc);
        pen_tool(&ctx, &response, shell, &to_doc);
        curvature_tool(&ctx, &response, shell, &to_doc);
        super::camera_tools::interact(&ctx, &response, shell, &to_doc);
    }

    // what is under the pointer decides the cursor: a handle, else the tool
    let hover_hit = response
        .hover_pos()
        .filter(|_| !handle_busy && !picking)
        .and_then(|p| handles::hit_test(&screen, frame_seen.as_ref(), radius_seen.as_ref(), p));
    if let Some(hit) = hover_hit {
        ctx.set_cursor_icon(handles::cursor(&screen, frame_seen.as_ref(), hit));
    } else if picking && response.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if response.hovered() || response.dragged() {
        ctx.set_cursor_icon(tool_cursor(&ctx, &response, shell.editor.tool));
    }
    // the frame as it is now, for drawing and for the next frame's clicks
    shell.ui.frame = (tool == Tool::TransformLayer)
        .then(|| shell.editor.selection_frame())
        .flatten();

    // render the document into a texture and show it
    let aids = canvas_overlays(shell);
    if let (Some(canvas), Some(rs)) = (&mut shell.canvas, &shell.render_state) {
        let size_px = [
            (rect.width() * ppp).round() as u32,
            (rect.height() * ppp).round() as u32,
        ];
        let view = View::looking_at(
            shell.view.center,
            Vec2::new(size_px[0] as f32, size_px[1] as f32),
            shell.view.zoom * ppp,
        );
        let p = shell.palette.pasteboard;
        let pasteboard = Color::rgb(p.r() as f32 / 255.0, p.g() as f32 / 255.0, p.b() as f32 / 255.0);
        let pointer = response
            .hover_pos()
            .map(|p| to_doc(shell.view.center, shell.view.zoom, p));
        let preview = shell
            .editor
            .stroke_preview()
            .or(shape_preview)
            .or(shape_e_preview)
            .or_else(|| shell.editor.pen_preview(pointer))
            .or_else(|| shell.editor.curvature_preview(pointer));
        let id = canvas.draw(
            rs,
            &shell.editor.doc,
            shell.editor.frame,
            size_px,
            &view,
            pasteboard,
            preview.as_ref(),
            &aids,
        );
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        ui.painter().image(id, rect, uv, Color32::WHITE);
    } else {
        ui.painter().rect_filled(rect, 0.0, shell.palette.pasteboard);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "No GPU available for the canvas",
            egui::FontId::proportional(14.0),
            shell.palette.error,
        );
    }

    // The lines a drag snapped to, over the artwork
    {
        let painter = ui.painter_at(rect);
        for (a, b) in &shell.ui.snap_hint {
            let sa = to_screen(shell.view.center, shell.view.zoom, *a);
            let sb = to_screen(shell.view.center, shell.view.zoom, *b);
            painter.line_segment([sa, sb], Stroke::new(1.0, shell.palette.accent_strong));
        }
    }

    // The grid, then the rulers and their guides. The canvas picture is
    // opaque, so these go over it: drawn first, the picture hid them.
    {
        let (center, zoom) = (shell.view.center, shell.view.zoom);
        let to_screen_v = |p: Vec2| to_screen(center, zoom, p);
        let to_doc_z = |z: f32, p: Pos2| to_doc(center, z, p);
        let painter = ui.painter_at(rect);
        crate::panels::rulers::grid(&painter, shell, rect, &to_screen_v);
        crate::panels::rulers::rulers(ui, shell, full_rect, &to_doc_z, &to_screen_v);
    }

    // Frame 0 is the rest pose, where an edit changes the artwork itself and
    // does not key it: the canvas area has an amber border, the colour of
    // keyframes, so it is plain which of the two an edit will be.
    if shell.editor.editing_action().is_some() {
        // an open action: the canvas is framed in the accent, so it is never
        // mistaken for the scene
        ui.painter_at(rect).rect_stroke(
            rect,
            0.0,
            Stroke::new(3.0, shell.palette.accent),
            egui::StrokeKind::Inside,
        );
    } else if shell.editor.current_frame() <= fanimate_core::REST_FRAME {
        ui.painter_at(rect).rect_stroke(
            rect,
            0.0,
            Stroke::new(3.0, shell.palette.keyframe),
            egui::StrokeKind::Inside,
        );
    }

    if looking {
        let p = shell.palette;
        ui.painter_at(rect).text(
            rect.left_top() + egui::vec2(12.0, 10.0),
            egui::Align2::LEFT_TOP,
            "Looking through the camera. Editing is off.",
            egui::FontId::proportional(12.0),
            p.text_muted,
        );
    } else {
        camera_overlay(ui, shell, rect, &to_screen);
        overlays(ui, shell, rect, &to_screen);
        selection_overlay(ui, shell, &response, &screen, hover_hit);
        crate::panels::selbar::show(ui.ctx(), shell, rect, &screen);
        crate::panels::bone_bar::show(ui.ctx(), shell, rect);
        point_overlay(ui, shell, rect, &to_screen);
        pen_overlay(ui, shell, rect, &to_screen);
        curvature_overlay(ui, shell, rect, &to_screen);
        weight_overlay(ui, shell, rect, &to_screen);
        brush_cursor(ui, &response, shell);
        line_width_overlay(ui, &response, shell, rect, &to_screen);
        super::text_tool::overlay(ui, shell, rect, &to_screen);
        crate::colour_pick::overlay(ui, shell, rect);
    }

    menus::context_menu(&response, |ui| {
        menus::item(ui, shell, Action::FitView);
        menus::item(ui, shell, Action::ActualSize);
        if shell.view.rotation != 0.0 {
            menus::item(ui, shell, Action::ResetViewRotation);
        }
        menus::item(ui, shell, Action::ZoomIn);
        menus::item(ui, shell, Action::ZoomOut);
        ui.separator();
        let bone = shell.editor.selected_bone().is_some()
            && shell.editor.tool.group() == fanimate_editor::ToolGroup::Bone;
        if bone {
            shell.editor.set_focus(fanimate_editor::Focus::Canvas);
            menus::item(ui, shell, Action::Tool(Tool::TransformBone));
            menus::item(ui, shell, Action::Tool(Tool::ManipulateBones));
            menus::item(ui, shell, Action::Tool(Tool::ReparentBone));
            menus::item(ui, shell, Action::Delete);
            ui.separator();
        }
        if shell.editor.tool.edits_points() {
            // the canvas has the focus here, so these act on points and shapes
            shell.editor.set_focus(fanimate_editor::Focus::Canvas);
            menus::item(ui, shell, Action::Cut);
            menus::item(ui, shell, Action::Copy);
            menus::item(ui, shell, Action::Paste);
            ui.separator();
            menus::shape_items(ui, shell);
            ui.separator();
        }
        // with a bone's own commands above, the layer's go in a submenu, or
        // the menu runs off a 768 px screen
        if bone {
            ui.menu_button("Layer", |ui| menus::layer_context(ui, shell));
        } else {
            menus::layer_context(ui, shell);
        }
    });
}

/// The camera's frame on the canvas: what a render sees at this frame. Shown
/// when the camera is not looking at all of the canvas, or while its row on
/// the timeline is open.
fn camera_overlay(ui: &egui::Ui, shell: &Shell, rect: Rect, to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2) {
    let doc = &shell.editor.doc;
    let open = shell
        .ui
        .timeline_expanded
        .contains(&crate::panels::timeline::CAMERA_ROW);
    // a camera tool shows the frame it is moving, even before it has moved
    let tool_active = super::camera_tools::is_camera_tool(shell.editor.tool);
    if doc.camera.is_default() && !open && !tool_active {
        return;
    }
    let Some(corners) = fanimate_core::camera_frame(doc, shell.editor.frame) else {
        return;
    };
    let (c, z, p) = (shell.view.center, shell.view.zoom, shell.palette);
    let screen: Vec<Pos2> = corners.iter().map(|q| to_screen(c, z, *q)).collect();
    let painter = ui.painter_at(rect);
    let stroke = Stroke::new(1.5, p.bone);
    for i in 0..4 {
        painter.line_segment([screen[i], screen[(i + 1) % 4]], stroke);
    }
    painter.text(
        screen[0] + egui::vec2(4.0, 3.0),
        egui::Align2::LEFT_TOP,
        "Camera",
        egui::FontId::proportional(11.0),
        p.bone,
    );
}

/// Onion skins and the light table, from the view settings. Not while
/// playing: they would only flicker.
/// The view's turn about its centre as a transform of the document, for the picture.
fn view_turn(view: &crate::app::CanvasView) -> fanimate_core::Affine2 {
    if view.rotation == 0.0 {
        return fanimate_core::Affine2::IDENTITY;
    }
    let c = view.center;
    fanimate_core::Affine2::from_translation(c)
        * fanimate_core::Affine2::from_angle(view.rotation)
        * fanimate_core::Affine2::from_translation(-c)
}

fn canvas_overlays(shell: &Shell) -> crate::canvas_gpu::Overlays {
    let ed = &shell.editor;
    let mut out = crate::canvas_gpu::Overlays {
        camera: shell.look_through_camera,
        turn: view_turn(&shell.view),
        ..Default::default()
    };
    // looking through the camera, only the artwork is shown
    if shell.look_through_camera {
        return out;
    }
    // selecting a layer inside a switch shows that layer, not the switch's keyed one
    out.peek = ed.switch_peek();
    if shell.light_table && !ed.selection.is_empty() {
        out.light_table = Some(ed.selection.clone());
    }
    let o = shell.onion;
    if !o.on || ed.playing {
        return out;
    }
    let to_color = |c: egui::Color32| {
        fanimate_core::Color::rgb(c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0)
    };
    let (past, future) = ed.onion_frames(o.before, o.after, o.keys);
    let fade = |k: usize, n: usize| 0.45 * (1.0 - k as f32 / (n as f32 + 1.0));
    // farthest first, so nearer skins are on top
    for (k, f) in past.iter().enumerate().rev() {
        out.onion
            .push((*f as f32, to_color(shell.palette.onion_past), fade(k, past.len())));
    }
    for (k, f) in future.iter().enumerate().rev() {
        out.onion.push((
            *f as f32,
            to_color(shell.palette.onion_future),
            fade(k, future.len()),
        ));
    }
    if !o.all_layers && !ed.selection.is_empty() {
        out.onion_layers = Some(ed.selection.clone());
    }
    out
}

/// The pointer over the canvas says what the active tool will do.
fn tool_cursor(ctx: &egui::Context, response: &egui::Response, tool: Tool) -> egui::CursorIcon {
    use egui::CursorIcon;
    if response.dragged_by(egui::PointerButton::Middle) {
        return CursorIcon::Move;
    }
    match tool {
        // Windows has no hand cursors, so panning shows the move arrows
        Tool::Pan | Tool::TransformLayer | Tool::TranslatePoints | Tool::TrackCamera => CursorIcon::Move,
        Tool::ZoomCamera => CursorIcon::ZoomIn,
        Tool::Text => CursorIcon::Text,
        Tool::RollCamera => CursorIcon::Crosshair,
        Tool::SelectPoints | Tool::SelectBone | Tool::TransformBone | Tool::ManipulateBones => {
            CursorIcon::Default
        }
        // over a bone it can be grabbed; the rest of the canvas is not a target
        Tool::ReparentBone => CursorIcon::Default,
        Tool::Zoom if ctx.input(|i| i.modifiers.alt) => CursorIcon::ZoomOut,
        Tool::Zoom => CursorIcon::ZoomIn,
        Tool::Freehand
        | Tool::AddPoint
        | Tool::Pen
        | Tool::Curvature
        | Tool::AddBone
        | Tool::PaintWeights
        | Tool::Eraser
        | Tool::Rectangle
        | Tool::Ellipse
        | Tool::Line
        | Tool::Polygon
        | Tool::Star
        | Tool::Triangle
        | Tool::DeleteEdge
        | Tool::HideEdge
        | Tool::Magnet
        | Tool::DrawShape
        | Tool::LineWidth
        | Tool::StrokeExposure
        | Tool::ShapeBuilder
        | Tool::PaintBucket
        | Tool::Eyedropper => CursorIcon::Crosshair,
    }
}

fn navigate(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    rect: Rect,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    let view = &mut shell.view;
    // a waiting colour pipette takes the primary button, as the Pan and Zoom tools would
    let pipette = crate::colour_pick::is_armed(ctx);
    // pan: middle-drag with any tool, or the Pan tool
    let turning = response.dragged_by(egui::PointerButton::Middle) && ctx.input(|i| i.modifiers.shift);
    let panning = !turning
        && (response.dragged_by(egui::PointerButton::Middle)
            || (shell.editor.tool == Tool::Pan
                && !pipette
                && response.dragged_by(egui::PointerButton::Primary)));
    if turning && let Some(now) = response.interact_pointer_pos() {
        // Shift + middle-drag turns the view about the middle of the canvas, by the angle
        // the pointer swept
        let before = now - response.drag_delta();
        let (a, b) = (before - rect.center(), now - rect.center());
        if a.length() > 4.0 && b.length() > 4.0 {
            view.turn_by(b.y.atan2(b.x) - a.y.atan2(a.x));
        }
    }
    if panning {
        let d = response.drag_delta();
        view.center -= turned(Vec2::new(d.x, d.y) / view.zoom, -view.rotation);
    }
    if !response.hovered() {
        return;
    }
    // Ctrl+scroll or pinch zooms about the pointer; plain scroll pans
    let (zoom_delta, scroll, pointer) =
        ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.pointer.hover_pos()));
    let pointer = pointer.unwrap_or(rect.center());
    if zoom_delta != 1.0 {
        zoom_about(view, pointer, zoom_delta, to_doc);
    } else if scroll != egui::Vec2::ZERO {
        view.center -= turned(Vec2::new(scroll.x, scroll.y) / view.zoom, -view.rotation);
    }
    // Zoom tool: click in, Alt-click out
    if shell.editor.tool == Tool::Zoom && !pipette && response.clicked() {
        let factor = if ctx.input(|i| i.modifiers.alt) { 0.8 } else { 1.25 };
        zoom_about(view, pointer, factor, to_doc);
    }
}

fn zoom_about(
    view: &mut crate::app::CanvasView,
    pointer: Pos2,
    factor: f32,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    let before = to_doc(view.center, view.zoom, pointer);
    view.zoom = (view.zoom * factor).clamp(0.02, 64.0);
    let after = to_doc(view.center, view.zoom, pointer);
    // keep the document point under the pointer still
    view.center += before - after;
}

fn transform_tool(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    if shell.editor.tool != Tool::TransformLayer {
        return;
    }
    let mods = ctx.input(|i| i.modifiers);

    // click: select the topmost shape under the pointer
    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let p = to_doc(shell.view.center, shell.view.zoom, pos);
        match hit_test(shell, p) {
            Some(id) => {
                let mode = if mods.command {
                    SelectMode::Toggle
                } else if mods.shift {
                    SelectMode::Range
                } else {
                    SelectMode::Replace
                };
                shell.editor.select(id, mode);
            }
            None if !mods.command && !mods.shift => shell.editor.selection.clear(),
            None => {}
        }
    }

    // drag: move the selected layer (pick one under the pointer if none)
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        if shell.editor.primary().is_none()
            && let Some(id) = hit_test(shell, to_doc(shell.view.center, shell.view.zoom, pos))
        {
            shell.editor.select(id, SelectMode::Replace);
        }
        if let Some(id) = shell.editor.primary()
            && let Some(t) = shell.editor.layer_transform(id)
        {
            shell.editor.checkpoint("Move layer");
            shell.ui.drag_origin = Some((id, t));
            shell.ui.axis_lock.reset();
        }
    }
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some((id, origin)) = shell.ui.drag_origin
    {
        let total = response.total_drag_delta().unwrap_or_default();
        let raw_delta = Vec2::new(total.x, total.y) / shell.view.zoom;
        // Shift keeps the move on a horizontal or vertical line (the snap may nudge it off, so
        // the line is applied again after it)
        let dead = AXIS_DEAD_ZONE_PX / shell.view.zoom;
        let raw_delta = shell.ui.axis_lock.apply(Vec2::ZERO, raw_delta, mods.shift, dead);
        let snapped_pos = do_snap(shell, origin.position + raw_delta);
        let doc_delta = shell
            .ui
            .axis_lock
            .apply(Vec2::ZERO, snapped_pos - origin.position, mods.shift, dead);
        // drag in document space -> movement in the layer's parent space
        let parent = shell.editor.parent_world(id);
        let local = parent.matrix2.inverse() * doc_delta;
        let mut t = origin;
        t.position += if local.is_finite() { local } else { doc_delta };
        shell.editor.set_layer_transform(id, t);
    }
    if response.drag_stopped() {
        shell.ui.drag_origin = None;
    }
}

/// Brush strokes. Every pointer position since the last frame is used, not
/// just the latest, so fast strokes keep their shape. A pen reports touch
/// events with pressure; a mouse has none and draws at full pressure.
fn freehand_tool(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    // Draw Shape sketches a closed shape; the others make brush strokes
    let outline = shell.editor.tool == Tool::DrawShape;
    if !outline && shell.editor.tool != Tool::Freehand {
        if shell.editor.is_drawing() {
            shell.editor.cancel_stroke();
        }
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: Pos2| to_doc(center, zoom, p);
    let (moves, press_origin) = pointer_moves(ctx);
    let pressure = moves.first().map_or(1.0, |m| m.1);

    if response.clicked_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        // a tap leaves a dot with a brush; a shape needs a drag to enclose something
        if outline {
            shell.editor.set_status(
                fanimate_editor::StatusKind::Info,
                "Drag around an area to sketch a shape, then let go to close and fill it",
            );
        } else {
            let at = do_snap(shell, doc(pos));
            if shell.editor.begin_stroke(at, pressure, zoom) {
                shell.editor.finish_stroke();
            }
        }
        return;
    }
    if response.drag_started_by(egui::PointerButton::Primary) {
        // start where the button went down: the drag only registers after
        // the pointer has moved a little
        let start = press_origin.or(response.interact_pointer_pos());
        if let Some(start) = start {
            // only where a stroke starts snaps (to join strokes at a point or
            // a guide); the rest of it follows the hand
            let start = do_snap(shell, doc(start));
            let began = if outline {
                shell.editor.begin_outline(start, zoom)
            } else {
                shell.editor.begin_stroke(start, pressure, zoom)
            };
            if !began {
                return;
            }
        }
    }
    if shell.editor.is_drawing() {
        for (pos, pressure) in &moves {
            shell.editor.continue_stroke(doc(*pos), *pressure);
        }
        shell.editor.flush_paint();
        if response.drag_stopped() || !response.dragged_by(egui::PointerButton::Primary) {
            shell.editor.finish_stroke();
        }
    }
}

/// Every pointer position since the last frame, with pen pressure (1 for
/// a mouse), and where the button went down.
fn pointer_moves(ctx: &egui::Context) -> (Vec<(Pos2, f32)>, Option<Pos2>) {
    ctx.input(|i| {
        let (mut pen, mut mouse) = (Vec::new(), Vec::new());
        for event in &i.events {
            match event {
                egui::Event::Touch {
                    pos,
                    force,
                    phase: egui::TouchPhase::Start | egui::TouchPhase::Move,
                    ..
                } => pen.push((*pos, force.unwrap_or(1.0))),
                egui::Event::PointerMoved(pos) => mouse.push((*pos, 1.0)),
                _ => {}
            }
        }
        // egui also turns pen input into pointer moves; prefer the pen's own
        (if pen.is_empty() { mouse } else { pen }, i.pointer.press_origin())
    })
}

/// The Eraser: one drag is one undo step.
fn eraser_tool(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    if shell.editor.tool != Tool::Eraser {
        shell.editor.end_erase();
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: Pos2| to_doc(center, zoom, p);
    let (moves, press_origin) = pointer_moves(ctx);
    if response.clicked_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        shell.editor.begin_erase(doc(pos), zoom);
        shell.editor.end_erase();
        return;
    }
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(start) = press_origin.or(response.interact_pointer_pos())
        && !shell.editor.begin_erase(doc(start), zoom)
    {
        return;
    }
    if shell.editor.is_erasing() {
        for (pos, _) in &moves {
            shell.editor.erase_to(doc(*pos));
        }
        shell.editor.flush_paint();
        if response.drag_stopped() || !response.dragged_by(egui::PointerButton::Primary) {
            shell.editor.end_erase();
        }
    }
}

/// A circle the size of the brush or eraser around the pointer, drawn in a
/// dark and a light ring so it shows on any artwork.
fn brush_cursor(ui: &egui::Ui, response: &egui::Response, shell: &Shell) {
    let size = match shell.editor.tool {
        Tool::Freehand => shell.editor.draw.width,
        Tool::Eraser => shell.editor.draw.eraser,
        Tool::PaintWeights => shell.editor.draw.weight_brush,
        _ => return,
    };
    let Some(pos) = response.hover_pos().or(response.interact_pointer_pos()) else {
        return;
    };
    let r = size * shell.view.zoom / 2.0;
    if r >= 2.0 {
        let painter = ui.painter_at(response.rect);
        painter.circle_stroke(pos, r, Stroke::new(1.0, shell.palette.bg));
        painter.circle_stroke(pos, r + 1.0, Stroke::new(1.0, shell.palette.text));
    }
}

/// Line Width: a ring on the point a press would widen, with its width and
/// how to change it; while dragging, the width beside the pointer.
fn line_width_overlay(
    ui: &egui::Ui,
    response: &egui::Response,
    shell: &Shell,
    rect: Rect,
    to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2,
) {
    if shell.editor.tool != Tool::LineWidth {
        return;
    }
    let p = shell.palette;
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let painter = ui.painter_at(rect);
    let label = |at: Pos2, text: String| {
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), p.text);
        let size = galley.size();
        let pos = at + egui::vec2(14.0, 14.0);
        let bg = Rect::from_min_size(pos - egui::vec2(5.0, 3.0), size + egui::vec2(10.0, 6.0));
        painter.rect_filled(bg, 4.0, p.raised);
        painter.rect_stroke(bg, 4.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        painter.galley(pos, galley, p.text);
    };
    if let Some(width) = shell.editor.line_width_readout() {
        // dragging: the point stays marked, and the width follows the pointer
        if let Some(pointer) = response.interact_pointer_pos() {
            label(pointer, format!("Width {width:.1} px"));
        }
        return;
    }
    let Some(pointer) = response.hover_pos() else {
        return;
    };
    let d = pointer - rect.center();
    let at = center + Vec2::new(d.x, d.y) / zoom;
    if let Some((_, point, width)) = shell.editor.line_width_point(at, POINT_SLOP_PX / zoom * 3.0) {
        let s = to_screen(center, zoom, point);
        painter.circle_stroke(s, 9.0, Stroke::new(2.0, p.bg));
        painter.circle_stroke(s, 9.0, Stroke::new(1.0, p.accent_strong));
        label(
            pointer,
            format!("Width {width:.1} px. Drag up to widen, down to narrow."),
        );
    }
}

/// How close, in screen pixels, a click must be to a shape to hit it.
const HIT_SLOP_PX: f32 = 4.0;

/// The layer of the topmost shape under `p`.
fn hit_test(shell: &Shell, p: Vec2) -> Option<LayerId> {
    shell
        .editor
        .shape_at(p, HIT_SLOP_PX / shell.view.zoom)
        .map(|(layer, _)| layer)
}

/// Rectangle and Ellipse: drag out a shape. Shift keeps the sides equal;
/// Alt grows it from where the drag started. Returns the shape being
/// dragged, to preview.
fn shape_tools(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) -> Option<fanimate_core::Shape> {
    let tool = shell.editor.tool;
    if !matches!(tool, Tool::Rectangle | Tool::Ellipse) {
        shell.ui.shape_drag = None;
        return None;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let (mods, press_origin) = ctx.input(|i| (i.modifiers, i.pointer.press_origin()));
    if response.drag_started_by(egui::PointerButton::Primary) {
        shell.ui.shape_drag = press_origin.map(|p| to_doc(center, zoom, p));
    }
    let from = shell.ui.shape_drag?;
    let to = do_snap(shell, to_doc(center, zoom, response.interact_pointer_pos()?));
    if response.drag_stopped() {
        shell.ui.shape_drag = None;
        shell
            .editor
            .add_drag_shape(tool, from, to, mods.shift, mods.alt, zoom);
        return None;
    }
    shell
        .editor
        .drag_shape(tool, from, to, mods.shift, mods.alt, zoom)
}

/// A point gesture on the canvas.
#[derive(Clone, Copy, Debug)]
pub enum PointGesture {
    /// Moving the selected points; where the pointer was last frame.
    Move(Vec2),
    /// Dragging a selection box from this screen position.
    Box(Pos2),
}

/// Select Points and Transform Points. Clicking a point selects it (Shift
/// or Ctrl adds). With Select Points, dragging a selected point moves the
/// selection and dragging elsewhere draws a selection box; Transform
/// Points moves the selection from anywhere.
fn point_tools(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    let tool = shell.editor.tool;
    if !matches!(tool, Tool::SelectPoints | Tool::TranslatePoints) {
        // Add Point keeps its own drag in the same place
        if tool != Tool::AddPoint {
            shell.ui.point_gesture = None;
        }
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: Pos2| to_doc(center, zoom, p);
    let slop = POINT_SLOP_PX / zoom;
    let (mods, press_origin) = ctx.input(|i| (i.modifiers, i.pointer.press_origin()));
    let adding = mods.shift || mods.command;
    let mode = if mods.command {
        SelectMode::Toggle
    } else if mods.shift {
        SelectMode::Range
    } else {
        SelectMode::Replace
    };

    if response.clicked_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        match shell.editor.point_at(doc(pos), slop) {
            Some(point) => shell.editor.select_point(point, mode),
            // not on a point: on a shape, which is chosen whole
            None => match shell.editor.shape_to_select_at(doc(pos), HIT_SLOP_PX / zoom) {
                Some((layer, index)) => shell.editor.select_shape(layer, index, mode),
                None if !adding => shell.editor.points.clear(),
                None => {}
            },
        }
        return;
    }

    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(start) = press_origin
    {
        let hit = shell.editor.point_at(doc(start), slop);
        if let Some(point) = hit
            && !shell.editor.points.contains(&point)
        {
            shell
                .editor
                .select_point(point, if adding { mode } else { SelectMode::Replace });
        }
        // pressing on a shape's body takes the whole shape along (choosing
        // it first if it is not chosen), so it can be dragged without
        // choosing every point
        let body = if hit.is_none() && tool == Tool::SelectPoints {
            shell.editor.shape_to_select_at(doc(start), HIT_SLOP_PX / zoom)
        } else {
            None
        };
        if let Some((layer, index)) = body
            && !shell.editor.shape_selected(layer, index)
        {
            shell
                .editor
                .select_shape(layer, index, if adding { mode } else { SelectMode::Replace });
        }
        let moving = hit.is_some() || body.is_some() || tool == Tool::TranslatePoints;
        if tool == Tool::TranslatePoints && hit.is_none() && shell.editor.points.is_empty() {
            // nothing selected: move the nearest point, if one is close
            if let Some(point) = shell.editor.point_at(doc(start), slop * 4.0) {
                shell.editor.select_point(point, SelectMode::Replace);
            }
        }
        shell.ui.point_drag_from = doc(start);
        shell.ui.axis_lock.reset();
        shell.ui.point_gesture = if moving {
            shell
                .editor
                .begin_point_drag()
                .then_some(PointGesture::Move(doc(start)))
        } else {
            Some(PointGesture::Box(start))
        };
    }

    let Some(gesture) = shell.ui.point_gesture else {
        return;
    };
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    match gesture {
        PointGesture::Move(last) => {
            // Shift keeps the move on a horizontal or vertical line through where it began
            let (from, dead) = (shell.ui.point_drag_from, AXIS_DEAD_ZONE_PX / zoom);
            let raw = shell.ui.axis_lock.apply(from, doc(pos), mods.shift, dead);
            let now = do_snap(shell, raw);
            let now = shell.ui.axis_lock.apply(from, now, mods.shift, dead);
            shell.editor.drag_points(now - last);
            shell.ui.point_gesture = Some(PointGesture::Move(now));
        }
        PointGesture::Box(start) if response.drag_stopped() => {
            // a box picks the shapes it touches; with Alt, only the points inside it
            if mods.alt {
                shell.editor.select_points_in(doc(start), doc(pos), adding);
            } else {
                shell.editor.select_shapes_touching(doc(start), doc(pos), adding);
            }
        }
        PointGesture::Box(_) => {}
    }
    if response.drag_stopped() || !response.dragged_by(egui::PointerButton::Primary) {
        shell.ui.point_gesture = None;
    }
}

/// How close, in screen pixels, a click must be to a point to pick it.
const POINT_SLOP_PX: f32 = 6.0;

/// How far, in screen pixels, a Shift-drag must go before it picks a horizontal or vertical line.
const AXIS_DEAD_ZONE_PX: f32 = 5.0;

/// Add Point: click a line to add a point on it; drag from an open end to
/// extend the path, or from empty space to start a line, the new point
/// following the pointer.
fn add_point_tool(response: &egui::Response, shell: &mut Shell, to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2) {
    if shell.editor.tool != Tool::AddPoint {
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: Pos2| to_doc(center, zoom, p);
    let slop = POINT_SLOP_PX / zoom;
    if response.clicked_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
        && !shell.editor.insert_point_at(doc(pos), slop)
    {
        shell.editor.set_status(
            fanimate_editor::StatusKind::Info,
            "Click on a line, or drag to draw one",
        );
    }
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(start) = response.ctx.input(|i| i.pointer.press_origin())
        && shell.editor.begin_add_point(doc(start), slop)
    {
        shell.ui.point_gesture = Some(PointGesture::Move(doc(start)));
        shell.ui.point_drag_from = doc(start);
        shell.ui.axis_lock.reset();
    }
    if let Some(PointGesture::Move(last)) = shell.ui.point_gesture
        && let Some(pos) = response.interact_pointer_pos()
    {
        let shift = response.ctx.input(|i| i.modifiers.shift);
        let (from, dead) = (shell.ui.point_drag_from, AXIS_DEAD_ZONE_PX / zoom);
        let raw = shell.ui.axis_lock.apply(from, doc(pos), shift, dead);
        let now = do_snap(shell, raw);
        let now = shell.ui.axis_lock.apply(from, now, shift, dead);
        shell.editor.drag_points(now - last);
        shell.ui.point_gesture = Some(PointGesture::Move(now));
    }
    if response.drag_stopped() || (shell.editor.is_adding_point() && !response.dragged()) {
        shell.editor.end_add_point(slop);
        shell.ui.point_gesture = None;
    }
}

/// How close, in screen pixels, a click must be to a bone to pick it.
const BONE_SLOP_PX: f32 = 6.0;

/// Add Bone, Select Bone, Manipulate Bones and Paint Weights.
fn bone_tools(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    let tool = shell.editor.tool;
    if !matches!(
        tool,
        Tool::AddBone
            | Tool::SelectBone
            | Tool::TransformBone
            | Tool::ReparentBone
            | Tool::ManipulateBones
            | Tool::PaintWeights
    ) {
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: Pos2| to_doc(center, zoom, p);
    let slop = BONE_SLOP_PX / zoom;
    let (mods, press_origin) = ctx.input(|i| (i.modifiers, i.pointer.press_origin()));

    // right-clicking a bone picks it, so the menu acts on it
    if response.secondary_clicked()
        && let Some(pos) = response.interact_pointer_pos()
        && let Some(bone) = shell.editor.bone_at(doc(pos), slop)
    {
        shell.editor.select_bone(Some(bone));
    }

    // a click picks a bone (or clears the choice) with any bone tool but Add
    if response.clicked_by(egui::PointerButton::Primary)
        && tool != Tool::AddBone
        && let Some(pos) = response.interact_pointer_pos()
    {
        if tool == Tool::PaintWeights {
            if shell.editor.begin_paint_weights() {
                shell
                    .editor
                    .paint_weights(doc(pos), shell.editor.draw.weight_brush / 2.0, 0.2, mods.alt);
                shell.editor.end_paint_weights();
            }
        } else {
            // Transform Bone keeps the chosen bone where bones meet
            let bone = match tool {
                Tool::TransformBone => shell.editor.transform_bone_at(doc(pos), slop).map(|h| h.0),
                _ => shell.editor.bone_at(doc(pos), slop),
            };
            shell.editor.select_bone(bone);
        }
        return;
    }
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(start) = press_origin.or(response.interact_pointer_pos())
    {
        let at = doc(start);
        match tool {
            Tool::AddBone => {
                shell.editor.begin_add_bone(at);
            }
            Tool::SelectBone => {
                if !shell.editor.begin_bone_edit(at, slop) {
                    let bone = shell.editor.bone_at(at, slop);
                    shell.editor.select_bone(bone);
                    shell.editor.begin_bone_edit(at, slop);
                }
            }
            Tool::TransformBone => {
                shell.editor.begin_transform_bone(at, slop);
            }
            Tool::ReparentBone => {
                shell.editor.begin_reparent(at, slop);
            }
            Tool::ManipulateBones => {
                shell.editor.begin_pose(at, slop, mods.alt);
            }
            _ => {
                shell.editor.begin_paint_weights();
            }
        }
    }
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        if tool == Tool::PaintWeights {
            // per frame, so the brush builds up gently while held
            let amount = (ctx.input(|i| i.stable_dt) * 1.5).min(0.2);
            shell
                .editor
                .paint_weights(doc(pos), shell.editor.draw.weight_brush / 2.0, amount, mods.alt);
            ctx.request_repaint();
        } else if shell.editor.is_dragging_bone() && tool == Tool::TransformBone {
            let step = mods.shift.then_some(shell.snap.angle_step);
            shell.editor.drag_transform_bone(doc(pos), step);
        } else if shell.editor.is_dragging_bone() && tool == Tool::ManipulateBones {
            // snapping would pull the held point away from the pointer
            shell.editor.drag_bone(doc(pos));
        } else if shell.editor.is_dragging_bone() && tool != Tool::ReparentBone {
            let mut tip = do_snap(shell, doc(pos));
            // Shift + AddBone: snap the bone angle to 15° multiples
            if tool == Tool::AddBone
                && mods.shift
                && let Some(joint) = shell.editor.bone_drag_joint()
            {
                let raw_angle = (tip - joint).y.atan2((tip - joint).x);
                let snapped = fanimate_editor::snap::snap_angle(raw_angle, shell.snap.angle_step);
                let len = (tip - joint).length();
                tip = joint + Vec2::new(snapped.cos(), snapped.sin()) * len;
            }
            shell.editor.drag_bone(tip);
        }
    }
    if response.drag_stopped() {
        // Reparent Bone changes nothing until it is let go
        if shell.editor.reparenting().is_some()
            && let Some(pos) = ctx.input(|i| i.pointer.latest_pos())
        {
            shell.editor.finish_reparent(doc(pos), slop);
        }
        shell.editor.end_bone_drag();
        shell.editor.end_paint_weights();
    }
}

/// With Paint Weights, each point of the bound layer as a dot whose
/// strength shows how much it follows the selected bone.
fn weight_overlay(ui: &egui::Ui, shell: &Shell, rect: Rect, to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2) {
    if shell.editor.tool != Tool::PaintWeights {
        return;
    }
    let painter = ui.painter_at(rect);
    let (c, z, p) = (shell.view.center, shell.view.zoom, shell.palette);
    for (pos, w) in shell.editor.bone_weights() {
        let s = to_screen(c, z, pos);
        painter.circle_filled(s, 5.0, p.panel);
        painter.circle_filled(s, 4.0, p.bone.gamma_multiply(w.clamp(0.0, 1.0)));
        painter.circle_stroke(s, 5.0, Stroke::new(1.0, p.bone));
    }
}

/// The Pen: press to add a point, drag before releasing to make it smooth.
fn pen_tool(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    if shell.editor.tool != Tool::Pen {
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: Pos2| to_doc(center, zoom, p);
    let slop = POINT_SLOP_PX / zoom;
    let (pressed, released, origin) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            i.pointer.press_origin(),
        )
    });
    // react to the press itself, not the click, so a drag shapes the curve
    if pressed
        && response.hovered()
        && let Some(at) = origin
    {
        shell.ui.pen_down = shell.editor.pen_down(doc(at), slop);
    }
    if shell.ui.pen_down {
        if response.dragged_by(egui::PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            let snapped = do_snap(shell, doc(pos));
            shell.editor.pen_drag(snapped);
        }
        if released {
            shell.ui.pen_down = false;
            shell.editor.pen_up();
        }
    }
}

/// The Pen path's points and the handles of smooth ones.
fn pen_overlay(ui: &egui::Ui, shell: &Shell, rect: Rect, to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2) {
    if shell.editor.tool != Tool::Pen {
        return;
    }
    let painter = ui.painter_at(rect);
    let (c, z, p) = (shell.view.center, shell.view.zoom, shell.palette);
    for (i, (at, handle)) in shell.editor.pen_points().into_iter().enumerate() {
        let s = to_screen(c, z, at);
        if handle != Vec2::ZERO {
            for h in [at + handle, at - handle] {
                let hs = to_screen(c, z, h);
                painter.line_segment([s, hs], Stroke::new(1.0, p.accent));
                painter.circle_filled(hs, 3.0, p.accent);
            }
        }
        let r = Rect::from_center_size(s, egui::vec2(7.0, 7.0));
        // the first point is filled: clicking it closes the shape
        painter.rect_filled(r, 1.0, if i == 0 { p.accent } else { p.panel });
        painter.rect_stroke(r, 1.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    }
}

/// The point layer's points as small squares, filled when selected, and
/// the selection box being dragged.
fn point_overlay(ui: &egui::Ui, shell: &Shell, rect: Rect, to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2) {
    if !shell.editor.tool.edits_points() {
        return;
    }
    let painter = ui.painter_at(rect);
    let (c, z, p) = (shell.view.center, shell.view.zoom, shell.palette);
    // the points take the colour of their layer's label, like the frame
    let color = shell
        .editor
        .point_layer()
        .and_then(|id| shell.editor.doc.find(id))
        .map_or(p.accent, |l| crate::theme::label_color(l.shown_label()));
    // the shapes chosen, outlined
    let screen = Screen {
        origin: rect.center(),
        center: c,
        zoom: z,
        turn: shell.view.rotation,
    };
    for outline in shell.editor.selected_shape_outlines() {
        handles::paint_outline(&painter, &screen, &outline, Stroke::new(1.5, color));
    }
    for (point, pos) in shell.editor.point_positions() {
        let r = Rect::from_center_size(to_screen(c, z, pos), egui::vec2(7.0, 7.0));
        let selected = shell.editor.points.contains(&point);
        painter.rect_filled(r, 1.0, if selected { color } else { p.panel });
        painter.rect_stroke(
            r,
            1.0,
            Stroke::new(1.0, if selected { p.text } else { color }),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(PointGesture::Box(start)) = shell.ui.point_gesture
        && let Some(now) = ui.ctx().pointer_latest_pos()
    {
        let r = Rect::from_two_pos(start, now);
        painter.rect_filled(r, 0.0, p.accent.gamma_multiply(0.12));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    }
}

/// Paint Bucket and Eyedropper act on the shape clicked. The Eyedropper also
/// reads the colour on screen where there is no shape to take it from (a
/// picture, say); `rect` is the canvas picture.
fn click_tools(
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
    rect: Rect,
    ppp: f32,
) {
    let tool = shell.editor.tool;
    if !matches!(tool, Tool::PaintBucket | Tool::Eyedropper)
        || !response.clicked_by(egui::PointerButton::Primary)
    {
        return;
    }
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let p = to_doc(shell.view.center, shell.view.zoom, pos);
    let slop = HIT_SLOP_PX / shell.view.zoom;
    // on a raster layer the bucket floods pixels: the fill colour, or the line colour with no fill
    if tool == Tool::PaintBucket
        && let Some(group) = shell
            .editor
            .primary()
            .and_then(|l| shell.editor.raster_group_of(l))
    {
        let d = shell.editor.draw;
        match shell.editor.fill_raster_closing(
            group,
            p,
            d.fill.unwrap_or(d.line),
            d.fill_tolerance,
            d.fill_gap,
        ) {
            Ok(0) => shell.editor.set_status(
                fanimate_editor::StatusKind::Info,
                "Nothing to fill there: it is off the page or already that colour",
            ),
            Ok(_) => {}
            Err(e) => shell.editor.set_status(fanimate_editor::StatusKind::Info, e),
        }
        return;
    }
    // the Eyedropper on a raster layer takes the colour of the pixel
    if tool == Tool::Eyedropper
        && let Some(group) = shell
            .editor
            .primary()
            .and_then(|l| shell.editor.raster_group_of(l))
    {
        shell.editor.pick_raster_colour(group, p);
        return;
    }
    let hit = if tool == Tool::PaintBucket {
        shell.editor.paint_at(p, slop) || shell.editor.shape_at(p, slop).is_some()
    } else {
        // a shape gives its exact colours and line width; anything else (an
        // image) gives the colour seen on the canvas
        shell.editor.pick_style_at(p, slop)
            || crate::colour_pick::sample(shell, rect, ppp, pos).is_some_and(|c| {
                shell.editor.use_picked_colour(super::properties::from_color32(c));
                true
            })
    };
    if !hit {
        shell
            .editor
            .set_status(fanimate_editor::StatusKind::Info, "Click on a shape");
    }
}

/// A bone layer's bones as tapered shapes from joint to tip, the selected
/// one in the interaction colour, pinned ones with a square joint. The
/// selected bone's parent is drawn lighter, and a Reparent Bone drag shows
/// the link it would make.
fn bone_overlay(
    painter: &egui::Painter,
    shell: &Shell,
    rig: LayerId,
    to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2,
) {
    let ed = &shell.editor;
    let (c, z, p) = (shell.view.center, shell.view.zoom, shell.palette);
    let selected = ed.selected_bone().filter(|b| b.layer == rig).map(|b| b.bone);
    let parent_of_selected =
        selected.and_then(|i| ed.bone(fanimate_editor::BoneRef { layer: rig, bone: i })?.parent);
    // while a bone is dragged to a new parent: the bone under the pointer that
    // would be the parent, measured on screen
    let dragged = ed.reparenting().filter(|b| b.layer == rig);
    let pointer = painter.ctx().pointer_latest_pos();
    let positions = ed.bone_positions(rig);
    let screen: Vec<(Pos2, Pos2)> = positions
        .iter()
        .map(|(_, joint, tip)| (to_screen(c, z, *joint), to_screen(c, z, *tip)))
        .collect();
    let target = dragged.zip(pointer).and_then(|(b, pos)| {
        let choices = ed.parent_choices(b);
        positions
            .iter()
            .zip(&screen)
            .filter(|((i, _, _), _)| choices.contains(i))
            .map(|((i, _, _), (a, b))| (*i, screen_distance(pos, *a, *b)))
            .filter(|(_, d)| *d <= BONE_SLOP_PX * 2.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    });
    // arrows from a bone to its parent, as Moho shows when bones are being
    // parented: all of them with Reparent Bone, else the picked bone's
    if matches!(ed.tool, Tool::ReparentBone | Tool::SelectBone) {
        for ((i, _, _), (joint, _)) in positions.iter().zip(&screen) {
            let all = ed.tool == Tool::ReparentBone;
            if !all && selected != Some(*i) {
                continue;
            }
            let Some(parent) = ed
                .bone(fanimate_editor::BoneRef { layer: rig, bone: *i })
                .and_then(|b| b.parent)
            else {
                continue;
            };
            let Some(&(pj, pt)) = screen.get(parent) else {
                continue;
            };
            let color = if selected == Some(*i) {
                p.accent_strong
            } else {
                p.text_muted
            };
            if joint.distance(pt) > 6.0 {
                // the bone starts away from its parent's tip: a link between
                parent_arrow(painter, *joint, pt, color);
            } else {
                // joined end to end: a small arrow on the parent, pointing back
                // up the chain
                let back = pj - *joint;
                if back.length() > 24.0 {
                    let dir = back / back.length();
                    arrow_head(painter, *joint + dir * 16.0, dir, 6.0, color);
                }
            }
        }
    }
    for ((i, _, _), (sa, sb)) in positions.iter().zip(&screen) {
        let (i, sa, sb) = (*i, *sa, *sb);
        let color = if selected == Some(i) || dragged.is_some_and(|b| b.bone == i) {
            p.accent
        } else if target == Some(i) {
            p.accent_strong
        } else if parent_of_selected == Some(i) {
            p.accent.gamma_multiply(0.6)
        } else {
            p.bone
        };
        let d = sb - sa;
        let len = d.length();
        if len > 1.0 {
            // a kite: wide near the joint, to a point at the tip
            let n = egui::vec2(-d.y, d.x) / len * (len * 0.12).clamp(3.0, 9.0);
            let m = sa + d * 0.15;
            let width = if target == Some(i) { 2.5 } else { 1.5 };
            painter.add(egui::Shape::convex_polygon(
                vec![sa, m + n, sb, m - n],
                color.gamma_multiply(0.55),
                Stroke::new(width, color),
            ));
        }
        let pinned = ed
            .bone(fanimate_editor::BoneRef { layer: rig, bone: i })
            .is_some_and(|b| b.pinned);
        if pinned {
            let r = Rect::from_center_size(sa, egui::vec2(9.0, 9.0));
            painter.rect_filled(r, 1.0, color);
            painter.rect_stroke(r, 1.0, Stroke::new(1.0, p.bg), egui::StrokeKind::Outside);
        } else {
            painter.circle_filled(sa, 4.5, color);
            painter.circle_stroke(sa, 4.5, Stroke::new(1.0, p.bg));
        }
    }

    // what the selected bone's swing stops at: the floor and the body parts
    if selected.is_some() {
        let outline = Stroke::new(1.0, p.bone.gamma_multiply(0.7));
        if let Some(floor) = ed.spring_extra.floor {
            let ends = [0.0, ed.doc.width].map(|x| to_screen(c, z, Vec2::new(x, floor)));
            painter.extend(egui::Shape::dashed_line(&ends, outline, 8.0, 6.0));
        }
        for collider in &ed.spring_extra.colliders {
            let index = ed.skeleton(rig).and_then(|s| s.index_of(collider.bone));
            let Some((_, a, b)) = positions.iter().find(|(i, _, _)| Some(*i) == index) else {
                continue;
            };
            let along = (*b - *a).normalize_or_zero();
            let side = along.perp() * collider.radius;
            for s in [side, -side] {
                painter.line_segment([to_screen(c, z, *a + s), to_screen(c, z, *b + s)], outline);
            }
            // the rounded ends
            for (centre, from) in [(*b, -side), (*a, side)] {
                let arc: Vec<Pos2> = (0..=12)
                    .map(|k| {
                        let turn = Vec2::from_angle(std::f32::consts::PI * k as f32 / 12.0);
                        to_screen(c, z, centre + turn.rotate(from))
                    })
                    .collect();
                painter.add(egui::Shape::line(arc, outline));
            }
        }
    }

    // the link being made: an arrow from the dragged bone's joint to the
    // parent's tip (or to the pointer while there is no parent under it)
    if let Some(b) = dragged
        && let Some(pos) = pointer
        && let Some(&(from, _)) = screen.get(b.bone)
    {
        let end = target.and_then(|t| screen.get(t)).map_or(pos, |(_, tip)| *tip);
        parent_arrow(painter, from, end, p.accent_strong);
        let has_parent = ed.bone(b).is_some_and(|bone| bone.parent.is_some());
        let text = match target.and_then(|t| ed.bone(fanimate_editor::BoneRef { layer: rig, bone: t })) {
            Some(parent) => format!("Parent: {}", parent.name),
            None if has_parent => "Release on empty space for no parent".to_owned(),
            None => "Drop on the parent bone".to_owned(),
        };
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), p.text);
        let at = pos + egui::vec2(14.0, 14.0);
        painter.rect_filled(
            Rect::from_min_size(at, galley.size()).expand2(egui::vec2(5.0, 3.0)),
            3.0,
            p.panel,
        );
        painter.galley(at, galley, p.text);
    }
}

/// A dashed link from a bone to its parent, ending in an arrowhead at the parent.
fn parent_arrow(painter: &egui::Painter, from: Pos2, to: Pos2, color: Color32) {
    let d = to - from;
    let len = d.length();
    if len < 1.0 {
        return;
    }
    let dir = d / len;
    painter.extend(egui::Shape::dashed_line(
        &[from, to - dir * 8.0],
        Stroke::new(2.0, color),
        6.0,
        3.0,
    ));
    arrow_head(painter, to, dir, 11.0, color);
}

/// A filled arrowhead with its point at `tip`, pointing along `dir` (a unit vector).
fn arrow_head(painter: &egui::Painter, tip: Pos2, dir: egui::Vec2, size: f32, color: Color32) {
    let side = egui::vec2(-dir.y, dir.x) * size * 0.5;
    let base = tip - dir * size;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, base + side, base - side],
        color,
        Stroke::NONE,
    ));
}

/// How far `p` is from the segment `a` to `b`, in screen points.
fn screen_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * t).distance(p)
}

/// The Transform tool's frame and handles, a rectangle's radius handles,
/// the label beside a dragged handle, and the outline of the shape the
/// pointer is over, which says what a click would choose.
fn selection_overlay(
    ui: &egui::Ui,
    shell: &mut Shell,
    response: &egui::Response,
    screen: &Screen,
    hover: Option<Hit>,
) {
    let tool = shell.editor.tool;
    if !matches!(tool, Tool::TransformLayer | Tool::SelectPoints) {
        shell.ui.hover = None;
        return;
    }
    let painter = ui.painter_at(response.rect);
    let p = shell.palette;

    // the outline of what a click would choose
    let busy = shell.ui.handle_gesture.is_some()
        || shell.ui.point_gesture.is_some()
        || shell.ui.drag_origin.is_some()
        || shell.editor.playing;
    let pointer = response.hover_pos().filter(|_| !busy && hover.is_none());
    if let Some(outline) = hover_outline(shell, screen, pointer) {
        handles::paint_outline(&painter, screen, &outline, Stroke::new(1.0, p.text_muted));
    }

    if let Some(frame) = shell.ui.frame.clone() {
        handles::paint_frame(&painter, shell, screen, &frame, hover);
    }
    if let Some(target) = shell.editor.radius_target() {
        handles::paint_radius(&painter, shell, screen, &target, hover);
    }
    if shell.ui.handle_gesture.is_some()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        handles::paint_readout(&painter, shell, pos);
    }
}

/// The outline of the shape under `pointer`, kept between frames: it is only
/// worked out again when the pointer, the document, the frame or the view
/// has changed, so hovering costs nothing while the mouse is still.
fn hover_outline(
    shell: &mut Shell,
    screen: &Screen,
    pointer: Option<Pos2>,
) -> Option<Vec<(Vec<Vec2>, bool)>> {
    let Some(pos) = pointer else {
        shell.ui.hover = None;
        return None;
    };
    let key = (
        pos,
        shell.editor.revision(),
        shell.editor.current_frame(),
        screen.zoom.to_bits(),
        screen.center.x.to_bits() ^ screen.center.y.to_bits().rotate_left(7),
    );
    if let Some(cache) = &shell.ui.hover
        && cache.key == key
    {
        return (!cache.outline.is_empty()).then(|| cache.outline.clone());
    }
    let hit = shell.editor.shape_at(screen.doc(pos), HIT_SLOP_PX / screen.zoom);
    let outline = hit.map_or_else(Vec::new, |(layer, index)| {
        shell.editor.shape_outline(layer, index)
    });
    shell.ui.hover = Some(crate::panels::handles::HoverCache {
        key,
        outline: outline.clone(),
    });
    (!outline.is_empty()).then_some(outline)
}

fn bounds(points: impl Iterator<Item = Vec2>) -> Option<(Vec2, Vec2)> {
    points.fold(None, |acc, q| match acc {
        None => Some((q, q)),
        Some((lo, hi)) => Some((lo.min(q), hi.max(q))),
    })
}

/// Outlines of the selected layers (in each one's label colour, as the
/// Transform tool's frame draws them) and the bones of selected bone layers.
fn overlays(ui: &egui::Ui, shell: &Shell, rect: Rect, to_screen: &impl Fn(Vec2, f32, Vec2) -> Pos2) {
    let ed = &shell.editor;
    if ed.selection.is_empty() {
        return;
    }
    let painter = ui.painter_at(rect);
    let (c, z) = (shell.view.center, shell.view.zoom);

    // the Transform tool draws a frame with handles instead of a bare box
    let outlines = ed.tool != Tool::TransformLayer;
    let items = if outlines {
        evaluate(&ed.doc, ed.frame)
    } else {
        Vec::new()
    };
    let mut drawn = Vec::new();
    for sel in &ed.selection {
        let pts = items
            .iter()
            .filter(|i| ed.doc.is_within(i.layer, *sel))
            .flat_map(|i| {
                i.shape
                    .path
                    .points()
                    .map(move |q| i.transform.transform_point2(q))
            });
        if let Some((lo, hi)) = bounds(pts) {
            let r = Rect::from_two_pos(to_screen(c, z, lo), to_screen(c, z, hi)).expand(3.0);
            let color = ed.doc.find(*sel).map_or(shell.palette.accent, |l| {
                crate::theme::label_color(l.shown_label())
            });
            painter.rect_stroke(r, 2.0, Stroke::new(1.5, color), egui::StrokeKind::Outside);
        }

        // bones of a selected bone layer, or with a bone tool, of the bone
        // layer around the selection
        let rig = match ed.doc.find(*sel).map(|l| &l.kind) {
            Some(LayerKind::Bone { .. }) => Some(*sel),
            _ if ed.tool.group() == fanimate_editor::ToolGroup::Bone => ed.enclosing_rig(*sel),
            _ => None,
        };
        if let Some(rig) = rig
            && !drawn.contains(&rig)
        {
            drawn.push(rig);
            bone_overlay(&painter, shell, rig, to_screen);
        }
    }
}

// ===========================================================================
// Phase E tool interactions
// ===========================================================================

/// Shape tools E: Line, Polygon, Star, Triangle. Drag to preview; release to
/// commit. Scroll wheel adjusts the side/point count while dragging.
fn shape_tools_e(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) -> Option<fanimate_core::Shape> {
    let tool = shell.editor.tool;
    if !matches!(tool, Tool::Line | Tool::Polygon | Tool::Star | Tool::Triangle) {
        shell.ui.shape_drag_e = None;
        return None;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let (mods, scroll, press_origin) =
        ctx.input(|i| (i.modifiers, i.smooth_scroll_delta, i.pointer.press_origin()));

    // Scroll wheel adjusts sides / point count
    if response.hovered() && scroll.y != 0.0 {
        let delta = if scroll.y > 0.0 { 1 } else { -1 };
        if mods.alt && tool == Tool::Star {
            shell.editor.adjust_star_inner(delta as f32 * 0.05);
        } else {
            shell.editor.adjust_shape_sides(delta);
        }
    }

    if response.drag_started_by(egui::PointerButton::Primary) {
        shell.ui.shape_drag_e = press_origin.map(|p| to_doc(center, zoom, p));
    }
    let from = shell.ui.shape_drag_e?;
    let to = do_snap(shell, to_doc(center, zoom, response.interact_pointer_pos()?));
    if response.drag_stopped() {
        shell.ui.shape_drag_e = None;
        shell
            .editor
            .add_drag_shape_e(tool, from, to, mods.shift, mods.alt, zoom);
        return None;
    }
    shell
        .editor
        .drag_shape_e(tool, from, to, mods.shift, mods.alt, zoom)
}

/// Editing tools E: Delete Edge, Magnet, Line Width, Stroke Exposure, Shape Builder.
fn editing_tools_e(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    let tool = shell.editor.tool;
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: egui::Pos2| to_doc(center, zoom, p);
    let slop = POINT_SLOP_PX / zoom;
    let mods = ctx.input(|i| i.modifiers);

    match tool {
        // ---- Delete Edge ----
        Tool::DeleteEdge => {
            if response.clicked_by(egui::PointerButton::Primary)
                && let Some(pos) = response.interact_pointer_pos()
            {
                let p = doc(pos);
                if !shell.editor.delete_edge_at(p, slop * 2.0) {
                    shell.editor.set_status(
                        fanimate_editor::StatusKind::Info,
                        "Click on a line segment to delete it",
                    );
                }
            }
        }

        // ---- Hide Edge ----
        Tool::HideEdge => {
            if response.clicked_by(egui::PointerButton::Primary)
                && let Some(pos) = response.interact_pointer_pos()
            {
                let p = doc(pos);
                if !shell.editor.toggle_edge_at(p, slop * 2.0, mods.alt) {
                    shell.editor.set_status(
                        fanimate_editor::StatusKind::Info,
                        if mods.alt {
                            "Alt+click a hidden segment to show it"
                        } else {
                            "Click on a line segment to hide it"
                        },
                    );
                }
            }
        }

        // ---- Magnet ----
        Tool::Magnet => {
            let radius = shell.editor.draw.width * zoom / 2.0;
            if response.drag_started_by(egui::PointerButton::Primary) {
                shell.editor.checkpoint_magnet();
                shell.ui.magnet_active = true;
            }
            if shell.ui.magnet_active {
                if let Some(pos) = response.interact_pointer_pos() {
                    shell
                        .editor
                        .apply_magnet(doc(pos), shell.editor.draw.width * 3.0, 0.15, mods.alt);
                    ctx.request_repaint();
                }
                if response.drag_stopped() || !response.dragged_by(egui::PointerButton::Primary) {
                    shell.ui.magnet_active = false;
                }
            }
            let _ = radius;
        }

        // ---- Line Width ----
        // press next to a point of a stroke, drag up to widen it, down to
        // narrow it (the point and its width show while hovering and dragging)
        Tool::LineWidth => {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(press) = ctx.input(|i| i.pointer.press_origin())
                && shell.editor.begin_line_width(doc(press), slop * 3.0)
            {
                shell.ui.line_width_press = Some(press.y);
            }
            if let Some(press_y) = shell.ui.line_width_press {
                if let Some(pos) = response.interact_pointer_pos() {
                    // up is positive; in document units, so it scales with the zoom
                    shell.editor.drag_line_width((press_y - pos.y) / zoom);
                    ctx.request_repaint();
                }
                if response.drag_stopped() || !response.dragged_by(egui::PointerButton::Primary) {
                    shell.ui.line_width_press = None;
                    shell.editor.end_line_width();
                }
            }
        }

        // ---- Stroke Exposure ----
        // press on a stroke and drag along it: the end follows the pointer
        // (the start with Alt), and on a later frame it is keyed
        Tool::StrokeExposure => {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(press) = ctx.input(|i| i.pointer.press_origin())
                && shell.editor.begin_exposure(doc(press), slop * 3.0, mods.alt)
            {
                shell.ui.exposure_active = true;
            }
            if shell.ui.exposure_active {
                if let Some(pos) = response.interact_pointer_pos() {
                    shell.editor.drag_exposure(doc(pos));
                    ctx.request_repaint();
                }
                if response.drag_stopped() || !response.dragged_by(egui::PointerButton::Primary) {
                    shell.ui.exposure_active = false;
                    shell.editor.end_exposure();
                }
            }
        }

        // ---- Shape Builder ----
        Tool::ShapeBuilder => {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(start) = ctx.input(|i| i.pointer.press_origin())
            {
                shell.editor.shape_builder = Some(fanimate_editor::ShapeBuilderState {
                    from: doc(start),
                    subtract: mods.alt,
                });
            }
            if response.drag_stopped()
                && let Some(state) = shell.editor.shape_builder.take()
                && let Some(pos) = response.interact_pointer_pos()
            {
                shell
                    .editor
                    .apply_shape_builder(state.from, doc(pos), state.subtract);
            }
            if !response.dragged_by(egui::PointerButton::Primary) {
                shell.editor.shape_builder = None;
            }
        }

        _ => {}
    }
}

/// Curvature tool: click to add smooth/corner points; Esc to finish.
fn curvature_tool(
    ctx: &egui::Context,
    response: &egui::Response,
    shell: &mut Shell,
    to_doc: &impl Fn(Vec2, f32, Pos2) -> Vec2,
) {
    if shell.editor.tool != Tool::Curvature {
        if shell.editor.is_drawing_curvature() {
            shell.editor.cancel_curvature();
        }
        return;
    }
    let (center, zoom) = (shell.view.center, shell.view.zoom);
    let doc = |p: egui::Pos2| to_doc(center, zoom, p);
    let slop = POINT_SLOP_PX / zoom;
    let (pressed, released, mods, origin) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_released(),
            i.modifiers,
            i.pointer.press_origin(),
        )
    });
    if pressed
        && response.hovered()
        && let Some(at) = origin
    {
        shell.ui.curvature_down = shell.editor.curvature_down(doc(at), mods.alt, slop);
    }
    if shell.ui.curvature_down && released {
        shell.ui.curvature_down = false;
        shell.editor.curvature_up();
    }
}

/// The Curvature path's on-canvas points (dots at each committed position).
fn curvature_overlay(
    ui: &egui::Ui,
    shell: &Shell,
    rect: Rect,
    to_screen: &impl Fn(Vec2, f32, Vec2) -> egui::Pos2,
) {
    if shell.editor.tool != Tool::Curvature {
        return;
    }
    let painter = ui.painter_at(rect);
    let (c, z, p) = (shell.view.center, shell.view.zoom, shell.palette);
    for (i, at) in shell.editor.curvature_points().into_iter().enumerate() {
        let s = to_screen(c, z, at);
        let r = Rect::from_center_size(s, egui::vec2(7.0, 7.0));
        painter.rect_filled(r, 1.0, if i == 0 { p.accent } else { p.panel });
        painter.rect_stroke(r, 1.0, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    }
}
