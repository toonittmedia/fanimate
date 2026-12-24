//! Gradient fills in the vector exports.

use std::collections::HashMap;
use std::fmt::Write;

use fanimate_core::eval::DrawItem;
use fanimate_core::{Affine2, Color, Gradient, GradientKind, Spread, Vec2};

use crate::svg::{num, paint};

/// What an item is filled with, as an exporter should write it.
pub(crate) enum Fill<'a> {
    Color(Color),
    /// A gradient, with the way from its own space (see `Gradient::frame`) to
    /// the canvas, which can be undone.
    Gradient(&'a Gradient, Affine2),
}

/// The fill of `item`, when it has one.
pub(crate) fn fill_of<'a>(item: &'a DrawItem<'_>) -> Option<Fill<'a>> {
    let flat = item.shape.style.fill?;
    let Some((g, frame)) = item.shape.placed_gradient() else {
        return Some(Fill::Color(flat));
    };
    let m = item.transform * frame;
    Some(if m.inverse().is_finite() {
        Fill::Gradient(g, m)
    } else {
        Fill::Color(g.color_at(1.0))
    })
}

impl Fill<'_> {
    /// Whether any of it can be seen through at `opacity`.
    pub(crate) fn is_translucent(&self, opacity: f32) -> bool {
        match self {
            Fill::Color(c) => c.a * opacity < 0.999,
            Fill::Gradient(g, _) => g.stops.iter().any(|s| s.color.a * opacity < 0.999),
        }
    }
}

/// The gradients an SVG file refers to, each written once.
#[derive(Default)]
pub(crate) struct Defs {
    ids: HashMap<String, usize>,
    out: String,
}

impl Defs {
    /// The `url(#...)` of `g` placed by `m`.
    pub(crate) fn add(&mut self, g: &Gradient, m: Affine2) -> String {
        let mut body = String::new();
        let (tag, place) = match g.kind {
            GradientKind::Linear => ("linearGradient", "x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\"".to_owned()),
            GradientKind::Radial => {
                let f = g.focus_in_frame();
                let focus = if f == Vec2::ZERO {
                    String::new()
                } else {
                    format!(" fx=\"{}\" fy=\"{}\"", num(f.x), num(f.y))
                };
                ("radialGradient", format!("cx=\"0\" cy=\"0\" r=\"1\"{focus}"))
            }
        };
        let spread = match g.spread {
            Spread::Pad => "",
            Spread::Reflect => " spreadMethod=\"reflect\"",
            Spread::Repeat => " spreadMethod=\"repeat\"",
        };
        let m = m.to_cols_array().map(num).join(" ");
        let _ = write!(
            body,
            " gradientUnits=\"userSpaceOnUse\" {place}{spread} gradientTransform=\"matrix({m})\">"
        );
        for s in &g.stops {
            let _ = write!(
                body,
                "<stop offset=\"{}\"{}/>",
                num(s.at),
                paint("stop", s.color, 1.0).replacen("stop=", "stop-color=", 1)
            );
        }
        let next = self.ids.len() + 1;
        let id = *self.ids.entry(format!("{tag}{body}")).or_insert(next);
        if id == next {
            let _ = writeln!(self.out, "<{tag} id=\"g{id}\"{body}</{tag}>");
        }
        format!("url(#g{id})")
    }

    /// The `<defs>` element, or nothing when no gradient was used.
    pub(crate) fn element(&self) -> String {
        if self.out.is_empty() {
            String::new()
        } else {
            format!("<defs>\n{}</defs>\n", self.out)
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.out.len()
    }
}
