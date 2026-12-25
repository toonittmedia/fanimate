//! Placed video: a layer that shows a clip from a file on the user's disk.
//!
//! The project keeps a reference to the file (its path and a fingerprint of
//! its content), never the footage. Playback uses a proxy the app builds in a
//! local cache and a final export decodes the file itself; neither is this
//! crate's business, which only says where the picture sits and which moment
//! of the clip a project frame shows.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::anim::Frame;

/// The longest clip that can be placed, in seconds.
pub const MAX_CLIP_SECONDS: f32 = 600.0;

/// The fastest frame rate a clip may declare.
pub const MAX_CLIP_FPS: f32 = 240.0;

/// The largest display size, in document units, a video may be given.
pub const MAX_VIDEO_SIZE: f32 = 100_000.0;

/// A clip on the timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Video {
    /// Where the file was when it was imported or last relinked.
    pub source: String,
    /// What the file held, so a changed or different file is noticed and the
    /// local cache is found (see [`is_fingerprint`]).
    pub fingerprint: String,
    /// Size in document units; the picture spans (0, 0) to (width, height) in
    /// the layer's space.
    pub width: f32,
    pub height: f32,
    /// The file's picture size in pixels, turned and squared as it is shown.
    pub pixels: [u32; 2],
    /// The file's own frame rate.
    pub source_fps: f32,
    /// The whole clip's length in seconds.
    pub duration: f32,
    /// The project frame the clip starts on.
    #[serde(default)]
    pub start: Frame,
    /// Seconds into the clip where it starts and stops being shown.
    #[serde(default)]
    pub trim_in: f32,
    pub trim_out: f32,
    /// Whether the file has sound, which plays with the picture.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sound: bool,
    /// 1 is as recorded.
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub volume: f32,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn full() -> f32 {
    1.0
}

fn is_full(v: &f32) -> bool {
    *v == 1.0
}

/// Whether `text` can be a fingerprint: lower-case hex digits and dashes,
/// short. It becomes part of a file name in the cache, so nothing else is
/// accepted.
pub fn is_fingerprint(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
}

/// The fingerprint of a clip whose file has not been read yet, as an importer
/// leaves it: `0-` and a hash of the path, so two files are told apart. A real
/// fingerprint starts with 16 hex digits, so it never looks like this.
pub fn unread_fingerprint(source: &str) -> String {
    // FNV-1a, 64-bit
    let h = source.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("0-{h:x}")
}

/// Whether the clip's file has not been read yet (see [`unread_fingerprint`]).
pub fn is_unread(fingerprint: &str) -> bool {
    fingerprint.starts_with("0-")
}

/// How far a file's stated length may fall short of the part placed and
/// still count as holding it (containers round lengths).
const LENGTH_SLACK: f32 = 0.05;

impl Video {
    /// Take the facts of the file, for a clip placed before it was read. Its
    /// place and size stay. A clip placed whole takes the file's length; one
    /// placed for a span of frames keeps the span, as far as the file goes.
    pub fn resolve(&mut self, fingerprint: String, pixels: [u32; 2], fps: f32, duration: f32, sound: bool) {
        let whole = self.trim_in <= 0.0 && self.trim_out >= self.duration;
        let to = if whole { duration } else { self.trim_out };
        self.fingerprint = fingerprint;
        self.pixels = pixels;
        self.source_fps = fps;
        self.duration = if to - duration <= LENGTH_SLACK {
            duration.max(to)
        } else {
            duration
        };
        self.sound = sound;
        self.set_trim(self.trim_in, to, 1.0 / MAX_CLIP_FPS);
    }

    /// The seconds of the clip that are shown.
    pub fn shown_seconds(&self) -> f32 {
        (self.trim_out - self.trim_in).max(0.0)
    }

    /// How many project frames the clip covers at `fps`, at least one.
    pub fn frames(&self, fps: f32) -> Frame {
        let n = (self.shown_seconds() * fps.max(1.0) + 1e-3).floor();
        (n as Frame).max(1)
    }

    /// The last project frame that shows the clip.
    pub fn last_frame(&self, fps: f32) -> Frame {
        self.start.saturating_add(self.frames(fps) - 1)
    }

