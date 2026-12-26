//! How one movement runs into the next, and the weight settling as a walk
//! stops.
//!
//! Blending joint angles from one movement into another drags the feet along
//! and through the ground. Here the feet are worked out in the rig's space
//! instead: a foot on the ground stays where it is, the other steps to its
//! place, and the legs are bent to reach them.

use std::f32::consts::PI;

use glam::Vec2;

use super::body::{Body, Pose, track};
use super::{Motion, MotionFrame, near, smooth, world_angle};
use crate::Frame;
use crate::bones::Skeleton;

/// The figure on the frame before a movement, against how it stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Every bone's angle.
    pub angles: Vec<f32>,
    /// Every bone's length against its length standing.
    pub stretch: Vec<f32>,
    /// How far the hips are from where they stand, rig space.
    pub hips: Vec2,
    /// How far the rig is from where the movement places it, rig space.
    pub root: Vec2,
    /// Sideways travel a frame, rig space.
    pub speed: f32,
}

/// How a movement is entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// The feet are gathered first and the movement follows (a walk, a run).
    Before,
    /// The feet are gathered during the first frames of a movement that
    /// keeps them where they stand (a jump, standing idle).
    Over,
}

/// How high the heel is as a foot leaves the ground to step.
const LEAVE: f32 = 0.45;

/// The bones a movement of the whole body drives.
pub fn body_bones(skeleton: &Skeleton) -> Vec<usize> {
    Body::new(skeleton, 0).all()
}

/// Whether the rig has the legs and hips a foot-locked join needs.
pub fn can_join(skeleton: &Skeleton) -> bool {
    Body::new(skeleton, 0).legs_for("a join").is_ok()
}

/// A foot: the ankle's place as if flat, its height above where it stands
/// (negative is up) and how far the heel is raised.
#[derive(Clone, Copy)]
struct Foot {
    x: f32,
    height: f32,
    pitch: f32,
}

fn feet(body: &Body, pose: &Pose, root: Vec2) -> Vec<Foot> {
    let built = body.built(pose);
    let mut poses = Vec::new();
    built.pose_from(&pose.angles, &mut poses);
    body.legs
        .iter()
        .zip(body.legs_of(&built))
        .map(|(rest, now)| {
            let ankle = poses[now.limb.lower].transform_point2(now.shin) + root;
            let pitch = now.limb.end.map_or(0.0, |f| {
                body.facing * near(world_angle(&poses[f]) - rest.foot_angle, 0.0)
            });
            let flat = ankle - rest.roll(pitch, body.facing);
            Foot {
                x: flat.x,
                height: flat.y - rest.ankle.y,
                pitch,
            }
        })
        .collect()
}

/// A curve from 0 to `to` that starts at speed `from` and ends at `end`,
/// never turning back.
fn travel(to: f32, from: f32, end: f32, t: f32) -> f32 {
    let held = |m: f32| {
        if m * to <= 0.0 {
            0.0
        } else {
            m.abs().min(3.0 * to.abs()).copysign(to)
        }
    };
    let (t2, t3) = (t * t, t * t * t);
    (t3 - 2.0 * t2 + t) * held(from) + (3.0 * t2 - 2.0 * t3) * to + (t3 - t2) * held(end)
}

