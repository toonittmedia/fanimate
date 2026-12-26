//! Ready-made movements for a person's own rig: a walk and a wave worked out
//! from the bones' names and lengths, as bone angles frame by frame.
//!
//! The maths is classical. A walk plants each foot on the ground and moves it
//! back at exactly the speed the body moves forward, so a planted foot does
//! not slide, and bends the knee to reach it (two-bone inverse kinematics).
//! Nothing here edits a project: the editor turns a [`Motion`] into ordinary
//! keys the animator can change.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Affine2, Vec2};

use crate::Frame;
use crate::autorig::{Role, classify, side_of};
use crate::bones::Skeleton;

mod body;
mod join;
pub use body::{RunOptions, idle, jump, run, talk};
pub use join::{Entry, Join, body_bones, can_join, join};

/// A limb: the upper bone, the bone beyond its joint, and what hangs off the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limb {
    pub upper: usize,
    pub lower: usize,
    /// The foot or hand.
    pub end: Option<usize>,
    pub toe: Option<usize>,
}

/// The parts of a skeleton a movement uses, found by the bones' names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RigParts {
    pub hips: Option<usize>,
    pub spine: Option<usize>,
    pub head: Option<usize>,
    /// Left first when the names say so.
    pub legs: Vec<Limb>,
    pub arms: Vec<Limb>,
    /// Bones that name no body part and hang from the body or an arm: cloth.
    pub loose: Vec<usize>,
}

fn is_leg(name: &str) -> bool {
    matches!(classify(name), Some(Role::Leg(_)))
}

fn is_arm(name: &str) -> bool {
    matches!(classify(name), Some(Role::Arm(_))) && !name.to_lowercase().contains("shoulder")
}

/// The longest child of `bone` that `keep` accepts.
fn child(skeleton: &Skeleton, bone: usize, keep: impl Fn(&str) -> bool) -> Option<usize> {
    skeleton
        .bones
        .iter()
        .enumerate()
        .filter(|(_, b)| b.parent == Some(bone) && keep(&b.name))
        .max_by(|a, b| a.1.length.total_cmp(&b.1.length))
        .map(|(i, _)| i)
}

/// Upper bones (a limb bone whose parent is not one) with their chains.
fn limbs(skeleton: &Skeleton, is: fn(&str) -> bool) -> Vec<Limb> {
    let mut out: Vec<(u8, Limb)> = Vec::new();
    for (i, bone) in skeleton.bones.iter().enumerate() {
        if !is(&bone.name)
            || bone
                .parent
                .and_then(|p| skeleton.bones.get(p))
                .is_some_and(|p| is(&p.name))
        {
            continue;
        }
        let Some(lower) = child(skeleton, i, is) else {
            continue;
        };
        // the foot or hand is the next one down, whatever it is called
        let end = child(skeleton, lower, is).or_else(|| child(skeleton, lower, |_| true));
        let toe = end.and_then(|e| child(skeleton, e, |_| true));
        let rank = match side_of(&bone.name) {
            Some(crate::autorig::Side::L) => 0,
            Some(crate::autorig::Side::R) => 1,
            None => 2,
        };
        out.push((
            rank,
            Limb {
                upper: i,
                lower,
                end,
                toe,
            },
        ));
    }
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, l)| l).take(2).collect()
}

/// Find the parts of a skeleton by what its bones are called.
pub fn rig_parts(skeleton: &Skeleton) -> RigParts {
    let legs = limbs(skeleton, is_leg);
    let arms = limbs(skeleton, is_arm);
    let body: Vec<usize> = (0..skeleton.bones.len())
        .filter(|&i| classify(&skeleton.bones[i].name) == Some(Role::Body))
        .collect();
    let hips = body.first().copied();
    let spine = hips.and_then(|h| {
        body.iter()
            .copied()
            .find(|&i| skeleton.bones[i].parent == Some(h))
    });
    let head = (0..skeleton.bones.len()).find(|&i| {
        classify(&skeleton.bones[i].name) == Some(Role::Head)
            && skeleton.bones[i]
                .parent
                .and_then(|p| skeleton.bones.get(p))
                .is_none_or(|p| classify(&p.name) != Some(Role::Head))
    });
    let loose = (0..skeleton.bones.len())
        .filter(|&i| classify(&skeleton.bones[i].name).is_none())
        .filter(|&i| {
            skeleton.bones[i]
                .parent
                .and_then(|p| skeleton.bones.get(p))
                .is_some_and(|p| matches!(classify(&p.name), Some(Role::Body | Role::Arm(_))))
        })
        .collect();
    RigParts {
        hips,
        spine,
        head,
        legs,
        arms,
        loose,
    }
}

/// Whether the two arms hang from about one place, as on a character seen from
/// the side. Forward is then the way the arms go, not away from the body.
fn arms_stacked(rest: &[Affine2], skeleton: &Skeleton, arms: &[Limb]) -> bool {
    match arms {
        [a, b] => {
            let apart = (rest[a.upper].translation.x - rest[b.upper].translation.x).abs();
            apart < 0.35 * skeleton.bones[a.upper].length
        }
        _ => false,
    }
}

/// The arm on the right of the screen (the other when `right` is false).
/// Arms that hang from about one place, as seen from the side, are told apart
/// by name instead: the near one (first) for `right`, the far one otherwise.
fn pick_arm(
    rest: &[Affine2],
    skeleton: &Skeleton,
    arms: &[Limb],
    across: &dyn Fn(&Limb) -> f32,
    right: bool,
) -> Option<Limb> {
    if arms_stacked(rest, skeleton, arms) {
        return arms.get(usize::from(!right)).copied();
    }
    let way = if right { 1.0 } else { -1.0 };
    arms.iter()
        .copied()
        .max_by(|a, b| (way * across(a)).total_cmp(&(way * across(b))))
}

