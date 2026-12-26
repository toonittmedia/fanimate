//! A run, a jump, standing idle and a talking gesture, with the wind-up and
//! the overshoot in them. Like the walk, they are bone angles worked out from
//! names and lengths; the jump, idle and gesture also move the hips and
//! stretch bones, so the rig's layer stays where it is.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Affine2, Vec2};

use super::{
    Leg, Limb, Motion, MotionFrame, RigParts, arms_stacked, facing_of, is_arm, near, pick_arm, placed,
    rig_parts, smooth, world_angle,
};
use crate::Frame;
use crate::bones::Skeleton;

/// The rig as it is placed where a movement starts, with what the maths reads.
pub(super) struct Body {
    pub(super) skeleton: Skeleton,
    pub(super) parts: RigParts,
    rest: Vec<Affine2>,
    pub(super) legs: Vec<Leg>,
    pub(super) base: Vec<f32>,
    /// Hip to ankle, or else the longest bone.
    pub(super) size: f32,
    /// +1 when the toes point right.
    pub(super) facing: f32,
}

/// How one frame differs from the rest pose.
pub(super) struct Pose {
    pub(super) angles: Vec<f32>,
    /// Each bone's length against the rest pose's.
    pub(super) stretch: Vec<f32>,
    /// How far the hips are moved, rig space.
    pub(super) hips: Vec2,
}

impl Body {
    pub(super) fn new(skeleton: &Skeleton, frame: Frame) -> Self {
        let skeleton = placed(skeleton, frame);
        let parts = rig_parts(&skeleton);
        let mut rest = Vec::new();
        skeleton.rest_pose(&mut rest);
        let legs: Vec<Leg> = parts
            .legs
            .iter()
            .map(|&l| Leg::new(&skeleton, &rest, l))
            .collect();
        let size = if legs.is_empty() {
            skeleton.bones.iter().map(|b| b.length).fold(1.0, f32::max)
        } else {
            legs.iter().map(Leg::length).sum::<f32>() / legs.len() as f32
        };
        let facing = facing_of(&rest, &parts.legs);
        let base = skeleton.bones.iter().map(|b| b.angle.base).collect();
        Self {
            skeleton,
            parts,
            rest,
            legs,
            base,
            size,
            facing,
        }
    }

    /// Two legs with some length and hips to carry them.
    pub(super) fn legs_for(&self, what: &str) -> Result<(), String> {
        if self.legs.len() < 2 {
            return Err(format!(
                "{what} needs two legs: name the bones thigh and shin, with L and R (for example \"thigh L\")"
            ));
        }
        if self.parts.hips.is_none() {
            return Err(format!("{what} needs a bone named \"hips\""));
        }
        if self
            .legs
            .iter()
            .any(|l| l.thigh.length() < 1.0 || l.shin.length() < 1.0)
        {
            return Err(format!(
                "{what} needs legs with some length: a thigh or shin here has none"
            ));
        }
        Ok(())
    }

    pub(super) fn pose(&self) -> Pose {
        Pose {
            angles: self.base.clone(),
            stretch: vec![1.0; self.base.len()],
            hips: Vec2::ZERO,
        }
    }

    /// The skeleton with the hips moved and the bones stretched as in `pose`.
    pub(super) fn built(&self, pose: &Pose) -> Skeleton {
        let mut out = self.skeleton.clone();
        for (i, bone) in out.bones.iter_mut().enumerate() {
            bone.length *= pose.stretch[i];
            if let Some(p) = bone.parent {
                bone.origin.x *= pose.stretch[p];
            }
        }
        if let Some(h) = self.parts.hips {
            let parent = self.skeleton.bones[h].parent.and_then(|p| self.rest.get(p));
            out.bones[h].origin += match parent {
                Some(p) => p.inverse().transform_vector2(pose.hips),
                None => pose.hips,
            };
        }
        out
    }

    /// The legs as built in `pose`.
    pub(super) fn legs_of(&self, built: &Skeleton) -> Vec<Leg> {
        self.parts
            .legs
            .iter()
            .map(|&l| Leg::new(built, &self.rest, l))
            .collect()
    }

    /// Bend each leg to put its ankle and foot where `targets` say.
    pub(super) fn plant(&self, pose: &mut Pose, targets: &[(Vec2, f32)]) {
        let built = self.built(pose);
        let legs = self.legs_of(&built);
        let facing = self.facing;
        let mut poses = Vec::new();
        for (leg, &(ankle, pitch)) in legs.iter().zip(targets) {
            leg.reach(&built, &mut pose.angles, &mut poses, ankle, facing);
            if let Some(foot) = leg.limb.end {
                built.pose_from(&pose.angles, &mut poses);
                let parent = world_angle(&poses[leg.limb.lower]);
                let way = leg.foot_angle + facing * pitch;
                pose.angles[foot] = near(way - parent, self.base[foot]);
                if let Some(toe) = leg.limb.toe {
                    // flat while the heel is up and the ball is near the ground,
                    // easing back to rest as the foot leaves it
                    let from_ankle = Vec2::from_angle(facing * pitch).rotate(leg.ball - leg.ankle);
                    let off = (leg.ball.y - (ankle + from_ankle).y).max(0.0) / (0.3 * self.size);
                    let flat = if pitch > 0.0 { 1.0 - smooth(off) } else { 0.0 };
                    let bent = near(leg.toe_angle - way, self.base[toe]);
                    pose.angles[toe] = self.base[toe] + (bent - self.base[toe]) * flat;
                }
            }
        }
    }