    /// The moment of the clip, in seconds, that project frame `frame` shows,
    /// or `None` when the clip is not on screen then. A frame between two
    /// whole ones shows the earlier one.
    pub fn time_at(&self, frame: f32, fps: f32) -> Option<f32> {
        if !frame.is_finite() {
            return None;
        }
        let local = (frame + 1e-3).floor() as i64 - i64::from(self.start);
        if local < 0 || local >= i64::from(self.frames(fps)) {
            return None;
        }
        Some(self.trim_in + local as f32 / fps.max(1.0))
    }

    /// Set the part shown, kept inside the clip and at least `shortest`
    /// seconds long.
    pub fn set_trim(&mut self, trim_in: f32, trim_out: f32, shortest: f32) {
        let whole = self.duration.max(0.0);
        let shortest = shortest.clamp(0.0, whole);
        let trim_out = if trim_out.is_finite() { trim_out } else { whole };
        let trim_in = if trim_in.is_finite() { trim_in } else { 0.0 };
        self.trim_in = trim_in.clamp(0.0, whole - shortest);
        self.trim_out = trim_out.clamp(self.trim_in + shortest, whole);
    }

    /// The picture's corners with their texture coordinates, as an image
    /// layer's mesh of one cell.
    pub fn vertices(&self) -> Vec<(Vec2, Vec2)> {
        [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
            .map(|uv| (uv * Vec2::new(self.width, self.height), uv))
            .to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> Video {
        Video {
            source: "a.mp4".into(),
            fingerprint: "0f-10".into(),
            width: 320.0,
            height: 180.0,
            pixels: [640, 360],
            source_fps: 30.0,
            duration: 4.0,
            start: 10,
            trim_in: 1.0,
            trim_out: 3.0,
            sound: true,
            volume: 1.0,
        }
    }

    #[test]
    fn frames_map_to_moments_of_the_clip() {
        let v = clip();
        assert_eq!(v.frames(24.0), 48);
        assert_eq!(v.last_frame(24.0), 57);
        assert_eq!(v.time_at(9.0, 24.0), None);
        assert_eq!(v.time_at(10.0, 24.0), Some(1.0));
        assert_eq!(v.time_at(34.0, 24.0), Some(2.0));
        assert_eq!(v.time_at(34.9, 24.0), Some(2.0));
        assert!(v.time_at(57.0, 24.0).is_some());
        assert_eq!(v.time_at(58.0, 24.0), None);
        assert_eq!(v.time_at(f32::NAN, 24.0), None);
    }

    #[test]
    fn a_trim_stays_inside_the_clip() {
        let mut v = clip();
        v.set_trim(-3.0, 99.0, 0.1);
        assert_eq!((v.trim_in, v.trim_out), (0.0, 4.0));
        v.set_trim(9.0, 0.0, 0.5);
        assert_eq!((v.trim_in, v.trim_out), (3.5, 4.0));
        v.set_trim(f32::NAN, f32::INFINITY, 0.5);
        assert_eq!((v.trim_in, v.trim_out), (0.0, 4.0));
    }

    #[test]
    fn reading_an_unread_clip_keeps_its_place_and_span() {
        assert!(is_unread(&unread_fingerprint("a.flv")) && is_fingerprint(&unread_fingerprint("a.flv")));
        assert!(!is_unread(&clip().fingerprint));
        let mut whole = Video {
            trim_in: 0.0,
            trim_out: 10.0,
            duration: 10.0,
            ..clip()
        };
        whole.resolve("ab-1".into(), [576, 1024], 30.0, 24.3, true);
        assert_eq!((whole.trim_out, whole.duration, whole.width), (24.3, 24.3, 320.0));
        let mut span = Video {
            trim_in: 0.0,
            trim_out: 0.125,
            duration: 0.126,
            ..clip()
        };
        span.resolve("ab-1".into(), [32, 64], 25.0, 0.12, false);
        assert_eq!((span.trim_out, span.frames(24.0)), (0.125, 3));
        let mut longer = Video {
            trim_in: 0.0,
            trim_out: 8.0,
            duration: 8.001,
            ..clip()
        };
        longer.resolve("ab-1".into(), [32, 64], 25.0, 2.0, false);
        assert_eq!((longer.trim_out, longer.duration), (2.0, 2.0));
    }

    #[test]
    fn a_fingerprint_is_never_a_path() {
        assert!(is_fingerprint("00ff-12"));
        for bad in ["", "../x", "a/b", "A0", "g", "a.b"] {
            assert!(!is_fingerprint(bad), "{bad}");
        }
    }
}
