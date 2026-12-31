//! Action blocks: an action placed on the timeline as one piece that can be
//! moved, repeated and stretched, instead of being copied there as keys.
//!
//! While a block runs, it wins: the bones and points its action animates take
//! the action's values, whatever their keys say, easing from the keys at the
//! block's start and back to them at its end. Everything else follows the keys
//! as usual. Where two blocks move the same thing, the one in the lower lane
//! wins. Nothing is written to any key, so editing the action changes every
//! block of it.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::actions::{RigAction, sample_keys};
use crate::anim::{Frame, REST_FRAME};
use crate::bones::{MAX_STRETCH, MIN_STRETCH, Placing, Skeleton};
use crate::path::{Path, Shape};
use crate::scene::LayerId;

/// The most blocks a rig holds.
pub const MAX_BLOCKS: usize = 1024;
/// Blocks that run at the same time sit in separate lanes; this many at most.
pub const MAX_LANES: u8 = 8;
/// The slowest and fastest a block plays its action.
pub const MIN_SPEED: f32 = 0.05;
pub const MAX_SPEED: f32 = 20.0;
/// The longest block, in frames.
pub const MAX_BLOCK_LENGTH: Frame = 1_000_000;

/// One action placed on the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionBlock {
    /// The action's index in the rig's list. Never a Smart Bone action.
    pub action: usize,
    /// The row it sits in under the rig, from 0 at the top.
    #[serde(default, skip_serializing_if = "is_zero_lane")]
    pub lane: u8,
    /// The timeline frame the action's first frame plays on.
    pub start: Frame,
    /// How many frames after `start` the block runs; it covers both ends.
    /// Longer than the action repeats it.
    pub length: Frame,
    /// Action frames per timeline frame.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f32,
    /// Frames over which the block takes over from the keys.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ease_in: Frame,
    /// Frames over which it hands back to the keys.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ease_out: Frame,
}

fn one() -> f32 {
    1.0
}
fn is_one(v: &f32) -> bool {
    *v == 1.0
}
fn is_zero(v: &Frame) -> bool {
    *v == 0
}
fn is_zero_lane(v: &u8) -> bool {
    *v == 0
}

impl ActionBlock {
    /// One pass of an action of `action_length` frames, placed on `start`.
    pub fn once(action: usize, start: Frame, action_length: Frame) -> Self {
        let length = action_length.clamp(1, MAX_BLOCK_LENGTH);
        let ease = (length / 4).min(4);
        Self {
            action,
            lane: 0,
            start,
            length,
            speed: 1.0,
            ease_in: ease,
            ease_out: ease,
        }
    }

    /// The last frame the block covers.
    pub fn end(&self) -> Frame {
        self.start.saturating_add(self.length)
    }

