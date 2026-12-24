//! Gradient fills: a shape's fill that changes colour across it.
//!
//! A gradient lives beside a shape's plain fill colour, not in place of it.
//! `style.fill` keeps the one colour that stands for the gradient, so code
//! that can only draw one colour still draws something sensible, and the
//! gradient counts only while the fill is still that colour (see
//! [`Shape::gradient`]). Anything that recolours the shape therefore ends the
//! gradient without having to know about it.
//!
//! Its points are fractions of the shape's box, so a gradient moves and
//! stretches with the shape, through point keys too. Turning and bending are
//! not something a box can follow: [`Gradient::carried`] is for those.

use glam::{Affine2, Vec2};
use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::path::{Path, PathCmd, Shape};

/// The most colour stops a gradient may have.
pub const MAX_STOPS: usize = 32;

/// How far from the shape's box a gradient's points may be, in boxes.
const MAX_REACH: f32 = 1.0e4;

/// The shortest side a box counts as having, so a flat path has one.
const MIN_SIDE: f32 = 1.0e-3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientKind {
    /// The colour changes from `start` to `end`.
    #[default]
    Linear,
    /// The colour changes from the centre (`start`) out to the edge.
    Radial,
}

/// What is drawn before the first stop and after the last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spread {
    /// The end colours go on.
    #[default]
    Pad,
    /// The gradient again, there and back.
    Reflect,
    /// The gradient again from its start.
    Repeat,
}

impl Spread {
    fn is_pad(&self) -> bool {
        *self == Spread::Pad
    }
}

/// A colour and where it is, from 0 (the start) to 1 (the end).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub at: f32,
    pub color: Color,
}

/// A gradient fill. Every point is a fraction of the shape's box: `(0, 0)` is
/// its top left and `(1, 1)` its bottom right.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    pub kind: GradientKind,
    /// Where a linear gradient starts, or the centre of a radial one.
    pub start: Vec2,
    /// Where a linear gradient ends, or a point on a radial one's edge.
    pub end: Vec2,
    /// A linear gradient's colour is the same along the line from `start` to
    /// here. For a radial one it is the end of the second radius, so the edge
    /// can be an ellipse.
    pub side: Vec2,
    /// Where a radial gradient's first colour is, when it is not the centre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<Vec2>,
    #[serde(default, skip_serializing_if = "Spread::is_pad")]
    pub spread: Spread,
    /// Two or more, in order.
    pub stops: Vec<GradientStop>,
    /// The one colour that stands for the gradient. It counts only while the
    /// shape's fill is this colour.
    pub flat: Color,
}

impl Gradient {
    /// Across the box from `start` to `end`, the colour the same at right
    /// angles to that line as measured in the box.
    pub fn linear(start: Vec2, end: Vec2, stops: Vec<GradientStop>) -> Self {
        Self::new(
            GradientKind::Linear,
            start,
            end,
            start + (end - start).perp(),
            stops,
        )
    }

    /// From the middle of the box to its sides, an ellipse when the box is not square.
    pub fn radial(stops: Vec<GradientStop>) -> Self {
        let centre = Vec2::splat(0.5);
        Self::new(
            GradientKind::Radial,
            centre,
            Vec2::new(1.0, 0.5),
            Vec2::new(0.5, 1.0),
            stops,
        )
    }

    pub fn new(kind: GradientKind, start: Vec2, end: Vec2, side: Vec2, stops: Vec<GradientStop>) -> Self {
        let mut g = Self {
            kind,
            start,
            end,
            side,
            focus: None,
            spread: Spread::Pad,
            stops,
            flat: Color::BLACK,
        };
        g.settle();
        g
    }

    /// Work out [`flat`](Self::flat) again, after the stops have changed.
    pub fn settle(&mut self) {
        self.flat = self.average();
    }

