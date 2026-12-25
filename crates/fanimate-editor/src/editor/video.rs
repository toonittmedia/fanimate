//! Video layers: placing a clip, its timing and trim, and pointing it at its
//! file again. Reading the file is the host's business; the editor is told
//! what it holds.

use fanimate_core::video::{MAX_CLIP_FPS, MAX_CLIP_SECONDS, is_fingerprint, is_unread};
use fanimate_core::{Frame, LayerId, LayerKind, Vec2, Video};

use super::{Editor, StatusKind, labelled};

/// What a video file holds, as the host read it.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoFile {
    /// The file's path.
    pub source: String,
    pub fingerprint: String,
    /// Its picture size as shown.
    pub pixels: [u32; 2],
    pub fps: f32,
    pub duration: f32,
    pub sound: bool,
}

impl VideoFile {
    fn check(&self) -> Result<(), String> {
        let ok = is_fingerprint(&self.fingerprint)
            && !self.source.is_empty()
            && self.pixels.iter().all(|p| (1..=32_768).contains(p))
            && self.fps > 0.0
            && self.fps <= MAX_CLIP_FPS
            && self.duration > 0.0
            && self.duration <= MAX_CLIP_SECONDS;
        ok.then_some(())
            .ok_or_else(|| "the video's size, rate or length is out of range".into())
    }
}

impl Editor {
    /// Place a clip as a video layer: centred, shrunk to fit the canvas,
    /// starting on the current frame. A project shorter than the clip is
    /// lengthened to reach its end. One undo step.
    pub fn import_video(&mut self, file: VideoFile) -> Result<LayerId, String> {
        file.check()?;
        let pixels = Vec2::new(file.pixels[0] as f32, file.pixels[1] as f32);
        let fit = (self.doc.size() / pixels).min_element().min(1.0);
        let size = pixels * if fit > 0.0 { fit } else { 1.0 };
        self.checkpoint("Import video");
        let video = Video {
            source: file.source.clone(),
            fingerprint: file.fingerprint,
            width: size.x,
            height: size.y,
            pixels: file.pixels,
            source_fps: file.fps,
            duration: file.duration,
            start: self.current_frame().max(self.doc.start),
            trim_in: 0.0,
            trim_out: file.duration,
            sound: file.sound,
            volume: 1.0,
        };
        let last = video.last_frame(self.doc.fps);
        let mut layer = labelled(
            self.doc
                .new_layer(super::import::stem(&file.source), LayerKind::Video(video)),
        );
        layer.transform.position.base = (self.doc.size() - size) / 2.0;
        let id = layer.id;
        self.place_imported(layer);
        let mut message = format!("Imported {}", super::import::file_name(&file.source));
        if last > self.doc.end {
            self.doc.end = last;
            message.push_str(&format!(". The timeline now ends at frame {last}"));
        }
        self.set_status(StatusKind::Success, message);
        Ok(id)
    }

