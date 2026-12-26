//! Ready-made movements (walk, wave, blink, bounce, camera moves) and the
//! keys behind the scripting calls for the camera, switch layers, saved styles
//! and deleting keys.
//!
//! Every movement is one undo step and writes ordinary keys the animator can
//! change afterwards. The walk and wave maths is in `fanimate_core::motion`.

use fanimate_core::anim::{Channel, KeyList};
use fanimate_core::autorig::{Side, side_of};
use fanimate_core::motion::{self, Join, Motion, RunOptions, WalkOptions};
use fanimate_core::{
    Affine2, ChannelId, Color, Easing, Frame, GestureRecord, Interpolation, Keying, Layer, LayerId,
    LayerKind, MAX_GESTURE_RECORDS, Path, REST_FRAME, Shape, Skeleton, Stroke, Style, StylePreset, Vec2,
};

use std::f32::consts::{PI, TAU};

use super::{Editor, MouthCue, StatusKind};

/// The longest movement one call writes, in frames.
const MAX_PRESET_FRAMES: Frame = 2_400;

/// What a movement did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetReport {
    pub first: Frame,
    pub last: Frame,
    /// What could not be done and why, as sentences.
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WalkSettings {
    /// The playhead when left out (frame 1 from the rest pose).
    pub start: Option<Frame>,
    /// The end of the project when left out.
    pub end: Option<Frame>,
    /// Frames for two steps (one second when left out).
    pub cycle: Option<u32>,
    /// Ground covered in two steps as a part of the leg's length (1.12 when left out).
    pub stride: Option<f32>,
    pub in_place: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RunSettings {
    /// The playhead when left out (frame 1 from the rest pose).
    pub start: Option<Frame>,
    /// The end of the project when left out.
    pub end: Option<Frame>,
    /// Frames for two steps (two thirds of a second when left out).
    pub cycle: Option<u32>,
    /// Ground covered in two steps as a part of the leg's length (2.1 when left out).
    pub stride: Option<f32>,
    pub in_place: bool,
}

/// The ready-made camera moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraMove {
    PushIn,
    PullOut,
    PanLeft,
    PanRight,
    /// End with a layer filling the picture.
    FrameLayer,
}

impl CameraMove {
    pub fn label(self) -> &'static str {
        match self {
            Self::PushIn => "Push In",
            Self::PullOut => "Pull Out",
            Self::PanLeft => "Pan Left",
            Self::PanRight => "Pan Right",
            Self::FrameLayer => "Frame Selected Layer",
        }
    }
}

/// One camera key; a value left out keeps what the camera has there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraKey {
    pub frame: Frame,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub zoom: Option<f32>,
    /// Radians, positive clockwise.
    pub roll: Option<f32>,
    pub interp: Option<Interpolation>,
}