    /// Keep the ankles where they are at rest without bending the knees: the
    /// whole leg turns and grows or shrinks a little with the hips.
    pub(super) fn stand(&self, pose: &mut Pose) {
        for leg in &self.legs {
            let Limb {
                upper, lower, end, ..
            } = leg.limb;
            let mut poses = Vec::new();
            self.built(pose).pose_from(&pose.angles, &mut poses);
            let parent = self.skeleton.bones[upper]
                .parent
                .and_then(|p| poses.get(p))
                .map_or(0.0, world_angle);
            let was = leg.ankle - leg.hip;
            let now = leg.ankle - poses[upper].translation;
            let turn = near(now.y.atan2(now.x) - was.y.atan2(was.x), 0.0);
            pose.angles[upper] = near(world_angle(&self.rest[upper]) + turn - parent, self.base[upper]);
            pose.angles[lower] = self.base[lower];
            let grown = now.length() / was.length().max(1e-3);
            pose.stretch[upper] = grown;
            pose.stretch[lower] = grown;
            if let Some(foot) = end {
                let shin = world_angle(&self.rest[lower]) + turn;
                pose.angles[foot] = near(leg.foot_angle - shin, self.base[foot]);
            }
        }
    }

    /// How far the hips must come down for both ankles to be within reach.
    pub(super) fn need(&self, pose: &Pose, targets: &[(Vec2, f32)]) -> f32 {
        let built = self.built(pose);
        let mut poses = Vec::new();
        built.pose_from(&pose.angles, &mut poses);
        let mut down = f32::MIN;
        for (leg, (ankle, _)) in self.legs_of(&built).iter().zip(targets) {
            let hip = poses[leg.limb.upper].translation;
            let reach = 0.9995 * leg.length();
            let dx = (ankle.x - hip.x).abs().min(reach);
            down = down.max(ankle.y - hip.y - (reach * reach - dx * dx).sqrt());
        }
        down
    }

    /// Which way is away from the body for an arm, +1 to the right.
    fn out(&self, arm: &Limb) -> f32 {
        let middle = self
            .parts
            .spine
            .or(self.parts.hips)
            .map_or(Vec2::ZERO, |s| self.rest[s].translation);
        let dx = self.rest[arm.upper].translation.x - middle.x;
        if dx.abs() > 1.0 && !arms_stacked(&self.rest, &self.skeleton, &self.parts.arms) {
            dx.signum()
        } else {
            self.facing
        }
    }

    /// The motion for these bones from one pose per frame.
    fn motion(&self, first: Frame, poses: Vec<(Pose, Vec2)>, moving: Vec<usize>) -> Motion {
        let stretched: Vec<usize> = moving
            .iter()
            .copied()
            .filter(|&b| poses.iter().any(|(p, _)| (p.stretch[b] - 1.0).abs() > 1e-4))
            .collect();
        let hips = self
            .parts
            .hips
            .filter(|_| poses.iter().any(|(p, _)| p.hips.length() > 1e-3));
        let frames = poses
            .into_iter()
            .enumerate()
            .map(|(k, (pose, offset))| MotionFrame {
                frame: first + k as Frame,
                angles: moving.iter().map(|&b| pose.angles[b]).collect(),
                stretch: stretched.iter().map(|&b| pose.stretch[b]).collect(),
                shift: pose.hips,
                offset,
            })
            .collect();
        Motion {
            bones: moving,
            stretched,
            hips,
            lead: Vec::new(),
            frames,
            notes: Vec::new(),
            settled: None,
            swap: None,
        }
    }

    /// The body's bones: hips, spine, head, limbs and cloth.
    pub(super) fn all(&self) -> Vec<usize> {
        let p = &self.parts;
        let mut out: Vec<usize> = p.hips.iter().chain(&p.spine).chain(&p.head).copied().collect();
        for limb in p.legs.iter().chain(&p.arms) {
            out.extend(
                [Some(limb.upper), Some(limb.lower), limb.end, limb.toe]
                    .into_iter()
                    .flatten(),
            );
        }
        out.extend(&p.loose);
        out.sort_unstable();
        out.dedup();
        out
    }

    fn on_arm(&self, bone: usize) -> bool {
        self.skeleton.bones[bone]
            .parent
            .is_some_and(|p| is_arm(&self.skeleton.bones[p].name))
    }
}

/// The value of a track of (frame, value) poses at `t`, easing between them.
pub(super) fn track(keys: &[(f32, f32)], t: f32) -> f32 {
    let Some(&(first, start)) = keys.first() else {
        return 0.0;
    };
    let (mut at, mut value) = (first, start);
    if t <= at {
        return value;
    }
    for &(next, to) in &keys[1..] {
        if t <= next {
            return value + (to - value) * smooth((t - at) / (next - at).max(1e-3));
        }
        (at, value) = (next, to);
    }
    value
}

// ----------------------------------------------------------------------
// Run

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunOptions {
    pub first: Frame,
    pub last: Frame,
    /// Frames for two steps.
    pub cycle: u32,
    /// Ground covered in two steps, as a part of the leg's length.
    pub stride: f32,
    /// Run on the spot, as a loop. A run that travels winds up and stops.
    pub in_place: bool,
}

/// How much of a running cycle a foot is on the ground.
const STANCE: f32 = 0.32;
const PUSH: f32 = 0.85;

