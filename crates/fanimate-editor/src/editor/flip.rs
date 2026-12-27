//! Flip layers: mirror a layer, a group, a rig or a switch about the middle
//! of what it shows.

use fanimate_core::{Frame, Interpolation, LayerId, REST_FRAME, Vec2};

use super::{Editor, plural};
use crate::StatusKind;

impl Editor {
    /// Mirror the selected layers left to right (`horizontal`) or top to
    /// bottom. On the first frame the whole animation is mirrored; on a later
    /// one the layer turns at that frame and stays as it was before it. One
    /// undo step. Returns how many layers were flipped.
    pub fn flip_layers(&mut self, horizontal: bool) -> usize {
        if self.editing_blocked() {
            return 0;
        }
        let ids: Vec<LayerId> = self
            .selected_roots()
            .into_iter()
            .filter(|id| !self.is_locked(*id))
            .collect();
        let found: Vec<_> = ids
            .iter()
            .zip(self.layer_bounds(&ids))
            .filter_map(|(id, b)| b.map(|(lo, hi)| (*id, (lo + hi) / 2.0)))
            .collect();
        if found.is_empty() {
            self.set_status(StatusKind::Info, "Select a layer with something on it to flip.");
            return 0;
        }
        self.checkpoint(if horizontal {
            "Flip horizontal"
        } else {
            "Flip vertical"
        });
        let frame = self.current_frame();
        for &(id, middle) in &found {
            self.flip_layer(id, middle, frame, horizontal);
        }
        let n = found.len();
        self.set_status(StatusKind::Success, format!("Flipped {n} layer{}", plural(n)));
        n
    }

    fn flip_layer(&mut self, id: LayerId, middle: Vec2, frame: Frame, horizontal: bool) {
        let keying = self.keying();
        let first = self.doc.start;
        let Some(layer) = self.doc.find_mut(id) else {
            return;
        };
        let t = &mut layer.transform;
        let pivot = t.pivot.unwrap_or(Vec2::ZERO);
        let now = frame as f32;
        // where the middle of the layer's box is in its parent
        let local = middle - pivot;
        let turned = Vec2::from_angle(t.rotation.sample(now)).rotate(local * t.scale.sample(now));
        let centre = t.position.sample(now) + pivot + turned;
        let axis = if horizontal {
            Vec2::new(-1.0, 1.0)
        } else {
            Vec2::new(1.0, -1.0)
        };
        let position = move |p: Vec2| {
            let at = p + pivot;
            let mirrored = if horizontal {
                Vec2::new(2.0 * centre.x - at.x, at.y)
            } else {
                Vec2::new(at.x, 2.0 * centre.y - at.y)
            };
            mirrored - pivot
        };
        if frame <= first {
            let p = &mut t.position;
            p.base = position(p.base);
            p.keys.iter_mut().for_each(|k| k.value = position(k.value));
            let r = &mut t.rotation;
            r.base = -r.base;
            r.keys.iter_mut().for_each(|k| k.value = -k.value);
            let s = &mut t.scale;
            s.base *= axis;
            s.keys.iter_mut().for_each(|k| k.value *= axis);
            return;
        }
        let before = frame - 1;
        let held = (
            t.position.sample(before as f32),
            t.rotation.sample(before as f32),
            t.scale.sample(before as f32),
        );
        let (p, r, s) = (
            position(t.position.sample(now)),
            -t.rotation.sample(now),
            t.scale.sample(now) * axis,
        );
        t.position.write(frame, p, keying);
        t.rotation.write(frame, r, keying);
        t.scale.write(frame, s, keying);
        // hold the old way round until the frame it turns on
        if before > REST_FRAME {
            t.position.set_key(before, held.0, Interpolation::Step);
            t.rotation.set_key(before, held.1, Interpolation::Step);
            t.scale.set_key(before, held.2, Interpolation::Step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanimate_core::{Document, LayerKind};

    fn square() -> (Editor, LayerId) {
        let mut ed = Editor::new(Document::new("f", 200.0, 100.0, 24.0));
        let id = ed.add_mouth_set(4).unwrap();
        (ed, id)
    }

    fn middle(ed: &Editor, id: LayerId) -> Vec2 {
        let f = ed.selection_frame().unwrap();
        let _ = id;
        f.corners.iter().copied().sum::<Vec2>() / 4.0
    }

    #[test]
    fn flipping_a_switch_mirrors_it_about_its_own_middle() {
        let (mut ed, id) = square();
        ed.go_to(1);
        let was = middle(&ed, id);
        assert_eq!(ed.flip_layers(true), 1);
        assert!(middle(&ed, id).abs_diff_eq(was, 0.5), "it turns in place");
        assert_eq!(ed.doc.find(id).unwrap().transform.scale.base.x, -1.0);
        assert!(matches!(ed.doc.find(id).unwrap().kind, LayerKind::Switch { .. }));
        ed.undo();
        assert_eq!(ed.doc.find(id).unwrap().transform.scale.base.x, 1.0);
    }

    #[test]
    fn a_flip_on_a_later_frame_happens_at_once() {
        let (mut ed, id) = square();
        ed.go_to(10);
        ed.flip_layers(true);
        let scale = &ed.doc.find(id).unwrap().transform.scale;
        assert_eq!(scale.sample(9.0).x, 1.0);
        assert_eq!(scale.sample(9.5).x, 1.0);
        assert_eq!(scale.sample(10.0).x, -1.0);
    }
}