    /// Set video layer `id`'s start frame, the part of the clip it shows (in
    /// seconds, kept inside it) and its volume. The caller checkpoints, once
    /// per gesture. Returns whether there is such a layer.
    pub fn set_video(&mut self, id: LayerId, start: Frame, trim_in: f32, trim_out: f32, volume: f32) -> bool {
        let frame = 1.0 / self.doc.fps.max(1.0);
        let Some(LayerKind::Video(v)) = self.doc.find_mut(id).map(|l| &mut l.kind) else {
            return false;
        };
        v.start = start;
        v.set_trim(trim_in, trim_out, frame);
        v.volume = if volume.is_finite() {
            volume.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.dirty = true;
        true
    }

    /// Take the facts of a file an importer placed without reading, on every
    /// layer waiting for it. It is part of the import, so it is no undo step.
    /// Returns how many layers took them.
    pub fn resolve_video(&mut self, waiting: &str, file: &VideoFile) -> usize {
        if !is_unread(waiting) || file.check().is_err() {
            return 0;
        }
        let mut took = 0;
        self.doc.walk_mut(|l| {
            if let LayerKind::Video(v) = &mut l.kind
                && v.fingerprint == waiting
            {
                v.source.clone_from(&file.source);
                v.resolve(
                    file.fingerprint.clone(),
                    file.pixels,
                    file.fps,
                    file.duration,
                    file.sound,
                );
                took += 1;
            }
        });
        self.dirty |= took > 0;
        took
    }

    /// Point video layer `id` at a file again. Its place, start and width
    /// stay; the height follows the new picture's shape and the trim is kept
    /// within the new length. One undo step.
    pub fn relink_video(&mut self, id: LayerId, file: VideoFile) -> Result<(), String> {
        file.check()?;
        if !matches!(self.doc.find(id).map(|l| &l.kind), Some(LayerKind::Video(_))) {
            return Err("select a video layer first".into());
        }
        let frame = 1.0 / self.doc.fps.max(1.0);
        self.checkpoint("Relink video");
        if let Some(LayerKind::Video(v)) = self.doc.find_mut(id).map(|l| &mut l.kind) {
            let whole = v.trim_in <= 0.0 && v.trim_out >= v.duration;
            v.source = file.source;
            v.fingerprint = file.fingerprint;
            v.height = v.width * file.pixels[1] as f32 / file.pixels[0] as f32;
            v.pixels = file.pixels;
            v.source_fps = file.fps;
            v.duration = file.duration;
            v.sound = file.sound;
            let (from, to) = if whole {
                (0.0, file.duration)
            } else {
                (v.trim_in, v.trim_out)
            };
            v.set_trim(from, to, frame);
        }
        self.set_status(StatusKind::Success, "Relinked the video");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanimate_core::Document;
    use fanimate_core::video::unread_fingerprint;

    fn file() -> VideoFile {
        VideoFile {
            source: "C:\\film\\take one.mp4".into(),
            fingerprint: "ab-12".into(),
            pixels: [1920, 1080],
            fps: 25.0,
            duration: 10.0,
            sound: true,
        }
    }

    fn video(ed: &Editor, id: LayerId) -> Video {
        let LayerKind::Video(v) = &ed.doc.find(id).unwrap().kind else {
            panic!("not a video");
        };
        v.clone()
    }

    #[test]
    fn a_clip_is_fitted_centred_and_reached_by_the_timeline_in_one_step() {
        let mut ed = Editor::new(Document::new("v", 960.0, 960.0, 24.0));
        let before = ed.doc.clone();
        let id = ed.import_video(file()).unwrap();
        let v = video(&ed, id);
        assert_eq!((v.width, v.height), (960.0, 540.0));
        assert_eq!(
            ed.doc.find(id).unwrap().transform.position.base,
            Vec2::new(0.0, 210.0)
        );
        assert_eq!((v.start, v.trim_out), (1, 10.0));
        assert_eq!(ed.doc.end, 240);
        assert_eq!(ed.doc.find(id).unwrap().name, "take one");
        ed.undo();
        assert_eq!(ed.doc, before);
    }

    #[test]
    fn an_unread_clip_takes_its_file_without_an_undo_step() {
        let mut ed = Editor::new(Document::new("v", 960.0, 960.0, 24.0));
        let id = ed.import_video(file()).unwrap();
        let waiting = unread_fingerprint("take one.mp4");
        if let Some(LayerKind::Video(v)) = ed.doc.find_mut(id).map(|l| &mut l.kind) {
            v.fingerprint.clone_from(&waiting);
            (v.width, v.height) = (300.0, 500.0);
        }
        let steps = ed.revision;
        assert_eq!(ed.resolve_video("ab-12", &file()), 0);
        assert_eq!(ed.resolve_video(&waiting, &file()), 1);
        let v = video(&ed, id);
        assert_eq!(
            (v.fingerprint.as_str(), v.width, v.height),
            ("ab-12", 300.0, 500.0)
        );
        assert_eq!(ed.revision, steps);
    }

    #[test]
    fn timing_is_held_inside_the_clip() {
        let mut ed = Editor::new(Document::new("v", 100.0, 100.0, 24.0));
        let id = ed.import_video(file()).unwrap();
        assert!(ed.set_video(id, 5, 2.0, 99.0, 7.0));
        let v = video(&ed, id);
        assert_eq!((v.start, v.trim_in, v.trim_out, v.volume), (5, 2.0, 10.0, 2.0));
        assert!(!ed.set_video(LayerId(999), 1, 0.0, 1.0, 1.0));
    }

    #[test]
    fn relinking_keeps_the_place_and_a_bad_file_changes_nothing() {
        let mut ed = Editor::new(Document::new("v", 1920.0, 1080.0, 24.0));
        let id = ed.import_video(file()).unwrap();
        ed.set_video(id, 7, 1.0, 9.0, 1.0);
        let other = VideoFile {
            source: "b.mov".into(),
            fingerprint: "cd-1".into(),
            pixels: [1000, 1000],
            duration: 5.0,
            ..file()
        };
        ed.relink_video(id, other).unwrap();
        let v = video(&ed, id);
        assert_eq!((v.width, v.height, v.start), (1920.0, 1920.0, 7));
        assert_eq!((v.trim_in, v.trim_out), (1.0, 5.0));
        let before = ed.doc.clone();
        let bad = VideoFile {
            duration: f32::NAN,
            ..file()
        };
        assert!(ed.relink_video(id, bad.clone()).is_err());
        assert!(ed.import_video(bad).is_err());
        assert_eq!(ed.doc, before);
    }
}
