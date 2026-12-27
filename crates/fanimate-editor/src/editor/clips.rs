//! Another project brought into this one as a clip: a group of ordinary
//! layers that plays on its own timing (see [`fanimate_core::clip`]). It is a
//! copy, with no link to the other file, and nothing in it is rendered first.

use fanimate_core::{ClipTime, Document, Frame, Layer, LayerId, LayerKind, Vec2};

use super::{Editor, plural};
use crate::StatusKind;

/// Take the video layers out, since a video plays on the project's own
/// frames and cannot follow a clip's timing. Returns how many there were.
fn drop_video(layers: &mut Vec<Layer>) -> usize {
    let before = layers.len();
    layers.retain(|l| !matches!(l.kind, LayerKind::Video(_)));
    let mut dropped = before - layers.len();
    for layer in layers {
        if let Some(children) = layer.kind.children_mut() {
            dropped += drop_video(children);
        }
    }
    dropped
}

/// Move everything on a layer's own timeline by `by` frames.
fn shift_layer(layer: &mut Layer, by: Frame) {
    layer.key_lists_mut(|keys| keys.shift(by));
    if let LayerKind::Audio(a) = &mut layer.kind {
        a.start = a.start.saturating_add(by);
    }
    if let Some(clip) = &mut layer.clip {
        // a clip inside moves as one bar; what it holds is in its own time
        clip.start = clip.start.saturating_add(by);
        return;
    }
    if let Some(children) = layer.kind.children_mut() {
        for child in children {
            shift_layer(child, by);
        }
    }
}

impl Editor {
    /// Copy `source` into the project as a clip starting on the playhead (the
    /// first frame when the playhead is on the rest pose). It is fitted to
    /// the page, and the timeline grows to hold it. One undo step.
    pub fn add_clip(&mut self, source: &Document, name: &str) -> Result<LayerId, String> {
        if self.editing_blocked() {
            return Err(super::PAUSE_TO_EDIT.into());
        }
        let source = source.mainline();
        let mut layers = source.layers.clone();
        let videos = drop_video(&mut layers);
        if layers.is_empty() {
            return Err("That project has no layers to add.".into());
        }
        self.checkpoint("Add clip");
        for (media, file) in &source.media {
            self.doc
                .media
                .entry(media.clone())
                .or_insert_with(|| file.clone());
        }
        for layer in &mut layers {
            self.doc.reassign_ids(layer);
        }
        let mut group = self.doc.new_layer(name, LayerKind::Group { children: layers });
        let start = self.current_frame().max(1);
        let rate = source.fps.max(1.0) / self.doc.fps.max(1.0);
        let clip = ClipTime::whole(start, source.start, source.end, rate);
        group.clip = Some(clip);
        let size = Vec2::new(source.width.max(1.0), source.height.max(1.0));
        let fit = (self.doc.width / size.x).min(self.doc.height / size.y);
        let fit = if fit.is_finite() && fit > 0.0 { fit } else { 1.0 };
        group.transform.scale.base = Vec2::splat(fit);
        group.transform.position.base = (self.doc.size() - size * fit) / 2.0;
        let id = group.id;
        self.doc.insert(None, self.doc.layers.len(), group);
        self.doc.assign_ids();
        self.selection = vec![id];
        self.anchor = Some(id);

        let grew = clip.end() > self.doc.end;
        if grew {
            self.doc.end = clip.end();
        }
        let mut said = format!("Added {name} as a clip");
        if grew {
            said.push_str(&format!(". The project now ends on frame {}", self.doc.end));
        }
        if videos > 0 {
            said.push_str(&format!(". {videos} video layer{} left out", plural(videos)));
        }
        if !source.camera.is_default() {
            said.push_str(". Its camera was left out");
        }
        let kind = if videos > 0 {
            StatusKind::Warning
        } else {
            StatusKind::Success
        };
        self.set_status(kind, said);
        Ok(id)
    }

