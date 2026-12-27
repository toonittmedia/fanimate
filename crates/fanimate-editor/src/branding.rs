//! Outros and watermarks added to a copy of the project on its way to export.
//! The project itself is never changed.
//!
//! The designs come from `assets/branding/outro.fnm`: a switch layer with one
//! child per design. A design that is itself a switch has a child per colour.

use std::path::PathBuf;

use fanimate_core::{Document, Frame, Layer, LayerId, LayerKind};

use crate::Editor;

const DESIGNS: &[u8] = include_bytes!("../assets/branding/outro.fnm");

/// Where a design goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Plays after the last frame.
    After,
    /// Plays over the last seconds.
    Over,
    /// Stays in a corner for the whole video.
    Always,
}

#[derive(Clone, Debug)]
pub struct Design {
    pub name: String,
    pub placement: Placement,
    /// Colour variants; empty when there is only one.
    pub colours: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Outro {
    #[default]
    None,
    /// A shipped design and its colour, both by index.
    Design(usize, usize),
    /// Another project, played after the last frame.
    Project(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Watermark {
    #[default]
    None,
    /// The shipped one, by colour.
    Design(usize),
    /// The person's own picture, in the bottom right corner.
    Picture(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Branding {
    pub outro: Outro,
    pub watermark: Watermark,
}

impl Branding {
    pub fn is_none(&self) -> bool {
        self.outro == Outro::None && self.watermark == Watermark::None
    }
}

/// The bundled file and its designs, bottom child first.
fn bundled() -> Result<(Document, Vec<Layer>), String> {
    let (doc, _) = fanimate_fnm::load_archive("outro.fnm", DESIGNS)
        .map_err(|e| format!("the designs are damaged: {e}"))?;
    let designs = doc
        .layers
        .iter()
        .find(|l| l.name.starts_with("OUTRO"))
        .and_then(|l| l.kind.children())
        .ok_or("the designs are missing")?
        .clone();
    Ok((doc, designs))
}

/// A design's name without the number it is filed under.
fn plain(name: &str) -> String {
    name.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ')
        .to_owned()
}

fn placement(name: &str) -> Placement {
    if plain(name) == "Watermark" {
        return Placement::Always;
    }
    match name.split(' ').next().and_then(|n| n.parse::<u32>().ok()) {
        Some(10..) => Placement::Over,
        _ => Placement::After,
    }
}

/// Every shipped design, in the order of the file.
pub fn designs() -> Vec<Design> {
    let Ok((_, layers)) = bundled() else {
        return Vec::new();
    };
    layers
        .iter()
        .map(|l| Design {
            name: plain(&l.name),
            placement: placement(&l.name),
            colours: match &l.kind {
                LayerKind::Switch { children, .. } => children.iter().map(|c| c.name.clone()).collect(),
                _ => Vec::new(),
            },
        })
        .collect()
}

/// Design `index` in colour `colour`, as a project of its own.
fn design(index: usize, colour: usize) -> Result<(Document, Placement, String), String> {
    let (doc, mut layers) = bundled()?;
    if index >= layers.len() {
        return Err("there is no such design".into());
    }
    let mut layer = layers.swap_remove(index);
    let (name, place) = (plain(&layer.name), placement(&layer.name));
    if let LayerKind::Switch { children, switch } = &mut layer.kind
        && colour < children.len()
    {
        switch.clear();
        let chosen = children.swap_remove(colour);
        *children = vec![chosen];
    }
    layer.visible = true;
    let mut own = doc.clone();
    own.layers = vec![layer];
    Ok((own, place, name))
}

/// Hold a layer added over the artwork still when the camera moves.
fn pin(ed: &mut Editor, id: LayerId) {
    if !ed.doc.camera.is_default() {
        ed.selection = vec![id];
        ed.pin_to_screen();
    }
}

/// `doc` as it is to be exported over frames `start..=end`, with the outro and
/// watermark added. The result's `end` is the last frame to render.
pub fn brand(doc: &Document, choice: &Branding, start: Frame, end: Frame) -> Result<Document, String> {
    let mut doc = doc.clone();
    doc.start = start;
    doc.end = end.max(start);
    let film = doc.end;
    let mut ed = Editor::new(doc);
    let mut card_follows = false;
    let outro = match &choice.outro {
        Outro::None => None,
        Outro::Design(index, colour) => Some(design(*index, *colour)?),
        Outro::Project(path) => {
            let (own, _) = fanimate_fnm::load_and_repair(path)
                .map_err(|e| format!("the outro could not be opened: {e}"))?;
            Some((own, Placement::After, "Outro".to_owned()))
        }
    };
    if let Some((source, place, name)) = outro {
        let rate = source.fps.max(1.0) / ed.doc.fps.max(1.0);
        let length = (source.frame_count() as f32 / rate).round() as Frame;
        let at = match place {
            Placement::After => ed.doc.end + 1,
            Placement::Over | Placement::Always => (ed.doc.end - length + 1).max(ed.doc.start),
        };
        card_follows = place == Placement::After;
        ed.go_to(at);
        let id = ed.add_clip(&source, &name)?;
        pin(&mut ed, id);
    }
    let last = ed.doc.end;
    // an outro's own card already says who made it
    let marked = if card_follows { film } else { last };
    match &choice.watermark {
        Watermark::None => {}
        Watermark::Design(colour) => {
            let index = designs()
                .iter()
                .position(|d| d.placement == Placement::Always)
                .ok_or("there is no watermark design")?;
            let (source, _, name) = design(index, *colour)?;
            ed.go_to(start);
            let id = ed.add_clip(&source, &name)?;
            if let Some(mut clip) = ed.doc.find(id).and_then(|l| l.clip) {
                // one settled frame, held: a mark should not animate again
                // every few seconds
                clip.start = start.max(1);
                clip.length = (marked - clip.start + 1).max(1);
                clip.first += clip.cycle / 2;
                clip.cycle = 1;
                ed.set_clip(id, clip);
            }
            // add_clip grows the timeline to hold one pass, which this is not
            ed.doc.end = last;
            pin(&mut ed, id);
        }
        Watermark::Picture(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("the watermark could not be read: {e}"))?;
            ed.selection.clear();
            let id = ed.import_picture("Watermark", bytes)?;
            let (width, height) = (ed.doc.width, ed.doc.height);
            if let Some(layer) = ed.doc.find_mut(id)
                && let LayerKind::Image(image) = &layer.kind
            {
                let size = fanimate_core::Vec2::new(image.width, image.height);
                let fit = (width / 8.0 / size.x.max(1.0)).min(height / 8.0 / size.y.max(1.0));
                let margin = width / 50.0;
                layer.transform.scale.base = fanimate_core::Vec2::splat(fit);
                layer.transform.position.base =
                    fanimate_core::Vec2::new(width, height) - size * fit - fanimate_core::Vec2::splat(margin);
            }
            pin(&mut ed, id);
        }
    }
    Ok(ed.doc)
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
    fn the_shipped_designs_are_listed_with_where_they_go() {
        let designs = designs();
        assert_eq!(designs.len(), 16);
        let count = |p| designs.iter().filter(|d| d.placement == p).count();
        assert_eq!(
            (
                count(Placement::After),
                count(Placement::Over),
                count(Placement::Always)
            ),
            (9, 6, 1)
        );
        assert_eq!(designs[9].colours, ["Night", "Day", "Violet"]);
    }

    #[test]
    fn an_outro_follows_the_film_and_a_watermark_covers_all_of_it() {
        let choice = Branding {
            outro: Outro::Design(0, 0),
            watermark: Watermark::Design(0),
        };
        let out = brand(&project(), &choice, 1, 48).unwrap();
        assert_eq!(out.end, 48 + 120);
        let clips: Vec<_> = out.layers.iter().filter_map(|l| l.clip).collect();
        assert_eq!((clips[0].start, clips[0].length), (49, 120));
        assert_eq!((clips[1].start, clips[1].length, clips[1].cycle), (1, 48, 1));
        assert!(fanimate_fnm::validate(&out).is_clean());
    }

    #[test]
    fn an_overlay_ends_with_the_film_and_nothing_chosen_changes_nothing() {
        let out = brand(
            &project(),
            &Branding {
                outro: Outro::Design(10, 1),
                ..Branding::default()
            },
            1,
            48,
        )
        .unwrap();
        // the film is shorter than the overlay, so it starts with the film
        assert_eq!(out.layers[0].clip.unwrap().start, 1);
        let plain = brand(&project(), &Branding::default(), 1, 48).unwrap();
        assert!(plain.layers.is_empty() && plain.end == 48);
    }
}
