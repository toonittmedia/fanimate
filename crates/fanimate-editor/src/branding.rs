//! A watermark added to a copy of the project on its way to export. The
//! project itself is never changed.
//!
//! The shipped mark is `assets/branding/watermark.fnm`: one switch layer with
//! a child per colour.

use std::path::PathBuf;

use fanimate_core::{Document, Frame, LayerId, LayerKind, Vec2};
use serde::{Deserialize, Serialize};

use crate::Editor;

const MARK: &[u8] = include_bytes!("../assets/branding/watermark.fnm");

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Watermark {
    #[default]
    None,
    /// The shipped one, by colour.
    Design(usize),
    /// The person's own picture, in the bottom right corner.
    Picture(PathBuf),
}

/// Where the watermark sits and how big it is, all as fractions of the frame,
/// so it holds at any resolution and either way up.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// 0 is the left edge, 1 the right.
    pub x: f32,
    /// 0 is the top, 1 the bottom.
    pub y: f32,
    /// Its width, as a share of the frame's shorter side.
    pub size: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            x: 1.0,
            y: 1.0,
            size: 0.22,
        }
    }
}

impl Place {
    pub const SMALLEST: f32 = 0.05;
    pub const LARGEST: f32 = 0.9;

    /// The space kept between the watermark and the frame's edges.
    pub fn margin(width: f32, height: f32) -> f32 {
        width.min(height) * 0.03
    }
}

fn bundled() -> Result<Document, String> {
    let (doc, _) = fanimate_fnm::load_archive("watermark.fnm", MARK)
        .map_err(|e| format!("the watermark design is damaged: {e}"))?;
    Ok(doc)
}

