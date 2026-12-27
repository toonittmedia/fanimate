//! A clip: a group whose contents play on their own timing, like a video.
//!
//! Another project brought in as a clip keeps its keys where they were, on its
//! own frames. Where the clip sits on the timeline, how long it lasts and
//! which part of it plays are four numbers here, so moving, trimming and
//! repeating it never rewrite a key. The group's own transform and opacity
//! stay on the project's timeline: they are how the clip as a whole is placed
//! and animated.

use serde::{Deserialize, Serialize};

use crate::anim::{Frame, REST_FRAME};

/// Frame numbers past this are read as damage.
const LONGEST: Frame = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipTime {
    /// The project frame the clip begins on.
    pub start: Frame,
    /// How many project frames it is shown for. Longer than one pass repeats.
    pub length: Frame,
    /// The first frame of one pass, in the clip's own numbering.
    pub first: Frame,
    /// The clip's own frames in one pass.
    pub cycle: Frame,
    /// Clip frames skipped before the first one shown (the trimmed start).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset: Frame,
    /// Clip frames per project frame: above 1 when the clip was made at a
    /// higher frame rate than the project.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub rate: f32,
}

fn is_zero(v: &Frame) -> bool {
    *v == 0
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

impl ClipTime {
    /// A whole clip of the frames `first..=last`, placed on `start`.
    pub fn whole(start: Frame, first: Frame, last: Frame, rate: f32) -> Self {
        let cycle = (last - first + 1).max(1);
        let mut clip = Self {
            start,
            length: 1,
            first,
            cycle,
            offset: 0,
            rate,
        };
        clip.sanitize();
        clip.length = ((cycle as f32 / clip.rate).round() as Frame).max(1);
        clip
    }

    /// Hold every number in range. Returns whether anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = *self;
        self.start = self.start.clamp(-LONGEST, LONGEST);
        self.length = self.length.clamp(1, LONGEST);
        self.first = self.first.clamp(0, LONGEST);
        self.cycle = self.cycle.clamp(1, LONGEST);
        self.offset = self.offset.clamp(0, LONGEST);
        self.rate = if self.rate.is_finite() {
            self.rate.clamp(0.01, 100.0)
        } else {
            1.0
        };
        *self != before
    }

    /// The last project frame it is shown on.
    pub fn end(&self) -> Frame {
        self.start.saturating_add(self.length - 1)
    }

    /// The clip's own frame shown on project frame `frame`, or `None` outside
    /// it. Frame 0 is the rest pose, where the clip shows its own.
    pub fn local(&self, frame: f32) -> Option<f32> {
        if frame < (REST_FRAME + 1) as f32 {
            return Some(REST_FRAME as f32);
        }
        let into = frame - self.start as f32;
        if into < 0.0 || into >= self.length as f32 {
            return None;
        }
        let along = self.offset as f32 + into * self.rate;
        Some(self.first as f32 + along.rem_euclid(self.cycle as f32))
    }

    /// Whether the clip's own frame numbers are the project's, so editing a
    /// key inside it lands where the person is looking.
    pub fn matches_timeline(&self) -> bool {
        self.rate == 1.0 && self.start == self.first + self.offset && self.length <= self.cycle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_shows_its_own_frames_where_it_is_placed_and_repeats() {
        let mut clip = ClipTime::whole(10, 1, 4, 1.0);
        assert_eq!(
            (clip.local(9.0), clip.local(10.0), clip.local(13.0)),
            (None, Some(1.0), Some(4.0))
        );
        assert_eq!(clip.local(14.0), None);
        clip.length = 8;
        assert_eq!(clip.local(14.0), Some(1.0));
        assert_eq!(clip.end(), 17);
        clip.offset = 2;
        assert_eq!(clip.local(10.0), Some(3.0));
        assert_eq!(clip.local(0.0), Some(0.0), "the rest pose");
        assert_eq!(ClipTime::whole(1, 1, 48, 2.0).length, 24);
    }
}
