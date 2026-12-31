//! The pictures on the Actions panel's pose tiles: the rig's own artwork in
//! each pose, drawn on the painter's thread and kept until the project
//! changes. The panel never waits for one.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use fanimate_core::actions::RigAction;
use fanimate_core::{Document, Interpolation, LayerId, LayerKind, Vec2, evaluate};
use fanimate_export::snapshot::{Region, Request};

use crate::assistant::look::Painter;

/// The longest side of a picture, twice the tile's, so it stays sharp.
const SIZE: f64 = 144.0;

/// Which pose a picture is of: the document's tab, the rig and the action.
pub type Key = (u64, LayerId, usize);

struct Entry {
    /// The editor revision the picture was asked for at.
    revision: u64,
    texture: Option<TextureHandle>,
}

pub struct PoseThumbs {
    painter: Painter,
    entries: HashMap<Key, Entry>,
    send: Sender<(Key, u64, ColorImage)>,
    got: Receiver<(Key, u64, ColorImage)>,
}

impl Default for PoseThumbs {
    fn default() -> Self {
        let (send, got) = mpsc::channel();
        Self {
            painter: Painter::default(),
            entries: HashMap::new(),
            send,
            got,
        }
    }
}

impl PoseThumbs {
    /// The picture of pose `key` as the project stands at `revision`. Asks for
    /// one when there is none or it is out of date, and shows the old one
    /// meanwhile.
    pub fn picture(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        revision: u64,
        doc: &Document,
        backdrop: Color32,
    ) -> Option<&TextureHandle> {
        while let Ok((done, at, image)) = self.got.try_recv() {
            if let Some(entry) = self.entries.get_mut(&done)
                && entry.revision == at
            {
                let name = format!("pose-{}-{}-{}", done.0, done.1.0, done.2);
                entry.texture = Some(ctx.load_texture(name, image, TextureOptions::LINEAR));
            }
        }
        let stale = self.entries.get(&key).is_none_or(|e| e.revision != revision);
        if stale {
            let texture = self.entries.remove(&key).and_then(|e| e.texture);
            self.entries.insert(key, Entry { revision, texture });
            if let Some((picture, request)) = posed(doc, key.1, key.2, backdrop) {
                let (send, ctx) = (self.send.clone(), ctx.clone());
                self.painter.draw(
                    picture,
                    request,
                    1,
                    Box::new(move |result| {
                        if let Ok(s) = result {
                            let size = [s.width as usize, s.height as usize];
                            let image = ColorImage::from_rgba_unmultiplied(size, &s.rgba);
                            // the panel may have closed; the picture is then dropped
                            let _ = send.send((key, revision, image));
                            ctx.request_repaint();
                        }
                    }),
                );
            }
        }
        self.entries.get(&key).and_then(|e| e.texture.as_ref())
    }
}

/// A document holding only the rig, posed as action `action` on frame 1, and
/// the part of the page its artwork covers.
fn posed(doc: &Document, rig: LayerId, action: usize, backdrop: Color32) -> Option<(Document, Request)> {
    let main = doc.mainline();
    let mut layer = main.find(rig)?.clone();
    let LayerKind::Bone { skeleton, .. } = &mut layer.kind else {
        return None;
    };
    let act: RigAction = skeleton.actions.get(action)?.clone();
    skeleton.blocks.clear();
    skeleton.controllers.clear();
    for (i, bone) in skeleton.bones.iter_mut().enumerate() {
        let keys = act.bones.iter().find(|k| k.bone == i);
        let angle = keys
            .and_then(|k| k.angle.keys.first())
            .map_or_else(|| bone.angle.sample(1.0), |k| k.value);
        bone.angle.keys.clear();
        bone.angle.set_key(1, angle, Interpolation::Step);
        if let Some(k) = keys.and_then(|k| k.shift.keys.first()) {
            bone.shift.keys.clear();
            bone.shift.set_key(1, k.value, Interpolation::Step);
        }
        if let Some(k) = keys.and_then(|k| k.stretch.keys.first()) {
            bone.stretch.keys.clear();
            bone.stretch.set_key(1, k.value, Interpolation::Step);
        }
    }
    layer.visible = true;
    let mut picture = (*main).clone();
    picture.layers = vec![layer];
    picture.camera = Default::default();
    let [r, g, b, _] = backdrop.to_normalized_gamma_f32();
    picture.background = fanimate_core::Color::rgb(r, g, b);

    let mut corners: Option<(Vec2, Vec2)> = None;
    for item in evaluate(&picture, 1.0) {
        let Some(bounds) = item.shape.path.tight_box() else {
            continue;
        };
        let (a, b) = (bounds.min, bounds.max);
        for p in [a, b, Vec2::new(a.x, b.y), Vec2::new(b.x, a.y)] {
            let p = item.transform.transform_point2(p);
            if p.is_finite() {
                let (min, max) = corners.unwrap_or((p, p));
                corners = Some((min.min(p), max.max(p)));
            }
        }
    }
    let (min, max) = corners?;
    let margin = ((max - min).max_element() * 0.05).max(2.0);
    let request = Request {
        frame: Some(1.0),
        region: Some(Region {
            x: min.x - margin,
            y: min.y - margin,
            width: max.x - min.x + 2.0 * margin,
            height: max.y - min.y + 2.0 * margin,
        }),
        size: Some(SIZE),
        ..Request::default()
    };
    Some((picture, request))
}