/// Run `motion` on from `entry`, spending `count` frames getting the feet to
/// where it needs them. `skeleton` is the rig as `motion` was worked out from.
pub fn join(skeleton: &Skeleton, entry: &Entry, motion: Motion, how: Join, count: u32) -> Motion {
    let Some(first) = motion.frames.first().map(|f| f.frame) else {
        return motion;
    };
    let body = Body::new(skeleton, first);
    let count = match how {
        Join::Before => count,
        Join::Over => count.min(motion.frames.len().saturating_sub(1) as u32),
    } as usize;
    if body.legs_for("a join").is_err() || count == 0 {
        return motion;
    }
    let (size, facing) = (body.size, body.facing);
    let on_ground = |f: &Foot| f.height > -0.02 * size;

    // one frame of the movement as a pose of every bone
    let of = |f: &MotionFrame| -> Pose {
        let mut pose = body.pose();
        for (&b, &a) in motion.bones.iter().zip(&f.angles) {
            pose.angles[b] = a;
        }
        for (&b, &v) in motion.stretched.iter().zip(&f.stretch) {
            pose.stretch[b] = v;
        }
        pose.hips = f.shift;
        pose
    };
    let mut from = body.pose();
    from.angles.clone_from(&entry.angles);
    from.stretch.clone_from(&entry.stretch);
    from.hips = entry.hips;
    let was = feet(&body, &from, entry.root);
    // where the movement needs each foot, from where the rig is then
    let wanted: Vec<Foot> = match how {
        Join::Before => {
            let start = &motion.frames[0];
            feet(&body, &of(start), Vec2::new(0.0, start.offset.y))
        }
        Join::Over => body
            .legs
            .iter()
            .map(|l| Foot {
                x: l.ankle.x,
                height: 0.0,
                pitch: 0.0,
            })
            .collect(),
    };
    // the foot the body comes to rest over: one on the ground, ahead if both are
    let ahead = |n: usize| facing * (was[n].x - wanted[n].x);
    let planted = (0..was.len())
        .filter(|&n| on_ground(&was[n]))
        .max_by(|&a, &b| ahead(a).total_cmp(&ahead(b)));
    let support = planted
        .or_else(|| (0..was.len()).max_by(|&a, &b| was[a].height.total_cmp(&was[b].height)))
        .unwrap_or(0);
    // in the air, the body carries on for a little
    let across = match planted {
        Some(n) => was[n].x - wanted[n].x,
        None => entry.speed * count as f32 * 0.5,
    };
    let pace = match (how, motion.frames.get(1)) {
        (Join::Before, Some(next)) => next.offset.x - motion.frames[0].offset.x,
        _ => 0.0,
    };

    let steps = (count + 1) as f32;
    let mut poses: Vec<(Pose, f32)> = Vec::with_capacity(count);
    for k in 0..count {
        let s = (k + 1) as f32 / steps;
        let ease = smooth(s);
        let target = match how {
            Join::Before => &motion.frames[0],
            Join::Over => &motion.frames[k],
        };
        let to = of(target);
        let mut pose = body.pose();
        for (i, angle) in pose.angles.iter_mut().enumerate() {
            *angle = from.angles[i] + near(to.angles[i] - from.angles[i], 0.0) * ease;
            pose.stretch[i] = from.stretch[i] + (to.stretch[i] - from.stretch[i]) * ease;
        }
        let gone = travel(across, entry.speed * steps, pace * steps, s);

        let ankles: Vec<(Vec2, f32)> = body
            .legs
            .iter()
            .enumerate()
            .map(|(n, leg)| {
                let (a, goal) = (was[n], across + wanted[n].x);
                let b = wanted[n].pitch;
                let steps_over = n != support && (goal - a.x).abs() > 0.005 * size;
                let (x, height, pitch) = if !on_ground(&a) {
                    // come down, done with going sideways before it lands
                    let t = smooth(s / 0.6);
                    let over = smooth(s / 0.48);
                    (
                        a.x + (goal - a.x) * over,
                        a.height * (1.0 - t),
                        a.pitch + (b - a.pitch) * t,
                    )
                } else if !steps_over {
                    // stays put; the heel or toe comes to how the movement has it
                    let t = if b.abs() < 0.01 { smooth(s / 0.35) } else { ease };
                    (a.x, a.height * (1.0 - t), a.pitch + (b - a.pitch) * t)
                } else {
                    let raised = a.pitch.max(LEAVE);
                    if s < 0.2 {
                        (a.x, a.height, a.pitch + (raised - a.pitch) * (s / 0.2))
                    } else {
                        let u = ((s - 0.2) / 0.7).min(1.0);
                        let t = smooth(u);
                        let up = 0.1 * size * (PI * u).sin().max(0.0);
                        // over its place before it is down, so it lands without a skid
                        (
                            a.x + (goal - a.x) * smooth(u / 0.82),
                            a.height * (1.0 - t) - up,
                            raised + (b - raised) * t,
                        )
                    }
                };
                let mut ankle = Vec2::new(x - gone, leg.ankle.y + height) + leg.roll(pitch, facing);
                // neither the heel nor the ball goes under the ground
                let turn = Vec2::from_angle(facing * pitch);
                let ball = leg.ball - leg.ankle;
                let heel = Vec2::new(0.0, ball.y);
                let low = ankle.y + turn.rotate(ball).y.max(turn.rotate(heel).y);
                ankle.y -= (low - leg.ball.y).max(0.0);
                (ankle, pitch)
            })
            .collect();

        // the hips go from where they were to where the movement has them,
        // and lower still if a foot is out of reach
        let start = entry.hips + Vec2::new(0.0, entry.root.y);
        let end = target.shift + Vec2::new(0.0, target.offset.y);
        pose.hips = start.lerp(end, ease);
        let need = body.need(&pose, &ankles);
        if need > 0.002 * size {
            pose.hips.y += need;
        }
        body.plant(&mut pose, &ankles);
        poses.push((pose, gone));
    }

    let mut bones = motion.bones.clone();
    bones.sort_unstable();
    bones.dedup();
    let stretched: Vec<usize> = bones
        .iter()
        .copied()
        .filter(|b| {
            motion.stretched.contains(b) || poses.iter().any(|(p, _)| (p.stretch[*b] - 1.0).abs() > 1e-4)
        })
        .collect();
    let mut frames: Vec<MotionFrame> = poses
        .into_iter()
        .enumerate()
        .map(|(k, (pose, gone))| MotionFrame {
            frame: first + k as Frame,
            angles: motion.bones.iter().map(|&b| pose.angles[b]).collect(),
            stretch: stretched.iter().map(|&b| pose.stretch[b]).collect(),
            shift: pose.hips,
            offset: Vec2::new(gone, 0.0),
        })
        .collect();
    let (skip, later) = match how {
        Join::Before => (0, count as Frame),
        Join::Over => (count, 0),
    };
    frames.extend(motion.frames.iter().skip(skip).map(|f| {
        MotionFrame {
            frame: f.frame + later,
            angles: f.angles.clone(),
            stretch: stretched
                .iter()
                .map(|b| {
                    let slot = motion.stretched.iter().position(|m| m == b);
                    slot.map_or(1.0, |i| f.stretch[i])
                })
                .collect(),
            shift: f.shift,
            offset: f.offset + Vec2::new(across, 0.0),
        }
    }));
    Motion {
        hips: motion.hips.or(body.parts.hips),
        stretched,
        frames,
        settled: motion.settled.map(|f| f + later),
        swap: motion.swap.map(|f| f + later),
        ..motion
    }
}