struct Stride {
    length: f32,
    lift: f32,
}

impl Stride {
    /// The ankle and foot pitch of `leg` at `u` of its own cycle.
    fn ankle(&self, leg: &Leg, u: f32, facing: f32) -> (Vec2, f32) {
        let half = STANCE * self.length / 2.0;
        let (x, offset, pitch) = if u < STANCE {
            let q = u / STANCE;
            let pitch = if q > 0.45 {
                PUSH * ((q - 0.45) / 0.55).powi(2)
            } else {
                0.0
            };
            (half - self.length * u, leg.roll(pitch, facing), pitch)
        } else {
            let s = (u - STANCE) / (1.0 - STANCE);
            // leaves and meets the ground at the ground's own speed
            let tangent = -self.length * (1.0 - STANCE);
            let (s2, s3) = (s * s, s * s * s);
            let x = (2.0 * s3 - 3.0 * s2 + 1.0) * -half
                + (s3 - 2.0 * s2 + s) * tangent
                + (-2.0 * s3 + 3.0 * s2) * half
                + (s3 - s2) * tangent;
            // the heel kicks up behind early and the foot comes down late
            let up = self.lift * (PI * s.powf(0.7)).sin();
            let pitch = PUSH * (1.0 - smooth(s)) + 0.35 * (PI * s).sin();
            // turning about the ball keeps the toes out of the ground
            let offset = leg.roll(pitch, facing) - Vec2::new(0.0, up);
            (x, offset, pitch)
        };
        (Vec2::new(leg.hip.x + facing * x, leg.ankle.y) + offset, pitch)
    }

    /// Where in its cycle a leg's foot is where it stands at rest.
    fn home(&self, leg: &Leg, facing: f32) -> f32 {
        let half = STANCE * self.length / 2.0;
        ((half - facing * (leg.ankle.x - leg.hip.x)) / self.length).clamp(0.02, 0.7 * STANCE)
    }
}

/// The upper body and hip height `u` of the way through a running cycle.
fn running(body: &Body, u: f32) -> (Pose, f32) {
    let mut pose = body.pose();
    let parts = &body.parts;
    let facing = body.facing;
    let wave = |turns: f32, late: f32| (TAU * turns * (u - late)).sin();
    if let Some(h) = parts.hips {
        pose.angles[h] += facing * 0.04 + 0.03 * wave(1.0, 0.05);
    }
    let mut lean = 0.0;
    if let Some(s) = parts.spine {
        lean = facing * 0.2 + 0.035 * wave(2.0, 0.12);
        pose.angles[s] += lean;
    }
    if let Some(h) = parts.head {
        pose.angles[h] += -0.75 * lean + 0.04 * wave(2.0, 0.25);
    }
    let mut poses = Vec::new();
    for (side, arm) in parts.arms.iter().enumerate() {
        let phase = if side == 0 { 0.0 } else { 0.5 };
        let swing = |late: f32| -(TAU * (u + phase - late)).cos();
        body.skeleton.pose_from(&pose.angles, &mut poses);
        let parent = body.skeleton.bones[arm.upper]
            .parent
            .and_then(|p| poses.get(p))
            .map_or(0.0, world_angle);
        let hang = near(world_angle(&body.rest[arm.upper]), FRAC_PI_2);
        let way = FRAC_PI_2 + (hang - FRAC_PI_2) * 0.4 - facing * 0.95 * swing(0.04);
        pose.angles[arm.upper] = near(way - parent, body.base[arm.upper]);
        pose.angles[arm.lower] = -facing * (1.35 + 0.35 * swing(0.1));
        if let Some(hand) = arm.end {
            pose.angles[hand] = body.base[hand] - facing * 0.15 * swing(0.18);
        }
    }
    for (n, &cloth) in parts.loose.iter().enumerate() {
        let (trail, size) = if body.on_arm(cloth) {
            (0.03, 0.05)
        } else {
            (0.12, 0.08)
        };
        let late = 0.2 + 0.03 * n as f32;
        pose.angles[cloth] += facing * trail + size * wave(2.0, late);
    }
    // low as the foot takes the weight, high in the air
    let down = body.size * (0.075 + 0.055 * (2.0 * TAU * (u - 0.45 * STANCE)).cos());
    (pose, down)
}

fn mix(body: &Body, from: &Pose, to: &Pose, t: f32) -> Pose {
    let mut pose = body.pose();
    for (i, angle) in pose.angles.iter_mut().enumerate() {
        *angle = from.angles[i] + (near(to.angles[i], from.angles[i]) - from.angles[i]) * t;
    }
    pose
}