    /// The colour of the whole gradient seen from far away: the mean between
    /// the stops, each colour counting as much as it covers.
    fn average(&self) -> Color {
        let (mut rgb, mut alpha, mut covered) = ([0.0f32; 3], 0.0f32, 0.0f32);
        let mut add = |c: Color, w: f32| {
            for (sum, v) in rgb.iter_mut().zip([c.r, c.g, c.b]) {
                *sum += v * c.a * w;
            }
            alpha += c.a * w;
            covered += w;
        };
        if let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) {
            add(first.color, first.at.clamp(0.0, 1.0));
            add(last.color, 1.0 - last.at.clamp(0.0, 1.0));
        }
        for w in self.stops.windows(2) {
            let half = (w[1].at - w[0].at).max(0.0) / 2.0;
            add(w[0].color, half);
            add(w[1].color, half);
        }
        if alpha <= 0.0 || covered <= 0.0 {
            return self
                .stops
                .first()
                .map_or(Color::TRANSPARENT, |s| s.color.with_alpha(0.0));
        }
        Color::rgba(rgb[0] / alpha, rgb[1] / alpha, rgb[2] / alpha, alpha / covered)
    }

    /// The colour at `t`, 0 at the start and 1 at the end, mixed in sRGB.
    /// Where two stops share a place the later one wins.
    pub fn color_at(&self, t: f32) -> Color {
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else {
            return self.flat;
        };
        let t = match self.spread {
            Spread::Pad => t.clamp(0.0, 1.0),
            Spread::Repeat => t.rem_euclid(1.0),
            Spread::Reflect => 1.0 - (t.rem_euclid(2.0) - 1.0).abs(),
        };
        let next = self.stops.partition_point(|s| s.at <= t);
        match (next.checked_sub(1).map(|i| self.stops[i]), self.stops.get(next)) {
            (Some(a), Some(b)) => Color::lerp(a.color, b.color, (t - a.at) / (b.at - a.at)),
            (Some(_), None) => last.color,
            (None, _) => first.color,
        }
    }

    /// Run a linear gradient straight across a shape whose box is `b`, corner
    /// to corner, at `angle` (0 left to right, a quarter turn top to bottom).
    pub fn set_angle(&mut self, angle: f32, b: PathBox) {
        let to_shape = b.to_shape();
        let size = to_shape.matrix2.x_axis.x.abs() * Vec2::X + to_shape.matrix2.y_axis.y.abs() * Vec2::Y;
        let along = Vec2::from_angle(angle);
        let half = along * (along.abs().dot(size) / 2.0);
        let start = to_shape.transform_point2(Vec2::splat(0.5)) - half;
        let to_box = to_shape.inverse();
        self.start = to_box.transform_point2(start);
        self.end = to_box.transform_point2(start + half * 2.0);
        self.side = to_box.transform_point2(start + half.perp());
    }

    /// The way a linear gradient's colours change, as an angle in the space
    /// of a shape whose box is `b`.
    pub fn angle(&self, b: PathBox) -> f32 {
        let m = (b.to_shape() * self.frame()).matrix2;
        let across = m.y_axis.perp();
        if m.x_axis.dot(across) < 0.0 {
            (-across).to_angle()
        } else {
            across.to_angle()
        }
    }

    /// Set where the gradient starts and ends, in a shape whose box is `b`: a
    /// linear one changes at right angles to that line, a radial one is as
    /// oval as the box.
    pub fn set_line(&mut self, start: Vec2, end: Vec2, b: PathBox) {
        (self.start, self.end) = (start, end);
        self.side = match self.kind {
            GradientKind::Radial => start + (end - start).perp(),
            GradientKind::Linear => {
                let m = b.to_shape();
                start
                    + m.inverse()
                        .transform_vector2(m.transform_vector2(end - start).perp())
            }
        };
    }

    /// The gradient's own space to its shape's box: a linear one runs from
    /// x 0 to x 1, and a radial one is the circle of radius 1 about the origin.
    pub fn frame(&self) -> Affine2 {
        Affine2::from_cols(self.end - self.start, self.side - self.start, self.start)
    }

    /// The focus in the gradient's own space, within the circle. The centre
    /// when there is none.
    pub fn focus_in_frame(&self) -> Vec2 {
        let (Some(focus), GradientKind::Radial) = (self.focus, self.kind) else {
            return Vec2::ZERO;
        };
        let f = self.frame().inverse().transform_point2(focus);
        // on the edge the colours would run in a wedge with nothing outside it
        if f.is_finite() {
            f.clamp_length_max(0.99)
        } else {
            Vec2::ZERO
        }
    }

    /// The same gradient for artwork moved by `by` from `from` to `to`, the
    /// boxes of its path before and after: it turns, shears and flips with
    /// it. Unchanged when the box already says it all or nothing usable is left.
    pub fn carried(&self, by: Affine2, from: PathBox, to: PathBox) -> Self {
        let m = to.to_shape().inverse() * by * from.to_shape();
        let mut out = self.clone();
        for p in [&mut out.start, &mut out.end, &mut out.side]
            .into_iter()
            .chain(out.focus.as_mut())
        {
            *p = m.transform_point2(*p);
        }
        if out.usable_points() && !m.abs_diff_eq(Affine2::IDENTITY, 1.0e-4) {
            out
        } else {
            self.clone()
        }
    }

    fn usable_points(&self) -> bool {
        [self.start, self.end, self.side]
            .into_iter()
            .chain(self.focus)
            .all(|p| p.is_finite() && p.abs().max_element() <= MAX_REACH)
    }

    /// What is wrong with it, in words that finish "the gradient …".
    pub fn problem(&self) -> Option<&'static str> {
        let number = |c: &Color| [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite());
        if !self.usable_points() {
            Some("has points that are not usable numbers")
        } else if self.stops.iter().any(|s| !s.at.is_finite() || !number(&s.color)) || !number(&self.flat) {
            Some("has stops that are not numbers")
        } else if self.stops.len() < 2 {
            Some("needs two colours or more")
        } else if self.stops.len() > MAX_STOPS {
            Some("has more than 32 colours")
        } else if self.stops.iter().any(|s| !(0.0..=1.0).contains(&s.at))
            || self.stops.windows(2).any(|w| w[0].at > w[1].at)
        {
            Some("has stops out of order or outside 0 to 1")
        } else {
            None
        }
    }

    /// This gradient put right, or `None` when too little of it is usable.
    /// `flat` stays as it is, so the shape still counts it.
    pub fn repaired(&self) -> Option<Self> {
        let mut g = self.clone();
        let number = |c: &Color| [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite());
        g.stops.retain(|s| s.at.is_finite() && number(&s.color));
        for s in &mut g.stops {
            s.at = s.at.clamp(0.0, 1.0);
        }
        g.stops.sort_by(|a, b| a.at.total_cmp(&b.at));
        thin_stops(&mut g.stops);
        g.problem().is_none().then_some(g)
    }
}

