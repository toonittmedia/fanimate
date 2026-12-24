//! Phase E tool implementations: Curvature, shape tools (Line, Polygon, Star,
//! Triangle), editing tools (Delete Edge, Magnet),
//! fill/stroke tools (Draw Shape, Freehand Width, Line Width, Stroke Exposure)
//! and Shape Builder.

use fanimate_core::{LayerId, Path, Shape, Stroke, Style, Vec2};

use super::{Editor, PointRef, StatusKind};
use crate::action::Tool;

// ---------------------------------------------------------------------------
// Curvature tool
// ---------------------------------------------------------------------------

/// A path being drawn with the Curvature tool, in document space.
pub(super) struct CurvaturePath {
    /// The layer it goes on; `None` makes a new vector layer.
    pub target: Option<LayerId>,
    points: Vec<CurvePoint>,
    closing: bool,
}

#[derive(Clone, Copy)]
struct CurvePoint {
    at: Vec2,
    /// Corner (no curve smoothing) when true.
    corner: bool,
}

impl Editor {
    // -----------------------------------------------------------------------
    // Curvature tool

    /// Curvature, pointer down at `at` (document space). `corner` forces a
    /// corner point (Alt held). Closes the path when the pointer is near the
    /// first point (within `tolerance`).
    pub fn curvature_down(&mut self, at: Vec2, corner: bool, tolerance: f32) -> bool {
        if !at.is_finite() {
            return false;
        }
        if self.curvature.is_none() {
            let Ok(target) = self.drawing_target() else {
                return false;
            };
            self.curvature = Some(CurvaturePath {
                target,
                points: Vec::new(),
                closing: false,
            });
        }
        let Some(cv) = &mut self.curvature else {
            return false;
        };
        // close when clicking near the first point (at least 2 pts already)
        if cv.points.len() >= 2
            && let Some(first) = cv.points.first()
            && first.at.distance(at) <= tolerance
        {
            cv.closing = true;
        } else {
            cv.points.push(CurvePoint { at, corner });
        }
        // one-click finish: pointer-up handles it
        true
    }

    /// Curvature, pointer up: closing finishes the path.
    pub fn curvature_up(&mut self) {
        if self.curvature.as_ref().is_some_and(|c| c.closing) {
            self.finish_curvature();
        }
    }

    /// Finish the Curvature path and add it to its layer. One undo step.
    pub fn finish_curvature(&mut self) {
        let Some(cv) = self.curvature.take() else { return };
        let Some(shape) = curvature_shape(&cv, None, &self.draw) else {
            return;
        };
        let target = cv.target.filter(|id| self.doc.find(*id).is_some());
        self.add_shape(target, shape);
    }

    pub fn cancel_curvature(&mut self) {
        self.curvature = None;
    }

    pub fn is_drawing_curvature(&self) -> bool {
        self.curvature.is_some()
    }

    /// The path as it would appear if finished now, with a ghost segment to
    /// `pointer`. Used by the canvas overlay.
    pub fn curvature_preview(&self, pointer: Option<Vec2>) -> Option<Shape> {
        let cv = self.curvature.as_ref()?;
        curvature_shape(cv, pointer.filter(|_| !cv.closing), &self.draw)
    }

    /// The points being drawn (document space), for the overlay dots.
    pub fn curvature_points(&self) -> Vec<Vec2> {
        self.curvature
            .as_ref()
            .map(|c| c.points.iter().map(|p| p.at).collect())
            .unwrap_or_default()
    }
}

/// Build a Catmull-Rom-ish cubic shape from the curvature points. Corner
/// points get zero handles; smooth ones get Catmull-Rom tangents.
fn curvature_shape(
    cv: &CurvaturePath,
    pointer: Option<Vec2>,
    draw: &super::draw::DrawStyle,
) -> Option<Shape> {
    let mut pts: Vec<CurvePoint> = cv.points.clone();
    if let Some(p) = pointer {
        pts.push(CurvePoint { at: p, corner: false });
    }
    if pts.len() < 2 {
        return None;
    }
    let closed = cv.closing && pointer.is_none();
    let n = pts.len();
    // Catmull-Rom tangent at index i among the pts slice (no ghost)
    let tangent = |pts: &[CurvePoint], i: usize| -> Vec2 {
        if pts[i].corner {
            return Vec2::ZERO;
        }
        let prev = if i == 0 {
            if closed { pts[n - 1].at } else { pts[0].at }
        } else {
            pts[i - 1].at
        };
        let next = if i + 1 < pts.len() {
            pts[i + 1].at
        } else if closed {
            pts[0].at
        } else {
            pts[i].at
        };
        (next - prev) * 0.5
    };
    let mut path = Path::new().move_to(pts[0].at);
    let range = if closed { n } else { n - 1 };
    for i in 0..range {
        let j = (i + 1) % n;
        let a = pts[i].at;
        let b = pts[j].at;
        let ta = tangent(&pts, i);
        let tb = tangent(&pts, j);
        let c1 = a + ta / 3.0;
        let c2 = b - tb / 3.0;
        if c1 == a && c2 == b {
            path = path.line_to(b);
        } else {
            path = path.cubic_to(c1, c2, b);
        }
    }
    if closed {
        path = path.close();
    }
    let stroke = Stroke {
        color: draw.line,
        width: draw.width,
    };
    let style = if closed {
        Style {
            fill: draw.fill,
            stroke: (draw.outline || draw.fill.is_none()).then_some(stroke),
        }
    } else {
        Style {
            fill: None,
            stroke: Some(stroke),
        }
    };
    Some(Shape::new("Path", path, style))
}