/// A run from `first` to `last`, the way the feet point: a wind-up, the run,
/// and a stop with the weight carrying on for a moment. On the spot it is a
/// loop of whole cycles.
pub fn run(skeleton: &Skeleton, options: RunOptions) -> Result<Motion, String> {
    let body = Body::new(skeleton, options.first);
    body.legs_for("a run")?;
    let cycle = options.cycle.clamp(8, 120);
    let stride = Stride {
        length: body.size * options.stride.clamp(0.8, 3.0),
        lift: body.size * 0.36,
    };
    let facing = body.facing;
    let asked = (options.last - options.first + 1).max(2) as u32;
    let cycle_targets = |p: f32| -> Vec<(Vec2, f32)> {
        body.legs
            .iter()
            .enumerate()
            .map(|(n, leg)| stride.ankle(leg, (p + 0.5 * n as f32).fract(), facing))
            .collect()
    };

    let mut poses: Vec<(Pose, Vec2)> = Vec::new();
    let mut settled = None;
    if options.in_place {
        let frames = (asked + cycle / 2) / cycle;
        let frames = frames.max(1) * cycle;
        for k in 0..frames {
            let p = (k % cycle) as f32 / cycle as f32;
            let (mut pose, mut down) = running(&body, p);
            let targets = cycle_targets(p);
            down = down.max(body.need(&pose, &targets));
            pose.hips = Vec2::new(0.0, down);
            body.plant(&mut pose, &targets);
            poses.push((pose, Vec2::ZERO));
        }
    } else {
        let windup = (cycle as f32 * 0.45).round() as u32;
        let settle = (cycle as f32 * 0.85).round() as u32;
        let ramp = cycle / 2;
        let least = windup + settle + cycle + ramp;
        if asked < least {
            return Err(format!(
                "a run that stops needs at least {least} frames: end it later or run on the spot"
            ));
        }
        let moving = asked - windup - settle;
        let start = stride.home(&body.legs[0], facing);
        let natural = (moving - ramp) as f32 / cycle as f32;
        // stop with a foot where it stands at rest
        let mut stops: Vec<(f32, usize)> = Vec::new();
        for n in 0..2 {
            let at = stride.home(&body.legs[n], facing) - 0.5 * n as f32 - start;
            stops.extend((0..natural as i32 + 3).map(|turn| (turn as f32 + at, n)));
        }
        let (distance, planted) = stops
            .into_iter()
            .filter(|(d, _)| *d > 0.3)
            .min_by(|a, b| (a.0 - natural).abs().total_cmp(&(b.0 - natural).abs()))
            .ok_or("a run needs a longer range")?;
        // speed builds and falls away over `ramp` frames
        let speed = |j: u32| {
            let t = j as f32 + 0.5;
            smooth(t / ramp as f32).min(smooth((moving as f32 - t) / ramp as f32))
        };
        let total: f32 = (0..moving).map(speed).sum();

        let ready = {
            let (mut pose, _) = running(&body, start);
            // leaning back, arms cocked the other way
            if let Some(s) = body.parts.spine {
                pose.angles[s] = body.base[s] - facing * 0.12;
            }
            if let Some(h) = body.parts.head {
                pose.angles[h] = body.base[h] + facing * 0.08;
            }
            for (side, arm) in body.parts.arms.iter().enumerate() {
                let way = if side == 0 { 1.0 } else { -1.0 };
                pose.angles[arm.upper] = body.base[arm.upper] - facing * way * 0.55;
            }
            pose
        };
        let rest = body.pose();
        let ankles_at_rest: Vec<(Vec2, f32)> = body.legs.iter().map(|l| (l.ankle, 0.0)).collect();

        for k in 0..windup {
            let t = k as f32 / windup as f32;
            let back = smooth(t / 0.6);
            let go = smooth((t - 0.6) / 0.4);
            let (running_pose, running_down) = running(&body, start);
            let mut pose = mix(&body, &rest, &ready, back);
            pose = mix(&body, &pose, &running_pose, go);
            let mut targets = ankles_at_rest.clone();
            let cycle_now = cycle_targets(start);
            // the front foot stays put; the other leaves the ground to step
            targets[1].0 = targets[1].0.lerp(cycle_now[1].0, go);
            targets[1].1 = cycle_now[1].1 * go;
            targets[0].1 = cycle_now[0].1 * go;
            targets[0].0 = targets[0].0.lerp(cycle_now[0].0, go);
            let mut down = body.size * 0.1 * back * (1.0 - go) + running_down * go;
            down = down.max(body.need(&pose, &targets));
            pose.hips = Vec2::new(0.0, down);
            body.plant(&mut pose, &targets);
            poses.push((pose, Vec2::ZERO));
        }
        let mut gone = 0.0;
        for j in 0..moving {
            gone += speed(j) * distance / total;
            let p = start + gone;
            let (mut pose, mut down) = running(&body, p.fract());
            let targets = cycle_targets(p);
            down = down.max(body.need(&pose, &targets));
            pose.hips = Vec2::new(0.0, down);
            body.plant(&mut pose, &targets);
            poses.push((pose, Vec2::new(facing * stride.length * gone, 0.0)));
        }
        let end = start + distance;
        let (last_pose, last_down) = running(&body, end.fract());
        let last_targets = cycle_targets(end);
        let across = Vec2::new(facing * stride.length * distance, 0.0);
        for k in 0..settle {
            let t = (k + 1) as f32 / settle as f32;
            let ease = smooth(t / 0.75);
            let mut pose = mix(&body, &last_pose, &rest, ease);
            // the weight carries on, then comes back and settles
            let carry = track(&[(0.0, 0.0), (0.3, 1.0), (0.65, -0.25), (1.0, 0.0)], t);
            if let Some(s) = body.parts.spine {
                pose.angles[s] += facing * 0.16 * carry;
            }
            if let Some(h) = body.parts.head {
                pose.angles[h] +=
                    facing * 0.1 * track(&[(0.15, 0.0), (0.45, 1.0), (0.8, -0.3), (1.0, 0.0)], t);
            }
            for &cloth in &body.parts.loose {
                pose.angles[cloth] -=
                    facing * 0.14 * track(&[(0.1, 0.0), (0.45, 1.0), (0.75, -0.4), (1.0, 0.0)], t);
            }
            let step = smooth(t / 0.55);
            let targets: Vec<(Vec2, f32)> = body
                .legs
                .iter()
                .enumerate()
                .map(|(n, leg)| {
                    let (from, pitch) = last_targets[n];
                    if n == planted {
                        (from, pitch * (1.0 - step))
                    } else {
                        let up = Vec2::new(0.0, 0.08 * body.size * (PI * step).sin());
                        (from.lerp(leg.ankle, step) - up, pitch * (1.0 - step))
                    }
                })
                .collect();
            let low = body.size * track(&[(0.0, 0.0), (0.3, 0.12), (0.7, 0.01), (1.0, 0.0)], t);
            let mut down = last_down * (1.0 - smooth(t / 0.3)) + low;
            let need = body.need(&pose, &targets);
            if need > 0.002 * body.size {
                down = down.max(need);
            }
            pose.hips = Vec2::new(0.0, down);
            body.plant(&mut pose, &targets);
            if k + 1 == settle {
                pose = body.pose();
            }
            poses.push((pose, across));
        }
        settled = Some(options.first + poses.len() as Frame - 1);
    }
    let mut motion = body.motion(options.first, poses, body.all());
    motion.settled = settled;
    note_missing(&body, &mut motion);
    Ok(motion)
}