/// Keep at most [`MAX_STOPS`] stops: the first, the last, and an even choice between.
pub fn thin_stops(stops: &mut Vec<GradientStop>) {
    let n = stops.len();
    if n > MAX_STOPS {
        *stops = (0..MAX_STOPS)
            .map(|i| stops[i * (n - 1) / (MAX_STOPS - 1)])
            .collect();
    }
}

/// The smallest upright box around a path's outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathBox {
    pub min: Vec2,
    pub max: Vec2,
}

impl PathBox {
    /// Fractions of the box to the shape's space.
    pub fn to_shape(self) -> Affine2 {
        let size = (self.max - self.min).max(Vec2::splat(MIN_SIDE));
        Affine2::from_scale_angle_translation(size, 0.0, self.min)
    }
}

impl Path {
    /// The smallest upright box around the outline, curves by where they
    /// actually go and not their handles. `None` for an empty path or one
    /// with a point that is not a number.
    pub fn tight_box(&self) -> Option<PathBox> {
        let mut found: Option<PathBox> = None;
        let mut add = |p: Vec2| {
            found = Some(match found {
                None => PathBox { min: p, max: p },
                Some(b) => PathBox {
                    min: b.min.min(p),
                    max: b.max.max(p),
                },
            });
        };
        let (mut last, mut start) = (Vec2::ZERO, Vec2::ZERO);
        for cmd in &self.cmds {
            match *cmd {
                PathCmd::MoveTo(p) => {
                    add(p);
                    (last, start) = (p, p);
                }
                PathCmd::LineTo(p) => {
                    add(p);
                    last = p;
                }
                PathCmd::CubicTo(c1, c2, p) => {
                    add(p);
                    for t in turns(last.x, c1.x, c2.x, p.x)
                        .into_iter()
                        .chain(turns(last.y, c1.y, c2.y, p.y))
                        .flatten()
                    {
                        let u = 1.0 - t;
                        add(last * (u * u * u)
                            + c1 * (3.0 * u * u * t)
                            + c2 * (3.0 * u * t * t)
                            + p * (t * t * t));
                    }
                    last = p;
                }
                PathCmd::Close => last = start,
            }
        }
        found.filter(|_| self.is_finite())
    }
}