/// The weight settling once a walk has stopped: a small dip and back, on the
/// `frames` after it. The legs shorten a little with the feet where they are,
/// so nothing bends oddly, and a change of drawing is lost at the bottom.
pub(super) fn dip(skeleton: &Skeleton, motion: &mut Motion, frames: u32) {
    let (Some(first), Some(settled)) = (motion.frames.first().map(|f| f.frame), motion.settled) else {
        return;
    };
    let body = Body::new(skeleton, first);
    if body.legs_for("a settle").is_err() {
        return;
    }
    let soft: Vec<usize> = body
        .legs
        .iter()
        .flat_map(|l| [l.limb.upper, l.limb.lower])
        .chain(body.parts.spine)
        .filter(|b| motion.bones.contains(b))
        .collect();
    motion.stretched.clone_from(&soft);
    motion.hips = body.parts.hips;
    for f in &mut motion.frames {
        f.stretch = vec![1.0; soft.len()];
        let since = f.frame - settled;
        if since < 0 {
            continue;
        }
        // from here on the legs are as the rig rests, whichever way its knees
        // are drawn
        let low = track(
            &[(0.0, 0.0), (0.4, 1.0), (1.0, 0.0)],
            since as f32 / frames as f32,
        );
        let mut pose = body.pose();
        pose.hips = Vec2::new(0.0, 0.05 * body.size * low);
        body.stand(&mut pose);
        if let Some(spine) = body.parts.spine {
            pose.stretch[spine] = 1.0 - 0.035 * low;
        }
        f.angles = motion.bones.iter().map(|&b| pose.angles[b]).collect();
        f.stretch = soft.iter().map(|&b| pose.stretch[b]).collect();
        f.shift = pose.hips;
    }
    motion.swap = Some(settled + (0.4 * frames as f32).round() as Frame);
}