fn note_missing(body: &Body, motion: &mut Motion) {
    if body.legs.iter().any(|l| l.limb.end.is_none()) {
        motion.notes.push("no foot bones, so the feet do not roll".into());
    }
    if body.parts.arms.len() < 2 {
        motion
            .notes
            .push("no pair of arms found, so the arms stay still".into());
    }
}

// ----------------------------------------------------------------------
// Jump

/// A jump on the spot from `first`: a crouch, the spring up stretched, the
/// legs tucked in the air, a squashed landing and a settle. `height` is how
/// high the feet go, as a part of the leg's length; `rate` is frames per 24th
/// of a second.
pub fn jump(skeleton: &Skeleton, first: Frame, height: f32, rate: f32) -> Result<Motion, String> {
    let body = Body::new(skeleton, first);
    body.legs_for("a jump")?;
    let size = body.size;
    let high = size * height.clamp(0.05, 2.0);
    let facing = body.facing;
    // times in 24ths of a second
    let off = 14.0;
    let air = (13.0 * (height.clamp(0.05, 2.0) / 0.35).sqrt())
        .round()
        .clamp(9.0, 30.0);
    let land = off + air;
    let end = land + 18.0;

    let squash = [
        (0.0, 0.0),
        (8.0, -0.09),
        (11.0, -0.1),
        (off, 0.1),
        (off + 0.5 * air, 0.0),
        (land - 1.0, 0.07),
        (land + 3.0, -0.12),
        (land + 8.0, 0.045),
        (land + 13.0, -0.015),
        (end, 0.0),
    ];
    let lean = [
        (0.0, 0.0),
        (9.0, 0.22),
        (11.0, 0.24),
        (off, 0.02),
        (off + 0.5 * air, -0.05),
        (land, 0.02),
        (land + 4.0, 0.2),
        (land + 10.0, -0.04),
        (end, 0.0),
    ];
    // arms away from the body: out a little to load, up overhead, then past
    // where they hang before they rest
    let raise = [
        (0.0, 0.0),
        (9.0, 0.45),
        (11.0, 0.5),
        (off + 2.0, 1.7),
        (off + 0.6 * air, 2.25),
        (land, 1.5),
        (land + 5.0, -0.12),
        (land + 10.0, 0.22),
        (end, 0.0),
    ];
    let elbow = [
        (0.0, 0.0),
        (9.0, 0.5),
        (off, 0.6),
        (off + 0.6 * air, 0.2),
        (land, 0.45),
        (land + 5.0, 0.3),
        (end, 0.0),
    ];
    let crouch = [
        (0.0, 0.0),
        (9.0, 0.17),
        (11.0, 0.19),
        (off, 0.0),
        (land, 0.0),
        (land + 3.0, 0.2),
        (land + 5.0, 0.19),
        (land + 11.0, 0.0),
        (end, 0.0),
    ];
    let heel = [
        (0.0, 0.0),
        (11.0, 0.0),
        (off, PUSH),
        (off + 0.5 * air, 0.55),
        (land - 1.0, 0.3),
        (land + 2.0, 0.0),
    ];

    let frames = (end * rate).round() as u32;
    let mut poses = Vec::new();
    for k in 0..=frames {
        let t = k as f32 / rate;
        let mut pose = body.pose();
        let flight = ((t - off) / air).clamp(0.0, 1.0);
        let up = high * 4.0 * flight * (1.0 - flight);
        let stretch = track(&squash, t);
        for bone in body.parts.spine.iter().chain(&body.parts.head) {
            pose.stretch[*bone] = 1.0 + stretch;
        }
        if t > off - 2.0 && t < land {
            // the legs reach down as the body leaves and lands
            let reach = 1.0 + 0.5 * stretch.max(0.0) * (1.0 - (PI * flight).sin());
            for leg in &body.legs {
                pose.stretch[leg.limb.upper] = reach;
                pose.stretch[leg.limb.lower] = reach;
            }
        }
        if let Some(s) = body.parts.spine {
            pose.angles[s] += facing * track(&lean, t);
        }
        if let Some(h) = body.parts.head {
            // a beat behind the body
            pose.angles[h] += -0.55 * facing * track(&lean, t - 2.0);
        }
        for arm in &body.parts.arms {
            let out = body.out(arm);
            pose.angles[arm.upper] -= out * track(&raise, t);
            pose.angles[arm.lower] -= out * track(&elbow, t - 1.0);
            if let Some(hand) = arm.end {
                pose.angles[hand] -= out * 0.3 * (track(&raise, t - 2.0) - track(&raise, t));
            }
        }
        for (n, &cloth) in body.parts.loose.iter().enumerate() {
            let way =
                if body.rest[cloth].translation.x >= body.rest[body.parts.hips.unwrap_or(0)].translation.x {
                    1.0
                } else {
                    -1.0
                };
            // cloth lifts as the body falls and drops as it lands
            let lift = track(
                &[
                    (off, 0.0),
                    (off + 0.35 * air, -0.05),
                    (land - 1.0, 0.22),
                    (land + 4.0, -0.07),
                    (land + 9.0, 0.06),
                    (end, 0.0),
                ],
                t - 0.5 * n as f32,
            );
            pose.angles[cloth] -= way * lift;
        }
        // drawn up and let down gently, so the knees do not snap on landing
        let tuck = 0.17 * size * (PI * (flight / 0.85).min(1.0)).sin().max(0.0).powi(2);
        let pitch = track(&heel, t);
        let targets: Vec<(Vec2, f32)> = body
            .legs
            .iter()
            .map(|leg| {
                let ankle = leg.ankle + leg.roll(pitch, facing) - Vec2::new(0.0, up + tuck * 0.6);
                (ankle, pitch)
            })
            .collect();
        // on the toes the hips are that much higher
        let toes = body.legs.first().map_or(0.0, |l| l.roll(pitch, facing).y);
        let mut down = size * track(&crouch, t) + toes + tuck * 0.4 - up;
        if flight <= 0.0 || flight >= 1.0 {
            down = down.max(body.need(&pose, &targets));
        }
        pose.hips = Vec2::new(0.0, down);
        body.plant(&mut pose, &targets);
        if k == 0 || k == frames {
            pose = body.pose();
        }
        poses.push((pose, Vec2::ZERO));
    }
    let mut motion = body.motion(first, poses, body.all());
    note_missing(&body, &mut motion);
    Ok(motion)
}