/// The lower-case words of a name.
fn words(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn has_word(name: &str, any: &[&str]) -> bool {
    words(name).iter().any(|w| any.contains(&w.as_str()))
}

/// Forget the keys from `first` to `last`, after holding what the channel had
/// just before, so the frames leading up to the movement do not drift.
fn clear_range<T: fanimate_core::anim::Animatable>(
    channel: &mut Channel<T>,
    first: Frame,
    last: Frame,
    keying: Keying,
) {
    let there = channel.keys.iter().any(|k| k.frame == first - 1);
    let held = (first > 1 && !there).then(|| channel.sample((first - 1) as f32));
    channel.keys.retain(|k| k.frame < first || k.frame > last);
    if let Some(value) = held {
        channel.write(first - 1, value, keying);
    }
}

/// The fewest frames on end that are taken for a movement and not for keys
/// someone made.
const MOVEMENT_FRAMES: usize = 8;

/// The fewest keys on end that belong to a movement, inside one.
const MOVEMENT_RUN: usize = 3;

/// The stretches of frames where a movement keyed `bones`: most of them turn
/// on frame after frame. Its last key is smooth, which parts it from a
/// movement that follows straight on.
fn movement_spans(skeleton: &Skeleton, bones: &[usize]) -> Vec<(Frame, Frame)> {
    // for each frame, how many bones are keyed there and how many end there
    let mut keyed: std::collections::BTreeMap<Frame, (usize, usize)> = Default::default();
    for &bone in bones {
        for key in &skeleton.bones[bone].angle.keys {
            if key.frame > REST_FRAME {
                let at = keyed.entry(key.frame).or_default();
                at.0 += 1;
                at.1 += usize::from(key.interp == Interpolation::Smooth);
            }
        }
    }
    let enough = bones.len().clamp(1, 3);
    let mut spans = Vec::new();
    let mut open: Option<(Frame, Frame)> = None;
    let close = |open: &mut Option<(Frame, Frame)>, spans: &mut Vec<(Frame, Frame)>| {
        if let Some((from, to)) = open.take()
            && (to - from) as usize + 1 >= MOVEMENT_FRAMES
        {
            spans.push((from, to));
        }
    };
    for (frame, (count, ends)) in keyed {
        if count < enough {
            continue;
        }
        if open.is_some_and(|(_, to)| to + 1 != frame) {
            close(&mut open, &mut spans);
        }
        open = Some((open.map_or(frame, |o| o.0), frame));
        if 2 * ends > count {
            close(&mut open, &mut spans);
        }
    }
    close(&mut open, &mut spans);
    spans
}

/// The movements that are under `first..=last`, from `first` of the earliest
/// to the end of the latest.
fn movements_under(
    skeleton: &Skeleton,
    bones: &[usize],
    first: Frame,
    last: Frame,
) -> Option<(Frame, Frame)> {
    let mut under = movement_spans(skeleton, bones)
        .into_iter()
        .filter(|&(from, to)| to >= first && from <= last);
    let from = under.next()?;
    Some(under.fold(from, |all, span| (all.0, span.1)))
}

/// Remove the keys an earlier movement wrote from `first` to the end of
/// `span`, leaving keys that stand alone. `cut` is the value the channel had
/// before the movement and at `first - 1`; it returns what to hold from
/// `first` when the movement is cut part way.
fn forget<T: fanimate_core::anim::Animatable>(
    channel: &mut Channel<T>,
    first: Frame,
    span: (Frame, Frame),
    cut: impl Fn(T, T) -> T,
) -> bool {
    let frames: Vec<Frame> = channel.keys.iter().map(|k| k.frame).collect();
    let mut gone = Vec::new();
    for run in frames.chunk_by(|a, b| a + 1 == *b) {
        let inside: Vec<Frame> = run
            .iter()
            .copied()
            .filter(|&f| f > REST_FRAME && f >= first.max(span.0) && f <= span.1)
            .collect();
        if inside.len() >= MOVEMENT_RUN {
            gone.extend(inside);
        }
    }
    if gone.is_empty() {
        return false;
    }
    let before = channel.sample((span.0 - 1).max(REST_FRAME) as f32);
    let held = channel.sample((first - 1).max(REST_FRAME) as f32);
    channel.keys.retain(|k| gone.binary_search(&k.frame).is_err());
    if span.0 < first {
        let keying = Keying::new(REST_FRAME, Interpolation::Linear);
        channel.write(first - 1, held, keying);
        channel.write(first, cut(before, held), keying);
        // what is left of the earlier movement still ends where it was cut
        mark_end(channel, first - 1);
    }
    true
}

/// Take away what an earlier movement wrote on `bones` over `first..=last`:
/// their turns, moves and stretches. Returns the frames it covered.
fn forget_bones(
    skeleton: &mut Skeleton,
    bones: &[usize],
    first: Frame,
    last: Frame,
) -> Option<(Frame, Frame)> {
    let span = movements_under(skeleton, bones, first, last)?;
    for &i in bones {
        let bone = &mut skeleton.bones[i];
        forget(&mut bone.angle, first, span, |before, _| before);
        forget(&mut bone.shift, first, span, |before, _| before);
        forget(&mut bone.stretch, first, span, |before, _| before);
    }
    Some(span)
}

/// The frame whose pose is the figure standing, when a movement before `first`
/// left it in another: one that runs into `first`, or ended earlier with
/// nothing keyed since (a run on the spot holds its last stride).
fn standing_before(skeleton: &Skeleton, bones: &[usize], first: Frame) -> Option<Frame> {
    let spans = movement_spans(skeleton, bones);
    let mut at = spans
        .iter()
        .rposition(|s| s.0 + (MOVEMENT_RUN as Frame) <= first)?;
    let end = spans[at].1;
    // a key that only holds where the movement ended is not a new pose
    let keyed_since = bones.iter().any(|&b| {
        let bone = &skeleton.bones[b];
        let between = |frame: Frame| frame > end && frame < first;
        let at = end as f32;
        let turned = |v: f32| (v - bone.angle.sample(at) + PI).rem_euclid(TAU) - PI;
        bone.angle
            .keys
            .iter()
            .any(|k| between(k.frame) && turned(k.value).abs() > 0.02)
            || (bone.shift.keys.iter())
                .any(|k| between(k.frame) && k.value.distance(bone.shift.sample(at)) > 0.5)
            || (bone.stretch.keys.iter())
                .any(|k| between(k.frame) && (k.value - bone.stretch.sample(at)).abs() > 0.005)
    });
    if keyed_since {
        return None;
    }
    while at > 0 && spans[at - 1].1 + 1 >= spans[at].0 {
        at -= 1;
    }
    Some((spans[at].0 - 1).max(REST_FRAME))
}

/// Key `channel` back to `standing` on `first`, holding what it had until then.
fn settle<T: fanimate_core::anim::Animatable>(channel: &mut Channel<T>, first: Frame, standing: T) {
    if channel.keys.is_empty() {
        return;
    }
    let keying = Keying::new(REST_FRAME, Interpolation::Linear);
    if !channel.keys.iter().any(|k| k.frame == first - 1) {
        let held = channel.sample((first - 1) as f32);
        channel.write(first - 1, held, keying);
    }
    mark_end(channel, first - 1);
    channel.write(first, standing, keying);
}

/// Stand the bones up on `first`, as they were on `standing`.
fn stand_bones(skeleton: &mut Skeleton, bones: &[usize], first: Frame, standing: Frame) {
    let at = standing as f32;
    for &i in bones {
        let bone = &mut skeleton.bones[i];
        let (angle, shift, stretch) = (
            bone.angle.sample(at),
            bone.shift.sample(at),
            bone.stretch.sample(at),
        );
        let held = (first - 1) as f32;
        let turned = (bone.angle.sample(held) - angle + PI).rem_euclid(TAU) - PI;
        if turned.abs() > 0.02 {
            settle(&mut bone.angle, first, angle);
        }
        if bone.shift.sample(held).distance(shift) > 0.5 {
            settle(&mut bone.shift, first, shift);
        }
        if (bone.stretch.sample(held) - stretch).abs() > 0.005 {
            settle(&mut bone.stretch, first, stretch);
        }
    }
}

/// The pose a movement is entered from.
struct Entry {
    standing: Frame,
    /// By bone: its turn, move and length on the frame before the movement.
    bones: Vec<(usize, f32, Vec2, f32)>,
    /// Where the rig is there, and how far sideways it came in that frame.
    position: Vec2,
    travel: f32,
    /// The switches showing their walking drawing there.
    walking: Vec<LayerId>,
}

/// How a movement is run on from the one before it.
struct LeadIn {
    entry: Option<Entry>,
    /// Frames spent getting the feet into place, 0 when the rig cannot.
    frames: Frame,
}

/// Ease the first frames of a movement out of the pose it was entered from.
fn ease_from<T: fanimate_core::anim::Animatable>(
    channel: &mut Channel<T>,
    first: Frame,
    ramp: Frame,
    differs: bool,
    mix: impl Fn(T, f32) -> T,
) {
    if !differs {
        return;
    }
    let now: Vec<T> = (0..=ramp).map(|k| channel.sample((first + k) as f32)).collect();
    let keying = Keying::new(REST_FRAME, Interpolation::Linear);
    for (k, value) in now.into_iter().enumerate() {
        let t = (k + 1) as f32 / (ramp + 1) as f32;
        let t = t.min(1.0);
        let value = mix(value, t * t * (3.0 - 2.0 * t));
        let frame = first + k as Frame;
        // a key keeps its curve, so the end of the movement stays marked
        match channel.keys.iter_mut().find(|key| key.frame == frame) {
            Some(key) => key.value = value,
            None => channel.write(frame, value, keying),
        }
    }
}

/// Mark the key on `frame` as the last of a movement.
fn mark_end<T>(channel: &mut Channel<T>, frame: Frame) {
    if let Some(key) = channel.keys.iter_mut().find(|k| k.frame == frame) {
        key.interp = Interpolation::Smooth;
    }
}

/// The side-on drawing of a switch, shown while walking.
fn walking_child(children: &[Layer]) -> Option<String> {
    children
        .iter()
        .find(|c| has_word(&c.name, &["walk", "walking", "side"]))
        .map(|c| c.name.clone())
}

/// The name of the drawing a switch shows on `frame`.
fn shown_on(children: &[Layer], switch: &[fanimate_core::Key<String>], frame: Frame) -> Option<String> {
    fanimate_core::scene::switch_choice(children, switch, frame.max(0) as f32)
        .and_then(|i| children.get(i))
        .map(|c| c.name.clone())
}

/// The drawing to come back to after `walking`: the one shown on `frame`, or
/// else the last other one before it.
fn standing_drawing(
    children: &[Layer],
    switch: &[fanimate_core::Key<String>],
    frame: Frame,
    walking: &str,
) -> Option<String> {
    shown_on(children, switch, frame)
        .filter(|n| n != walking)
        .or_else(|| {
            switch
                .iter()
                .rfind(|k| k.frame <= frame && k.value != walking)
                .map(|k| k.value.clone())
        })
}

/// Switch layers below `layer` (itself included).
fn switches(layer: &Layer, out: &mut Vec<LayerId>) {
    if matches!(layer.kind, LayerKind::Switch { .. }) {
        out.push(layer.id);
    }
    for child in layer.kind.children().into_iter().flatten() {
        switches(child, out);
    }
}

/// Whether a name is that of an eye, and not of an eyebrow.
fn names_eyes(name: &str) -> bool {
    has_word(
        name,
        &["eye", "eyes", "eyelid", "eyelids", "lid", "lids", "blink"],
    )
}

/// Switch layers of eyes below `layer`: the switch, a layer it is in or one of
/// its drawings is named for them. A mouth with closed teeth is not an eye.
fn eye_switches(layer: &Layer, inside: bool, out: &mut Vec<LayerId>) {
    let inside = inside || names_eyes(&layer.name);
    if let LayerKind::Switch { children, .. } = &layer.kind
        && (inside || children.iter().any(|c| names_eyes(&c.name)))
    {
        out.push(layer.id);
    }
    for child in layer.kind.children().into_iter().flatten() {
        eye_switches(child, inside, out);
    }
}

/// One layer of an open eye: a drawing, or a switch of drawings.
struct EyeUnit {
    parent: Option<LayerId>,
    id: LayerId,
    name: String,
}

/// The layers of one eye (or of both, when their names give no side).
struct Eyes {
    parent: Option<LayerId>,
    /// What the closed-eye layer is called.
    name: &'static str,
    units: Vec<LayerId>,
    /// The closed-eye layer already there, when there is one.
    lid: Option<LayerId>,
    /// Otherwise what to draw in it.
    lines: Vec<Shape>,
}

fn eye_units(layers: &[Layer], parent: Option<LayerId>, inside: bool, out: &mut Vec<EyeUnit>) {
    for layer in layers {
        let name = &layer.name;
        let brow = has_word(name, &["brow", "brows", "eyebrow", "eyebrows"]);
        let eye = !brow && (inside || has_word(name, &["eye", "eyes"]));
        if eye && has_word(name, &["closed"]) {
            continue;
        }
        match &layer.kind {
            LayerKind::Vector { .. } | LayerKind::Switch { .. } if eye => out.push(EyeUnit {
                parent,
                id: layer.id,
                name: name.clone(),
            }),
            kind => {
                if let Some(children) = kind.children() {
                    eye_units(children, Some(layer.id), eye, out);
                }
            }
        }
    }
}

impl Editor {
    /// The bone layer a movement is for: `target` or the rig it is in, else
    /// the project's only rig.
    pub fn motion_rig(&self, target: Option<LayerId>) -> Result<LayerId, String> {
        let is_rig = |id: LayerId| matches!(self.doc.find(id).map(|l| &l.kind), Some(LayerKind::Bone { .. }));
        if let Some(id) = target {
            if is_rig(id) {
                return Ok(id);
            }
            if let Some(rig) = self.enclosing_rig(id) {
                return Ok(rig);
            }
        }
        let mut rigs = Vec::new();
        self.doc.walk(|l| {
            if matches!(l.kind, LayerKind::Bone { .. }) {
                rigs.push(l.id);
            }
        });
        match rigs[..] {
            [only] => Ok(only),
            [] => Err("This needs a rig: there is no bone layer. Build bones first".into()),
            _ => Err("Select the bone layer to animate".into()),
        }
    }

    fn preset_range(&self, start: Option<Frame>, end: Option<Frame>, least: Frame) -> (Frame, Frame) {
        let first = start.unwrap_or_else(|| self.current_frame()).max(1);
        let last = end
            .unwrap_or_else(|| self.doc.end.max(first + least))
            .clamp(first + 1, first + MAX_PRESET_FRAMES);
        (first, last)
    }

    /// Frames per 24th of a second.
    fn rate(&self) -> f32 {
        (self.doc.fps / 24.0).clamp(0.25, 10.0)
    }

    fn preset_keying(&self, interp: Interpolation) -> Keying {
        Keying::new(REST_FRAME, interp)
    }

    fn unlocked(&self, id: LayerId) -> Result<(), String> {
        if self.is_locked(id) {
            return Err("The layer is locked".into());
        }
        Ok(())
    }

    /// Walk a rig from `start` to `end`: legs with planted feet, arms, body
    /// and any loose cloth bones, the whole rig moving forward. A switch in
    /// the rig with a side-on drawing named "walking" or "side" is switched
    /// to for the walk.
    pub fn walk(&mut self, target: Option<LayerId>, settings: WalkSettings) -> Result<PresetReport, String> {
        let rig = self.motion_rig(target)?;
        self.unlocked(rig)?;
        let cycle = settings
            .cycle
            .unwrap_or_else(|| self.doc.fps.round().max(8.0) as u32)
            .clamp(8, 240);
        let (first, last) = self.preset_range(settings.start, settings.end, cycle as Frame);
        let stride = settings.stride.unwrap_or(1.12);
        if !stride.is_finite() {
            return Err("The stride must be a number".into());
        }
        let skeleton = self.rig_skeleton(rig, first)?;
        let mut lead = self.lead_in(rig, &skeleton, first, 12.0, last - first);
        if motion::reshaped(&skeleton, first) {
            lead.frames = 0;
        }
        let motion = motion::walk(
            &skeleton,
            WalkOptions {
                first,
                last: last - lead.frames,
                cycle,
                stride,
                in_place: settings.in_place,
            },
        )?;
        let travelling = !settings.in_place || motion.hips.is_none();
        Ok(self.apply_body(rig, "Walk", &skeleton, motion, travelling, lead))
    }

    /// The rig's skeleton as a movement from `first` should find it.
    fn rig_skeleton(&self, rig: LayerId, first: Frame) -> Result<Skeleton, String> {
        match self.doc.find(rig).map(|l| &l.kind) {
            Some(LayerKind::Bone { skeleton, .. }) => {
                let mut out = skeleton.clone();
                let all: Vec<usize> = (0..out.bones.len()).collect();
                let standing = standing_before(&out, &all, first);
                forget_bones(&mut out, &all, first, first + MAX_PRESET_FRAMES);
                if let Some(standing) = standing {
                    stand_bones(&mut out, &all, first, standing);
                }
                Ok(out)
            }
            _ => Err("This needs a rig".into()),
        }
    }

    /// Run a rig from `start` to `end`: a wind-up, the run and a stop, or a
    /// loop on the spot. A switch with a side-on drawing is switched to, as
    /// for the walk.
    pub fn run_cycle(
        &mut self,
        target: Option<LayerId>,
        settings: RunSettings,
    ) -> Result<PresetReport, String> {
        let rig = self.motion_rig(target)?;
        self.unlocked(rig)?;
        let cycle = settings
            .cycle
            .unwrap_or_else(|| (self.doc.fps * 2.0 / 3.0).round() as u32)
            .clamp(8, 120);
        let (first, last) = self.preset_range(settings.start, settings.end, 3 * cycle as Frame);
        let stride = settings.stride.unwrap_or(2.1);
        if !stride.is_finite() {
            return Err("The stride must be a number".into());
        }
        let skeleton = self.rig_skeleton(rig, first)?;
        let mut lead = self.lead_in(rig, &skeleton, first, 10.0, last - first);
        if motion::reshaped(&skeleton, first) {
            lead.frames = 0;
        }
        let motion = motion::run(
            &skeleton,
            RunOptions {
                first,
                last: last - lead.frames,
                cycle,
                stride,
                in_place: settings.in_place,
            },
        )?;
        Ok(self.apply_body(rig, "Run", &skeleton, motion, !settings.in_place, lead))
    }

    /// Jump on the spot from `start`. `height` is how high the feet go as a
    /// part of the leg's length.
    pub fn jump(
        &mut self,
        target: Option<LayerId>,
        start: Option<Frame>,
        height: Option<f32>,
    ) -> Result<PresetReport, String> {
        let rig = self.motion_rig(target)?;
        self.unlocked(rig)?;
        let height = height.unwrap_or(0.3);
        if !(0.05..=2.0).contains(&height) {
            return Err("A jump is 0.05 to 2 times as high as the legs are long".into());
        }
        let first = start.unwrap_or_else(|| self.current_frame()).max(1);
        let skeleton = self.rig_skeleton(rig, first)?;
        let motion = motion::jump(&skeleton, first, height, self.rate())?;
        let lead = self.lead_in(rig, &skeleton, first, 10.0, MAX_PRESET_FRAMES);
        Ok(self.apply_body(rig, "Jump", &skeleton, motion, false, lead))
    }

    /// Breathing and shifting weight from `start` to `end`, as a loop.
    /// `breath` is seconds for one breath.
    pub fn idle(
        &mut self,
        target: Option<LayerId>,
        start: Option<Frame>,
        end: Option<Frame>,
        breath: Option<f32>,
    ) -> Result<PresetReport, String> {
        let rig = self.motion_rig(target)?;
        self.unlocked(rig)?;
        let breath = breath.unwrap_or(3.0);
        if !(1.0..=20.0).contains(&breath) {
            return Err("A breath takes 1 to 20 seconds".into());
        }
        let breath = breath * self.doc.fps;
        let (first, last) = self.preset_range(start, end, breath as Frame);
        let skeleton = self.rig_skeleton(rig, first)?;
        let motion = motion::idle(&skeleton, first, last, breath)?;
        let lead = self.lead_in(rig, &skeleton, first, 10.0, last - first);
        Ok(self.apply_body(rig, "Idle", &skeleton, motion, false, lead))
    }

    /// A hand gesture for a speaking character from `start`, marking `beats`
    /// points.
    pub fn talk_gesture(
        &mut self,
        target: Option<LayerId>,
        start: Option<Frame>,
        beats: Option<u32>,
        right: Option<bool>,
    ) -> Result<PresetReport, String> {
        let rig = self.motion_rig(target)?;
        self.unlocked(rig)?;
        let first = start.unwrap_or_else(|| self.current_frame()).max(1);
        let skeleton = self.rig_skeleton(rig, first)?;
        let motion = motion::talk(
            &skeleton,
            first,
            beats.unwrap_or(3),
            right.unwrap_or(true),
            self.rate(),
        )?;
        let lead = LeadIn {
            entry: None,
            frames: 0,
        };
        Ok(self.apply_body(rig, "Talk gesture", &skeleton, motion, false, lead))
    }

    /// The pose a movement is entered from and the frames the feet need to get
    /// ready, about `frames` 24ths of a second, within `room`.
    fn lead_in(&self, rig: LayerId, skeleton: &Skeleton, first: Frame, frames: f32, room: Frame) -> LeadIn {
        let entry = self.entry(rig, &motion::body_bones(skeleton), first);
        let frames = (frames * self.rate()).round() as Frame;
        let can = entry.is_some() && motion::can_join(skeleton) && room >= frames + 8;
        LeadIn {
            entry,
            frames: if can { frames } else { 0 },
        }
    }

    /// Write a movement that has a key on every frame, as one undo step.
    /// `skeleton` is the rig it was worked out from.
    fn apply_body(
        &mut self,
        rig: LayerId,
        label: &'static str,
        skeleton: &Skeleton,
        mut motion: Motion,
        move_rig: bool,
        lead: LeadIn,
    ) -> PresetReport {
        let first = motion.frames.first().map_or(1, |f| f.frame);
        let mut last = motion.frames.last().map_or(first, |f| f.frame);
        // a walk or a run shows the side-on drawing itself
        let travels = matches!(label, "Walk" | "Run");
        self.checkpoint(label);
        if !motion.lead.is_empty() && self.moving_legs(rig, first, last) {
            self.take_back_gestures(rig, &motion, first, last);
            self.write_gesture(rig, &motion);
        } else {
            // a gesture moves only the upper body: the legs stay as they are
            let entry = lead.entry.as_ref();
            // a walk or a run that is run on ends later than it was worked out
            let until = last + if travels { lead.frames } else { 0 };
            self.replace_movements(rig, &motion.bones, first, until);
            self.stand_up(rig, &motion.bones, first, entry);
            let joined = entry.filter(|_| lead.frames > 0).map(|e| {
                let from = self.join_from(rig, skeleton, first, e);
                let how = if travels { Join::Before } else { Join::Over };
                (from, how)
            });
            if let Some((from, how)) = &joined {
                motion = motion::join(skeleton, from, motion, *how, lead.frames as u32);
                last = motion.frames.last().map_or(first, |f| f.frame);
            }
            let move_rig = move_rig || motion.frames.iter().any(|f| f.offset.length() > 0.5);
            self.write_motion(rig, &motion, Interpolation::Linear, move_rig, last);
            if joined.is_none() {
                self.ease_in(rig, first, last, entry);
            } else if !travels && let Some(entry) = entry {
                // the side-on drawing stays until the feet are nearly together
                self.keep_walking(&entry.walking, first, first + (lead.frames * 3) / 4);
            }
            if travels {
                // a step is under way before the drawing turns side-on
                let from = if joined.is_some() {
                    first + (3.0 * self.rate()).round() as Frame
                } else {
                    first
                };
                // the standing drawing comes back as the weight settles, or a
                // little before the feet are still
                let early = (5.0 * self.rate()).round() as Frame;
                let back = motion
                    .swap
                    .or(motion.settled.map(|at| (at - early).max(from + 1)));
                self.switch_to_walking(rig, first, from, last, back);
            }
        }
        let mut notes = motion.notes.clone();
        if let Some(note) = self.limit_note(rig, &motion) {
            notes.push(note);
        }
        PresetReport { first, last, notes }
    }

    /// `entry` as the movement maths reads it, against the rig standing as
    /// `skeleton` has it on `first`.
    fn join_from(&self, rig: LayerId, skeleton: &Skeleton, first: Frame, entry: &Entry) -> motion::Entry {
        let at = first as f32;
        let mut from = motion::Entry {
            angles: skeleton.bones.iter().map(|b| b.angle.base).collect(),
            stretch: vec![1.0; skeleton.bones.len()],
            hips: Vec2::ZERO,
            root: Vec2::ZERO,
            speed: 0.0,
        };
        let parts = motion::rig_parts(skeleton);
        let mut rest = Vec::new();
        skeleton.rest_pose(&mut rest);
        for &(b, angle, shift, stretch) in &entry.bones {
            from.angles[b] = angle;
            from.stretch[b] = stretch / skeleton.bones[b].stretch_at(at).max(1e-3);
            if parts.hips == Some(b) {
                let by = shift - skeleton.bones[b].shift_at(at);
                let parent = skeleton.bones[b].parent.and_then(|p| rest.get(p));
                from.hips = parent.map_or(by, |p| p.transform_vector2(by));
            }
        }
        if let Some(layer) = self.doc.find(rig) {
            let now = layer.transform.sample(at);
            let turn = Affine2::from_scale_angle_translation(now.scale, now.rotation, Vec2::ZERO);
            if turn.matrix2.determinant().abs() > 1e-6 {
                let back = turn.inverse();
                from.root = back.transform_vector2(entry.position - now.position);
                from.speed = back.transform_vector2(Vec2::new(entry.travel, 0.0)).x;
            }
        }
        from
    }

    /// Leave the walking drawing of `switches_shown` up from `first` until
    /// `until`, where the drawing shown now comes back.
    fn keep_walking(&mut self, switches_shown: &[LayerId], first: Frame, until: Frame) {
        for &id in switches_shown {
            let Some(LayerKind::Switch { children, switch }) = self.doc.find(id).map(|l| &l.kind) else {
                continue;
            };
            let Some(walking) = walking_child(children) else {
                continue;
            };
            let Some(now) = standing_drawing(children, switch, first, &walking) else {
                continue;
            };
            self.write_switch(id, &[(first, walking), (until, now)], None);
        }
    }

    /// The pose a movement from `first` starts in, when an earlier one left the
    /// figure other than standing.
    fn entry(&self, rig: LayerId, bones: &[usize], first: Frame) -> Option<Entry> {
        let layer = self.doc.find(rig)?;
        let LayerKind::Bone { skeleton, .. } = &layer.kind else {
            return None;
        };
        let standing = standing_before(skeleton, bones, first)?;
        let at = (first - 1) as f32;
        Some(Entry {
            standing,
            bones: bones
                .iter()
                .map(|&b| {
                    let bone = &skeleton.bones[b];
                    (
                        b,
                        bone.angle.sample(at),
                        bone.shift.sample(at),
                        bone.stretch.sample(at),
                    )
                })
                .collect(),
            position: layer.transform.sample(at).position,
            travel: layer.transform.sample(at).position.x
                - layer.transform.sample((first - 2).max(0) as f32).position.x,
            walking: {
                let mut found = Vec::new();
                switches(layer, &mut found);
                found.retain(|&id| {
                    let Some(LayerKind::Switch { children, switch }) = self.doc.find(id).map(|l| &l.kind)
                    else {
                        return false;
                    };
                    walking_child(children).is_some()
                        && shown_on(children, switch, first - 1) == walking_child(children)
                });
                found
            },
        })
    }

    fn stand_up(&mut self, rig: LayerId, bones: &[usize], first: Frame, entry: Option<&Entry>) {
        let (Some(entry), Some(layer)) = (entry, self.doc.find_mut(rig)) else {
            return;
        };
        if let LayerKind::Bone { skeleton, .. } = &mut layer.kind {
            stand_bones(skeleton, bones, first, entry.standing);
        }
        let position = &mut layer.transform.position;
        let level = position.sample(entry.standing as f32).y;
        let held = position.sample((first - 1) as f32);
        if (held.y - level).abs() > 0.5 {
            settle(position, first, Vec2::new(held.x, level));
        }
    }

    /// Carry the pose a movement was entered from into its first frames.
    fn ease_in(&mut self, rig: LayerId, first: Frame, last: Frame, entry: Option<&Entry>) {
        let ramp = ((8.0 * self.rate()).round() as Frame).min(last - first);
        let (Some(entry), Some(layer)) = (entry, self.doc.find_mut(rig)) else {
            return;
        };
        let turn = |a: f32| (a + PI).rem_euclid(TAU) - PI;
        if let LayerKind::Bone { skeleton, .. } = &mut layer.kind {
            for &(b, angle, shift, stretch) in &entry.bones {
                let bone = &mut skeleton.bones[b];
                let differs = turn(bone.angle.sample(first as f32) - angle).abs() > 0.02;
                ease_from(&mut bone.angle, first, ramp, differs, |to, t| {
                    angle + turn(to - angle) * t
                });
                let differs = bone.shift.sample(first as f32).distance(shift) > 0.5;
                ease_from(&mut bone.shift, first, ramp, differs, |to, t| shift.lerp(to, t));
                let differs = (bone.stretch.sample(first as f32) - stretch).abs() > 0.005;
                ease_from(&mut bone.stretch, first, ramp, differs, |to, t| {
                    stretch + (to - stretch) * t
                });
            }
        }
        let position = &mut layer.transform.position;
        let height = entry.position.y;
        let differs = (position.sample(first as f32).y - height).abs() > 0.5;
        ease_from(position, first, ramp, differs, |to: Vec2, t| {
            Vec2::new(to.x, height + (to.y - height) * t)
        });
    }

    /// Whether a movement of the whole body is keyed somewhere on these frames.
    fn moving_legs(&self, rig: LayerId, first: Frame, last: Frame) -> bool {
        let Some(LayerKind::Bone { skeleton, .. }) = self.doc.find(rig).map(|l| &l.kind) else {
            return false;
        };
        let legs: Vec<usize> = motion::rig_parts(skeleton)
            .legs
            .iter()
            .flat_map(|l| [l.upper, l.lower])
            .collect();
        !legs.is_empty() && movements_under(skeleton, &legs, first, last).is_some()
    }

    /// A gesture on top of a walk or another movement: only the arm that makes
    /// it changes, easing out of the movement and back into it.
    fn write_gesture(&mut self, rig: LayerId, motion: &Motion) {
        let ramp = (8.0 * self.rate()).max(1.0);
        let keying = self.preset_keying(Interpolation::Linear);
        let Some(LayerKind::Bone { skeleton, .. }) = self.doc.find_mut(rig).map(|l| &mut l.kind) else {
            return;
        };
        let count = motion.frames.len();
        let mut records = Vec::new();
        for (slot, &bone) in motion.bones.iter().enumerate() {
            if !motion.lead.contains(&bone) {
                continue;
            }
            let id = skeleton.bones[bone].id;
            let channel = &mut skeleton.bones[bone].angle;
            let span = (motion.frames[0].frame, motion.frames[count - 1].frame);
            let inside = |channel: &Channel<f32>| {
                let keys = channel.keys.iter();
                keys.filter(|k| (span.0..=span.1).contains(&k.frame))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let before = inside(channel);
            let under: Vec<f32> = motion
                .frames
                .iter()
                .map(|f| channel.sample(f.frame as f32))
                .collect();
            for (k, (f, under)) in motion.frames.iter().zip(under).enumerate() {
                let t = (k.min(count - 1 - k) as f32 / ramp).min(1.0);
                let turn = (f.angles[slot] - under + PI).rem_euclid(TAU) - PI;
                let value = under + turn * t * t * (3.0 - 2.0 * t);
                // the key keeps its curve, so the movement under stays whole
                match channel.keys.iter_mut().find(|key| key.frame == f.frame) {
                    Some(key) => key.value = value,
                    None => channel.write(f.frame, value, keying),
                }
            }
            records.push(GestureRecord {
                bone: id,
                start: span.0,
                end: span.1,
                before,
                after: inside(channel),
            });
        }
        skeleton.gestures.extend(records);
        let over = skeleton.gestures.len().saturating_sub(MAX_GESTURE_RECORDS);
        skeleton.gestures.drain(..over);
        self.dirty = true;
    }

    /// Give a movement back the arm an earlier gesture took over it, where the
    /// keys are still as that gesture left them. The record is kept in the
    /// project (see [`GestureRecord`]).
    fn take_back_gestures(&mut self, rig: LayerId, motion: &Motion, first: Frame, last: Frame) {
        let Some(LayerKind::Bone { skeleton, .. }) = self.doc.find_mut(rig).map(|l| &mut l.kind) else {
            return;
        };
        // newest first, so gestures on top of each other come off in turn
        let mut records = std::mem::take(&mut skeleton.gestures);
        for i in (0..records.len()).rev() {
            let record = &records[i];
            if record.end < first || record.start > last {
                continue;
            }
            let Some(bone) = motion
                .lead
                .iter()
                .copied()
                .find(|&b| skeleton.bones[b].id == record.bone)
            else {
                continue;
            };
            let channel = &mut skeleton.bones[bone].angle;
            let inside = |k: &fanimate_core::Key<f32>| (record.start..=record.end).contains(&k.frame);
            if !channel.keys.iter().filter(|k| inside(k)).eq(record.after.iter()) {
                continue;
            }
            channel.keys.retain(|k| !inside(k));
            for key in &record.before {
                fanimate_core::anim::set_key_in(&mut channel.keys, key.frame, key.value, key.interp);
            }
            records.remove(i);
        }
        skeleton.gestures = records;
    }

    /// Take away what earlier movements wrote over `first..=last`: the keys of
    /// `bones`, the travel of the rig and the walking drawings.
    fn replace_movements(&mut self, rig: LayerId, bones: &[usize], first: Frame, last: Frame) {
        let Some(layer) = self.doc.find_mut(rig) else {
            return;
        };
        let LayerKind::Bone { skeleton, .. } = &mut layer.kind else {
            return;
        };
        let Some(span) = forget_bones(skeleton, bones, first, last) else {
            return;
        };
        // part way through a walk the rig stays where it got to, at its height from before
        let travelled = forget(&mut layer.transform.position, first, span, |before, held| {
            Vec2::new(held.x, before.y)
        });
        if travelled {
            self.forget_walking_drawings(rig, first, span);
        }
    }

    /// Undo what a walk or a run did to the switches of a rig on these frames.
    fn forget_walking_drawings(&mut self, rig: LayerId, first: Frame, span: (Frame, Frame)) {
        let mut found = Vec::new();
        if let Some(layer) = self.doc.find(rig) {
            switches(layer, &mut found);
        }
        for id in found {
            let Some(LayerKind::Switch { children, switch }) = self.doc.find_mut(id).map(|l| &mut l.kind)
            else {
                continue;
            };
            let Some(walking) = walking_child(children) else {
                continue;
            };
            // the drawing to come back to
            let before = switch
                .iter()
                .rfind(|k| k.frame < span.0.max(1) && k.value != walking)
                .map(|k| k.value.clone());
            let from = first.max(span.0);
            let mut removed = false;
            // one past the end: where a walk puts the standing drawing back
            switch.retain(|k| {
                if k.frame < from || k.frame > span.1 + 1 {
                    return true;
                }
                if k.value == walking {
                    removed = true;
                    return false;
                }
                !(removed && Some(&k.value) == before.as_ref())
            });
            let shown = fanimate_core::scene::switch_choice(children, switch, first as f32)
                .and_then(|i| children.get(i))
                .map(|c| c.name.clone());
            if shown.as_ref() == Some(&walking)
                && span.0 < first
                && let Some(before) = before
            {
                fanimate_core::anim::set_key_in(switch, first, before, Interpolation::Step);
            }
        }
    }

    /// Wave with one arm from `start`.
    pub fn wave(
        &mut self,
        target: Option<LayerId>,
        start: Option<Frame>,
        swings: Option<u32>,
        right: Option<bool>,
    ) -> Result<PresetReport, String> {
        let rig = self.motion_rig(target)?;
        self.unlocked(rig)?;
        let first = start.unwrap_or_else(|| self.current_frame()).max(1);
        let rate = self.rate();
        let Some(LayerKind::Bone { skeleton, .. }) = self.doc.find(rig).map(|l| &l.kind) else {
            return Err("This needs a rig".into());
        };
        let mut motion = motion::wave(skeleton, first, swings.unwrap_or(3), right.unwrap_or(true), rate)?;
        let last = motion.frames.last().map_or(first, |f| f.frame);
        // an earlier wave from here may have swung for longer: it is known by
        // its keys being exactly where such a wave puts them
        let mut over = last;
        for longer in (swings.unwrap_or(3) + 1..=12).rev() {
            let old = motion::wave(skeleton, first, longer, right.unwrap_or(true), rate)?;
            let end = old.frames.last().map_or(first, |f| f.frame);
            let keys = &skeleton.bones[old.bones[0]].angle.keys;
            let there = keys.iter().map(|k| k.frame).filter(|f| (first..=end).contains(f));
            if there.eq(old.frames.iter().map(|f| f.frame)) {
                over = end;
                break;
            }
        }
        // begin and end wherever the arm already is
        for (slot, &bone) in motion.bones.iter().enumerate() {
            let angle = &skeleton.bones[bone].angle;
            if let Some(f) = motion.frames.first_mut() {
                f.angles[slot] = angle.sample(first as f32);
            }
            if let Some(f) = motion.frames.last_mut() {
                f.angles[slot] = angle.sample(over as f32);
            }
        }
        self.checkpoint("Wave");
        self.write_motion(rig, &motion, Interpolation::Smooth, false, over);
        let mut notes = motion.notes.clone();
        if let Some(note) = self.limit_note(rig, &motion) {
            notes.push(note);
        }
        Ok(PresetReport { first, last, notes })
    }

    /// Write a movement as keys, first clearing its frames up to `over`.
    fn write_motion(
        &mut self,
        rig: LayerId,
        motion: &Motion,
        interp: Interpolation,
        move_rig: bool,
        over: Frame,
    ) {
        let Some(first) = motion.frames.first().map(|f| f.frame) else {
            return;
        };
        let keying = self.preset_keying(interp);
        let Some(layer) = self.doc.find_mut(rig) else {
            return;
        };
        if move_rig {
            let at = layer.transform.sample(first as f32);
            let turn = Affine2::from_scale_angle_translation(at.scale, at.rotation, Vec2::ZERO);
            clear_range(&mut layer.transform.position, first, over, keying);
            for f in &motion.frames {
                let to = at.position + turn.transform_vector2(f.offset);
                layer.transform.position.write(f.frame, to, keying);
            }
        }
        if let LayerKind::Bone { skeleton, .. } = &mut layer.kind {
            for (slot, &bone) in motion.bones.iter().enumerate() {
                let angle = &mut skeleton.bones[bone].angle;
                clear_range(angle, first, over, keying);
                for f in &motion.frames {
                    angle.write(f.frame, f.angles[slot], keying);
                }
            }
            // moves and stretches are on top of what the rig has where the movement starts
            for (slot, &bone) in motion.stretched.iter().enumerate() {
                let channel = &mut skeleton.bones[bone].stretch;
                let from = channel.sample(first as f32);
                clear_range(channel, first, over, keying);
                for f in &motion.frames {
                    channel.write(f.frame, from * f.stretch[slot], keying);
                }
            }
            if let Some(bone) = motion.hips {
                let parent = skeleton.bones[bone].parent;
                let mut rest = Vec::new();
                skeleton.rest_pose(&mut rest);
                let inverse = parent.and_then(|p| rest.get(p)).map(|p| p.inverse());
                let channel = &mut skeleton.bones[bone].shift;
                let from = channel.sample(first as f32);
                clear_range(channel, first, over, keying);
                for f in &motion.frames {
                    let by = inverse.map_or(f.shift, |p| p.transform_vector2(f.shift));
                    channel.write(f.frame, from + by, keying);
                }
            }
        }
        // a key on every frame is marked where it ends (see `movement_spans`)
        if interp == Interpolation::Linear {
            let end = motion.frames.last().map_or(first, |f| f.frame);
            if let LayerKind::Bone { skeleton, .. } = &mut layer.kind {
                for &bone in &motion.bones {
                    let bone = &mut skeleton.bones[bone];
                    mark_end(&mut bone.angle, end);
                    mark_end(&mut bone.shift, end);
                    mark_end(&mut bone.stretch, end);
                }
            }
        }
        self.dirty = true;
    }

    fn limit_note(&self, rig: LayerId, motion: &Motion) -> Option<String> {
        let LayerKind::Bone { skeleton, .. } = &self.doc.find(rig)?.kind else {
            return None;
        };
        let mut held: Vec<&str> = Vec::new();
        for (slot, &bone) in motion.bones.iter().enumerate() {
            let bone = &skeleton.bones[bone];
            if motion
                .frames
                .iter()
                .any(|f| (bone.clamp(f.angles[slot]) - f.angles[slot]).abs() > 0.03)
            {
                held.push(&bone.name);
            }
        }
        (!held.is_empty()).then(|| format!("angle limits held back {}", held.join(", ")))
    }

    /// Show the side-on drawing of every switch in the rig that has one, for
    /// a movement over `first..=last`: from `from`, until `back` when the
    /// figure comes to rest.
    fn switch_to_walking(
        &mut self,
        rig: LayerId,
        first: Frame,
        from: Frame,
        last: Frame,
        back: Option<Frame>,
    ) {
        let mut found = Vec::new();
        if let Some(layer) = self.doc.find(rig) {
            switches(layer, &mut found);
        }
        for id in found {
            let Some(LayerKind::Switch { children, switch }) = self.doc.find(id).map(|l| &l.kind) else {
                continue;
            };
            let Some(walking) = walking_child(children) else {
                continue;
            };
            let held = shown_on(children, switch, first - 1);
            // coming out of another walk, the drawing to come back to is the
            // one from before it
            let before = if held.as_ref() == Some(&walking) {
                standing_drawing(children, switch, first, &walking)
            } else {
                held.clone()
            };
            let after = last < self.doc.end;
            let mut keys = vec![(from, walking)];
            if let Some(held) = held.filter(|_| first > 0) {
                keys.insert(0, (first - 1, held));
            }
            if let Some(before) = before {
                match back {
                    Some(at) if at > from => keys.push((at, before)),
                    _ if after => keys.push((last + 1, before)),
                    _ => {}
                }
            }
            self.write_switch(id, &keys, Some((first, last)));
        }
    }

    fn write_switch(&mut self, id: LayerId, keys: &[(Frame, String)], clear: Option<(Frame, Frame)>) {
        if let Some(LayerKind::Switch { switch, .. }) = self.doc.find_mut(id).map(|l| &mut l.kind) {
            if let Some((first, last)) = clear {
                switch.retain(|k| k.frame < first || k.frame > last);
            }
            for (frame, name) in keys {
                fanimate_core::anim::set_key_in(switch, *frame, name.clone(), Interpolation::Step);
            }
        }
        self.dirty = true;
    }

    /// Key which child a switch layer shows. One undo step.
    pub fn set_switch_keys(&mut self, id: LayerId, keys: &[(Frame, String)]) -> Result<(), String> {
        self.unlocked(id)?;
        let Some(LayerKind::Switch { children, .. }) = self.doc.find(id).map(|l| &l.kind) else {
            return Err("It is not a switch layer".into());
        };
        let mut ready = Vec::with_capacity(keys.len());
        for (frame, name) in keys {
            let child = children
                .iter()
                .find(|c| c.name == *name)
                .or_else(|| children.iter().find(|c| c.name.eq_ignore_ascii_case(name)));
            let Some(child) = child else {
                let names: Vec<&str> = children.iter().map(|c| c.name.as_str()).collect();
                return Err(format!(
                    "The switch layer has no child \"{name}\": it has {}",
                    names.join(", ")
                ));
            };
            if *frame < 0 {
                return Err("A frame is 0 or later".into());
            }
            ready.push((*frame, child.name.clone()));
        }
        self.checkpoint("Switch layer");
        self.write_switch(id, &ready, None);
        Ok(())
    }

    /// Blink from `start` to `end`, about every `every` seconds. A switch
    /// with a child named "closed" is switched; otherwise layers named as
    /// eyes are hidden and a lid line, drawn once in a "closed eye" layer the
    /// artist can redraw, shows. `target` limits it to one layer's eyes.
    pub fn blink(
        &mut self,
        target: Option<LayerId>,
        start: Option<Frame>,
        end: Option<Frame>,
        every: Option<f32>,
    ) -> Result<PresetReport, String> {
        let every = every.unwrap_or(3.0);
        if !(0.5..=60.0).contains(&every) {
            return Err("Blink every 0.5 to 60 seconds".into());
        }
        let (first, last) = self.preset_range(start, end, (self.doc.fps * every) as Frame);
        let shut = (3.0 * self.rate()).round().max(2.0) as Frame;
        let gap = every * self.doc.fps;
        let mut times = Vec::new();
        let mut at = first as f32 + gap * 0.3;
        for k in 0u32.. {
            // a little uneven, the same on every run
            let jitter = (k.wrapping_mul(2_654_435_761) % 1000) as f32 / 1000.0 - 0.5;
            let frame = (at + jitter * gap * 0.4).round() as Frame;
            if frame + shut + 1 > last {
                break;
            }
            times.push(frame.max(first));
            at += gap;
        }
        if times.is_empty() {
            times.push(first);
        }

        let scope: Vec<&Layer> = match target.and_then(|id| self.doc.find(id)) {
            Some(layer) => vec![layer],
            None => self.doc.layers.iter().collect(),
        };
        let mut found = Vec::new();
        scope.iter().for_each(|l| eye_switches(l, false, &mut found));
        // a switch pointed at is taken at its word
        if let Some(id) = target
            && self
                .doc
                .find(id)
                .is_some_and(|l| matches!(l.kind, LayerKind::Switch { .. }))
            && !found.contains(&id)
        {
            found.push(id);
        }
        let closed: Vec<(LayerId, String, String)> = found
            .iter()
            .filter_map(|&id| {
                let LayerKind::Switch { children, switch } = &self.doc.find(id)?.kind else {
                    return None;
                };
                let shut = children
                    .iter()
                    .find(|c| has_word(&c.name, &["closed", "shut", "blink"]))?;
                let open = fanimate_core::scene::switch_choice(children, switch, first as f32)
                    .and_then(|i| children.get(i))
                    .filter(|c| c.id != shut.id)
                    .or_else(|| children.iter().find(|c| c.id != shut.id))?;
                Some((id, open.name.clone(), shut.name.clone()))
            })
            .collect();
        if !closed.is_empty() {
            for (id, ..) in &closed {
                self.unlocked(*id)?;
            }
            self.checkpoint("Blink");
            for (id, open, closed) in &closed {
                if let Some(LayerKind::Switch { switch, .. }) = self.doc.find_mut(*id).map(|l| &mut l.kind) {
                    let old: Vec<Frame> = switch
                        .iter()
                        .filter(|k| k.value == *closed && (first..=last).contains(&k.frame))
                        .map(|k| k.frame)
                        .collect();
                    switch.retain(|k| {
                        !old.iter().any(|&t| {
                            k.frame == t || (k.value == *open && k.frame > t && k.frame <= t + shut)
                        })
                    });
                }
                let keys: Vec<(Frame, String)> = times
                    .iter()
                    .flat_map(|&t| [(t, closed.clone()), (t + shut, open.clone())])
                    .collect();
                self.write_switch(*id, &keys, None);
            }
            return Ok(PresetReport {
                first,
                last,
                notes: Vec::new(),
            });
        }

        let eyes = self.eyes(target, first as f32);
        if eyes.is_empty() {
            return Err(
                "A blink needs eyes drawn as vector layers named \"eye\", or a switch layer with a child named \"closed\""
                    .into(),
            );
        }
        for eye in &eyes {
            for &id in &eye.units {
                self.unlocked(id)?;
            }
        }
        self.checkpoint("Blink");
        let step = self.preset_keying(Interpolation::Step);
        for eye in eyes {
            let lid = match eye.lid {
                Some(id) => id,
                None => self.add_lid(&eye),
            };
            // where the lids already close in this range, from an earlier blink
            let old: Vec<Frame> = self.doc.find(lid).map_or_else(Vec::new, |l| {
                l.opacity
                    .keys
                    .iter()
                    .filter(|k| k.value > 0.5 && (first..=last).contains(&k.frame))
                    .map(|k| k.frame - 1)
                    .collect()
            });
            for &id in eye.units.iter().chain([&lid]) {
                let Some(layer) = self.doc.find_mut(id) else {
                    continue;
                };
                layer
                    .opacity
                    .keys
                    .retain(|k| !old.iter().any(|&t| (t..=t + shut).contains(&k.frame)));
                // read with the earlier blink gone, or a start on a closed frame
                // would keep the eyes shut for good
                let (open, shut_to) = if id == lid {
                    (0.0, 1.0)
                } else {
                    (layer.opacity.sample(first as f32), 0.0)
                };
                for &t in &times {
                    clear_range(&mut layer.opacity, t, t + shut, step);
                    layer.opacity.write(t, open, step);
                    layer.opacity.write(t + 1, shut_to, step);
                    layer.opacity.write(t + shut, open, step);
                }
            }
        }
        self.dirty = true;
        Ok(PresetReport {
            first,
            last,
            notes: Vec::new(),
        })
    }

    /// The open eyes drawn as ordinary layers, one entry for each group of
    /// layers that sit together (usually a side of the face).
    fn eyes(&self, target: Option<LayerId>, at: f32) -> Vec<Eyes> {
        let mut found = Vec::new();
        eye_units(&self.doc.layers, None, false, &mut found);
        found.retain(|u| target.is_none_or(|t| self.doc.is_within(u.id, t)));
        let mut groups: Vec<(Option<LayerId>, Option<Side>, Vec<EyeUnit>)> = Vec::new();
        for unit in found {
            let side = side_of(&unit.name);
            match groups.iter_mut().find(|g| g.0 == unit.parent && g.1 == side) {
                Some(g) => g.2.push(unit),
                None => groups.push((unit.parent, side, vec![unit])),
            }
        }
        groups
            .into_iter()
            .filter_map(|(parent, side, units)| {
                let name = match side {
                    Some(Side::L) => "closed eye left",
                    Some(Side::R) => "closed eye right",
                    None => "closed eye",
                };
                let siblings = match parent {
                    Some(id) => self.doc.find(id)?.kind.children()?,
                    None => &self.doc.layers,
                };
                let lid = siblings.iter().find(|l| l.name == name).map(|l| l.id);
                let lines = match lid {
                    Some(_) => Vec::new(),
                    None => self.lid_lines(&units, at),
                };
                if lid.is_none() && lines.is_empty() {
                    return None;
                }
                Some(Eyes {
                    parent,
                    name,
                    units: units.iter().map(|u| u.id).collect(),
                    lid,
                    lines,
                })
            })
            .collect()
    }

    /// A closed lid for each eye among `units`, in their parent's space: one
    /// gentle curve in the colour and weight of the artwork's own lines.
    fn lid_lines(&self, units: &[EyeUnit], at: f32) -> Vec<Shape> {
        // (box, the shape whose binding the lid takes)
        let mut boxes: Vec<(Vec2, Vec2, &Shape)> = Vec::new();
        // (named as a lid or lash, width, colour)
        let mut lines: Vec<(bool, f32, Color)> = Vec::new();
        let mut fills: Vec<Color> = Vec::new();
        for unit in units {
            let Some(layer) = self.doc.find(unit.id) else {
                continue;
            };
            let outer = layer.transform.sample(at).to_affine();
            let drawn = match &layer.kind {
                LayerKind::Switch { children, switch } => {
                    fanimate_core::scene::switch_choice(children, switch, at)
                        .and_then(|i| children.get(i))
                        .map(|c| (c, outer * c.transform.sample(at).to_affine()))
                }
                _ => Some((layer, outer)),
            };
            let Some((
                Layer {
                    kind: LayerKind::Vector { shapes },
                    composite,
                    ..
                },
                to_parent,
            )) = drawn
            else {
                continue;
            };
            let grown = to_parent.matrix2.determinant().abs().sqrt();
            for shape in shapes.iter().filter(|s| s.visible) {
                if let Some(stroke) = shape.style.stroke.filter(|s| s.color.a > 0.9) {
                    let named = has_word(&shape.name, &["lid", "lash", "lashes"]);
                    lines.push((named, stroke.width * grown, stroke.color));
                }
                fills.extend(shape.style.fill.filter(|c| c.a > 0.9));
                // a clipped layer shows only inside another, so it has no say
                // in how big the eye is
                if composite.clip {
                    continue;
                }
                let points = shape.path.polylines(0.25);
                let mut all = points
                    .iter()
                    .flat_map(|(p, _)| p.iter())
                    .map(|&p| to_parent.transform_point2(p));
                if let Some(first) = all.next() {
                    let (lo, hi) = all.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
                    if lo.is_finite() && hi.is_finite() {
                        boxes.push((lo, hi, shape));
                    }
                }
            }
        }
        // shapes that overlap are one eye; widest first, so a highlight or a
        // lash never stands for the eye
        boxes.sort_by(|a, b| (b.1.x - b.0.x).total_cmp(&(a.1.x - a.0.x)));
        let mut eyes: Vec<(Vec2, Vec2, &Shape)> = Vec::new();
        for (lo, hi, shape) in boxes {
            match eyes
                .iter_mut()
                .find(|e| lo.cmple(e.1).all() && hi.cmpge(e.0).all())
            {
                Some(e) => {
                    e.0 = e.0.min(lo);
                    e.1 = e.1.max(hi);
                }
                None => eyes.push((lo, hi, shape)),
            }
        }
        let line = lines
            .iter()
            .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
            .map(|l| (l.1, l.2));
        eyes.into_iter()
            .map(|(lo, hi, from)| {
                let size = hi - lo;
                let (width, color) = line.unwrap_or_else(|| {
                    let dark = fills
                        .iter()
                        .copied()
                        .min_by(|a, b| (a.r + a.g + a.b).total_cmp(&(b.r + b.g + b.b)));
                    (
                        (size.x * 0.07).max(1.0),
                        dark.unwrap_or(Color::rgb(0.0, 0.0, 0.0)),
                    )
                });
                let y = lo.y + 0.56 * size.y;
                // the curve's lowest point is three quarters of the way to its handles
                let down = 0.14 * size.y / 0.75;
                let (a, b) = (Vec2::new(lo.x, y), Vec2::new(hi.x, y));
                let path = Path::new().move_to(a).cubic_to(
                    a + Vec2::new(0.25 * size.x, down),
                    b + Vec2::new(-0.25 * size.x, down),
                    b,
                );
                let mut shape = Shape::new(
                    "closed lid",
                    path,
                    Style {
                        fill: None,
                        stroke: Some(Stroke { color, width }),
                    },
                );
                shape.bone = from.bone;
                // smooth binding: each end follows what the drawing's first point does
                shape.skin = from
                    .skin
                    .as_ref()
                    .and_then(|s| s.first())
                    .map(|w| vec![w.clone(); 2]);
                shape
            })
            .collect()
    }

    /// Put a hidden closed-eye drawing just above the open one.
    fn add_lid(&mut self, eye: &Eyes) -> LayerId {
        let mut lid = self.doc.new_layer(eye.name, LayerKind::vector(eye.lines.clone()));
        lid.opacity = Channel::new(0.0);
        let id = lid.id;
        let siblings = match eye.parent {
            Some(parent) => self.doc.find_mut(parent).and_then(|l| l.kind.children_mut()),
            None => Some(&mut self.doc.layers),
        };
        if let Some(siblings) = siblings {
            let top = siblings
                .iter()
                .rposition(|l| eye.units.contains(&l.id))
                .map_or(siblings.len(), |i| i + 1);
            // layers clipped to the eye stay clipped to the eye, not to the lid
            let at = top + siblings[top..].iter().take_while(|l| l.composite.clip).count();
            siblings.insert(at, lid);
        }
        id
    }

    /// Make a layer hop `bounces` times from where it is, `height` high, with
    /// squash and stretch about the bottom of its drawing.
    pub fn bounce(
        &mut self,
        id: LayerId,
        start: Option<Frame>,
        height: Option<f32>,
        bounces: Option<u32>,
    ) -> Result<PresetReport, String> {
        self.unlocked(id)?;
        if self.doc.find(id).is_none() {
            return Err("The layer is gone".into());
        }
        let first = start.unwrap_or_else(|| self.current_frame()).max(1);
        let was = self.frame;
        self.frame = first as f32;
        let bounds = self.layer_bounds(&[id]).pop().flatten();
        let parent_to_world = self.world(id);
        self.frame = was;
        let Some((lo, hi)) = bounds else {
            return Err("A bounce needs something drawn in the layer".into());
        };
        let Some(layer) = self.doc.find(id) else {
            return Err("The layer is gone".into());
        };
        let at = layer.transform.sample(first as f32);
        let tall = (hi.y - lo.y) * at.scale.y.abs();
        let height = height.unwrap_or((tall * 0.5).max(40.0));
        if !height.is_finite() || height <= 0.0 || !parent_to_world.is_finite() {
            return Err("The height must be a number above 0".into());
        }
        let bounces = bounces.unwrap_or(3).clamp(1, 20);
        let pivot = Vec2::new((lo.x + hi.x) / 2.0, hi.y);
        let rate = self.rate();
        let frames = |n: f32| (n * rate).round().max(1.0) as Frame;
        let size = at.scale;

        // (frame, height above ground, the curve leaving it) and (frame, squash)
        let mut heights: Vec<(Frame, f32, Interpolation)> = vec![(first, 0.0, Interpolation::Linear)];
        let mut squash: Vec<(Frame, f32, f32)> = vec![(first, 1.0, 1.0)];
        let mut t = first + frames(4.0);
        squash.push((t, 1.15, 0.82));
        let (mut high, mut air) = (height, 9.0 * (height / 150.0).sqrt().clamp(0.6, 2.5));
        heights.push((t, 0.0, Interpolation::Ease(Easing::EaseOut)));
        for n in 0..bounces {
            let half = frames(air);
            squash.push((t + frames(2.0), 0.9, 1.12));
            squash.push((t + half, 1.0, 1.0));
            heights.push((t + half, high, Interpolation::Ease(Easing::EaseIn)));
            squash.push((t + 2 * half - frames(1.0), 0.92, 1.1));
            t += 2 * half;
            heights.push((t, 0.0, Interpolation::Linear));
            squash.push((
                t + frames(1.0),
                1.0 + 0.18 * high / height,
                1.0 - 0.2 * high / height,
            ));
            if n + 1 < bounces {
                t += frames(3.0);
                heights.push((t, 0.0, Interpolation::Ease(Easing::EaseOut)));
            }
            high *= 0.5;
            air *= 0.72;
        }
        let last = t + frames(7.0);
        squash.push((last, 1.0, 1.0));
        heights.push((last, 0.0, Interpolation::Linear));

        self.checkpoint("Bounce");
        let keying = self.preset_keying(Interpolation::Smooth);
        let Some(layer) = self.doc.find_mut(id) else {
            return Err("The layer is gone".into());
        };
        layer.transform.set_pivot_keeping_look(pivot, first as f32);
        // setting the pivot may have moved the position, not the picture
        let ground = layer.transform.position.sample(first as f32);
        // an earlier bounce from here may have gone on for longer: its keys stay
        // over the same spot, a hop apart at most
        let mut over = last;
        if layer.transform.position.keys.iter().any(|k| k.frame == first) {
            for key in layer.transform.position.keys.iter().filter(|k| k.frame > last) {
                if key.frame - over > frames(25.0) || (key.value.x - ground.x).abs() > 0.01 {
                    break;
                }
                over = key.frame;
            }
        }
        clear_range(&mut layer.transform.position, first, over, keying);
        clear_range(&mut layer.transform.scale, first, over, keying);
        for (frame, up, interp) in heights {
            let keying = Keying::new(REST_FRAME, interp);
            layer
                .transform
                .position
                .write(frame, ground - Vec2::new(0.0, up), keying);
        }
        for (frame, wide, high) in squash {
            layer
                .transform
                .scale
                .write(frame, size * Vec2::new(wide, high), keying);
        }
        self.dirty = true;
        Ok(PresetReport {
            first,
            last,
            notes: Vec::new(),
        })
    }

    /// Key the camera. One undo step.
    pub fn set_camera_keys(&mut self, keys: &[CameraKey]) -> Result<(), String> {
        let finite = |v: Option<f32>| v.is_none_or(f32::is_finite);
        if keys
            .iter()
            .any(|k| k.frame < 0 || ![k.x, k.y, k.zoom, k.roll].into_iter().all(finite))
        {
            return Err("A camera key needs numbers on frame 0 or later".into());
        }
        if keys.iter().any(|k| k.zoom.is_some_and(|z| z <= 0.0)) {
            return Err("Zoom is above 0 (1 sees the whole canvas)".into());
        }
        self.checkpoint("Camera keys");
        let mut ordered = keys.to_vec();
        ordered.sort_by_key(|k| k.frame);
        for key in ordered {
            self.write_camera(&key);
        }
        Ok(())
    }

    fn write_camera(&mut self, key: &CameraKey) {
        let keying = self.preset_keying(key.interp.unwrap_or(self.key_interp));
        let camera = &mut self.doc.camera;
        let frame = key.frame;
        if key.x.is_some() || key.y.is_some() {
            let now = camera.position.sample(frame as f32);
            let to = Vec2::new(key.x.unwrap_or(now.x), key.y.unwrap_or(now.y));
            camera.position.write(frame, to, keying);
        }
        if let Some(zoom) = key.zoom {
            let range = fanimate_core::CAMERA_ZOOM;
            camera
                .zoom
                .write(frame, zoom.clamp(*range.start(), *range.end()), keying);
        }
        if let Some(roll) = key.roll {
            camera.roll.write(frame, roll, keying);
        }
        self.dirty = true;
    }

    /// A camera move from `start` to `end`, from wherever the camera is.
    pub fn camera_move(
        &mut self,
        kind: CameraMove,
        target: Option<LayerId>,
        start: Option<Frame>,
        end: Option<Frame>,
    ) -> Result<PresetReport, String> {
        let (first, last) = self.preset_range(start, end, self.doc.fps as Frame * 2);
        let camera = &self.doc.camera;
        let at = camera.position.sample(first as f32);
        let zoom = camera.zoom.sample(first as f32);
        let size = self.doc.size();
        let mut to = CameraKey {
            frame: last,
            interp: Some(Interpolation::Smooth),
            ..CameraKey::default()
        };
        match kind {
            CameraMove::PushIn => to.zoom = Some(zoom * 1.35),
            CameraMove::PullOut => to.zoom = Some(zoom / 1.35),
            CameraMove::PanLeft => to.x = Some(at.x - 0.2 * size.x / zoom),
            CameraMove::PanRight => to.x = Some(at.x + 0.2 * size.x / zoom),
            CameraMove::FrameLayer => {
                let id = target.ok_or("Select the layer to frame")?;
                let was = self.frame;
                self.frame = last as f32;
                let bounds = self.layer_bounds(&[id]).pop().flatten();
                let world = self.world(id);
                self.frame = was;
                let (lo, hi) = bounds.ok_or("There is nothing drawn in that layer to frame")?;
                let corners =
                    [lo, hi, Vec2::new(lo.x, hi.y), Vec2::new(hi.x, lo.y)].map(|c| world.transform_point2(c));
                let lo = corners.into_iter().fold(Vec2::splat(f32::MAX), Vec2::min);
                let hi = corners.into_iter().fold(Vec2::splat(f32::MIN), Vec2::max);
                let room = size / (hi - lo).max(Vec2::ONE);
                let middle = (lo + hi) / 2.0 - size / 2.0;
                to.x = Some(middle.x);
                to.y = Some(middle.y);
                to.zoom = Some(0.85 * room.x.min(room.y));
            }
        }
        self.checkpoint("Camera move");
        let keying = self.preset_keying(Interpolation::Smooth);
        let camera = &mut self.doc.camera;
        clear_range(&mut camera.position, first, last, keying);
        clear_range(&mut camera.zoom, first, last, keying);
        let from = CameraKey {
            frame: first,
            x: to.x.map(|_| at.x),
            y: to.y.map(|_| at.y).or(to.x.map(|_| at.y)),
            zoom: to.zoom.map(|_| zoom),
            roll: None,
            interp: Some(Interpolation::Smooth),
        };
        self.write_camera(&from);
        self.write_camera(&to);
        Ok(PresetReport {
            first,
            last,
            notes: Vec::new(),
        })
    }

    /// Delete the keys of a layer (or the camera when `layer` is `None`) on
    /// `frames`, in one of its channels or all of them. The rest pose's keys
    /// on frame 0 go only when 0 is named. Returns how many keys went.
    pub fn delete_keys(
        &mut self,
        layer: Option<LayerId>,
        channel: Option<ChannelId>,
        frames: &[Frame],
    ) -> Result<usize, String> {
        if let Some(id) = layer {
            self.unlocked(id)?;
            if self.doc.find(id).is_none() {
                return Err("The layer is gone".into());
            }
        }
        let mut gone = 0;
        let mut remove = |list: &mut dyn KeyList| {
            for &frame in frames {
                gone += usize::from(list.delete_key(frame));
            }
        };
        let before = self.doc.clone();
        match (layer, channel) {
            (Some(id), Some(ch)) => {
                if let Some(list) = self.doc.find_mut(id).and_then(|l| l.channel_keys_mut(ch)) {
                    remove(list);
                }
            }
            (Some(id), None) => {
                if let Some(l) = self.doc.find_mut(id) {
                    l.own_key_lists_mut(|list| remove(list));
                }
            }
            (None, channel) => {
                for ch in ChannelId::CAMERA {
                    if channel.is_none_or(|c| c == ch)
                        && let Some(list) = self.doc.camera.keys_mut(ch)
                    {
                        remove(list);
                    }
                }
            }
        }
        if gone > 0 {
            // the step must hold the document as it was before the keys went
            let after = std::mem::replace(&mut self.doc, before);
            self.checkpoint("Delete keyframes");
            self.doc = after;
            self.prune_key_selection();
            self.dirty = true;
        }
        Ok(gone)
    }

    /// Give shapes of a vector layer a saved style's fill and outline: one
    /// shape, or all of them. Returns how many changed.
    pub fn apply_style(
        &mut self,
        id: LayerId,
        index: Option<usize>,
        preset: &StylePreset,
    ) -> Result<usize, String> {
        self.unlocked(id)?;
        let Some(LayerKind::Vector { shapes, .. }) = self.doc.find(id).map(|l| &l.kind) else {
            return Err("A style goes on a vector layer's shapes".into());
        };
        if index.is_some_and(|i| i >= shapes.len()) {
            return Err(format!("The layer has {} shapes", shapes.len()));
        }
        if shapes.is_empty() {
            return Err("The layer has no shapes".into());
        }
        let outline = preset.outline.then_some(Stroke {
            color: preset.line,
            width: preset.width,
        });
        self.checkpoint("Apply style");
        let mut changed = 0;
        if let Some(LayerKind::Vector { shapes, .. }) = self.doc.find_mut(id).map(|l| &mut l.kind) {
            for (i, shape) in shapes.iter_mut().enumerate() {
                if index.is_some_and(|wanted| wanted != i) {
                    continue;
                }
                // a brush stroke is drawn with its line colour and keeps its own width
                let style = if shape.widths.is_some() {
                    Style {
                        fill: shape.style.fill,
                        stroke: Some(Stroke {
                            color: preset.line,
                            width: shape.style.stroke.map_or(preset.width, |s| s.width),
                        }),
                    }
                } else {
                    Style {
                        fill: preset.fill,
                        stroke: outline,
                    }
                };
                // keyed colours would win over the style
                shape.fill_keys = Default::default();
                shape.stroke_keys = Default::default();
                shape.style = style;
                changed += 1;
            }
        }
        self.dirty = true;
        Ok(changed)
    }

    /// Mouth cues worked out from how loud a sound layer is, for when
    /// Rhubarb cannot be run: shut, a little open, open, wide. It follows the
    /// rhythm of speech, not its sounds.
    pub fn loudness_cues(&self, audio: LayerId) -> Result<(Vec<MouthCue>, Frame), String> {
        let Some(LayerKind::Audio(sound)) = self.doc.find(audio).map(|l| &l.kind) else {
            return Err("It is not a sound layer".into());
        };
        let media = self
            .doc
            .media
            .get(&sound.media)
            .ok_or("The sound's file is missing from the project")?;
        let mut reader = hound::WavReader::new(std::io::Cursor::new(&media.bytes))
            .map_err(|e| format!("The sound could not be read: {e}"))?;
        let spec = reader.spec();
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Int => {
                let full = (1u32 << (spec.bits_per_sample.clamp(8, 32) - 1)) as f32;
                reader
                    .samples::<i32>()
                    .filter_map(Result::ok)
                    .map(|s| s as f32 / full)
                    .collect()
            }
            hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
        };
        let per_frame = (spec.sample_rate as f32 / self.doc.fps.max(1.0)) as usize * spec.channels as usize;
        if samples.is_empty() || per_frame == 0 {
            return Err("There is no sound in the file".into());
        }
        let loud: Vec<f32> = samples
            .chunks(per_frame)
            .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
            .collect();
        let peak = loud.iter().copied().fold(0.0f32, f32::max);
        if peak < 1e-3 {
            return Err("The sound is silent".into());
        }
        let mut cues: Vec<MouthCue> = Vec::new();
        let mut held = 0;
        for (i, l) in loud.iter().chain(std::iter::once(&0.0)).enumerate() {
            let shape = match l / peak {
                v if v < 0.08 => "X",
                v if v < 0.3 => "B",
                v if v < 0.6 => "C",
                _ => "D",
            };
            held += 1;
            // a mouth holds a shape for two frames at least
            if cues.last().is_none_or(|c| c.value != shape && held >= 2) {
                cues.push(MouthCue {
                    start: i as f32 / self.doc.fps,
                    value: shape.to_owned(),
                });
                held = 0;
            }
        }
        Ok((cues, sound.start))
    }

    /// Say in the status bar what a movement did, or why it could not.
    pub(crate) fn report_preset(&mut self, what: &str, done: Result<PresetReport, String>) {
        match done {
            Ok(report) => {
                let mut message = format!("{what}: frames {} to {}", report.first, report.last);
                if !report.notes.is_empty() {
                    message.push_str(&format!(" ({})", report.notes.join("; ")));
                }
                self.set_status(StatusKind::Success, message);
            }
            Err(why) => self.set_status(StatusKind::Error, why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;

    /// A side-on rig with a switch of standing and walking legs inside it.
    fn rig() -> (Editor, LayerId, LayerId) {
        let mut ed = Editor::untitled();
        let mut skeleton = fanimate_core::Skeleton::default();
        let down = std::f32::consts::FRAC_PI_2;
        let hips = skeleton.add("hips", None, Vec2::new(300.0, 300.0), 20.0, -down);
        for side in ["L", "R"] {
            let thigh = skeleton.add(format!("thigh {side}"), Some(hips), Vec2::ZERO, 120.0, 2.0 * down);
            skeleton.add(
                format!("shin {side}"),
                Some(thigh),
                Vec2::new(120.0, 0.0),
                110.0,
                0.0,
            );
        }
        let standing = ed.doc.new_layer("standing", LayerKind::vector(Vec::new()));
        let walking = ed.doc.new_layer("walking", LayerKind::vector(Vec::new()));
        let legs = ed.doc.new_layer(
            "legs",
            LayerKind::Switch {
                children: vec![standing, walking],
                switch: vec![fanimate_core::Key {
                    frame: 0,
                    value: "standing".to_owned(),
                    interp: Interpolation::Step,
                }],
            },
        );
        let legs_id = legs.id;
        let layer = ed.doc.new_layer(
            "Rig",
            LayerKind::Bone {
                skeleton,
                children: vec![legs],
            },
        );
        let rig = layer.id;
        ed.doc.layers.push(layer);
        (ed, rig, legs_id)
    }

    fn shown(ed: &Editor, legs: LayerId, frame: Frame) -> String {
        let Some(LayerKind::Switch { children, switch }) = ed.doc.find(legs).map(|l| &l.kind) else {
            panic!("a switch");
        };
        let i = fanimate_core::scene::switch_choice(children, switch, frame as f32).unwrap();
        children[i].name.clone()
    }

    #[test]
    fn a_walk_shows_the_side_on_legs_while_it_lasts_and_is_one_undo_step() {
        let (mut ed, rig, legs) = rig();
        let before = ed.doc.clone();
        let done = ed
            .walk(
                Some(rig),
                WalkSettings {
                    start: Some(10),
                    end: Some(40),
                    ..WalkSettings::default()
                },
            )
            .unwrap();
        assert_eq!((done.first, done.last), (10, 40));
        assert_eq!(shown(&ed, legs, 9), "standing");
        assert_eq!(shown(&ed, legs, 10), "walking");
        assert_eq!(shown(&ed, legs, 41), "standing");
        // the frames before the walk stay as they were
        let at = ed.doc.find(rig).unwrap().transform.sample(9.0).position;
        assert_eq!(at, Vec2::ZERO);
        ed.run(Action::Undo);
        assert_eq!(ed.doc, before);
    }

    #[test]
    fn the_walk_command_says_why_it_cannot() {
        let mut ed = Editor::untitled();
        ed.run(Action::Walk);
        assert!(ed.doc.find(LayerId(1)).is_none_or(|l| l.key_frames().is_empty()));
    }

    #[test]
    fn a_switch_with_a_closed_child_blinks_by_switching() {
        let mut ed = Editor::untitled();
        let open = ed.doc.new_layer("open", LayerKind::vector(Vec::new()));
        let shut = ed.doc.new_layer("closed", LayerKind::vector(Vec::new()));
        let eyes = ed.doc.new_layer(
            "eyes",
            LayerKind::Switch {
                children: vec![open, shut],
                switch: Vec::new(),
            },
        );
        let id = eyes.id;
        ed.doc.layers.push(eyes);
        ed.blink(None, Some(1), Some(100), Some(1.0)).unwrap();
        let states: Vec<String> = (1..=100).map(|f| shown(&ed, id, f)).collect();
        assert!(states.iter().any(|s| s == "closed"));
        assert!(states.iter().filter(|s| *s == "open").count() > 70);
    }

    #[test]
    fn layered_eyes_blink_to_one_lid_line_each() {
        let mut ed = Editor::untitled();
        let line = Style {
            fill: Some(Color::rgb(1.0, 1.0, 1.0)),
            stroke: Some(Stroke {
                color: Color::rgb(0.1, 0.0, 0.0),
                width: 3.0,
            }),
        };
        let mut eye = |name: &str, x: f32| {
            let path = Path::rect(Vec2::new(x, 100.0), Vec2::new(60.0, 40.0), 8.0);
            let layer = ed
                .doc
                .new_layer(name, LayerKind::vector(vec![Shape::new("white", path, line)]));
            let id = layer.id;
            ed.doc.layers.push(layer);
            id
        };
        let left = eye("eye left", 100.0);
        let right = eye("eye right", 220.0);
        let before = ed.doc.clone();
        let layers = ed.doc.layers.len();
        ed.blink(None, Some(1), Some(100), Some(1.0)).unwrap();
        assert_eq!(ed.doc.layers.len(), layers + 2);
        let lid = ed
            .doc
            .layers
            .iter()
            .find(|l| l.name == "closed eye left")
            .unwrap();
        let LayerKind::Vector { shapes } = &lid.kind else {
            panic!("a drawing");
        };
        assert_eq!(shapes.len(), 1);
        assert_eq!(shapes[0].style.fill, None);
        assert_eq!(shapes[0].style.stroke, line.stroke);
        let lid = lid.id;
        let seen = |ed: &Editor, id, f: Frame| ed.doc.find(id).unwrap().opacity.sample(f as f32);
        assert_eq!(seen(&ed, lid, 0), 0.0);
        let shut: Vec<Frame> = (1..=100).filter(|&f| seen(&ed, lid, f) > 0.5).collect();
        assert!(!shut.is_empty() && shut.len() < 20);
        for f in 1..=100 {
            let open = if shut.contains(&f) { 0.0 } else { 1.0 };
            assert_eq!(seen(&ed, left, f), open);
            assert_eq!(seen(&ed, right, f), open);
        }
        // a second blink uses the same lids
        ed.blink(None, Some(1), Some(100), Some(2.0)).unwrap();
        assert_eq!(ed.doc.layers.len(), layers + 2);
        ed.run(Action::Undo);
        ed.run(Action::Undo);
        assert_eq!(ed.doc, before);
    }

    /// Run `first` then `again` on one editor and only `again` on another:
    /// the second run must leave nothing of the first.
    fn replaces(what: &str, first: impl Fn(&mut Editor, LayerId), again: impl Fn(&mut Editor, LayerId)) {
        let (mut twice, id, _) = rig();
        let (mut once, ..) = rig();
        for ed in [&mut twice, &mut once] {
            let Some(layer) = ed.doc.find_mut(id) else {
                panic!("the rig");
            };
            let LayerKind::Bone { skeleton, .. } = &mut layer.kind else {
                panic!("a rig");
            };
            let chest = skeleton.add("spine", Some(0), Vec2::new(20.0, 0.0), 100.0, 0.0);
            for side in ["L", "R"] {
                let arm = skeleton.add(
                    format!("arm {side}"),
                    Some(chest),
                    Vec2::new(90.0, 0.0),
                    80.0,
                    3.0,
                );
                skeleton.add(
                    format!("forearm {side}"),
                    Some(arm),
                    Vec2::new(80.0, 0.0),
                    80.0,
                    0.0,
                );
            }
            let path = Path::rect(Vec2::new(280.0, 100.0), Vec2::new(40.0, 40.0), 0.0);
            let style = Style::fill(Color::rgb(0.0, 0.0, 0.0));
            let eye = ed
                .doc
                .new_layer("eye", LayerKind::vector(vec![Shape::new("eye", path, style)]));
            ed.doc.layers.push(eye);
        }
        first(&mut twice, id);
        again(&mut twice, id);
        again(&mut once, id);
        let looks = |ed: &Editor| {
            (0..=200)
                .map(|f| {
                    fanimate_core::evaluate(&ed.doc, f as f32)
                        .iter()
                        .flat_map(|i| {
                            i.shape
                                .path
                                .polylines(0.5)
                                .into_iter()
                                .flat_map(|(p, _)| p)
                                .map(|p| i.transform.transform_point2(p))
                                .collect::<Vec<_>>()
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let rig_at = |ed: &Editor| {
            let layer = ed.doc.find(id).unwrap();
            let LayerKind::Bone { skeleton, .. } = &layer.kind else {
                panic!("a rig");
            };
            (0..=200)
                .map(|f| {
                    let mut poses = Vec::new();
                    skeleton.pose(f as f32, &mut poses);
                    let to = layer.transform.sample(f as f32).to_affine();
                    poses
                        .iter()
                        .map(|p| to.transform_point2(p.translation))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        for (f, (a, b)) in rig_at(&twice).iter().zip(rig_at(&once)).enumerate() {
            for (a, b) in a.iter().zip(&b) {
                assert!(
                    a.distance(*b) < 0.01,
                    "{what}: a bone is at {a}, not {b}, on frame {f}"
                );
            }
        }
        assert_eq!(looks(&twice), looks(&once), "{what}: the drawing differs");
    }

    fn walk_over(start: Frame, end: Frame) -> impl Fn(&mut Editor, LayerId) {
        move |ed, rig| {
            let settings = WalkSettings {
                start: Some(start),
                end: Some(end),
                ..WalkSettings::default()
            };
            ed.walk(Some(rig), settings).unwrap();
        }
    }

    #[test]
    fn a_movement_applied_again_replaces_the_earlier_one() {
        replaces("walk", walk_over(1, 72), walk_over(1, 72));
        replaces("shorter walk", walk_over(1, 96), walk_over(1, 40));
        replaces("later walk", walk_over(10, 90), walk_over(10, 50));
        let (mut ed, rig_id, _) = rig();
        walk_over(1, 72)(&mut ed, rig_id);
        walk_over(20, 72)(&mut ed, rig_id);
        let y = |ed: &Editor, f: Frame| ed.doc.find(rig_id).unwrap().transform.sample(f as f32).position.y;
        // past the half second that gathers the feet out of the first walk, it
        // is the walk a standing figure makes, no lower
        let (mut fresh, ..) = rig();
        walk_over(32, 72)(&mut fresh, rig_id);
        assert!(
            (y(&ed, 40) - y(&fresh, 40)).abs() < 0.01,
            "{} sank from {}",
            y(&ed, 40),
            y(&fresh, 40)
        );
        let wave = |swings| {
            move |ed: &mut Editor, rig| {
                ed.wave(Some(rig), Some(5), Some(swings), None).unwrap();
            }
        };
        replaces("wave", wave(3), wave(3));
        replaces("shorter wave", wave(5), wave(1));
        let blink = |every| {
            move |ed: &mut Editor, _| {
                ed.blink(None, Some(1), Some(200), Some(every)).unwrap();
            }
        };
        replaces("blink", blink(1.0), blink(3.0));
        let bounce = |times| {
            move |ed: &mut Editor, _| {
                let eye = ed.doc.layers.last().map(|l| l.id).unwrap();
                ed.bounce(eye, Some(3), Some(80.0), Some(times)).unwrap();
            }
        };
        replaces("bounce", bounce(3), bounce(3));
        replaces("fewer bounces", bounce(5), bounce(1));
        let push = |end| {
            move |ed: &mut Editor, _| {
                ed.camera_move(CameraMove::PushIn, None, Some(1), Some(end))
                    .unwrap();
            }
        };
        replaces("camera", push(48), push(48));
    }

    /// The rig with a spine and two arms, so every movement can use it.
    fn whole_rig() -> (Editor, LayerId) {
        let (mut ed, rig_id, _) = rig();
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find_mut(rig_id).map(|l| &mut l.kind) else {
            panic!("a rig");
        };
        let spine = skeleton.add("spine", Some(0), Vec2::new(20.0, 0.0), 90.0, 0.0);
        for side in ["L", "R"] {
            let down = std::f32::consts::PI;
            let arm = skeleton.add(
                format!("arm {side}"),
                Some(spine),
                Vec2::new(80.0, 0.0),
                60.0,
                down,
            );
            skeleton.add(
                format!("forearm {side}"),
                Some(arm),
                Vec2::new(60.0, 0.0),
                60.0,
                0.0,
            );
        }
        ed.doc.assign_ids();
        (ed, rig_id)
    }

    #[test]
    fn the_body_movements_are_one_undo_step_and_replace_themselves() {
        type Movement = fn(&mut Editor, LayerId, Frame);
        let movements: [(&str, Movement); 4] = [
            ("run", |ed, rig, end| {
                let settings = RunSettings {
                    start: Some(1),
                    end: Some(end),
                    ..RunSettings::default()
                };
                ed.run_cycle(Some(rig), settings).unwrap();
            }),
            ("jump", |ed, rig, end| {
                ed.jump(Some(rig), Some(1), Some(end as f32 / 200.0)).unwrap();
            }),
            ("idle", |ed, rig, end| {
                ed.idle(Some(rig), Some(1), Some(end), None).unwrap();
            }),
            ("talk", |ed, rig, end| {
                ed.talk_gesture(Some(rig), Some(1), Some(end as u32 / 20), None)
                    .unwrap();
            }),
        ];
        for (name, movement) in movements {
            let (mut ed, rig_id) = whole_rig();
            let before = ed.doc.clone();
            movement(&mut ed, rig_id, 96);
            assert_ne!(ed.doc, before, "{name}");
            ed.run(Action::Undo);
            assert_eq!(ed.doc, before, "{name} is one undo step");

            movement(&mut ed, rig_id, 96);
            movement(&mut ed, rig_id, 60);
            let (mut fresh, _) = whole_rig();
            movement(&mut fresh, rig_id, 60);
            assert_eq!(ed.doc.find(rig_id), fresh.doc.find(rig_id), "{name} replaces");
        }
    }

    #[test]
    fn a_locked_rig_is_not_moved() {
        let (mut ed, rig_id) = whole_rig();
        ed.doc.find_mut(rig_id).unwrap().locked = true;
        let before = ed.doc.clone();
        assert!(ed.jump(Some(rig_id), None, None).unwrap_err().contains("locked"));
        assert!(ed.jump(None, None, Some(f32::NAN)).is_err());
        assert_eq!(ed.doc, before);
    }

    fn jump_at(start: Frame) -> impl Fn(&mut Editor, LayerId) {
        move |ed, rig| {
            ed.jump(Some(rig), Some(start), None).unwrap();
        }
    }

    fn idle_over(start: Frame, end: Frame) -> impl Fn(&mut Editor, LayerId) {
        move |ed, rig| {
            ed.idle(Some(rig), Some(start), Some(end), None).unwrap();
        }
    }

    fn run_over(start: Frame, end: Frame) -> impl Fn(&mut Editor, LayerId) {
        move |ed, rig| {
            let settings = RunSettings {
                start: Some(start),
                end: Some(end),
                ..RunSettings::default()
            };
            ed.run_cycle(Some(rig), settings).unwrap();
        }
    }

    #[test]
    fn a_body_movement_replaces_a_walk_or_a_run_under_it() {
        replaces("jump over walk", walk_over(1, 72), jump_at(1));
        replaces("idle over walk", walk_over(1, 72), idle_over(1, 40));
        replaces("idle over run", run_over(1, 72), idle_over(1, 72));
        replaces("jump over run", run_over(1, 72), jump_at(1));
        replaces("walk over jump", jump_at(1), walk_over(1, 72));
        replaces("run over idle", idle_over(1, 96), run_over(1, 72));

        let (mut ed, rig_id) = whole_rig();
        let legs = ed.doc.find(rig_id).unwrap().kind.children().unwrap()[0].id;
        walk_over(1, 72)(&mut ed, rig_id);
        assert_eq!(shown(&ed, legs, 20), "walking");
        let walked = ed.doc.clone();
        jump_at(1)(&mut ed, rig_id);
        for f in [1, 20, 43, 60, 72] {
            assert_eq!(shown(&ed, legs, f), "standing", "frame {f}");
        }
        ed.run(Action::Undo);
        assert_eq!(ed.doc, walked, "one undo step");

        // part way through a walk: it stays where it got to and stands
        jump_at(30)(&mut ed, rig_id);
        let x = |ed: &Editor, f: Frame| ed.doc.find(rig_id).unwrap().transform.sample(f as f32).position.x;
        assert_eq!(shown(&ed, legs, 20), "walking");
        assert_eq!(shown(&ed, legs, 50), "standing");
        assert!(x(&ed, 29) > x(&ed, 1) + 50.0);
        // the body comes to rest over its front foot and stays there
        assert!(x(&ed, 40) >= x(&ed, 29) - 0.01);
        assert!((x(&ed, 90) - x(&ed, 40)).abs() < 0.01);
    }

    /// The keys of the rig's position and of one bone on `frames`.
    fn keys_on(ed: &Editor, rig: LayerId, bone: &str, frames: &[Frame]) -> Vec<(Frame, Vec2, f32)> {
        let layer = ed.doc.find(rig).unwrap();
        let LayerKind::Bone { skeleton, .. } = &layer.kind else {
            panic!("a rig");
        };
        let bone = skeleton.bones.iter().find(|b| b.name == bone).unwrap();
        frames
            .iter()
            .filter_map(|&f| {
                let place = layer.transform.position.keys.iter().find(|k| k.frame == f)?;
                let turn = bone.angle.keys.iter().find(|k| k.frame == f)?;
                Some((f, place.value, turn.value))
            })
            .collect()
    }

    #[test]
    fn keys_made_by_hand_are_left_alone() {
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 72)(&mut ed, rig_id);
        let layer = ed.doc.find_mut(rig_id).unwrap();
        let keying = Keying::new(REST_FRAME, Interpolation::Smooth);
        let LayerKind::Bone { skeleton, .. } = &mut layer.kind else {
            panic!("a rig");
        };
        let arm = skeleton.bones.iter_mut().find(|b| b.name == "arm L").unwrap();
        for f in [90, 110] {
            layer
                .transform
                .position
                .write(f, Vec2::new(f as f32, 0.0), keying);
            arm.angle.write(f, 1.0, keying);
        }
        let made = keys_on(&ed, rig_id, "arm L", &[90, 110]);
        assert_eq!(made.len(), 2);
        jump_at(1)(&mut ed, rig_id);
        assert_eq!(keys_on(&ed, rig_id, "arm L", &[90, 110]), made);
        idle_over(1, 72)(&mut ed, rig_id);
        assert_eq!(keys_on(&ed, rig_id, "arm L", &[90, 110]), made);
    }

    #[test]
    fn a_talk_gesture_over_a_walk_moves_only_its_arm() {
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 96)(&mut ed, rig_id);
        let walked = ed.doc.clone();
        let done = ed
            .talk_gesture(Some(rig_id), Some(1), Some(2), Some(true))
            .unwrap();
        let angle = |doc: &fanimate_core::Document, name: &str, f: Frame| {
            let Some(LayerKind::Bone { skeleton, .. }) = doc.find(rig_id).map(|l| &l.kind) else {
                panic!("a rig");
            };
            let bone = skeleton.bones.iter().find(|b| b.name == name).unwrap();
            bone.angle.sample(f as f32)
        };
        let changed = |name: &str, f: Frame| (angle(&ed.doc, name, f) - angle(&walked, name, f)).abs();
        for f in 1..=96 {
            for name in ["hips", "spine", "thigh L", "thigh R"] {
                assert!(changed(name, f) < 1e-4, "{name} on {f}");
            }
        }
        let middle = (done.first + done.last) / 2;
        let gesturing = ["L", "R"]
            .iter()
            .filter(|s| changed(&format!("forearm {s}"), middle) > 0.2)
            .count();
        assert_eq!(gesturing, 1);
        for f in [done.first, done.last, done.last + 1] {
            for side in ["L", "R"] {
                assert!(changed(&format!("forearm {side}"), f) < 1e-3, "snaps on {f}");
            }
        }
        // the walk under it still goes as one piece when something replaces it
        ed.jump(Some(rig_id), Some(1), None).unwrap();
        let (mut fresh, _) = whole_rig();
        jump_at(1)(&mut fresh, rig_id);
        for f in [1, 30, 50, 96] {
            for name in ["arm L", "arm R", "forearm L", "forearm R", "thigh L"] {
                let off = (angle(&ed.doc, name, f) - angle(&fresh.doc, name, f)).abs();
                assert!(off < 1e-3, "{name} on {f}: {off}");
            }
        }
    }

    fn bone_at(ed: &Editor, rig: LayerId, name: &str, frame: Frame) -> (f32, Vec2) {
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find(rig).map(|l| &l.kind) else {
            panic!("a rig");
        };
        let bone = skeleton.bones.iter().find(|b| b.name == name).unwrap();
        (bone.angle.sample(frame as f32), bone.shift_at(frame as f32))
    }

    /// No bone or height changes more from one frame to the next than `most`
    /// allows around `at`.
    fn no_snap(ed: &Editor, rig: LayerId, at: Frame) {
        for name in ["hips", "thigh L", "thigh R", "shin L", "shin R"] {
            let (a, p) = bone_at(ed, rig, name, at - 1);
            let (b, q) = bone_at(ed, rig, name, at);
            let turned = (a - b + PI).rem_euclid(TAU) - PI;
            assert!(turned.abs() < 0.3, "{name} turns {turned} on {at}");
            assert!(p.distance(q) < 9.0, "{name} moves {} on {at}", p.distance(q));
        }
        let y = |f: Frame| ed.doc.find(rig).unwrap().transform.sample(f as f32).position.y;
        assert!((y(at - 1) - y(at)).abs() < 9.0, "the rig drops on {at}");
    }

    #[test]
    fn a_movement_after_a_run_on_the_spot_starts_standing() {
        for start in [33, 45] {
            let (mut ed, rig_id) = whole_rig();
            let settings = RunSettings {
                start: Some(1),
                end: Some(32),
                in_place: true,
                ..RunSettings::default()
            };
            ed.run_cycle(Some(rig_id), settings).unwrap();
            jump_at(start)(&mut ed, rig_id);
            let (mut fresh, _) = whole_rig();
            jump_at(start)(&mut fresh, rig_id);
            // once it is under way the jump is the one a standing figure makes
            for f in [start + 10, start + 24, start + 60] {
                let (got, want) = (
                    bone_at(&ed, rig_id, "hips", f),
                    bone_at(&fresh, rig_id, "hips", f),
                );
                assert!(
                    got.1.distance(want.1) < 0.5,
                    "hips {} not {} on {f}",
                    got.1,
                    want.1
                );
                let (got, want) = (
                    bone_at(&ed, rig_id, "thigh L", f),
                    bone_at(&fresh, rig_id, "thigh L", f),
                );
                assert!((got.0 - want.0).abs() < 0.02, "thigh on {f}");
            }
            for f in start..start + 9 {
                no_snap(&ed, rig_id, f);
            }
            // jumping again from the same frame gives the same jump
            let once = ed.doc.clone();
            jump_at(start)(&mut ed, rig_id);
            let text = |d: &fanimate_core::Document| format!("{:#?}", d.find(rig_id));
            let (a, b) = (text(&ed.doc), text(&once));
            let at = a.lines().zip(b.lines()).position(|(x, y)| x != y);
            if let Some(i) = at {
                let show = |t: &str| {
                    t.lines()
                        .skip(i.saturating_sub(12))
                        .take(20)
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                panic!("line {i}\n{}\n---\n{}", show(&a), show(&b));
            }
            assert_eq!(a.lines().count(), b.lines().count(), "keys differ");
        }
    }

    #[test]
    fn a_jump_part_way_through_a_walk_eases_out_of_it() {
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 96)(&mut ed, rig_id);
        jump_at(30)(&mut ed, rig_id);
        for f in 30..40 {
            no_snap(&ed, rig_id, f);
        }
    }

    #[test]
    fn a_shorter_gesture_leaves_none_of_the_longer_one() {
        let gesture = |ed: &mut Editor, rig, beats| {
            ed.talk_gesture(Some(rig), Some(1), Some(beats), Some(true))
                .unwrap();
        };
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 144)(&mut ed, rig_id);
        let mut once = Editor::untitled();
        once.doc = ed.doc.clone();
        gesture(&mut ed, rig_id, 5);
        gesture(&mut ed, rig_id, 1);
        gesture(&mut once, rig_id, 1);
        for f in 1..=144 {
            for name in ["arm L", "arm R", "forearm L", "forearm R"] {
                let off = bone_at(&ed, rig_id, name, f).0 - bone_at(&once, rig_id, name, f).0;
                assert!(off.abs() < 1e-4, "{name} on {f}: {off}");
            }
        }
    }

    /// A side-on rig with feet and toes, so where it stands can be measured.
    fn footed() -> (Editor, LayerId) {
        let (mut ed, rig_id) = whole_rig();
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find_mut(rig_id).map(|l| &mut l.kind) else {
            panic!("a rig");
        };
        for side in ["L", "R"] {
            let shin = skeleton
                .bones
                .iter()
                .position(|b| b.name == format!("shin {side}"));
            let foot = skeleton.add(format!("foot {side}"), shin, Vec2::new(110.0, 0.0), 40.0, -0.9);
            skeleton.add(
                format!("toe {side}"),
                Some(foot),
                Vec2::new(40.0, 0.0),
                20.0,
                -0.67,
            );
        }
        ed.doc.assign_ids();
        (ed, rig_id)
    }

    /// Where the balls of the two feet are on the canvas.
    fn balls(ed: &Editor, rig: LayerId, frame: Frame) -> Vec<Vec2> {
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find(rig).map(|l| &l.kind) else {
            panic!("a rig");
        };
        let points = fanimate_core::measure::bone_points(&ed.doc, rig, frame as f32).unwrap();
        skeleton
            .bones
            .iter()
            .zip(points)
            .filter(|(b, _)| b.name.starts_with("toe"))
            .map(|(_, p)| p.0)
            .collect()
    }

    #[test]
    fn no_planted_foot_slides_or_sinks_where_one_movement_runs_into_the_next() {
        type Movement = fn(&mut Editor, LayerId, Frame);
        let movements: [(&str, Movement); 5] = [
            ("walk", |ed, rig, at| walk_over(at, at + 71)(ed, rig)),
            ("run", |ed, rig, at| run_over(at, at + 71)(ed, rig)),
            ("jump", |ed, rig, at| jump_at(at)(ed, rig)),
            ("idle", |ed, rig, at| idle_over(at, at + 71)(ed, rig)),
            ("talk", |ed, rig, at| {
                ed.talk_gesture(Some(rig), Some(at), Some(2), None).unwrap();
            }),
        ];
        let mut wrong = Vec::new();
        for (from, first) in movements {
            for (to, second) in movements {
                // part way through, near the end and after it
                for start in [9, 17, 24, 31, 40, 73, 90] {
                    let (mut ed, rig_id) = footed();
                    let ground = balls(&ed, rig_id, 0)[0].y;
                    first(&mut ed, rig_id, 1);
                    second(&mut ed, rig_id, start);
                    let mut was = balls(&ed, rig_id, 1);
                    let (mut slid, mut sunk) = (0.0f32, 0.0f32);
                    for f in 2..=start + 90 {
                        let now = balls(&ed, rig_id, f);
                        for (a, b) in was.iter().zip(&now) {
                            sunk = sunk.max(b.y - ground);
                            if (a.y - ground).abs() < 1.0 && (b.y - ground).abs() < 1.0 {
                                slid = slid.max((a.x - b.x).abs());
                            }
                        }
                        was = now;
                    }
                    if slid > 1.5 || sunk > 1.5 {
                        wrong.push(format!("{from} then {to} on {start}: slid {slid}, sunk {sunk}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_walk_settles_as_it_stops_and_the_drawing_changes_at_the_bottom() {
        let (mut ed, rig_id) = footed();
        let legs = ed.doc.find(rig_id).unwrap().kind.children().unwrap()[0].id;
        walk_over(1, 72)(&mut ed, rig_id);
        let hips = |ed: &Editor, f: Frame| {
            let points = fanimate_core::measure::bone_points(&ed.doc, rig_id, f as f32).unwrap();
            points[0].0.y
        };
        let swap = (2..=72)
            .find(|&f| shown(&ed, legs, f) == "standing")
            .expect("it stands again");
        let rest = hips(&ed, 72);
        assert!(hips(&ed, swap) > rest + 6.0, "no dip where the drawing changes");
        assert!(hips(&ed, swap - 1) > rest + 2.0, "going down before it");
        assert!(hips(&ed, swap + 1) > rest + 2.0, "and coming up after");
        // the feet are still while it settles
        for f in swap - 2..72 {
            for (a, b) in balls(&ed, rig_id, f).iter().zip(balls(&ed, rig_id, f + 1)) {
                assert!(a.distance(b) < 0.5, "a foot moves on {f}");
            }
        }
    }

    #[test]
    fn a_shorter_gesture_after_reopening_leaves_none_of_the_longer_one() {
        let gesture = |ed: &mut Editor, rig, beats| {
            ed.talk_gesture(Some(rig), Some(1), Some(beats), Some(true))
                .unwrap();
        };
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 144)(&mut ed, rig_id);
        let mut once = Editor::untitled();
        once.doc = ed.doc.clone();
        gesture(&mut ed, rig_id, 5);

        let dir = std::env::temp_dir().join(format!("fanimate-talk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("talk.fnm");
        fanimate_fnm::save(&ed.doc, &path).unwrap();
        let mut ed = Editor::untitled();
        ed.doc = fanimate_fnm::load(&path).unwrap().0;
        std::fs::remove_dir_all(&dir).unwrap();

        gesture(&mut ed, rig_id, 1);
        gesture(&mut once, rig_id, 1);
        for f in 1..=144 {
            for name in ["arm L", "arm R", "forearm L", "forearm R"] {
                let off = bone_at(&ed, rig_id, name, f).0 - bone_at(&once, rig_id, name, f).0;
                assert!(off.abs() < 1e-4, "{name} on {f}: {off}");
            }
        }
    }

    #[test]
    fn deleting_keys_is_one_undo_step_and_nothing_to_delete_records_none() {
        let mut ed = Editor::untitled();
        ed.set_camera_keys(&[CameraKey {
            frame: 12,
            zoom: Some(2.0),
            ..CameraKey::default()
        }])
        .unwrap();
        let keyed = ed.doc.clone();
        assert_eq!(ed.delete_keys(None, None, &[99]).unwrap(), 0);
        assert_eq!(ed.delete_keys(None, None, &[12]).unwrap(), 1);
        ed.run(Action::Undo);
        assert_eq!(ed.doc, keyed);
    }

    #[test]
    fn a_loud_sound_opens_the_mouth_and_silence_shuts_it() {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut bytes = Vec::new();
        {
            let mut w = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).unwrap();
            for i in 0..16000 {
                let loud = if i < 8000 {
                    0.0
                } else {
                    (i as f32 * 0.3).sin() * 12000.0
                };
                w.write_sample(loud as i16).unwrap();
            }
            w.finalize().unwrap();
        }
        let mut ed = Editor::untitled();
        let sound = ed.import_audio("line.wav", bytes).unwrap();
        let (cues, _) = ed.loudness_cues(sound).unwrap();
        assert_eq!(cues[0].value, "X");
        assert!(
            cues.iter()
                .any(|c| c.value == "D" && (0.9..1.2).contains(&c.start))
        );
        assert_eq!(cues.last().unwrap().value, "X");
    }

    #[test]
    fn a_blink_leaves_a_mouth_switch_alone() {
        let mut ed = Editor::untitled();
        let open = ed.doc.new_layer("Open", LayerKind::vector(Vec::new()));
        let teeth = ed.doc.new_layer("Closed teeth", LayerKind::vector(Vec::new()));
        let mouth = ed.doc.new_layer(
            "Mouth",
            LayerKind::Switch {
                children: vec![open, teeth],
                switch: Vec::new(),
            },
        );
        let mouth_id = mouth.id;
        ed.doc.layers.push(mouth);
        let path = Path::rect(Vec2::new(100.0, 100.0), Vec2::new(60.0, 40.0), 8.0);
        let white = Shape::new("white", path, Style::fill(Color::rgb(1.0, 1.0, 1.0)));
        let eye = ed.doc.new_layer("eye", LayerKind::vector(vec![white]));
        let eye_id = eye.id;
        ed.doc.layers.push(eye);
        ed.blink(None, Some(1), Some(100), Some(1.0)).unwrap();
        let Some(LayerKind::Switch { switch, .. }) = ed.doc.find(mouth_id).map(|l| &l.kind) else {
            panic!("a switch");
        };
        assert!(switch.is_empty(), "the mouth was keyed");
        assert!((1..=100).any(|f| ed.doc.find(eye_id).unwrap().opacity.sample(f as f32) < 0.5));
    }

    #[test]
    fn a_blink_started_on_a_closed_frame_still_opens_the_eyes() {
        let mut ed = Editor::untitled();
        let path = Path::rect(Vec2::new(100.0, 100.0), Vec2::new(60.0, 40.0), 8.0);
        let white = Shape::new("white", path, Style::fill(Color::rgb(1.0, 1.0, 1.0)));
        let eye = ed.doc.new_layer("eye", LayerKind::vector(vec![white]));
        let id = eye.id;
        ed.doc.layers.push(eye);
        ed.blink(None, Some(1), Some(100), Some(1.0)).unwrap();
        let seen = |ed: &Editor, f: Frame| ed.doc.find(id).unwrap().opacity.sample(f as f32);
        let shut = (1..=100).find(|&f| seen(&ed, f) < 0.5).unwrap();
        ed.blink(None, Some(shut), Some(100), Some(1.0)).unwrap();
        let open = (shut..=100).filter(|&f| seen(&ed, f) > 0.5).count();
        assert!(open > (100 - shut) as usize / 2, "open on {open} frames");
    }

    fn arm_angles(ed: &Editor, rig: LayerId, frames: std::ops::RangeInclusive<Frame>) -> Vec<f32> {
        frames
            .flat_map(|f| ["arm L", "arm R", "forearm L", "forearm R"].map(|n| bone_at(ed, rig, n, f).0))
            .collect()
    }

    #[test]
    fn a_wave_leaves_the_arm_keys_after_it() {
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 120)(&mut ed, rig_id);
        let walked = arm_angles(&ed, rig_id, 80..=120);
        ed.wave(Some(rig_id), Some(10), Some(1), None).unwrap();
        assert_eq!(arm_angles(&ed, rig_id, 80..=120), walked);
    }

    #[test]
    fn a_movement_on_the_spot_keeps_where_the_rig_was_put() {
        type Movement = fn(&mut Editor, LayerId);
        let movements: [(&str, Movement); 2] = [
            ("walk", |ed, rig| {
                let settings = WalkSettings {
                    start: Some(1),
                    end: Some(48),
                    in_place: true,
                    ..WalkSettings::default()
                };
                ed.walk(Some(rig), settings).unwrap();
            }),
            ("run", |ed, rig| {
                let settings = RunSettings {
                    start: Some(1),
                    end: Some(48),
                    in_place: true,
                    ..RunSettings::default()
                };
                ed.run_cycle(Some(rig), settings).unwrap();
            }),
        ];
        for (name, movement) in movements {
            let (mut ed, rig_id) = whole_rig();
            let keying = Keying::new(REST_FRAME, Interpolation::Linear);
            let position = &mut ed.doc.find_mut(rig_id).unwrap().transform.position;
            position.write(1, Vec2::ZERO, keying);
            position.write(48, Vec2::new(470.0, -94.0), keying);
            let before = position.clone();
            movement(&mut ed, rig_id);
            movement(&mut ed, rig_id);
            let after = &ed.doc.find(rig_id).unwrap().transform.position;
            for f in 1..=48 {
                let (a, b) = (before.sample(f as f32), after.sample(f as f32));
                assert!(a.distance(b) < 0.5, "{name}: at {b} not {a} on {f}");
            }
        }
    }

    #[test]
    fn a_walk_leaves_keyed_stretches_alone() {
        let (mut ed, rig_id) = whole_rig();
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find_mut(rig_id).map(|l| &mut l.kind) else {
            panic!("a rig");
        };
        let thigh = skeleton.bones.iter_mut().find(|b| b.name == "thigh L").unwrap();
        thigh.stretch.set_key(1, 1.2, Interpolation::Linear);
        thigh.stretch.set_key(72, 1.1, Interpolation::Linear);
        walk_over(1, 72)(&mut ed, rig_id);
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find(rig_id).map(|l| &l.kind) else {
            panic!("a rig");
        };
        let thigh = skeleton.bones.iter().find(|b| b.name == "thigh L").unwrap();
        assert!(
            (thigh.stretch_at(72.0) - 1.1).abs() < 1e-3,
            "{}",
            thigh.stretch_at(72.0)
        );
        assert!((thigh.stretch_at(36.0) - 1.15).abs() < 0.01);
    }

    #[test]
    fn a_walk_run_on_from_a_movement_replaces_one_that_starts_near_its_end() {
        let (mut ed, rig_id) = whole_rig();
        walk_over(1, 48)(&mut ed, rig_id);
        idle_over(82, 140)(&mut ed, rig_id);
        walk_over(30, 90)(&mut ed, rig_id);
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find(rig_id).map(|l| &l.kind) else {
            panic!("a rig");
        };
        let spine = skeleton.bones.iter().find(|b| b.name == "spine").unwrap();
        let left: Vec<Frame> = spine
            .angle
            .keys
            .iter()
            .map(|k| k.frame)
            .filter(|&f| f > 90)
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_swing_can_be_baked_again_after_a_bone_of_it_is_removed_or_reparented() {
        use fanimate_core::physics::SpringParams;
        let (mut ed, rig_id) = whole_rig();
        let Some(LayerKind::Bone { skeleton, .. }) = ed.doc.find_mut(rig_id).map(|l| &mut l.kind) else {
            panic!("a rig");
        };
        let tail = skeleton.add("tail", Some(0), Vec2::new(10.0, 0.0), 40.0, 1.0);
        let tip = skeleton.add("tail tip", Some(tail), Vec2::new(40.0, 0.0), 40.0, 0.0);
        skeleton.bones[tail].angle.set_key(1, 1.0, Interpolation::Linear);
        skeleton.bones[tail].angle.set_key(30, 1.5, Interpolation::Linear);
        ed.doc.assign_ids();
        let skeleton = |ed: &Editor| match ed.doc.find(rig_id).map(|l| &l.kind) {
            Some(LayerKind::Bone { skeleton, .. }) => skeleton.clone(),
            _ => panic!("a rig"),
        };
        let ids = [skeleton(&ed).bones[tail].id, skeleton(&ed).bones[tip].id];
        let world = |ed: &Editor, f: Frame| {
            let points = fanimate_core::measure::bone_points(&ed.doc, rig_id, f as f32).unwrap();
            let s = skeleton(ed);
            points[s.index_of(ids[0]).unwrap()]
        };
        let keyed = world(&ed, 20);
        ed.bake_spring(rig_id, &ids, SpringParams::default(), 1, 30)
            .unwrap();

        // under the spine, which points another way
        let at = skeleton(&ed).index_of(ids[0]).unwrap();
        let spine = skeleton(&ed)
            .bones
            .iter()
            .position(|b| b.name == "spine")
            .unwrap();
        let bone = crate::BoneRef {
            layer: rig_id,
            bone: at,
        };
        assert!(ed.set_bone_parent(bone, Some(spine)));
        ed.remove_spring(rig_id, &ids[..1]).unwrap();
        let now = world(&ed, 20);
        assert!((now.1 - now.0).angle_to(keyed.1 - keyed.0).abs() < 0.01, "turned");

        let tip_at = skeleton(&ed).index_of(ids[1]).unwrap();
        let Some(LayerKind::Bone { skeleton: live, .. }) = ed.doc.find_mut(rig_id).map(|l| &mut l.kind)
        else {
            panic!("a rig");
        };
        live.remove(tip_at);
        assert!(
            live.springs
                .iter()
                .all(|r| r.bones.iter().all(|b| b.bone != ids[1]))
        );
    }
}