    /// Set where clip `id` sits and which part of it plays. The caller
    /// checkpoints, once per gesture. Returns whether there is such a clip.
    pub fn set_clip(&mut self, id: LayerId, mut to: ClipTime) -> bool {
        to.sanitize();
        let Some(clip) = self.doc.find_mut(id).and_then(|l| l.clip.as_mut()) else {
            return false;
        };
        *clip = to;
        self.dirty = true;
        true
    }

    /// Whether clip `id` can be turned back into ordinary layers without
    /// changing what is seen: once through, at the project's own frame rate.
    pub fn can_unpack_clip(&self, id: LayerId) -> bool {
        self.doc
            .find(id)
            .and_then(|l| l.clip)
            .is_some_and(|c| c.rate == 1.0 && c.offset == 0 && c.length >= c.cycle)
    }

    /// Turn a clip back into an ordinary group, its keys moved to where the
    /// clip played them, so they can be edited on the timeline.
    pub fn unpack_clip(&mut self, id: LayerId) -> bool {
        if self.editing_blocked() {
            return false;
        }
        if !self.can_unpack_clip(id) {
            self.set_status(
                StatusKind::Warning,
                "Show the whole clip once, from its start, to unpack it.",
            );
            return false;
        }
        self.checkpoint("Unpack clip");
        let Some(group) = self.doc.find_mut(id) else {
            return false;
        };
        let Some(clip) = group.clip.take() else {
            return false;
        };
        let by = clip.start - clip.first;
        if let Some(children) = group.kind.children_mut() {
            for child in children {
                shift_layer(child, by);
            }
        }
        self.prune_key_selection();
        self.set_status(StatusKind::Success, "Unpacked the clip");
        true
    }

    /// The clip that `id` is inside, when its timing differs from the
    /// timeline's, so a key set here would not play where it was set.
    pub fn retimed_clip_around(&self, id: LayerId) -> Option<LayerId> {
        let mut current = self.doc.locate(id).and_then(|(parent, _)| parent);
        while let Some(parent) = current {
            if let Some(clip) = self.doc.find(parent).and_then(|l| l.clip)
                && !clip.matches_timeline()
            {
                return Some(parent);
            }
            current = self.doc.locate(parent).and_then(|(p, _)| p);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project of frames 1 to 4 whose one layer is half see-through on frame 3.
    fn source() -> Document {
        let mut doc = Document::new("Other", 640.0, 360.0, 24.0);
        doc.end = 4;
        let mut layer = doc.new_layer("Art", LayerKind::Vector { shapes: Vec::new() });
        layer.opacity.set_key(1, 1.0, Default::default());
        layer.opacity.set_key(3, 0.5, Default::default());
        doc.layers.push(layer);
        doc
    }

    #[test]
    fn a_project_is_copied_in_as_a_clip_on_the_playhead_and_fitted() {
        let mut ed = Editor::new(Document::new("Mine", 1280.0, 720.0, 24.0));
        ed.doc.end = 10;
        ed.go_to(9);
        let id = ed.add_clip(&source(), "Other").unwrap();
        let group = ed.doc.find(id).unwrap();
        let clip = group.clip.unwrap();
        assert_eq!((clip.start, clip.length, clip.first), (9, 4, 1));
        assert_eq!(group.transform.scale.base, Vec2::splat(2.0));
        assert_eq!(group.transform.position.base, Vec2::ZERO);
        assert_eq!(ed.doc.end, 12);
        ed.undo();
        assert_eq!((ed.doc.layers.len(), ed.doc.end), (0, 10));
    }

    #[test]
    fn unpacking_a_clip_moves_its_keys_to_where_they_played() {
        let mut ed = Editor::new(Document::new("Mine", 640.0, 360.0, 24.0));
        ed.go_to(9);
        let id = ed.add_clip(&source(), "Other").unwrap();
        assert!(ed.unpack_clip(id));
        let group = ed.doc.find(id).unwrap();
        assert!(group.clip.is_none());
        let art = &group.kind.children().unwrap()[0];
        let frames: Vec<Frame> = art.opacity.keys.iter().map(|k| k.frame).collect();
        assert_eq!(frames, [9, 11]);
    }
}