// ----------------------------------------------------------------------
// Idle

/// Standing still but alive, from `first` to `last` as a loop: breathing, and
/// the weight moving from one foot to the other. `breath` is frames for one
/// breath, rounded so that whole breaths fill the range.
pub fn idle(skeleton: &Skeleton, first: Frame, last: Frame, breath: f32) -> Result<Motion, String> {
    let body = Body::new(skeleton, first);
    let parts = &body.parts;
    if parts.spine.is_none() {
        return Err("standing idle needs a bone named \"spine\" above the hips".into());
    }
    let shifts = body.legs_for("a weight shift").is_ok();
    let frames = (last - first + 1).max(8) as u32;
    let breaths = (frames as f32 / breath.max(8.0)).round().max(1.0);
    let sways = (breaths / 2.0).round().max(1.0);
    let mut poses = Vec::new();
    for k in 0..frames {
        let at = k as f32 / frames as f32;
        let mut pose = body.pose();
        let air = |late: f32| (1.0 - (TAU * (breaths * at - late)).cos()) / 2.0;
        // starts and ends in the middle, a beat slower at each side
        let side = |late: f32| (TAU * (sways * at - late)).sin() + (TAU * late).sin();
        if let Some(s) = parts.spine {
            pose.stretch[s] = 1.0 + 0.028 * air(0.0);
            pose.angles[s] -= 0.022 * side(0.04);
        }
        if let Some(h) = parts.head {
            pose.angles[h] += 0.02 * side(0.04) + 0.018 * side(0.12);
            pose.angles[h] -= body.facing * 0.018 * air(0.12);
        }
        for arm in &parts.arms {
            let out = body.out(arm);
            pose.angles[arm.upper] -= out * 0.05 * air(0.08) - 0.018 * side(0.14);
            pose.angles[arm.lower] -= out * 0.03 * air(0.18);
        }
        for &cloth in &parts.loose {
            pose.angles[cloth] += 0.012 * side(0.18);
        }
        if shifts {
            pose.hips = Vec2::new(0.035 * body.size * side(0.0), 0.006 * body.size * side(0.0).abs());
            if let Some(h) = parts.hips {
                pose.angles[h] += 0.014 * side(0.02);
            }
            body.stand(&mut pose);
        }
        poses.push((pose, Vec2::ZERO));
    }
    let mut motion = body.motion(first, poses, body.all());
    if !shifts {
        motion
            .notes
            .push("no hips and pair of legs found, so there is no weight shift".into());
    }
    Ok(motion)
}

// ----------------------------------------------------------------------
// Talking gesture