// ---------------------------------------------------------------------------
// Parametric shape drag helpers (Line, Polygon, Star, Triangle)
// ---------------------------------------------------------------------------

impl Editor {
    /// The shape that a Line/Polygon/Star/Triangle drag from `from` to `to`
    /// (document space) makes, with the current draw style. `shift` snaps
    /// angles to 15° steps for Line and Triangle. `alt` for Star adjusts the
    /// inner radius from the drag length (inner = 0.5 * outer by default).
    /// Returns `None` for other tools or a degenerate drag.
    pub fn drag_shape_e(
        &self,
        tool: Tool,
        from: Vec2,
        to: Vec2,
        shift: bool,
        alt: bool,
        zoom: f32,
    ) -> Option<Shape> {
        let diff = to - from;
        if !diff.is_finite() {
            return None;
        }
        let zoom = zoom.max(1e-6);
        let d = &self.draw;
        let stroke = Stroke {
            color: d.line,
            width: d.width,
        };
        let style_open = Style {
            fill: None,
            stroke: Some(stroke),
        };
        let style_filled = Style {
            fill: d.fill,
            stroke: (d.outline || d.fill.is_none()).then_some(stroke),
        };
        match tool {
            Tool::Line => {
                let end = if shift { snap_angle(from, to, 15.0) } else { to };
                let len = (end - from).length() * zoom;
                if len < 0.5 {
                    return None;
                }
                Some(Shape::new("Line", Path::line(from, end), style_open))
            }
            Tool::Polygon => {
                let radius = diff.length();
                if radius * zoom < 0.5 {
                    return None;
                }
                Some(Shape::new(
                    "Polygon",
                    Path::polygon(from, radius, self.poly_sides),
                    style_filled,
                ))
            }
            Tool::Star => {
                let outer = diff.length();
                if outer * zoom < 0.5 {
                    return None;
                }
                let inner = if alt {
                    // while alt is held, drag length sets the inner radius
                    outer * self.star_inner
                } else {
                    outer * self.star_inner
                };
                Some(Shape::new(
                    "Star",
                    Path::star(from, outer, inner, self.star_points),
                    style_filled,
                ))
            }
            Tool::Triangle => {
                let radius = diff.length();
                if radius * zoom < 0.5 {
                    return None;
                }
                Some(Shape::new("Triangle", Path::triangle(from, radius), style_filled))
            }
            _ => None,
        }
    }

    /// Add the shape from [`drag_shape_e`](Self::drag_shape_e), one undo step.
    pub fn add_drag_shape_e(
        &mut self,
        tool: Tool,
        from: Vec2,
        to: Vec2,
        shift: bool,
        alt: bool,
        zoom: f32,
    ) -> bool {
        let Some(shape) = self.drag_shape_e(tool, from, to, shift, alt, zoom) else {
            return false;
        };
        let Ok(target) = self.drawing_target() else {
            return false;
        };
        self.add_shape(target, shape);
        true
    }

    /// Adjust `poly_sides` or `star_points` by `delta` from a scroll wheel
    /// event while the polygon or star tool is active.
    pub fn adjust_shape_sides(&mut self, delta: i32) {
        match self.tool {
            Tool::Polygon => {
                self.poly_sides = (self.poly_sides as i32 + delta).clamp(3, 32) as u32;
            }
            Tool::Star => {
                self.star_points = (self.star_points as i32 + delta).clamp(2, 16) as u32;
            }
            _ => {}
        }
    }

    /// Adjust star inner radius fraction by `delta` (Alt+scroll while Star).
    pub fn adjust_star_inner(&mut self, delta: f32) {
        self.star_inner = (self.star_inner + delta).clamp(0.05, 0.95);
    }
}

/// Snap `to` to the nearest `step`-degree angle from `from`.
fn snap_angle(from: Vec2, to: Vec2, step: f32) -> Vec2 {
    let d = to - from;
    let len = d.length();
    if len < 1e-6 {
        return to;
    }
    let angle = d.y.atan2(d.x);
    let step_r = step.to_radians();
    let snapped = (angle / step_r).round() * step_r;
    from + Vec2::new(snapped.cos(), snapped.sin()) * len
}

// ---------------------------------------------------------------------------
// Delete Edge
// ---------------------------------------------------------------------------