/// Where one coordinate of a cubic curve turns back, strictly between its ends.
fn turns(p0: f32, p1: f32, p2: f32, p3: f32) -> [Option<f32>; 2] {
    // the derivative, over 3: a t² + b t + c
    let a = p3 - 3.0 * p2 + 3.0 * p1 - p0;
    let b = 2.0 * (p2 - 2.0 * p1 + p0);
    let c = p1 - p0;
    let inside = |t: f32| (t > 0.0 && t < 1.0).then_some(t);
    let d = b * b - 4.0 * a * c;
    if d < 0.0 || !d.is_finite() {
        return [None, None];
    }
    // the form that stays exact when `a` is small beside `b`
    let q = -0.5 * (b + b.signum() * d.sqrt());
    [
        (a != 0.0).then(|| q / a).and_then(inside),
        (q != 0.0).then(|| c / q).and_then(inside),
    ]
}

impl Shape {
    /// The gradient the shape is filled with, when it is: one was set, and
    /// the fill's colour has not been changed or animated since.
    pub fn gradient(&self) -> Option<&Gradient> {
        self.gradient_fill
            .as_ref()
            .filter(|g| self.fill_keys.is_empty() && self.style.fill == Some(g.flat))
    }

    /// Fill the shape with `gradient`, ending any animation of the fill's
    /// colour, or with `None` leave it in the one colour that stood for it.
    pub fn set_gradient(&mut self, gradient: Option<Gradient>) {
        match gradient {
            Some(g) => {
                self.style.fill = Some(g.flat);
                self.fill_keys.clear();
                self.gradient_fill = Some(g);
            }
            None => self.gradient_fill = None,
        }
    }

    /// The gradient with the way from its own space (see [`Gradient::frame`])
    /// to the shape's.
    pub fn placed_gradient(&self) -> Option<(&Gradient, Affine2)> {
        let g = self.gradient()?;
        Some((g, self.path.tight_box()?.to_shape() * g.frame()))
    }

    /// Give the shape another outline that covers part of the same artwork
    /// (a cut or a join), with the gradient staying where it is on the canvas.
    pub fn recut(&mut self, path: Path) {
        self.carry_gradient(&path, Affine2::IDENTITY);
        self.path = path;
    }