/// The shipped mark's colours, by name.
pub fn colours() -> Vec<String> {
    let Ok(doc) = bundled() else {
        return Vec::new();
    };
    match doc.layers.first().map(|l| &l.kind) {
        Some(LayerKind::Switch { children, .. }) => children.iter().map(|c| c.name.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The shipped mark in colour `colour`, as a project of its own.
fn design(colour: usize) -> Result<Document, String> {
    let mut doc = bundled()?;
    let layer = doc.layers.first_mut().ok_or("the watermark design is missing")?;
    if let LayerKind::Switch { children, switch } = &mut layer.kind
        && colour < children.len()
    {
        switch.clear();
        let chosen = children.swap_remove(colour);
        *children = vec![chosen];
    }
    layer.visible = true;
    Ok(doc)
}

/// The box layer `id` covers on the page.
fn covered(ed: &Editor, id: LayerId) -> Option<(Vec2, Vec2)> {
    ed.layer_doc_bounds(&[id]).into_iter().next().flatten()
}

/// Size and move layer `id` as `place` says. Gives the size it ends up.
fn put(ed: &mut Editor, id: LayerId, place: Place) -> Vec2 {
    let page = ed.doc.size();
    let margin = Vec2::splat(Place::margin(page.x, page.y));
    let room = (page - margin * 2.0).max(Vec2::splat(1.0));
    let fraction = |v: f32, or: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { or };
    let size = if place.size.is_finite() {
        place.size.clamp(Place::SMALLEST, Place::LARGEST)
    } else {
        Place::default().size
    };
    let Some((lo, hi)) = covered(ed, id) else {
        return Vec2::ZERO;
    };
    let have = (hi - lo).max(Vec2::splat(1e-3));
    let by = (page.min_element() * size / have.x)
        .min(room.x / have.x)
        .min(room.y / have.y);
    if let Some(layer) = ed.doc.find_mut(id) {
        layer.transform.scale.base *= by;
    }
    let Some((lo, hi)) = covered(ed, id) else {
        return Vec2::ZERO;
    };
    let now = hi - lo;
    let at = Vec2::new(fraction(place.x, 1.0), fraction(place.y, 1.0));
    let target = margin + (room - now).max(Vec2::ZERO) * at;
    if let Some(layer) = ed.doc.find_mut(id) {
        layer.transform.position.base += target - lo;
    }
    now
}

/// Hold the mark still when the camera moves.
fn pin(ed: &mut Editor, id: LayerId) {
    if !ed.doc.camera.is_default() {
        ed.selection = vec![id];
        ed.pin_to_screen();
    }
}

/// `doc` as it is to be exported over frames `start..=end`, with the watermark
/// on every one of them, and how big the watermark came out.
pub fn mark(
    doc: &Document,
    choice: &Watermark,
    place: Place,
    start: Frame,
    end: Frame,
) -> Result<(Document, Vec2), String> {
    let mut doc = doc.clone();
    doc.start = start;
    doc.end = end.max(start);
    let last = doc.end;
    let mut ed = Editor::new(doc);
    let mut size = Vec2::ZERO;
    match choice {
        Watermark::None => {}
        Watermark::Design(colour) => {
            let source = design(*colour)?;
            ed.go_to(start);
            let id = ed.add_clip(&source, "Watermark")?;
            if let Some(mut clip) = ed.doc.find(id).and_then(|l| l.clip) {
                // one settled frame, held: a mark should not animate again
                // every few seconds
                clip.start = start.max(1);
                clip.length = (last - clip.start + 1).max(1);
                clip.first += clip.cycle / 2;
                clip.cycle = 1;
                ed.set_clip(id, clip);
            }
            // add_clip grows the timeline to hold one pass, which this is not
            ed.doc.end = last;
            ed.go_to(start);
            size = put(&mut ed, id, place);
            pin(&mut ed, id);
        }
        Watermark::Picture(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("the watermark could not be read: {e}"))?;
            ed.selection.clear();
            let id = ed.import_picture("Watermark", bytes)?;
            size = put(&mut ed, id, place);
            pin(&mut ed, id);
        }
    }
    Ok((ed.doc, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Document {
        let mut doc = Document::new("p", 640.0, 360.0, 24.0);
        doc.end = 48;
        doc
    }

    #[test]
    fn the_shipped_mark_covers_every_frame_and_adds_none() {
        assert!(!colours().is_empty());
        let place = Place::default();
        let (out, _) = mark(&project(), &Watermark::Design(0), place, 1, 48).unwrap();
        assert_eq!(out.end, 48);
        let clip = out.layers[0].clip.unwrap();
        assert_eq!((clip.start, clip.length, clip.cycle), (1, 48, 1));
        let found = fanimate_fnm::validate(&out);
        // a held frame keeps keys past the end, which is only worth a warning
        let errors = |i: &fanimate_fnm::Issue| i.severity == fanimate_fnm::Severity::Error;
        assert!(!found.issues.iter().any(errors), "{found:?}");
        let (plain, size) = mark(&project(), &Watermark::None, place, 1, 48).unwrap();
        assert!(plain.layers.is_empty() && plain.end == 48 && size == Vec2::ZERO);
    }

    #[test]
    fn the_mark_keeps_its_place_and_share_of_any_frame() {
        for (width, height) in [(1920.0, 1080.0), (640.0, 360.0), (1080.0, 1920.0)] {
            for (x, y) in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.5)] {
                let mut doc = Document::new("p", width, height, 24.0);
                doc.end = 24;
                let place = Place { x, y, size: 0.25 };
                let (out, size) = mark(&doc, &Watermark::Design(0), place, 1, 24).unwrap();
                let short = f32::min(width, height);
                assert!((size.x - short * 0.25).abs() < 0.5, "{width}x{height}: {size}");
                let mut ed = Editor::new(out);
                ed.go_to(1);
                let id = ed.doc.layers[0].id;
                let (lo, hi) = covered(&ed, id).unwrap();
                let margin = Vec2::splat(Place::margin(width, height));
                let target = margin + (Vec2::new(width, height) - margin * 2.0 - size) * Vec2::new(x, y);
                assert!((lo - target).abs().max_element() < 0.5, "{lo} {target}");
                assert!(hi.x <= width && hi.y <= height);
            }
        }
    }
}