/// A hand gesture for someone speaking: the arm dips, comes up past where it
/// is going, marks `beats` points and goes back down. `right` picks the arm on
/// the right of the screen; `rate` is frames per 24th of a second.
pub fn talk(skeleton: &Skeleton, first: Frame, beats: u32, right: bool, rate: f32) -> Result<Motion, String> {
    let body = Body::new(skeleton, first);
    let parts = &body.parts;
    let across = |a: &Limb| body.rest[a.upper].translation.x;
    let Some(arm) = pick_arm(&body.rest, &body.skeleton, &parts.arms, &across, right) else {
        return Err(
            "a talking gesture needs an arm: name the bones arm and forearm (for example \"arm L\" and \"forearm L\")"
                .into(),
        );
    };
    let out = body.out(&arm);
    let beats = beats.clamp(1, 12);
    // angles for the arm on the right, mirrored for the left
    let mirrored = |a: f32| if out > 0.0 { a } else { PI - a };
    let upper_rest = world_angle(&body.rest[arm.upper]);
    let lower_rest = world_angle(&body.rest[arm.lower]);
    let elbow_rest = near(lower_rest - upper_rest, 0.0);
    // how far the elbow turns for the forearm to point up and away
    let lifted = near(mirrored(-0.7) - mirrored(1.05), 0.0);

    let beat = 11.0;
    let held = 16.0 + beat * beats as f32;
    let end = held + 20.0;
    let mut up = vec![(0.0, 0.0), (5.0, -0.1), (12.0, 1.12), (16.0, 1.0)];
    let mut bob = vec![(0.0, 0.0), (16.0, 0.0)];
    for n in 0..beats {
        let at = 16.0 + beat * n as f32;
        // a small lift, a quick stroke down that goes too far, and back
        let size = if n % 2 == 0 { 1.0 } else { 0.7 };
        bob.extend([
            (at + 3.0, -0.6 * size),
            (at + 6.0, size),
            (at + 8.5, -0.15 * size),
            (at + beat, 0.0),
        ]);
    }
    up.extend([(held, 1.0), (held + 4.0, 1.08), (held + 12.0, -0.1), (end, 0.0)]);

    let frames = (end * rate).round() as u32;
    let mut poses = Vec::new();
    for k in 0..=frames {
        let t = k as f32 / rate;
        let mut pose = body.pose();
        let raised = track(&up, t);
        let stroke = track(&bob, t);
        let upper = near(mirrored(1.05) - upper_rest, 0.0) * track(&up, t + 1.0).clamp(-0.2, 1.1);
        pose.angles[arm.upper] += upper + out * 0.05 * stroke;
        pose.angles[arm.lower] += (lifted - elbow_rest) * raised + out * 0.42 * stroke;
        if let Some(hand) = arm.end {
            // the hand trails the forearm
            pose.angles[hand] += out
                * (0.4 * (track(&bob, t - 2.0) - stroke) + 0.35 * (track(&up, t - 2.0) - raised)
                    - 0.15 * raised.max(0.0));
        }
        if let Some(h) = parts.head {
            let tilt = track(
                &[(0.0, 0.0), (6.0, -0.02), (15.0, 0.05), (held, 0.035), (end, 0.0)],
                t,
            );
            pose.angles[h] += out * tilt + body.facing * 0.035 * track(&bob, t - 1.0);
        }
        if let Some(s) = parts.spine {
            let into = track(
                &[
                    (0.0, 0.0),
                    (5.0, -0.012),
                    (14.0, 0.035),
                    (held, 0.028),
                    (end, 0.0),
                ],
                t,
            );
            pose.angles[s] += out * into + out * 0.008 * stroke;
        }
        for other in parts.arms.iter().filter(|a| a.upper != arm.upper) {
            let side = body.out(other);
            pose.angles[other.upper] -= side * 0.07 * track(&up, t - 3.0);
            pose.angles[other.lower] -= side * (0.12 * track(&up, t - 4.0) + 0.04 * track(&bob, t - 3.0));
        }
        if k == frames {
            pose = body.pose();
        }
        poses.push((pose, Vec2::ZERO));
    }
    let mut moving: Vec<usize> = parts.spine.iter().chain(&parts.head).copied().collect();
    for a in &parts.arms {
        moving.extend([Some(a.upper), Some(a.lower), a.end].into_iter().flatten());
    }
    moving.sort_unstable();
    moving.dedup();
    let mut motion = body.motion(first, poses, moving);
    motion.lead = [Some(arm.upper), Some(arm.lower), arm.end]
        .into_iter()
        .flatten()
        .collect();
    Ok(motion)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A side-on figure facing right, standing with a little bend in nothing.
    fn figure() -> Skeleton {
        let mut s = Skeleton::default();
        let down = FRAC_PI_2;
        let hips = s.add("hips", None, Vec2::ZERO, 20.0, -down);
        let spine = s.add("spine", Some(hips), Vec2::new(20.0, 0.0), 100.0, 0.0);
        s.add("head", Some(spine), Vec2::new(100.0, 0.0), 60.0, 0.0);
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
        s
    }

    /// The ball of each foot in the rig's space, frame by frame.
    fn balls(s: &Skeleton, m: &Motion) -> Vec<[Vec2; 2]> {
        let toes = ["toe L", "toe R"].map(|n| s.bones.iter().position(|b| b.name == n).unwrap());
        m.frames
            .iter()
            .map(|f| {
                let mut posed = s.clone();
                for (slot, &b) in m.stretched.iter().enumerate() {
                    posed.bones[b].length *= f.stretch[slot];
                }
                for i in 0..posed.bones.len() {
                    if let Some(p) = posed.bones[i].parent {
                        posed.bones[i].origin.x *= posed.bones[p].length / s.bones[p].length;
                    }
                }
                if let Some(h) = m.hips {
                    posed.bones[h].origin += f.shift;
                }
                let mut angles: Vec<f32> = s.bones.iter().map(|b| b.angle.base).collect();
                for (&b, &a) in m.bones.iter().zip(&f.angles) {
                    angles[b] = a;
                }
                let mut poses = Vec::new();
                posed.pose_from(&angles, &mut poses);
                toes.map(|t| poses[t].translation + f.offset)
            })
            .collect()
    }

    /// No foot moves along the ground while it is on it, and none goes under.
    fn stays_put(s: &Skeleton, m: &Motion) {
        let at = balls(s, m);
        let ground = at[0][0].y.max(at[0][1].y);
        for pair in at.windows(2) {
            for (&a, &b) in pair[0].iter().zip(&pair[1]) {
                assert!(b.y < ground + 2.0, "under the ground: {b}");
                if (a.y - ground).abs() < 0.3 && (b.y - ground).abs() < 0.3 {
                    assert!((a.x - b.x).abs() < 0.8, "slid from {a} to {b}");
                }
            }
        }
    }

    fn at_rest(s: &Skeleton, m: &Motion, frame: &MotionFrame) {
        for (&b, &a) in m.bones.iter().zip(&frame.angles) {
            let off = near(a, s.bones[b].angle.base) - s.bones[b].angle.base;
            assert!(off.abs() < 0.03, "{} is {off} from rest", s.bones[b].name);
        }
        assert!(frame.stretch.iter().all(|v| (v - 1.0).abs() < 1e-3));
        assert!(frame.shift.length() < 0.5, "{}", frame.shift);
    }

    fn run_options(last: Frame, in_place: bool) -> RunOptions {
        RunOptions {
            first: 1,
            last,
            cycle: 16,
            stride: 2.1,
            in_place,
        }
    }

    #[test]
    fn a_run_leaves_the_ground_plants_its_feet_and_stops_standing() {
        let s = figure();
        for last in [45, 72, 101] {
            let m = run(&s, run_options(last, false)).unwrap();
            assert_eq!(m.frames.len(), last as usize);
            stays_put(&s, &m);
            at_rest(&s, &m, m.frames.last().unwrap());
            let at = balls(&s, &m);
            let ground = at[0][0].y.max(at[0][1].y);
            assert!(at.iter().any(|f| f[0].y < ground - 3.0 && f[1].y < ground - 3.0));
            assert!(m.frames.last().unwrap().offset.x > 300.0);
        }
        assert!(run(&s, run_options(20, false)).unwrap_err().contains("frames"));
    }

    #[test]
    fn a_run_on_the_spot_is_whole_cycles() {
        let s = figure();
        let m = run(&s, run_options(30, true)).unwrap();
        assert_eq!(m.frames.len(), 32);
        for (a, b) in m.frames[0].angles.iter().zip(&m.frames[16].angles) {
            assert!((a - b).abs() < 1e-4);
        }
    }

    #[test]
    fn a_jump_goes_up_squashes_and_comes_back() {
        let s = figure();
        let m = jump(&s, 1, 0.3, 1.0).unwrap();
        stays_put(&s, &m);
        at_rest(&s, &m, m.frames.last().unwrap());
        let at = balls(&s, &m);
        let ground = at[0][0].y.max(at[0][1].y);
        assert!(at.iter().any(|f| f[0].y.max(f[1].y) < ground - 60.0));
        let spine = m
            .stretched
            .iter()
            .position(|&b| s.bones[b].name == "spine")
            .unwrap();
        let lengths: Vec<f32> = m.frames.iter().map(|f| f.stretch[spine]).collect();
        assert!(lengths.iter().any(|&v| v < 0.92) && lengths.iter().any(|&v| v > 1.08));
        assert!(m.frames.iter().all(|f| f.offset == Vec2::ZERO));
    }

    #[test]
    fn idle_holds_the_ankles_and_closes_its_loop() {
        let s = figure();
        let m = idle(&s, 1, 96, 72.0).unwrap();
        stays_put(&s, &m);
        assert!(m.frames.iter().any(|f| f.shift.x > 5.0));
        let (first, last) = (&m.frames[0], &m.frames[95]);
        for (a, b) in first.angles.iter().zip(&last.angles) {
            assert!((a - b).abs() < 0.02);
        }
        assert!(first.shift.distance(last.shift) < 1.0);
    }

    #[test]
    fn a_talking_hand_comes_up_and_goes_back() {
        let s = figure();
        let m = talk(&s, 1, 3, true, 1.0).unwrap();
        at_rest(&s, &m, &m.frames[0]);
        at_rest(&s, &m, m.frames.last().unwrap());
        assert!(m.hips.is_none());
        let longer = talk(&s, 1, 5, true, 1.0).unwrap();
        assert!(longer.frames.len() > m.frames.len());
    }

    #[test]
    fn a_rig_without_the_parts_is_refused_by_name() {
        let mut s = Skeleton::default();
        s.add("tail", None, Vec2::ZERO, 10.0, 0.0);
        assert!(run(&s, run_options(60, false)).unwrap_err().contains("thigh"));
        assert!(jump(&s, 1, 0.3, 1.0).unwrap_err().contains("thigh"));
        assert!(idle(&s, 1, 48, 72.0).unwrap_err().contains("spine"));
        assert!(talk(&s, 1, 3, true, 1.0).unwrap_err().contains("forearm"));
    }
}