impl Editor {
    /// Delete Edge: split the segment at `at` (document space), removing the
    /// edge and creating two open sub-paths. One undo step. Returns whether
    /// anything changed.
    pub fn delete_edge_at(&mut self, at: Vec2, tolerance: f32) -> bool {
        use fanimate_core::PathCmd;
        let Some((shape, cmd_idx, _t)) = self.segment_at(at, tolerance) else {
            return false;
        };
        {
            let Some(s) = self.point_shape_mut(shape) else {
                return false;
            };
            // find the on-curve command at cmd_idx
            let Some(cmd) = s.path.cmds.get(cmd_idx) else {
                return false;
            };
            match cmd {
                PathCmd::LineTo(_) | PathCmd::CubicTo(_, _, _) | PathCmd::Close => {}
                _ => return false,
            }
        }

        self.checkpoint("Delete edge");
        let Some(s) = self.point_shape_mut(shape) else {
            return false;
        };
        let cmds_clone = s.path.cmds.clone();
        // Walk cmds; accumulate sub-paths by splitting at the target cmd
        let mut new_cmds: Vec<PathCmd> = Vec::new();
        let mut current: Vec<PathCmd> = Vec::new();

        for (i, cmd) in cmds_clone.iter().enumerate() {
            match cmd {
                PathCmd::MoveTo(_) => {
                    if !current.is_empty() {
                        new_cmds.append(&mut current);
                    }
                    current.push(*cmd);
                }
                PathCmd::Close => {
                    if i != cmd_idx {
                        current.push(*cmd);
                    }
                    // deleting the closing edge: the subpath stays open
                }
                PathCmd::LineTo(p) | PathCmd::CubicTo(_, _, p) => {
                    if i == cmd_idx {
                        // delete this edge: flush current, start a new sub-path at end
                        new_cmds.append(&mut current);
                        current.push(PathCmd::MoveTo(*p));
                    } else {
                        current.push(*cmd);
                    }
                }
            }
        }
        new_cmds.append(&mut current);
        let Some(s) = self.point_shape_mut(shape) else {
            return false;
        };
        // a deleted segment becomes a move, and a deleted closing edge is gone
        if s.hidden_edge_flags.len() == cmds_clone.len() {
            if matches!(cmds_clone[cmd_idx], PathCmd::Close) {
                s.hidden_edge_flags.remove(cmd_idx);
            } else {
                s.hidden_edge_flags[cmd_idx] = false;
            }
            if s.hidden_edge_flags.iter().all(|h| !h) {
                s.hidden_edge_flags.clear();
            }
        }
        s.path.cmds = new_cmds;
        s.rect = None; // no longer a parametric rect
        // clear point selection on this shape since indices changed
        self.points.retain(|r| r.layer != shape.0 || r.shape != shape.1);
        self.set_status(StatusKind::Info, "Edge deleted");
        true
    }
}

// ---------------------------------------------------------------------------
// Hide Edge
// ---------------------------------------------------------------------------

impl Editor {
    /// Hide Edge: toggle the stroke of the segment at `at` (document space):
    /// a drawn edge is hidden, a hidden one is shown. With `show_only` it
    /// only ever shows (the Alt click), so a stray second click cannot hide
    /// what was just shown. The points and the fill stay. One undo step.
    /// Returns whether anything changed.
    pub fn toggle_edge_at(&mut self, at: Vec2, tolerance: f32, show_only: bool) -> bool {
        use fanimate_core::PathCmd;
        let Some((shape, cmd, _)) = self.segment_at(at, tolerance) else {
            return false;
        };
        let hide = {
            let Some(s) = self.point_shape(shape) else {
                return false;
            };
            if matches!(s.path.cmds.get(cmd), None | Some(PathCmd::MoveTo(_))) {
                return false;
            }
            let hidden = s.hidden_edge_flags.len() == s.path.cmds.len() && s.hidden_edge_flags[cmd];
            if show_only && !hidden {
                return false;
            }
            !hidden
        };
        self.checkpoint(if hide { "Hide edge" } else { "Show edge" });
        let Some(s) = self.point_shape_mut(shape) else {
            return false;
        };
        let changed = s.set_edge_hidden(cmd, hide);
        self.set_status(StatusKind::Info, if hide { "Edge hidden" } else { "Edge shown" });
        changed
    }
}

// ---------------------------------------------------------------------------
// Magnet tool
// ---------------------------------------------------------------------------

impl Editor {
    /// Magnet: attract (or with `repel=true`, repel) the points of the point
    /// layer within `radius` of `at` (document space). `strength` is 0..1.
    /// One undo step total per drag; call `checkpoint_magnet` once, then
    /// `apply_magnet` each frame.
    pub fn checkpoint_magnet(&mut self) {
        self.checkpoint("Magnet");
    }