    /// Bring the gradient along to `path`, where moving by `by` takes the
    /// artwork. For changes the path's box cannot show, before the path is set.
    pub fn carry_gradient(&mut self, path: &Path, by: Affine2) {
        if self.gradient_fill.is_none() {
            return;
        }
        if let (Some(from), Some(to), Some(g)) =
            (self.path.tight_box(), path.tight_box(), &mut self.gradient_fill)
        {
            *g = g.carried(by, from, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::Style;

    fn stops(colors: &[(f32, Color)]) -> Vec<GradientStop> {
        colors
            .iter()
            .map(|&(at, color)| GradientStop { at, color })
            .collect()
    }

    fn black_to_white() -> Gradient {
        Gradient::linear(
            Vec2::ZERO,
            Vec2::new(1.0, 0.0),
            stops(&[(0.0, Color::BLACK), (1.0, Color::WHITE)]),
        )
    }

    fn square() -> Shape {
        let mut s = Shape::new(
            "s",
            Path::rect(Vec2::new(10.0, 20.0), Vec2::new(100.0, 50.0), 0.0),
            Style::fill(Color::BLACK),
        );
        s.set_gradient(Some(black_to_white()));
        s
    }

    /// How far along its gradient the shape's point `p` is.
    fn along(s: &Shape, p: Vec2) -> f32 {
        s.placed_gradient()
            .expect("has a gradient")
            .1
            .inverse()
            .transform_point2(p)
            .x
    }

    #[test]
    fn a_colour_change_or_colour_keys_end_the_gradient_and_the_flat_colour_stands_for_it() {
        let mut s = square();
        assert!((s.style.fill.unwrap().r - 0.5).abs() < 1e-6);
        assert!(s.gradient().is_some());
        s.style.fill = Some(Color::rgb(1.0, 0.0, 0.0));
        assert!(s.gradient().is_none());
        let mut s = square();
        s.fill_keys = vec![crate::Key {
            frame: 0,
            value: s.style.fill.unwrap(),
            interp: Default::default(),
        }];
        assert!(s.gradient().is_none());
        // setting it again ends the colour's animation
        s.set_gradient(Some(black_to_white()));
        assert!(s.gradient().is_some() && s.fill_keys.is_empty());
        s.set_gradient(None);
        assert!(s.gradient().is_none() && s.style.fill.is_some());
    }

    #[test]
    fn the_flat_colour_counts_each_colour_by_how_much_it_covers() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let g = Gradient::radial(stops(&[(0.0, red), (0.5, red), (0.5, blue), (1.0, blue)]));
        assert!((g.flat.r - 0.5).abs() < 1e-6 && (g.flat.b - 0.5).abs() < 1e-6);
        // a colour that cannot be seen does not tint it
        let g = Gradient::radial(stops(&[(0.0, red), (1.0, Color::rgba(0.0, 0.0, 0.0, 0.0))]));
        assert_eq!((g.flat.r, g.flat.a), (1.0, 0.5));
    }

    #[test]
    fn colours_mix_between_stops_and_spread_past_the_ends() {
        let mut g = black_to_white();
        assert_eq!(g.color_at(0.25).r, 0.25);
        assert_eq!((g.color_at(-1.0).r, g.color_at(3.0).r), (0.0, 1.0));
        g.spread = Spread::Repeat;
        assert_eq!(g.color_at(1.25).r, 0.25);
        g.spread = Spread::Reflect;
        assert_eq!((g.color_at(1.25).r, g.color_at(-0.25).r), (0.75, 0.25));
    }

    #[test]
    fn the_box_follows_the_curve_and_not_its_handles() {
        let p = Path::new().move_to(Vec2::ZERO).cubic_to(
            Vec2::new(0.0, 40.0),
            Vec2::new(100.0, 40.0),
            Vec2::new(100.0, 0.0),
        );
        let b = p.tight_box().unwrap();
        assert!(b.max.abs_diff_eq(Vec2::new(100.0, 30.0), 1e-3), "{b:?}");
        let c = Path::circle(Vec2::new(5.0, 5.0), 5.0).tight_box().unwrap();
        assert!(c.min.abs_diff_eq(Vec2::ZERO, 1e-3) && c.max.abs_diff_eq(Vec2::splat(10.0), 1e-3));
        assert!(Path::new().tight_box().is_none());
        assert!(Path::new().move_to(Vec2::NAN).tight_box().is_none());
        // a flat line still has a box that can be divided by
        let line = Path::line(Vec2::ZERO, Vec2::new(9.0, 0.0)).tight_box().unwrap();
        assert!(line.to_shape().inverse().is_finite());
    }

    #[test]
    fn it_moves_stretches_and_turns_with_the_shape() {
        let mut s = square();
        assert!((along(&s, Vec2::new(60.0, 40.0)) - 0.5).abs() < 1e-5);
        for t in [
            Affine2::from_translation(Vec2::new(500.0, -20.0)),
            Affine2::from_scale(Vec2::new(2.0, 0.5)),
            Affine2::from_angle(0.7),
            Affine2::from_scale(Vec2::new(-1.0, 1.0)),
        ] {
            let ends = [Vec2::new(10.0, 40.0), Vec2::new(85.0, 40.0)];
            let before = ends.map(|p| along(&s, p));
            let mut moved = s.clone();
            moved.transform(t);
            for (p, b) in ends.iter().zip(before) {
                let after = along(&moved, t.transform_point2(*p));
                assert!((after - b).abs() < 1e-3, "{t:?}: {after} vs {b}");
            }
        }
        // cutting half of it off leaves the rest coloured as it was
        s.recut(Path::rect(Vec2::new(60.0, 20.0), Vec2::new(50.0, 50.0), 0.0));
        assert!((along(&s, Vec2::new(60.0, 40.0)) - 0.5).abs() < 1e-5);
        assert!((along(&s, Vec2::new(110.0, 40.0)) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn an_angle_is_the_way_the_colours_run_on_the_shape() {
        let s = square();
        let b = s.path.tight_box().unwrap();
        let mut g = black_to_white();
        for degrees in [0.0f32, 30.0, 90.0, 135.0, -120.0] {
            g.set_angle(degrees.to_radians(), b);
            assert!((g.angle(b).to_degrees() - degrees).abs() < 1e-2, "{degrees}");
            // the far corner that way is the end
            let ends = g.frame().inverse() * b.to_shape().inverse();
            let far = [
                b.min,
                b.max,
                Vec2::new(b.min.x, b.max.y),
                Vec2::new(b.max.x, b.min.y),
            ]
            .map(|p| ends.transform_point2(p).x)
            .into_iter()
            .fold(0.0, f32::max);
            assert!((far - 1.0).abs() < 1e-4, "{degrees}: {far}");
        }
        g.set_line(Vec2::ZERO, Vec2::ONE, b);
        assert!((g.angle(b) - Vec2::new(100.0, 50.0).to_angle()).abs() < 1e-4);
    }

    #[test]
    fn a_focus_stays_inside_the_circle() {
        let mut g = Gradient::radial(stops(&[(0.0, Color::BLACK), (1.0, Color::WHITE)]));
        g.focus = Some(Vec2::new(0.75, 0.5));
        assert!(g.focus_in_frame().abs_diff_eq(Vec2::new(0.5, 0.0), 1e-6));
        g.focus = Some(Vec2::new(9.0, 0.5));
        assert!(g.focus_in_frame().length() < 1.0);
    }

    #[test]
    fn damaged_gradients_are_put_right_or_given_up() {
        let good = black_to_white();
        assert!(good.problem().is_none());
        let mut g = good.clone();
        g.stops = stops(&[(2.0, Color::WHITE), (f32::NAN, Color::BLACK), (0.0, Color::BLACK)]);
        assert!(g.problem().is_some());
        let r = g.repaired().unwrap();
        assert_eq!((r.stops.len(), r.stops[0].at, r.stops[1].at), (2, 0.0, 1.0));
        assert_eq!(r.flat, good.flat, "the shape still counts it");
        g.stops.truncate(2);
        assert!(g.repaired().is_none(), "one colour is no gradient");
        let mut g = good.clone();
        g.end.x = f32::INFINITY;
        assert!(g.problem().is_some() && g.repaired().is_none());
        let mut g = good;
        g.stops = (0..100)
            .map(|i| GradientStop {
                at: i as f32 / 99.0,
                color: Color::BLACK,
            })
            .collect();
        let r = g.repaired().unwrap();
        assert_eq!(r.stops.len(), MAX_STOPS);
        assert_eq!((r.stops[0].at, r.stops[MAX_STOPS - 1].at), (0.0, 1.0));
    }
}