    /// Whether the two run over more than one shared frame, so they need
    /// separate lanes. Blocks that only meet end to start can share one.
    pub fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end() && other.start < self.end()
    }

    /// Hold every number in range. Returns whether anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = *self;
        self.lane = self.lane.min(MAX_LANES - 1);
        self.start = self.start.clamp(REST_FRAME + 1, MAX_BLOCK_LENGTH);
        self.length = self.length.clamp(1, MAX_BLOCK_LENGTH);
        self.speed = if self.speed.is_finite() {
            self.speed.clamp(MIN_SPEED, MAX_SPEED)
        } else {
            1.0
        };
        self.ease_in = self.ease_in.clamp(0, self.length);
        self.ease_out = self.ease_out.clamp(0, self.length);
        *self != before
    }

    /// The action frame playing on timeline frame `frame` and how much of it
    /// shows, from 0 (the keys) to 1 (the action). `None` outside the block
    /// and on the rest pose.
    pub fn sample(&self, action_length: Frame, frame: f32) -> Option<(f32, f32)> {
        if frame < (REST_FRAME + 1) as f32 || frame < self.start as f32 || frame > self.end() as f32 {
            return None;
        }
        let since = frame - self.start as f32;
        let length = action_length.max(1) as f32;
        let played = since * self.speed;
        // the last frame of a pass is shown, not wrapped to the first
        let local = if played <= length + 1e-3 {
            played.min(length)
        } else {
            played % length
        };
        let ramp = |frames: f32, over: Frame| {
            if over > 0 {
                (frames / over as f32).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        let w = ramp(since, self.ease_in).min(ramp(self.end() as f32 - frame, self.ease_out));
        Some((local, w * w * (3.0 - 2.0 * w)))
    }
}

/// The blocks playing on `frame`, from the top lane down, so that applying
/// them in turn leaves the lowest lane on top.
pub fn playing<'a>(
    blocks: &'a [ActionBlock],
    actions: &'a [RigAction],
    frame: f32,
) -> impl Iterator<Item = (&'a ActionBlock, &'a RigAction, f32, f32)> {
    let lanes = if blocks.is_empty() { 0 } else { MAX_LANES };
    (0..lanes).flat_map(move |lane| {
        blocks
            .iter()
            .filter(move |b| b.lane == lane)
            .filter_map(move |b| {
                let act = actions.get(b.action).filter(|a| a.driver.is_none())?;
                let (local, weight) = b.sample(act.length, frame)?;
                Some((b, act, local, weight))
            })
    })
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Put the playing blocks' bone values over the keyed ones.
pub fn apply_to_bones(skeleton: &Skeleton, frame: f32, angles: &mut [f32], placing: &mut Placing) {
    for (_, act, local, w) in playing(&skeleton.blocks, &skeleton.actions, frame) {
        for keys in &act.bones {
            if keys.angle.is_animated()
                && let Some(a) = angles.get_mut(keys.bone)
            {
                *a = mix(*a, keys.angle.sample(local), w);
            }
            if keys.shift.is_animated()
                && let Some(s) = placing.shift.get_mut(keys.bone)
            {
                *s = s.lerp(keys.shift.sample(local), w);
            }
            if keys.stretch.is_animated()
                && let Some(s) = placing.stretch.get_mut(keys.bone)
            {
                *s = mix(*s, keys.stretch.sample(local), w).clamp(MIN_STRETCH, MAX_STRETCH);
            }
        }
    }
}

/// Put the playing blocks' points over shape `index` of `layer`.
pub fn apply_to_shape(
    shape: &mut Cow<'_, Shape>,
    blocks: &[ActionBlock],
    actions: &[RigAction],
    frame: f32,
    layer: LayerId,
    index: usize,
) {
    for (_, act, local, w) in playing(blocks, actions, frame) {
        let Some(path) = act.shape_keys(layer, index).and_then(|k| sample_keys(k, local)) else {
            continue;
        };
        if !path.same_structure(&shape.path) {
            continue;
        }
        if let Some(mixed) = Path::lerp(&shape.path, &path, w) {
            shape.to_mut().path = mixed;
        }
    }
}

impl Skeleton {
    /// Keep the actions `keep` accepts, and renumber the controllers and
    /// blocks that name them; those of a removed action go with it.
    pub fn retain_actions(&mut self, mut keep: impl FnMut(&mut RigAction) -> bool) {
        let mut next = 0;
        let mut map = Vec::with_capacity(self.actions.len());
        self.actions.retain_mut(|a| {
            let kept = keep(a);
            map.push(kept.then(|| {
                next += 1;
                next - 1
            }));
            kept
        });
        self.remap_actions(&map);
    }

    /// Put `action` into the list at `index`, keeping controllers and blocks
    /// on the actions they named.
    pub fn insert_action_at(&mut self, index: usize, action: RigAction) {
        let index = index.min(self.actions.len());
        let map: Vec<Option<usize>> = (0..self.actions.len())
            .map(|i| Some(if i < index { i } else { i + 1 }))
            .collect();
        self.actions.insert(index, action);
        self.remap_actions(&map);
    }

    fn remap_actions(&mut self, map: &[Option<usize>]) {
        let get = |i: usize| map.get(i).copied().flatten();
        for c in &mut self.controllers {
            c.links
                .retain_mut(|l| get(l.action).map(|n| l.action = n).is_some());
        }
        self.blocks
            .retain_mut(|b| get(b.action).map(|n| b.action = n).is_some());
    }

    /// The highest lane a new or moved block can sit in without running into
    /// another: the first free one from the top. `skip` is the block itself.
    pub fn free_lane(&self, block: &ActionBlock, skip: Option<usize>) -> Option<u8> {
        (0..MAX_LANES).find(|lane| {
            !self
                .blocks
                .iter()
                .enumerate()
                .any(|(i, b)| Some(i) != skip && b.lane == *lane && b.overlaps(block))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vec2;
    use crate::actions::BoneKeys;
    use crate::anim::{Channel, Interpolation};

    fn rig() -> Skeleton {
        let mut s = Skeleton::default();
        s.add("arm", None, Vec2::ZERO, 10.0, 0.0);
        s.add("leg", None, Vec2::ZERO, 10.0, 0.0);
        let mut act = RigAction::new("raise", None, 10);
        act.bones.push(BoneKeys::new(
            0,
            Channel::new(0.0)
                .with_key(0, 1.0, Interpolation::Linear)
                .with_key(10, 2.0, Interpolation::Linear),
        ));
        s.actions.push(act);
        s
    }

    fn angles(s: &Skeleton, frame: f32) -> Vec<f32> {
        let (mut angles, mut placing) = (vec![0.5, 0.5], Placing::default());
        s.placing(frame, &mut placing);
        apply_to_bones(s, frame, &mut angles, &mut placing);
        angles
    }

    #[test]
    fn a_block_wins_inside_its_span_and_only_on_the_bones_it_moves() {
        let mut s = rig();
        s.blocks.push(ActionBlock {
            ease_in: 0,
            ease_out: 0,
            ..ActionBlock::once(0, 5, 10)
        });
        assert_eq!(angles(&s, 4.0), [0.5, 0.5]);
        assert_eq!(angles(&s, 5.0), [1.0, 0.5]);
        assert_eq!(angles(&s, 10.0), [1.5, 0.5]);
        assert_eq!(
            angles(&s, 15.0),
            [2.0, 0.5],
            "the last frame is shown, not wrapped"
        );
        assert_eq!(angles(&s, 16.0), [0.5, 0.5]);
        assert_eq!(angles(&s, 0.0), [0.5, 0.5], "never on the rest pose");
    }

    #[test]
    fn a_longer_block_repeats_and_a_faster_one_plays_sooner() {
        let mut b = ActionBlock {
            ease_in: 0,
            ease_out: 0,
            ..ActionBlock::once(0, 1, 10)
        };
        b.length = 25;
        assert_eq!(b.sample(10, 16.0), Some((5.0, 1.0)));
        b.speed = 2.0;
        assert_eq!(b.sample(10, 4.0), Some((6.0, 1.0)));
    }

    #[test]
    fn a_block_eases_from_the_keys_and_back() {
        let b = ActionBlock::once(0, 1, 24);
        assert_eq!(b.ease_in, 4);
        assert_eq!(b.sample(24, 1.0).unwrap().1, 0.0);
        assert_eq!(b.sample(24, 3.0).unwrap().1, 0.5);
        assert_eq!(b.sample(24, 12.0).unwrap().1, 1.0);
        assert_eq!(b.sample(24, 25.0).unwrap().1, 0.0);
    }

    #[test]
    fn the_lower_lane_wins() {
        let mut s = rig();
        let mut low = RigAction::new("drop", None, 10);
        low.bones.push(BoneKeys::new(
            0,
            Channel::new(0.0).with_key(0, -1.0, Interpolation::Linear),
        ));
        s.actions.push(low);
        let flat = |action, lane| ActionBlock {
            lane,
            ease_in: 0,
            ease_out: 0,
            ..ActionBlock::once(action, 1, 10)
        };
        s.blocks = vec![flat(1, 1), flat(0, 0)];
        assert_eq!(angles(&s, 3.0)[0], -1.0);
    }

    #[test]
    fn blocks_follow_their_action_when_the_list_changes() {
        let mut s = rig();
        s.actions.push(RigAction::new("second", None, 5));
        s.blocks = vec![ActionBlock::once(0, 1, 10), ActionBlock::once(1, 20, 5)];
        s.insert_action_at(0, RigAction::new("first", None, 5));
        assert_eq!([s.blocks[0].action, s.blocks[1].action], [1, 2]);
        s.retain_actions(|a| a.name != "raise");
        assert_eq!(s.blocks.len(), 1);
        assert_eq!(s.actions[s.blocks[0].action].name, "second");
    }

    #[test]
    fn overlapping_blocks_take_separate_lanes() {
        let mut s = rig();
        s.blocks.push(ActionBlock::once(0, 1, 10));
        assert_eq!(s.free_lane(&ActionBlock::once(0, 5, 10), None), Some(1));
        assert_eq!(
            s.free_lane(&ActionBlock::once(0, 11, 10), None),
            Some(0),
            "end to start"
        );
    }
}