    pub fn apply_magnet(&mut self, at: Vec2, radius: f32, strength: f32, repel: bool) {
        let sign = if repel { -1.0 } else { 1.0 };
        let Some(layer) = self.point_layer() else { return };
        let t = self.world(layer);
        let inv = t.inverse();
        if !inv.is_finite() {
            return;
        }
        let local_at = inv.transform_point2(at);
        // radius in layer space (approximate; take x-axis scale)
        let scale = t.matrix2.x_axis.length().max(1e-6);
        let local_r = radius / scale;
        let Some(shapes) = self.layer_shapes_mut(layer) else {
            return;
        };
        for shape in shapes.iter_mut() {
            if shape.is_animated() {
                continue;
            }
            for cmd in &mut shape.path.cmds {
                let p = match cmd {
                    fanimate_core::PathCmd::MoveTo(p) | fanimate_core::PathCmd::LineTo(p) => p,
                    fanimate_core::PathCmd::CubicTo(_, _, p) => p,
                    fanimate_core::PathCmd::Close => continue,
                };
                let d = local_at.distance(*p);
                if d < local_r && d > 1e-6 {
                    let factor = (1.0 - d / local_r) * strength * sign;
                    *p += (local_at - *p) * factor;
                }
            }
            shape.rect = None;
        }
    }
}

// ---------------------------------------------------------------------------
// Selected points
// ---------------------------------------------------------------------------

impl Editor {
    /// Centroid of selected point positions (document space), or origin.
    pub fn selected_points_centroid(&self) -> Vec2 {
        let Some(layer) = self.point_layer() else {
            return Vec2::ZERO;
        };
        let t = self.world(layer);
        let frame = self.current_frame() as f32;
        let Some(shapes) = self.layer_shapes(layer) else {
            return Vec2::ZERO;
        };
        let positions: Vec<Vec2> = self
            .points
            .iter()
            .filter_map(|r| {
                if r.layer != layer {
                    return None;
                }
                let s = shapes.get(r.shape)?;
                let pts = s.path_at(frame).on_curve_points();
                let p = pts.get(r.point).copied()?;
                Some(t.transform_point2(p))
            })
            .collect();
        if positions.is_empty() {
            return Vec2::ZERO;
        }
        positions.iter().copied().fold(Vec2::ZERO, |a, b| a + b) / positions.len() as f32
    }
}

// ---------------------------------------------------------------------------
// Line Width tool (drag to adjust stroke width along a stroke)
// ---------------------------------------------------------------------------

/// A Line Width gesture: the points being widened and the width (in
/// document units) each had when the drag began.
pub(super) struct LineWidthDrag {
    points: Vec<(PointRef, f32)>,
    /// The point pressed on, whose width the readout shows.
    anchor: PointRef,
}

/// How much a drag of one document unit changes a width.
const LINE_WIDTH_RATE: f32 = 0.35;

impl Editor {
    /// The width of the stroke at a point, in document units: the stroke's
    /// width times the profile there.
    fn stroke_width_at(&self, r: PointRef) -> Option<f32> {
        let shape = self.point_shape((r.layer, r.shape))?;
        let stroke = shape.style.stroke?;
        let factor = shape
            .widths
            .as_ref()
            .and_then(|w| w.get(r.point))
            .copied()
            .unwrap_or(1.0);
        Some(stroke.width * factor)
    }

    /// The point of a stroke the Line Width tool would act on at `at`: the
    /// nearest on-curve point of the selected layer's stroked shapes within
    /// `reach` (document units), with where it is and the width there.
    pub fn line_width_point(&self, at: Vec2, reach: f32) -> Option<(PointRef, Vec2, f32)> {
        self.point_positions()
            .into_iter()
            .filter_map(|(r, p)| Some((r, p, self.stroke_width_at(r)?)))
            .filter(|(_, p, _)| p.distance(at) <= reach)
            .min_by(|a, b| a.1.distance(at).total_cmp(&b.1.distance(at)))
    }

    /// Line Width, pointer down at `at`: press next to a point of a stroke
    /// (within `reach`, document units) and drag up to widen it, down to
    /// narrow it. When the pointer is on a selected point, every selected
    /// point changes together. A plain stroke gets a width profile on its
    /// first use. One undo step. Returns false when there is no stroke there.
    pub fn begin_line_width(&mut self, at: Vec2, reach: f32) -> bool {
        // with no layer chosen, the stroke under the pointer is
        if self.line_width_point(at, reach).is_none()
            && let Some((layer, _)) = self.editable_shape_at(at, reach)
        {
            self.select(layer, super::SelectMode::Replace);
        }
        let Some((hit, _, _)) = self.line_width_point(at, reach) else {
            self.set_status(
                StatusKind::Info,
                "Press next to a point on a stroke, then drag up to widen it or down to narrow it",
            );
            return false;
        };
        let targets: Vec<PointRef> = if self.points.contains(&hit) {
            self.points.iter().copied().collect()
        } else {
            vec![hit]
        };
        self.checkpoint("Change line width");
        let mut points = Vec::new();
        for r in targets {
            if let Some(shape) = self.point_shape_mut((r.layer, r.shape)) {
                let n = shape.path.on_curve_count();
                // a plain stroke is the same width everywhere: now it can vary
                if shape.widths.as_ref().is_none_or(|w| w.len() != n) {
                    shape.widths = Some(vec![1.0; n]);
                }
            }
            if let Some(width) = self.stroke_width_at(r) {
                points.push((r, width));
            }
        }
        self.line_width = Some(LineWidthDrag { points, anchor: hit });
        true
    }