/// +1 when the toes point right, or there are no feet to say.
fn facing_of(rest: &[Affine2], legs: &[Limb]) -> f32 {
    match legs.first().and_then(|l| l.end) {
        Some(foot) if world_angle(&rest[foot]).cos() < -0.1 => -1.0,
        _ => 1.0,
    }
}

/// A movement: bone angles and, for a walk, where the whole rig is, frame by frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// The bones that move, by index in the skeleton.
    pub bones: Vec<usize>,
    /// The bones that are stretched.
    pub stretched: Vec<usize>,
    /// The bone that is moved (the hips), when it is.
    pub hips: Option<usize>,
    /// For a gesture, the bones of the arm that makes it.
    pub lead: Vec<usize>,
    /// Per frame: its number, one angle for each of `bones` (local, radians) and
    /// how far the rig is from where it started, in the rig's own space.
    pub frames: Vec<MotionFrame>,
    /// What could not be done and why, as sentences.
    pub notes: Vec<String>,
    /// The frame from which a walk stands still, when it comes to a stop.
    pub settled: Option<Frame>,
    /// Where the standing drawing is best brought back, when the movement
    /// has a place made for it.
    pub swap: Option<Frame>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MotionFrame {
    pub frame: Frame,
    pub angles: Vec<f32>,
    /// One length for each of `stretched`, against the length on the first frame.
    pub stretch: Vec<f32>,
    /// How far `hips` is moved from the first frame, rig space.
    pub shift: Vec2,
    pub offset: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkOptions {
    pub first: Frame,
    pub last: Frame,
    /// Frames for two steps.
    pub cycle: u32,
    /// Ground covered in two steps, as a part of the leg's length.
    pub stride: f32,
    /// Walk on the spot, as a loop. A walk that travels slows to a stop.
    pub in_place: bool,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The angle of a bone's own x axis in the rig's space.
fn world_angle(pose: &Affine2) -> f32 {
    pose.matrix2.x_axis.y.atan2(pose.matrix2.x_axis.x)
}

/// `angle` brought within half a turn of `near`, so keys never spin round.
fn near(angle: f32, near: f32) -> f32 {
    near + (angle - near + PI).rem_euclid(TAU) - PI
}

/// How much of a walk cycle a foot is on the ground.
const STANCE: f32 = 0.6;
/// Toe-up at heel strike and heel-up at toe-off, radians.
const STRIKE: f32 = 0.35;
const PUSH: f32 = 0.75;

fn stance_pitch(s: f32) -> f32 {
    if s < 0.2 {
        -STRIKE * (1.0 - smooth(s / 0.2))
    } else if s > 0.55 {
        PUSH * ((s - 0.55) / 0.45).powi(2)
    } else {
        0.0
    }
}

struct Leg {
    limb: Limb,
    /// Joint to joint, in the parent bone's space.
    thigh: Vec2,
    shin: Vec2,
    /// Ankle and ball of the foot at rest, rig space.
    ankle: Vec2,
    ball: Vec2,
    hip: Vec2,
    foot_angle: f32,
    toe_angle: f32,
}

impl Leg {
    fn new(skeleton: &Skeleton, rest: &[Affine2], limb: Limb) -> Self {
        let bone = |i: usize| &skeleton.bones[i];
        let thigh = bone(limb.lower).origin;
        let shin = limb
            .end
            .map_or(Vec2::new(bone(limb.lower).length, 0.0), |f| bone(f).origin);
        let ankle = rest[limb.lower].transform_point2(shin);
        let ball = match limb.end {
            Some(f) => rest[f].transform_point2(
                limb.toe
                    .map_or(Vec2::new(bone(f).length, 0.0), |t| bone(t).origin),
            ),
            None => ankle,
        };
        Self {
            limb,
            thigh,
            shin,
            ankle,
            ball,
            hip: rest[limb.upper].translation,
            foot_angle: limb.end.map_or(0.0, |f| world_angle(&rest[f])),
            toe_angle: limb.toe.map_or(0.0, |t| world_angle(&rest[t])),
        }
    }

    fn length(&self) -> f32 {
        self.thigh.length() + self.shin.length()
    }

    /// How far pitching the foot by `pitch` moves the ankle from where it is
    /// flat: about the heel when the toe is up, about the ball when the heel is.
    fn roll(&self, pitch: f32, facing: f32) -> Vec2 {
        let pivot = if pitch < 0.0 {
            Vec2::new(self.ankle.x, self.ball.y)
        } else {
            self.ball
        };
        let from = self.ankle - pivot;
        Vec2::from_angle(facing * pitch).rotate(from) - from
    }

    /// The ankle and foot pitch at `u` of this leg's own cycle. `x` is the
    /// ankle's place along the ground, from under the hip.
    fn ankle_at(&self, u: f32, stride: f32, lift: f32, facing: f32) -> (Vec2, f32) {
        let half = STANCE * stride / 2.0;
        let (x, offset, pitch) = if u < STANCE {
            let pitch = stance_pitch(u / STANCE);
            (half - stride * u, self.roll(pitch, facing), pitch)
        } else {
            let s = (u - STANCE) / (1.0 - STANCE);
            // leaves and meets the ground at the ground's own speed
            let tangent = -stride * (1.0 - STANCE);
            let (s2, s3) = (s * s, s * s * s);
            let x = (2.0 * s3 - 3.0 * s2 + 1.0) * -half
                + (s3 - 2.0 * s2 + s) * tangent
                + (-2.0 * s3 + 3.0 * s2) * half
                + (s3 - s2) * tangent;
            let pitch = PUSH + (-STRIKE - PUSH) * smooth(s);
            let offset = self
                .roll(PUSH, facing)
                .lerp(self.roll(-STRIKE, facing), smooth(s));
            (x, offset - Vec2::new(0.0, lift * (PI * s).sin()), pitch)
        };
        (Vec2::new(self.hip.x + facing * x, self.ankle.y) + offset, pitch)
    }

    /// Turn the thigh and shin so the ankle is at `target`, knee forward.
    fn reach(
        &self,
        skeleton: &Skeleton,
        angles: &mut [f32],
        poses: &mut Vec<Affine2>,
        target: Vec2,
        facing: f32,
    ) {
        let Limb { upper, lower, .. } = self.limb;
        skeleton.pose_from(angles, poses);
        let hip = poses[upper].translation;
        let parent = skeleton.bones[upper]
            .parent
            .and_then(|p| poses.get(p))
            .map_or(0.0, world_angle);
        let (a, b) = (self.thigh.length(), self.shin.length());
        let to = target - hip;
        let d = to.length().clamp((a - b).abs() + 1e-3, a + b - 1e-3);
        let bend = ((a * a + d * d - b * b) / (2.0 * a * d)).clamp(-1.0, 1.0).acos();
        let thigh_way = to.y.atan2(to.x) - facing * bend;
        let knee = hip + Vec2::from_angle(thigh_way) * a;
        let shin_way = (target - knee).y.atan2((target - knee).x);
        let thigh_angle = thigh_way - self.thigh.y.atan2(self.thigh.x);
        let shin_angle = shin_way - self.shin.y.atan2(self.shin.x);
        angles[upper] = near(thigh_angle - parent, skeleton.bones[upper].angle.base);
        angles[lower] = near(shin_angle - thigh_angle, skeleton.bones[lower].angle.base);
    }
}

/// The end of a walk: from the step on which one foot has just landed, the
/// body slows down over that foot and the other steps up beside it, leaving
/// the rig in its rest pose.
struct Stop {
    /// Frames from the start of the walk to where the stop begins.
    start: u32,
    frames: u32,
    /// The foot that stays where it is, and each foot's place in the cycle.
    planted: usize,
    phase: [f32; 2],
    /// Ground the body still covers.
    ahead: f32,
    stride: f32,
    facing: f32,
}

/// When the last foot leaves the ground and lands, as parts of the stop.
const LIFT_OFF: f32 = 0.2;
const TOUCH_DOWN: f32 = 0.9;
/// How far the heel is up as that foot leaves.
const LEAVE: f32 = 0.45;

impl Stop {
    fn new(legs: &[Leg], total: u32, cycle: u32, stride: f32, facing: f32) -> Self {
        let half = STANCE * stride / 2.0;
        let pace = stride / cycle as f32;
        // slowing evenly to nothing takes twice as long as walking the distance
        let frames_for = |ahead: f32| ((2.0 * ahead / pace).round() as u32).clamp(6, cycle);
        let lean = |leg: &Leg| facing * (leg.hip.x - leg.ankle.x);
        let room = total.saturating_sub(frames_for(half));
        let step = cycle as f32 / 2.0;
        let start = ((room as f32 / step).floor() * step).round() as u32;
        let u = (start % cycle) as f32 / cycle as f32;
        let phase = [u, (u + 0.5).fract()];
        // the foot that landed most recently
        let planted = usize::from(phase[1] < phase[0]);
        let ahead = (half - stride * phase[planted] + lean(&legs[planted])).max(pace);
        Self {
            start,
            frames: frames_for(ahead).min(total - start).max(1),
            planted,
            phase,
            ahead,
            stride,
            facing,
        }
    }

    fn progress(&self, since: u32) -> f32 {
        (since.saturating_sub(self.start) as f32 / self.frames as f32).min(1.0)
    }

    fn travelled(&self, since: u32, pace: f32) -> f32 {
        let t = self.progress(since);
        pace * since.min(self.start) as f32 + self.ahead * t * (2.0 - t)
    }

    /// The ankle and foot pitch of leg `n`, in the rig's space, `t` of the way
    /// through the stop with the body `travelled` along.
    fn ankle(&self, leg: &Leg, n: usize, t: f32, travelled: f32, lift: f32) -> (Vec2, f32) {
        let facing = self.facing;
        let was = travelled - self.ahead * t * (2.0 - t);
        // where the foot stood, flat, when the stop began
        let stood =
            facing * was + leg.hip.x + facing * (STANCE * self.stride / 2.0 - self.stride * self.phase[n]);
        let pitch_then = stance_pitch(self.phase[n] / STANCE);
        let (x, offset, pitch) = if n == self.planted {
            // the heel comes down and the foot stays put
            let pitch = pitch_then * (1.0 - smooth(t / LIFT_OFF));
            (stood, leg.roll(pitch, facing), pitch)
        } else if t < LIFT_OFF {
            let pitch = pitch_then + (LEAVE - pitch_then) * (t / LIFT_OFF);
            (stood, leg.roll(pitch, facing), pitch)
        } else {
            let s = smooth((t - LIFT_OFF) / (TOUCH_DOWN - LIFT_OFF));
            let home = leg.ankle.x + facing * (was + self.ahead);
            let up = 0.7 * lift * (PI * ((t - LIFT_OFF) / (TOUCH_DOWN - LIFT_OFF)).min(1.0)).sin();
            let offset = leg.roll(LEAVE, facing) * (1.0 - s) - Vec2::new(0.0, up);
            (stood + (home - stood) * s, offset, LEAVE * (1.0 - s))
        };
        (Vec2::new(x - facing * travelled, leg.ankle.y) + offset, pitch)
    }
}

/// Put every bone's joint and length where they are on `frame`, moved and
/// stretched, so that the movement maths (which reads how a bone is built)
/// works from the rig as it is then. `of` is the skeleton `into` was copied
/// from.
fn place(of: &Skeleton, into: &mut Skeleton, frame: Frame) {
    let at = frame as f32;
    for (i, bone) in of.bones.iter().enumerate() {
        let mut origin = bone.origin + bone.shift_at(at);
        origin.x *= bone
            .parent
            .and_then(|p| of.bones.get(p))
            .map_or(1.0, |p| p.stretch_at(at));
        into.bones[i].origin = origin;
        into.bones[i].length = bone.length * bone.stretch_at(at);
    }
}

/// `skeleton` as it is placed on `frame`, with nothing left to move.
fn placed(skeleton: &Skeleton, frame: Frame) -> Skeleton {
    let mut out = skeleton.clone();
    place(skeleton, &mut out, frame);
    for bone in &mut out.bones {
        bone.shift = crate::bones::no_shift();
        bone.stretch = crate::bones::no_stretch();
    }
    out
}

/// Whether bones are stretched or moved differently after `first` than on it.
pub fn reshaped(skeleton: &Skeleton, first: Frame) -> bool {
    let at = first as f32;
    skeleton.bones.iter().any(|b| {
        let (shift, stretch) = (b.shift_at(at), b.stretch_at(at));
        b.shift
            .keys
            .iter()
            .any(|k| k.frame > first && b.shift_at(k.frame as f32).distance(shift) > 0.5)
            || b.stretch
                .keys
                .iter()
                .any(|k| k.frame > first && (b.stretch_at(k.frame as f32) - stretch).abs() > 0.005)
    })
}

/// A walk from `first` to `last`, the way the feet point. Bones that are moved
/// or stretched are walked as they are on each frame, over the ground they
/// stand on at the start.
pub fn walk(skeleton: &Skeleton, options: WalkOptions) -> Result<Motion, String> {
    let given = skeleton;
    let mut now = placed(given, options.first);
    let moves = given.bones.iter().any(|b| b.moves());
    let skeleton = &now.clone();
    let parts = rig_parts(skeleton);
    if parts.legs.len() < 2 {
        return Err(
            "a walk needs two legs: name the bones thigh and shin, with L and R (for example \"thigh L\")"
                .into(),
        );
    }
    let mut rest = Vec::new();
    skeleton.rest_pose(&mut rest);
    let legs: Vec<Leg> = parts.legs.iter().map(|&l| Leg::new(skeleton, &rest, l)).collect();
    if legs
        .iter()
        .any(|l| l.thigh.length() < 1.0 || l.shin.length() < 1.0)
    {
        return Err("a walk needs legs with some length: a thigh or shin here has none".into());
    }
    let length = legs.iter().map(Leg::length).sum::<f32>() / 2.0;
    let cycle = options.cycle.clamp(8, 240);
    let stride = length * options.stride.clamp(0.2, 1.3);
    let lift = 0.13 * length;
    let facing = facing_of(&rest, &parts.legs);
    let mut motion = Motion::default();
    if legs.iter().any(|l| l.limb.end.is_none()) {
        motion.notes.push("no foot bones, so the feet do not roll".into());
    }
    if parts.arms.len() < 2 {
        motion
            .notes
            .push("no pair of arms found, so the arms do not swing".into());
    }

    let mut moving: Vec<usize> = parts
        .hips
        .iter()
        .chain(&parts.spine)
        .chain(&parts.head)
        .copied()
        .collect();
    for limb in parts.legs.iter().chain(&parts.arms) {
        moving.extend(
            [Some(limb.upper), Some(limb.lower), limb.end, limb.toe]
                .into_iter()
                .flatten(),
        );
    }
    moving.extend(&parts.loose);
    moving.sort_unstable();
    moving.dedup();

    let base: Vec<f32> = skeleton.bones.iter().map(|b| b.angle.base).collect();
    let mut poses = Vec::new();

    // the upper body for every phase of one cycle
    let upper_body = |u: f32| -> Vec<f32> {
        let mut angles = base.clone();
        let mut poses = Vec::new();
        let wave = |turns: f32, late: f32| (TAU * turns * (u - late)).sin();
        if let Some(h) = parts.hips {
            angles[h] += 0.018 * wave(1.0, 0.05);
        }
        let mut lean = 0.0;
        if let Some(s) = parts.spine {
            lean = facing * 0.055 - 0.022 * wave(1.0, 0.08) + 0.014 * wave(2.0, 0.1);
            angles[s] += lean;
        }
        if let Some(h) = parts.head {
            // held nearly level, a beat behind the body
            angles[h] += -0.7 * (lean - facing * 0.02) + 0.022 * wave(2.0, 0.22);
        }
        for (side, arm) in parts.arms.iter().enumerate() {
            let phase = if side == 0 { 0.0 } else { 0.5 };
            let big = if side == 0 { 1.0 } else { 0.9 };
            // forward when the leg on the same side is back
            let swing = |late: f32| {
                let t = TAU * (u + phase - late);
                -(t.cos()) + 0.12 * (2.0 * t).sin()
            };
            skeleton.pose_from(&angles, &mut poses);
            let parent = skeleton.bones[arm.upper]
                .parent
                .and_then(|p| poses.get(p))
                .map_or(0.0, world_angle);
            let hang = near(world_angle(&rest[arm.upper]), FRAC_PI_2);
            let way = FRAC_PI_2 + (hang - FRAC_PI_2) * 0.45 - facing * 0.72 * big * swing(0.03);
            angles[arm.upper] = near(way - parent, base[arm.upper]);
            let bend = 0.25 + 0.6 * big * swing(0.09).max(0.0);
            angles[arm.lower] = -facing * bend;
            if let Some(hand) = arm.end {
                angles[hand] = base[hand] - facing * 0.07 * swing(0.16);
            }
        }
        for (n, &cloth) in parts.loose.iter().enumerate() {
            let on_arm = skeleton.bones[cloth]
                .parent
                .is_some_and(|p| is_arm(&skeleton.bones[p].name));
            let size = if on_arm { 0.025 } else { 0.04 };
            let late = 0.18 + 0.03 * n as f32;
            angles[cloth] += size * (wave(2.0, late) + 0.45 * wave(1.0, late + 0.1));
        }
        angles
    };

    // how far the hips must sink on each frame of a cycle for both feet to reach
    let samples = cycle as usize;
    let phase_of = |i: usize, leg: usize| (i as f32 / samples as f32 + 0.5 * leg as f32).fract();
    let mut need = vec![0.0f32; samples];
    let mut sink = vec![0.0f32; samples];
    for i in 0..samples {
        let u = i as f32 / samples as f32;
        let angles = upper_body(u);
        skeleton.pose_from(&angles, &mut poses);
        for (n, leg) in legs.iter().enumerate() {
            let (ankle, _) = leg.ankle_at(phase_of(i, n), stride, lift, facing);
            let hip = poses[leg.limb.upper].translation;
            let reach = 0.9995 * leg.length();
            let dx = (ankle.x - hip.x).abs().min(reach);
            need[i] = need[i].max(ankle.y - hip.y - (reach * reach - dx * dx).sqrt());
        }
        let contact = (1.0 + (2.0 * TAU * (u - 0.04)).cos()) / 2.0;
        sink[i] = length * (0.001 + 0.05 * contact);
    }
    for i in 0..samples {
        sink[i] = sink[i].max(need[i]);
    }
    for _ in 0..3 {
        let was = sink.clone();
        for i in 0..samples {
            let around = was[(i + samples - 1) % samples] + 2.0 * was[i] + was[(i + 1) % samples];
            sink[i] = (around / 4.0).max(need[i]);
        }
    }

    let pace = stride / cycle as f32;
    // the frames after the stop in which the weight settles
    let total = (options.last - options.first).max(1) as u32;
    // a dip writes stretches and moves of its own, so bones animated that way are left be
    let settle = if total >= 2 * cycle && !reshaped(given, options.first) {
        (cycle / 3).clamp(6, 10)
    } else {
        0
    };
    let stop = (!options.in_place).then(|| Stop::new(&legs, total - settle, cycle, stride, facing));
    for frame in options.first..=options.last {
        let since = (frame - options.first) as u32;
        // how far into the stop, 0 while still walking
        let t = stop.as_ref().map_or(0.0, |s| s.progress(since));
        let i = (since % cycle) as usize;
        let mut angles = upper_body(i as f32 / samples as f32);
        let travelled = match &stop {
            Some(s) => s.travelled(since, pace),
            None => pace * since as f32,
        };

        // where each ankle belongs, before the hips sink
        let targets: Vec<(Vec2, f32)> = legs
            .iter()
            .enumerate()
            .map(|(n, leg)| match &stop {
                Some(s) if t > 0.0 => s.ankle(leg, n, t, travelled, lift),
                _ => leg.ankle_at(phase_of(i, n), stride, lift, facing),
            })
            .collect();
        // the rig as it is built on this frame
        let mut bent: Vec<Leg> = Vec::new();
        if moves {
            place(given, &mut now, frame);
            bent = parts.legs.iter().map(|&l| Leg::new(&now, &rest, l)).collect();
        }
        let built: &Skeleton = if moves { &now } else { skeleton };
        let legs_now: &[Leg] = if moves { &bent } else { &legs };
        let mut down = sink[i];
        if moves {
            // the hips sink further when the legs or the hips have changed
            built.pose_from(&angles, &mut poses);
            for (leg, (ankle, _)) in legs_now.iter().zip(&targets) {
                let hip = poses[leg.limb.upper].translation;
                let reach = 0.9995 * leg.length();
                let dx = (ankle.x - hip.x).abs().min(reach);
                down = down.max(ankle.y - hip.y - (reach * reach - dx * dx).sqrt());
            }
        }
        if let Some(s) = stop.as_ref().filter(|_| t > 0.0) {
            // the upper body comes to rest
            let ease = smooth(t);
            for (angle, &rest) in angles.iter_mut().zip(&base) {
                *angle += (near(rest, *angle) - *angle) * ease;
            }
            down = sink[s.start as usize % samples] * (1.0 - ease);
            built.pose_from(&angles, &mut poses);
            for (leg, (ankle, _)) in legs_now.iter().zip(&targets) {
                let hip = poses[leg.limb.upper].translation;
                let reach = 0.9995 * leg.length();
                let dx = (ankle.x - hip.x).abs().min(reach);
                let need = ankle.y - hip.y - (reach * reach - dx * dx).sqrt();
                if need > 0.002 * length {
                    down = down.max(need);
                }
            }
        }
        for (leg, &(mut ankle, pitch)) in legs_now.iter().zip(&targets) {
            // the rig has sunk by this much: the ground has not
            ankle.y -= down;
            leg.reach(built, &mut angles, &mut poses, ankle, facing);
            if let Some(foot) = leg.limb.end {
                built.pose_from(&angles, &mut poses);
                let parent = world_angle(&poses[leg.limb.lower]);
                let way = leg.foot_angle + facing * pitch;
                angles[foot] = near(way - parent, base[foot]);
                if let Some(toe) = leg.limb.toe {
                    // flat on the ground while the heel is up
                    angles[toe] = if pitch > 0.0 {
                        near(leg.toe_angle - way, base[toe])
                    } else {
                        base[toe]
                    };
                }
            }
        }
        let across = if options.in_place { 0.0 } else { facing * travelled };
        // on the spot the hips carry the bounce, so the rig's place stays the artist's
        let by_hips = options.in_place && parts.hips.is_some();
        motion.frames.push(MotionFrame {
            frame,
            angles: moving.iter().map(|&b| angles[b]).collect(),
            stretch: Vec::new(),
            shift: Vec2::new(0.0, if by_hips { down } else { 0.0 }),
            offset: Vec2::new(across, if by_hips { 0.0 } else { down }),
        });
    }
    motion.settled = stop.map(|s| options.first + (s.start + s.frames) as Frame);
    motion.bones = moving;
    motion.hips = parts.hips.filter(|_| options.in_place);
    if settle > 0 {
        join::dip(given, &mut motion, settle);
    }
    Ok(motion)
}

/// A wave: the arm comes up past the shoulder, the forearm swings `swings`
/// times and the arm goes back down. `right` picks the arm on the right of the
/// screen (the other when false). `rate` is frames per 24th of a second.
pub fn wave(
    skeleton: &Skeleton,
    first: Frame,
    swings: u32,
    right: bool,
    rate: f32,
) -> Result<Motion, String> {
    // as the rig is built where the wave starts
    let skeleton = &placed(skeleton, first);
    let parts = rig_parts(skeleton);
    if parts.arms.is_empty() {
        return Err(
            "a wave needs an arm: name the bones arm and forearm (for example \"arm L\" and \"forearm L\")"
                .into(),
        );
    }
    let mut rest = Vec::new();
    skeleton.rest_pose(&mut rest);
    let across = |a: &Limb| rest[a.upper].translation.x;
    let arm = pick_arm(&rest, skeleton, &parts.arms, &across, right).ok_or("a wave needs an arm")?;
    // which way is away from the body
    let middle = parts
        .spine
        .or(parts.hips)
        .map_or(Vec2::ZERO, |s| rest[s].translation);
    let out = match rest[arm.upper].translation.x - middle.x {
        _ if arms_stacked(&rest, skeleton, &parts.arms) => facing_of(&rest, &parts.legs),
        dx if dx.abs() > 1.0 => dx.signum(),
        _ => world_angle(&rest[arm.upper]).cos().signum(),
    };
    // an angle given for the right side, mirrored for the left
    let mirrored = |a: f32| if out > 0.0 { a } else { PI - a };

    let parent = skeleton.bones[arm.upper]
        .parent
        .and_then(|p| rest.get(p))
        .map_or(0.0, world_angle);
    let upper_rest = world_angle(&rest[arm.upper]);
    let lower_rest = world_angle(&rest[arm.lower]);
    let base = |i: usize| skeleton.bones[i].angle.base;

    // world angles of the upper arm and forearm, and the hand's own turn
    let hanging = (upper_rest, lower_rest, 0.0);
    let inward = near(mirrored(1.75), upper_rest);
    let up = |forearm: f32, hand: f32| {
        (
            near(mirrored(0.3), upper_rest),
            near(mirrored(forearm), upper_rest),
            out * hand,
        )
    };
    let mut poses: Vec<(f32, (f32, f32, f32))> = vec![
        (0.0, hanging),
        (4.0, (inward, lower_rest + (inward - upper_rest), 0.0)),
        (12.0, up(-1.4, -0.15)),
        (15.0, up(-1.25, 0.0)),
    ];
    let mut at = 15.0;
    for _ in 0..swings.clamp(1, 12) {
        poses.push((at + 6.0, up(-1.7, -0.3)));
        poses.push((at + 12.0, up(-0.95, 0.3)));
        at += 12.0;
    }
    poses.push((at + 6.0, up(-1.35, 0.0)));
    poses.push((at + 18.0, hanging));

    let mut bones = vec![arm.upper, arm.lower];
    bones.extend(arm.end);
    let frames = poses
        .iter()
        .map(|&(t, (upper, lower, hand))| {
            let mut angles = vec![
                near(upper - parent, base(arm.upper)),
                near(lower - upper, base(arm.lower)),
            ];
            if let Some(h) = arm.end {
                angles.push(base(h) + hand);
            }
            MotionFrame {
                frame: first + (t * rate).round() as Frame,
                angles,
                stretch: Vec::new(),
                shift: Vec2::ZERO,
                offset: Vec2::ZERO,
            }
        })
        .collect();
    Ok(Motion {
        bones,
        frames,
        notes: Vec::new(),
        settled: None,
        swap: None,
        stretched: Vec::new(),
        hips: None,
        lead: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Interpolation;

    /// A side-on figure facing right: hips, two legs with feet and toes, a spine and two arms.
    fn figure() -> Skeleton {
        let mut s = Skeleton::default();
        let down = FRAC_PI_2;
        let hips = s.add("hips", None, Vec2::new(0.0, 0.0), 20.0, -down);
        let spine = s.add("spine", Some(hips), Vec2::new(20.0, 0.0), 100.0, 0.0);
        for side in ["L", "R"] {
            let thigh = s.add(format!("thigh {side}"), Some(hips), Vec2::ZERO, 150.0, PI);
            let shin = s.add(
                format!("shin {side}"),
                Some(thigh),
                Vec2::new(150.0, 0.0),
                140.0,
                0.0,
            );
            let foot = s.add(
                format!("foot {side}"),
                Some(shin),
                Vec2::new(140.0, 0.0),
                60.0,
                -0.9,
            );
            s.add(
                format!("toe {side}"),
                Some(foot),
                Vec2::new(60.0, 0.0),
                30.0,
                -0.67,
            );
        }
        for side in ["L", "R"] {
            let arm = s.add(format!("arm {side}"), Some(spine), Vec2::new(90.0, 0.0), 80.0, PI);
            s.add(
                format!("forearm {side}"),
                Some(arm),
                Vec2::new(80.0, 0.0),
                80.0,
                0.0,
            );
        }
        s.add("vest", Some(spine), Vec2::new(80.0, 0.0), 50.0, PI);
        s
    }

    /// The ball of each foot in the world, frame by frame.
    fn balls(s: &Skeleton, m: &Motion) -> Vec<[Vec2; 2]> {
        let toes = [
            s.bones.iter().position(|b| b.name == "toe L"),
            s.bones.iter().position(|b| b.name == "toe R"),
        ];
        m.frames
            .iter()
            .map(|f| {
                let mut angles: Vec<f32> = s.bones.iter().map(|b| b.angle.base).collect();
                for (&b, &a) in m.bones.iter().zip(&f.angles) {
                    angles[b] = a;
                }
                let mut poses = Vec::new();
                s.pose_from(&angles, &mut poses);
                toes.map(|t| poses[t.unwrap()].translation + f.offset)
            })
            .collect()
    }

    fn options(last: Frame) -> WalkOptions {
        WalkOptions {
            first: 1,
            last,
            cycle: 24,
            stride: 1.0,
            in_place: false,
        }
    }

    #[test]
    fn parts_are_found_by_name() {
        let s = figure();
        let parts = rig_parts(&s);
        assert_eq!(parts.legs.len(), 2);
        assert_eq!(parts.arms.len(), 2);
        assert_eq!(s.bones[parts.legs[0].upper].name, "thigh L");
        assert_eq!(s.bones[parts.legs[0].toe.unwrap()].name, "toe L");
        assert_eq!(s.bones[parts.spine.unwrap()].name, "spine");
        assert_eq!(
            parts
                .loose
                .iter()
                .map(|&b| &s.bones[b].name[..])
                .collect::<Vec<_>>(),
            ["vest"]
        );
    }

    #[test]
    fn a_planted_foot_does_not_slide() {
        let s = figure();
        let m = walk(&s, options(72)).unwrap();
        let at = balls(&s, &m);
        let ground = at.iter().flat_map(|f| [f[0].y, f[1].y]).fold(f32::MIN, f32::max);
        let mut planted = 0;
        for pair in at.windows(2) {
            for (&a, &b) in pair[0].iter().zip(&pair[1]) {
                if (a.y - ground).abs() < 0.3 && (b.y - ground).abs() < 0.3 {
                    planted += 1;
                    assert!((a.x - b.x).abs() < 0.6, "slid from {a} to {b}");
                }
            }
        }
        assert!(planted > 50, "only {planted} planted steps");
        // and the body does travel
        assert!(m.frames[71].offset.x > 600.0, "{}", m.frames[71].offset.x);
    }

    #[test]
    fn a_walk_repeats_every_cycle_and_never_jumps() {
        let s = figure();
        let m = walk(&s, options(72)).unwrap();
        for (a, b) in m.frames[0].angles.iter().zip(&m.frames[24].angles) {
            assert!((a - b).abs() < 1e-4);
        }
        for pair in m.frames.windows(2) {
            for (a, b) in pair[0].angles.iter().zip(&pair[1].angles) {
                assert!((a - b).abs() < 0.6, "a bone jumped {} radians", (a - b).abs());
            }
        }
    }

    #[test]
    fn a_walk_that_travels_comes_to_rest_standing() {
        let s = figure();
        for last in [30, 47, 72, 100] {
            let m = walk(&s, options(last)).unwrap();
            let settled = m.settled.unwrap();
            assert!(settled <= last, "{settled} is past {last}");
            let end = m.frames.last().unwrap();
            for (&b, &a) in m.bones.iter().zip(&end.angles) {
                let off = a - s.bones[b].angle.base;
                assert!(off.abs() < 0.03, "{} ends {off} from rest", s.bones[b].name);
            }
            assert!(end.offset.y.abs() < 0.5, "{}", end.offset.y);
            // the body slows down and does not stop dead
            let speed: Vec<f32> = m
                .frames
                .windows(2)
                .map(|w| w[1].offset.x - w[0].offset.x)
                .collect();
            let at = (settled - 1) as usize;
            assert!(speed[at - 1] < 0.4 * speed[0], "{:?}", &speed[at - 6..at]);
            let ground = balls(&s, &m)[0].iter().map(|p| p.y).fold(f32::MIN, f32::max);
            for pair in balls(&s, &m).windows(2) {
                for (&a, &b) in pair[0].iter().zip(&pair[1]) {
                    if (a.y - ground).abs() < 0.3 && (b.y - ground).abs() < 0.3 {
                        assert!((a.x - b.x).abs() < 0.6, "slid from {a} to {b}");
                    }
                }
            }
        }
        let looped = walk(
            &s,
            WalkOptions {
                in_place: true,
                ..options(72)
            },
        )
        .unwrap();
        assert_eq!(looped.settled, None);
    }

    /// The figure with its left thigh stretched and its hips moved, on keys
    /// that change during the walk.
    fn bent_figure() -> Skeleton {
        let mut s = figure();
        let index = |s: &Skeleton, name: &str| s.bones.iter().position(|b| b.name == name).unwrap();
        for name in ["thigh L", "thigh R"] {
            let thigh = index(&s, name);
            s.bones[thigh].stretch.set_key(1, 1.3, Interpolation::Linear);
            s.bones[thigh].stretch.set_key(48, 1.15, Interpolation::Linear);
        }
        let hips = index(&s, "hips");
        s.bones[hips]
            .shift
            .set_key(1, Vec2::new(0.0, -20.0), Interpolation::Linear);
        s.bones[hips]
            .shift
            .set_key(48, Vec2::new(30.0, -10.0), Interpolation::Linear);
        s
    }

    #[test]
    fn a_walk_keeps_a_moved_and_stretched_rig_on_the_ground() {
        let s = bent_figure();
        let m = walk(&s, options(48)).unwrap();
        let toes: Vec<usize> = ["toe L", "toe R"]
            .iter()
            .map(|n| s.bones.iter().position(|b| &b.name == n).unwrap())
            .collect();
        let at: Vec<[Vec2; 2]> = m
            .frames
            .iter()
            .map(|f| {
                let mut angles: Vec<f32> = s.bones.iter().map(|b| b.angle.base).collect();
                for (&b, &a) in m.bones.iter().zip(&f.angles) {
                    angles[b] = a;
                }
                let mut poses = Vec::new();
                s.pose_from_at(&angles, f.frame as f32, &mut poses);
                [0, 1].map(|n| poses[toes[n]].translation + f.offset)
            })
            .collect();
        let ground = at.iter().flat_map(|f| [f[0].y, f[1].y]).fold(f32::MIN, f32::max);
        let mut planted = 0;
        for pair in at.windows(2) {
            for (&a, &b) in pair[0].iter().zip(&pair[1]) {
                if (a.y - ground).abs() < 0.5 && (b.y - ground).abs() < 0.5 {
                    planted += 1;
                    assert!((a.x - b.x).abs() < 1.0, "slid from {a} to {b}");
                }
            }
        }
        assert!(planted > 25, "only {planted} planted steps");
    }

    #[test]
    fn a_wave_starts_from_the_rig_as_it_is_placed() {
        let mut s = figure();
        let arm = s.bones.iter().position(|b| b.name == "arm L").unwrap();
        // moved to the far side of the body, so it is no longer the arm on the right
        s.bones[arm]
            .shift
            .set_key(1, Vec2::new(0.0, -200.0), Interpolation::Linear);
        let still = wave(&figure(), 1, 1, true, 1.0).unwrap();
        let moved = wave(&s, 1, 1, true, 1.0).unwrap();
        assert_eq!(still.bones[0], arm);
        assert_ne!(moved.bones[0], arm);
    }

    #[test]
    fn a_rig_without_legs_or_arms_says_what_is_missing() {
        let mut s = Skeleton::default();
        s.add("tail", None, Vec2::ZERO, 10.0, 0.0);
        assert!(walk(&s, options(24)).unwrap_err().contains("thigh"));
        assert!(wave(&s, 1, 2, true, 1.0).unwrap_err().contains("forearm"));
    }

    #[test]
    fn a_wave_lifts_the_hand_above_the_shoulder_and_puts_it_back() {
        let s = figure();
        let m = wave(&s, 5, 2, true, 1.0).unwrap();
        assert_eq!(m.frames[0].frame, 5);
        let pose = |f: &MotionFrame| {
            let mut angles: Vec<f32> = s.bones.iter().map(|b| b.angle.base).collect();
            for (&b, &a) in m.bones.iter().zip(&f.angles) {
                angles[b] = a;
            }
            let mut poses = Vec::new();
            s.pose_from(&angles, &mut poses);
            (poses[m.bones[0]].translation, s.tip(&poses, m.bones[1]))
        };
        let (shoulder, hand) = pose(&m.frames[3]);
        assert!(hand.y < shoulder.y - 30.0, "{hand} is not above {shoulder}");
        let first = pose(&m.frames[0]).1;
        let last = pose(m.frames.last().unwrap()).1;
        assert!(first.distance(last) < 0.1);
    }

    #[test]
    fn stacked_arms_give_the_near_one_unless_the_other_is_asked_for() {
        let s = figure();
        let named = |m: &Motion| s.bones[m.bones[0]].name.clone();
        assert_eq!(named(&wave(&s, 1, 1, true, 1.0).unwrap()), "arm L");
        assert_eq!(named(&wave(&s, 1, 1, false, 1.0).unwrap()), "arm R");
        let lead = |right| s.bones[talk(&s, 1, 1, right, 1.0).unwrap().lead[0]].name.clone();
        assert_eq!(lead(true), "arm L");
        assert_eq!(lead(false), "arm R");
    }

    #[test]
    fn a_walk_stops_on_the_ground_after_the_rig_has_moved() {
        let mut s = figure();
        let hips = s.bones.iter().position(|b| b.name == "hips").unwrap();
        s.bones[hips].shift.set_key(1, Vec2::ZERO, Interpolation::Linear);
        s.bones[hips]
            .shift
            .set_key(48, Vec2::new(0.0, -40.0), Interpolation::Linear);
        let m = walk(&s, options(72)).unwrap();
        let toes = ["toe L", "toe R"].map(|n| s.bones.iter().position(|b| b.name == n).unwrap());
        let lowest: Vec<f32> = m
            .frames
            .iter()
            .map(|f| {
                let mut angles: Vec<f32> = s.bones.iter().map(|b| b.angle.base).collect();
                for (&b, &a) in m.bones.iter().zip(&f.angles) {
                    angles[b] = a;
                }
                let mut poses = Vec::new();
                s.pose_from_at(&angles, f.frame as f32, &mut poses);
                toes.map(|t| poses[t].translation.y + f.offset.y)
                    .into_iter()
                    .fold(f32::MIN, f32::max)
            })
            .collect();
        for (f, y) in lowest.iter().enumerate() {
            assert!((y - lowest[0]).abs() < 2.0, "no foot on the ground on {f}: {y}");
        }
    }
}