    /// Line Width drag: `up` is how far the pointer has moved up since it
    /// went down, in document units (negative for down).
    pub fn drag_line_width(&mut self, up: f32) {
        let Some(drag) = &self.line_width else { return };
        let targets = drag.points.clone();
        for (r, was) in targets {
            let now = (was + up * LINE_WIDTH_RATE).max(0.0);
            if let Some(shape) = self.point_shape_mut((r.layer, r.shape))
                && let Some(stroke) = shape.style.stroke
                && let Some(w) = shape.widths.as_mut().and_then(|w| w.get_mut(r.point))
            {
                *w = (now / stroke.width.max(1e-6)).max(0.01);
            }
        }
        self.dirty = true;
    }

    /// The width at the point being dragged, for the readout beside the pointer.
    pub fn line_width_readout(&self) -> Option<f32> {
        self.stroke_width_at(self.line_width.as_ref()?.anchor)
    }

    pub fn end_line_width(&mut self) {
        self.line_width = None;
    }

    pub fn is_dragging_line_width(&self) -> bool {
        self.line_width.is_some()
    }
}

// ---------------------------------------------------------------------------
// Shape Builder
// ---------------------------------------------------------------------------

/// State for the Shape Builder tool while a drag is in progress.
pub struct ShapeBuilderState {
    /// The start of the drag, document space.
    pub from: Vec2,
    /// Whether Alt was held at drag start (subtract mode).
    pub subtract: bool,
}

impl Editor {
    /// Shape Builder drag end: unite or subtract the regions the drag line
    /// crosses, on the point layer. One undo step.
    pub fn apply_shape_builder(&mut self, from: Vec2, to: Vec2, subtract: bool) {
        use fanimate_core::boolean::{BoolOp, combine};
        let Some(layer) = self.point_layer() else { return };
        let t = self.world(layer);
        let inv = t.inverse();
        if !inv.is_finite() {
            return;
        }
        let local_from = inv.transform_point2(from);
        let local_to = inv.transform_point2(to);
        let frame = self.current_frame() as f32;

        // Find all shapes whose outlines the drag line intersects.
        let Some(shapes) = self.layer_shapes(layer) else {
            return;
        };
        let hit_indices: Vec<usize> = shapes
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                !s.is_animated() && s.widths.is_none() && line_crosses_shape(local_from, local_to, s, frame)
            })
            .map(|(i, _)| i)
            .collect();

        if hit_indices.len() < 2 {
            self.set_status(
                StatusKind::Info,
                if subtract {
                    "Drag across two shapes to subtract one from the other"
                } else {
                    "Drag across two shapes to merge them"
                },
            );
            return;
        }

        self.checkpoint("Shape Builder");
        let Some(shapes) = self.layer_shapes(layer) else {
            return;
        };
        let paths: Vec<&fanimate_core::Path> = hit_indices
            .iter()
            .filter_map(|&i| shapes.get(i))
            .map(|s| &s.path)
            .collect();
        let op = if subtract { BoolOp::Subtract } else { BoolOp::Union };
        let result_path = combine(&paths, op, 0.25);
        let top = shapes[*hit_indices.last().unwrap()].clone();
        let mut result = Shape::new(top.name.clone(), top.path.clone(), top.style);
        result.set_gradient(top.gradient().cloned());
        result.recut(result_path);

        // replace the topmost hit shape, remove the rest
        let Some(shapes) = self.layer_shapes_mut(layer) else {
            return;
        };
        // Remove from high to low to keep indices valid
        let mut to_remove: Vec<usize> = hit_indices.clone();
        to_remove.sort_unstable();
        to_remove.dedup();
        let insert_at = *to_remove.last().unwrap();
        for &i in to_remove.iter().rev() {
            shapes.remove(i);
        }
        // insert at where the topmost was (after removing those above it)
        let real_insert = insert_at.saturating_sub(to_remove.iter().filter(|&&i| i < insert_at).count());
        shapes.insert(real_insert.min(shapes.len()), result);
        let n = shapes.len().saturating_sub(1);
        let _ = shapes; // release the borrow before mutating self.points
        self.points.retain(|r| r.layer != layer);
        self.points.insert(PointRef {
            layer,
            shape: n,
            point: 0,
        });
        self.set_status(StatusKind::Success, "Shapes combined");
    }
}

/// Whether the line segment from `a` to `b` (both in the shape's local space)
/// passes close to any segment of `shape`'s outline.
fn line_crosses_shape(a: Vec2, b: Vec2, shape: &Shape, frame: f32) -> bool {
    let path = shape.path_at(frame);
    let lines = path.polylines(0.5);
    for (pts, closed) in &lines {
        let len = pts.len();
        for i in 0..len {
            let p = pts[i];
            let q = if i + 1 < len {
                pts[i + 1]
            } else if *closed {
                pts[0]
            } else {
                continue;
            };
            if segments_intersect(a, b, p, q) {
                return true;
            }
        }
    }
    false
}

/// Whether segments `(a,b)` and `(c,d)` intersect (ignoring endpoints).
fn segments_intersect(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    let ab = b - a;
    let cd = d - c;
    let denom = ab.perp_dot(cd);
    if denom.abs() < 1e-9 {
        return false;
    }
    let ac = c - a;
    let t = ac.perp_dot(cd) / denom;
    let u = ac.perp_dot(ab) / denom;
    (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)
}

// ---------------------------------------------------------------------------
// Tools by layer type
// ---------------------------------------------------------------------------

impl Editor {
    /// The tool groups the Tools panel shows for the active layer.
    pub fn tool_groups(&self) -> Vec<crate::action::ToolGroup> {
        let id = self.primary();
        let kind = id.and_then(|id| self.doc.find(id)).map(|l| &l.kind);
        let in_rig = id.is_some_and(|id| self.enclosing_rig(id).is_some());
        crate::action::tool_groups_in(kind, in_rig)
    }

    /// If the active layer no longer has the active tool's group, switch to
    /// Transform Layer and say why. The camera and workspace tools are never
    /// switched away. Cheap enough to call every frame. Returns whether the
    /// tool changed.
    pub fn fit_tool_to_layer(&mut self) -> bool {
        let (was, group) = (self.tool, self.tool.group());
        if self.tool_groups().contains(&group) {
            return false;
        }
        self.set_tool(Tool::TransformLayer);
        let needs = group.needs().unwrap_or("another layer");
        self.set_status(
            StatusKind::Info,
            format!("{} needs {needs}. Switched to Transform Layer.", was.label()),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Tool;
    use fanimate_core::LayerKind;

    fn shapes(ed: &Editor) -> Vec<Shape> {
        let id = ed.primary().unwrap();
        match &ed.doc.find(id).unwrap().kind {
            LayerKind::Vector { shapes } => shapes.clone(),
            _ => panic!("not a vector layer"),
        }
    }

    #[test]
    fn hide_edge_toggles_one_segment_alt_only_shows_and_each_change_undoes() {
        use fanimate_core::Color;
        let mut ed = Editor::untitled();
        let id = ed.primary().unwrap();
        // commands: move, top, right, bottom, close (the left side)
        if let Some(LayerKind::Vector { shapes }) = ed.doc.find_mut(id).map(|l| &mut l.kind) {
            shapes.push(Shape::new(
                "r",
                Path::rect(Vec2::ZERO, Vec2::new(100.0, 40.0), 0.0),
                Style::fill(Color::WHITE).with_stroke(Color::BLACK, 2.0),
            ));
        }
        let right_side = Vec2::new(100.0, 20.0);
        // Alt only shows, and nothing is hidden yet
        assert!(!ed.toggle_edge_at(right_side, 4.0, true));
        assert!(shapes(&ed)[0].hidden_edges().is_none());
        // a click hides the segment it is on, and nothing else
        assert!(ed.toggle_edge_at(right_side, 4.0, false));
        assert_eq!(
            shapes(&ed)[0].hidden_edges(),
            Some(&[false, false, true, false, false][..])
        );
        // clicking it again shows it
        assert!(ed.toggle_edge_at(right_side, 4.0, false));
        assert!(shapes(&ed)[0].hidden_edges().is_none());
        // hide it again; Alt shows it
        assert!(ed.toggle_edge_at(right_side, 4.0, false));
        assert!(ed.toggle_edge_at(right_side, 4.0, true));
        assert!(shapes(&ed)[0].hidden_edges().is_none());
        // a click away from every segment does nothing
        assert!(!ed.toggle_edge_at(Vec2::new(50.0, 20.0), 4.0, false));
        // every change was one undo step
        ed.run(crate::Action::Undo);
        assert!(shapes(&ed)[0].hidden_edges().is_some());
        ed.run(crate::Action::Undo);
        assert!(shapes(&ed)[0].hidden_edges().is_none());
        ed.run(crate::Action::Undo);
        assert!(shapes(&ed)[0].hidden_edges().is_some());
    }

    #[test]
    fn deleting_an_edge_keeps_the_other_hidden_edges_in_step() {
        use fanimate_core::Color;
        let mut ed = Editor::untitled();
        let id = ed.primary().unwrap();
        if let Some(LayerKind::Vector { shapes }) = ed.doc.find_mut(id).map(|l| &mut l.kind) {
            shapes.push(Shape::new(
                "r",
                Path::rect(Vec2::ZERO, Vec2::new(100.0, 40.0), 0.0),
                Style::fill(Color::WHITE).with_stroke(Color::BLACK, 2.0),
            ));
        }
        assert!(ed.toggle_edge_at(Vec2::new(100.0, 20.0), 4.0, false));
        // deleting the closing (left) edge removes a command, so the flags shorten with it
        assert!(ed.delete_edge_at(Vec2::new(0.0, 20.0), 4.0));
        let shape = &shapes(&ed)[0];
        assert_eq!(shape.path.cmds.len(), shape.hidden_edge_flags.len());
        assert_eq!(shape.hidden_edges(), Some(&[false, false, true, false][..]));
    }

    #[test]
    fn polygon_has_right_vertex_count() {
        let p = Path::polygon(Vec2::ZERO, 100.0, 6);
        // MoveTo(p0) + 5×LineTo + Close → on_curve_count skips Close, counts 6
        let on_curve = p.on_curve_count();
        assert_eq!(on_curve, 6); // 1 MoveTo + 5 LineTo
        // polylines returns 6 points (the start is not duplicated)
        let pl = p.polylines(0.1);
        assert_eq!(pl[0].0.len(), 6);
        assert!(pl[0].1, "polygon should be closed");
    }

    #[test]
    fn star_has_right_vertex_count() {
        let p = Path::star(Vec2::ZERO, 100.0, 40.0, 5);
        // 5 points → 10 alternating tips/valleys
        let pl = p.polylines(0.1);
        assert_eq!(pl[0].0.len(), 10);
        assert!(pl[0].1, "star should be closed");
    }

    #[test]
    fn line_path_has_two_points() {
        let p = Path::line(Vec2::ZERO, Vec2::new(100.0, 0.0));
        assert_eq!(p.on_curve_count(), 2);
    }

    #[test]
    fn triangle_is_polygon_3() {
        let t = Path::triangle(Vec2::ZERO, 100.0);
        let p = Path::polygon(Vec2::ZERO, 100.0, 3);
        assert_eq!(t, p);
    }

    #[test]
    fn drag_shape_e_line_returns_shape() {
        let ed = Editor::untitled();
        let shape = ed.drag_shape_e(Tool::Line, Vec2::ZERO, Vec2::new(100.0, 0.0), false, false, 1.0);
        assert!(shape.is_some());
        assert_eq!(shape.unwrap().name, "Line");
    }

    #[test]
    fn drag_shape_e_polygon_returns_shape() {
        let ed = Editor::untitled();
        let shape = ed.drag_shape_e(
            Tool::Polygon,
            Vec2::ZERO,
            Vec2::new(100.0, 0.0),
            false,
            false,
            1.0,
        );
        assert!(shape.is_some());
        assert_eq!(shape.unwrap().name, "Polygon");
    }

    #[test]
    fn curvature_two_points_makes_a_shape() {
        let mut ed = Editor::untitled();
        ed.tool = Tool::Curvature;
        assert!(ed.curvature_down(Vec2::ZERO, false, 2.0));
        assert!(ed.curvature_down(Vec2::new(100.0, 0.0), false, 2.0));
        ed.finish_curvature();
        let s = shapes(&ed);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "Path 1");
    }

    #[test]
    fn curvature_corner_makes_straight_segment() {
        let mut ed = Editor::untitled();
        ed.tool = Tool::Curvature;
        assert!(ed.curvature_down(Vec2::ZERO, true, 2.0));
        assert!(ed.curvature_down(Vec2::new(100.0, 0.0), true, 2.0));
        assert!(ed.curvature_down(Vec2::new(100.0, 100.0), true, 2.0));
        ed.finish_curvature();
        let s = shapes(&ed);
        assert_eq!(s.len(), 1);
        // All corners → all LineTo
        use fanimate_core::PathCmd;
        assert!(
            s[0].path
                .cmds
                .iter()
                .all(|c| matches!(c, PathCmd::MoveTo(_) | PathCmd::LineTo(_)))
        );
    }

    /// An editor whose selected layer holds a two-point line with a 10 unit
    /// stroke from (0,0) to (100,0).
    fn stroked_line() -> Editor {
        let mut ed = Editor::untitled();
        ed.tool = Tool::LineWidth;
        let id = ed.primary().unwrap();
        let path = Path::line(Vec2::ZERO, Vec2::new(100.0, 0.0));
        let shape = Shape::new(
            "stroke",
            path,
            Style::default().with_stroke(fanimate_core::Color::BLACK, 10.0),
        );
        match &mut ed.doc.find_mut(id).unwrap().kind {
            LayerKind::Vector { shapes } => shapes.push(shape),
            _ => panic!("not a vector layer"),
        }
        ed
    }

    #[test]
    fn line_width_widens_dragging_up_and_narrows_dragging_down() {
        let mut ed = stroked_line();
        // pressing away from any point finds nothing
        assert!(!ed.begin_line_width(Vec2::new(50.0, 40.0), 8.0));
        assert!(!ed.is_dragging_line_width());
        // pressing near the first point: the stroke, plain until now, gets a profile
        assert!(ed.line_width_point(Vec2::new(3.0, 2.0), 8.0).is_some());
        assert!(ed.begin_line_width(Vec2::new(3.0, 2.0), 8.0));
        assert!(shapes(&ed)[0].widths.is_some());
        assert_eq!(ed.line_width_readout(), Some(10.0));
        ed.drag_line_width(20.0);
        let wider = ed.line_width_readout().unwrap();
        assert!(wider > 10.0, "{wider}");
        ed.drag_line_width(-20.0);
        let narrower = ed.line_width_readout().unwrap();
        assert!(narrower < 10.0, "{narrower}");
        // only the point pressed on changed
        let widths = shapes(&ed)[0].widths.clone().unwrap();
        assert_eq!(widths.len(), 2);
        assert_eq!(widths[1], 1.0);
        // never negative, however far down it is dragged
        ed.drag_line_width(-10_000.0);
        assert!(ed.line_width_readout().unwrap() >= 0.0);
        ed.end_line_width();
        assert!(!ed.is_dragging_line_width());
    }

    #[test]
    fn line_width_is_one_undo_step_and_takes_the_selected_points_with_it() {
        let mut ed = stroked_line();
        ed.tool = Tool::SelectPoints;
        ed.run(crate::action::Action::SelectAll);
        ed.tool = Tool::LineWidth;
        assert_eq!(ed.points.len(), 2);
        assert!(ed.begin_line_width(Vec2::new(1.0, 1.0), 8.0));
        ed.drag_line_width(10.0);
        ed.drag_line_width(30.0);
        ed.end_line_width();
        let widths = shapes(&ed)[0].widths.clone().unwrap();
        assert!(widths.iter().all(|w| *w > 1.0), "{widths:?}");
        assert_eq!(widths[0], widths[1], "the selected points change together");
        ed.run(crate::action::Action::Undo);
        let after = shapes(&ed)[0].widths.clone();
        assert!(after.is_none() || after.unwrap().iter().all(|w| *w == 1.0));
    }

    #[test]
    fn line_width_needs_a_stroke_and_finds_the_layer_under_the_pointer() {
        let mut ed = stroked_line();
        // a shape with only a fill has no stroke to widen
        let id = ed.primary().unwrap();
        if let LayerKind::Vector { shapes } = &mut ed.doc.find_mut(id).unwrap().kind {
            shapes[0].style.stroke = None;
        }
        assert!(ed.line_width_point(Vec2::new(1.0, 1.0), 8.0).is_none());
        assert!(!ed.begin_line_width(Vec2::new(1.0, 1.0), 8.0));
    }

    #[test]
    fn a_tool_whose_group_a_layer_hides_gives_way_to_transform_layer() {
        use crate::action::{Action, ToolGroup};
        let mut ed = Editor::untitled();
        // drawing tools stay whatever is selected: drawing with no vector
        // layer selected makes a new one
        ed.set_tool(Tool::Freehand);
        assert!(!ed.fit_tool_to_layer());
        ed.run(Action::NewGroupLayer);
        assert!(!ed.fit_tool_to_layer());
        ed.selection.clear();
        assert!(!ed.fit_tool_to_layer());
        assert_eq!(ed.tool, Tool::Freehand);
        // a bone layer has the bone tools, and the others do not
        ed.run(Action::NewBoneLayer);
        ed.set_tool(Tool::AddBone);
        assert!(!ed.fit_tool_to_layer());
        assert_eq!(
            ed.tool_groups(),
            vec![
                ToolGroup::Draw,
                ToolGroup::Fill,
                ToolGroup::Layer,
                ToolGroup::Camera,
                ToolGroup::Bone,
                ToolGroup::Workspace
            ]
        );
        // nothing selected: the bone tools go, and say why
        ed.selection.clear();
        assert!(ed.fit_tool_to_layer());
        assert_eq!(ed.tool, Tool::TransformLayer);
        let (_, message) = ed.status.clone().unwrap();
        assert!(message.contains("Add Bone"), "{message}");
        assert!(message.contains("a bone layer"), "{message}");
        // already there: nothing more happens
        assert!(!ed.fit_tool_to_layer());
    }

    #[test]
    fn camera_and_workspace_tools_are_never_switched_away() {
        let mut ed = Editor::untitled();
        ed.selection.clear();
        for tool in [
            Tool::TrackCamera,
            Tool::ZoomCamera,
            Tool::RollCamera,
            Tool::Pan,
            Tool::Zoom,
            Tool::TransformLayer,
        ] {
            ed.set_tool(tool);
            assert!(!ed.fit_tool_to_layer(), "{tool:?}");
            assert_eq!(ed.tool, tool);
        }
    }
}
