//! Where a rig's bones are on the canvas frame by frame, and what is wrong
//! with a movement: a planted foot that slips, a foot under the ground, a
//! knee bending backwards, a loop that does not close.
//!
//! This is for something that cannot watch the animation play (a model, a
//! script). Positions are in canvas pixels, y down, with every layer
//! transform, Smart Bone and controller in them, but not the camera.

use std::ops::RangeInclusive;

use glam::{Affine2, Vec2};

use crate::Frame;
use crate::bones::{Placing, Skeleton};
use crate::eval::posed_bones;
use crate::motion::{Limb, rig_parts};
use crate::scene::{Document, Layer, LayerId, LayerKind};

/// A layer's space to canvas pixels on `frame`: its own transform and those
/// of the layers it is in.
pub fn world_of(doc: &Document, id: LayerId, frame: f32) -> Option<Affine2> {
    fn find(layers: &[Layer], id: LayerId, frame: f32, parent: Affine2) -> Option<Affine2> {
        for layer in layers {
            let world = || parent * layer.transform.sample(frame).to_affine();
            if layer.id == id {
                return Some(world());
            }
            if let Some(children) = layer.kind.children()
                && let Some(found) = find(children, id, frame, world())
            {
                return Some(found);
            }
        }
        None
    }
    find(&doc.layers, id, frame, Affine2::IDENTITY)
}

fn skeleton_of(doc: &Document, id: LayerId) -> Option<&Skeleton> {
    match &doc.find(id)?.kind {
        LayerKind::Bone { skeleton, .. } => Some(skeleton),
        _ => None,
    }
}

/// One bone layer on one frame: each bone's space to canvas pixels.
struct Posed {
    bones: Vec<Affine2>,
    tips: Vec<Vec2>,
}

impl Posed {
    fn joint(&self, bone: usize) -> Vec2 {
        self.bones[bone].translation
    }
}

fn posed(doc: &Document, id: LayerId, skeleton: &Skeleton, frame: f32) -> Option<Posed> {
    let world = world_of(doc, id, frame)?;
    let (mut angles, mut placing, mut smart) = (Vec::new(), Placing::default(), Vec::new());
    let actions_on = doc.action_edit.as_ref().is_none_or(|e| e.layer != id);
    posed_bones(skeleton, frame, actions_on, &mut angles, &mut placing, &mut smart);
    let mut poses = Vec::new();
    skeleton.pose_placed(&angles, &placing, &mut poses);
    let tips = (0..poses.len())
        .map(|i| {
            let stretch = placing.stretch.get(i).copied().unwrap_or(1.0);
            let tip = Vec2::new(skeleton.bones[i].length * stretch, 0.0);
            world.transform_point2(poses[i].transform_point2(tip))
        })
        .collect();
    Some(Posed {
        bones: poses.into_iter().map(|p| world * p).collect(),
        tips,
    })
}

/// Each bone's joint and tip on `frame`, in the order of the skeleton.
/// `None` when the layer is not a bone layer.
pub fn bone_points(doc: &Document, id: LayerId, frame: f32) -> Option<Vec<(Vec2, Vec2)>> {
    let posed = posed(doc, id, skeleton_of(doc, id)?, frame)?;
    Some(
        posed
            .bones
            .iter()
            .zip(&posed.tips)
            .map(|(b, tip)| (b.translation, *tip))
            .collect(),
    )
}

/// A point worth following on a rig.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Index in the skeleton.
    pub bone: usize,
    /// The bone's tip, or else its joint.
    pub tip: bool,
}

/// The points that show a body's movement: hips, head, wrists and ankles.
/// A rig without names for those gives the tips of its end bones.
pub fn key_marks(skeleton: &Skeleton) -> Vec<Mark> {
    let parts = rig_parts(skeleton);
    let joint = |bone| Mark { bone, tip: false };
    let mut marks: Vec<Mark> = parts.hips.map(joint).into_iter().collect();
    marks.extend(parts.head.map(|bone| Mark { bone, tip: true }));
    for limb in parts.arms.iter().chain(&parts.legs) {
        marks.push(match limb.end {
            Some(end) => joint(end),
            None => Mark {
                bone: limb.lower,
                tip: true,
            },
        });
    }
    if marks.is_empty() {
        marks = (0..skeleton.bones.len())
            .filter(|&i| !skeleton.bones.iter().any(|b| b.parent == Some(i)))
            .map(|bone| Mark { bone, tip: true })
            .collect();
    }
    marks
}

/// What is wrong with a movement, in sentences with frame numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    /// The canvas y the feet stand on, when the rig has feet.
    pub ground: Option<f32>,
    pub faults: Vec<String>,
    /// What was not checked and why.
    pub notes: Vec<String>,
}

/// A point on the sole of a foot, in the space of the bone that carries it.
#[derive(Clone, Copy)]
struct Sole {
    bone: usize,
    at: Vec2,
}

struct Foot {
    limb: Limb,
    ankle: usize,
    soles: Vec<Sole>,
    /// +1 when the toes point right, -1 left, 0 when neither.
    facing: f32,
    /// Hip to knee to ankle at rest.
    length: f32,
    lowest_at_rest: f32,
}

fn foot(rest: &Posed, limb: Limb) -> Foot {
    let ankle_bone = limb.end.unwrap_or(limb.lower);
    let ankle = match limb.end {
        Some(end) => rest.joint(end),
        None => rest.tips[limb.lower],
    };
    let mut points = Vec::new();
    let mut facing = 0.0;
    match limb.end {
        Some(end) => {
            let ball = limb.toe.map_or(rest.tips[end], |t| rest.joint(t));
            points.push((end, Vec2::new(ankle.x, ball.y)));
            points.push((end, ball));
            let tip = limb.toe.map_or(ball, |t| rest.tips[t]);
            if let Some(toe) = limb.toe {
                points.push((toe, Vec2::new(tip.x, ball.y)));
            }
            let along = tip - ankle;
            if along.x.abs() > 0.5 * along.length() {
                facing = along.x.signum();
            }
        }
        None => points.push((limb.lower, ankle)),
    }
    let lowest_at_rest = points.iter().map(|(_, p)| p.y).fold(f32::MIN, f32::max);
    let knee = rest.joint(limb.lower);
    Foot {
        limb,
        ankle: ankle_bone,
        soles: points
            .into_iter()
            .map(|(bone, p)| Sole {
                bone,
                at: rest.bones[bone].inverse().transform_point2(p),
            })
            .collect(),
        facing,
        length: rest.joint(limb.upper).distance(knee) + knee.distance(ankle),
        lowest_at_rest,
    }
}

impl Foot {
    fn soles(&self, posed: &Posed) -> Vec<Vec2> {
        self.soles
            .iter()
            .map(|s| posed.bones[s.bone].transform_point2(s.at))
            .collect()
    }

    fn ankle(&self, posed: &Posed) -> Vec2 {
        if self.limb.end.is_some() {
            posed.joint(self.ankle)
        } else {
            posed.tips[self.ankle]
        }
    }

    /// How far the knee is bent, radians: negative is the wrong way.
    fn bend(&self, posed: &Posed, facing: f32) -> f32 {
        let knee = posed.joint(self.limb.lower);
        let thigh = knee - posed.joint(self.limb.upper);
        let shin = self.ankle(posed) - knee;
        thigh.angle_to(shin) * facing
    }
}

/// Runs of following frames, with the worst value in each.
fn runs(hits: &[(Frame, f32)]) -> Vec<(Frame, Frame, f32, Frame)> {
    let mut out: Vec<(Frame, Frame, f32, Frame)> = Vec::new();
    for &(frame, value) in hits {
        match out.last_mut() {
            Some(run) if run.1 + 1 == frame => {
                run.1 = frame;
                if value > run.2 {
                    (run.2, run.3) = (value, frame);
                }
            }
            _ => out.push((frame, frame, value, frame)),
        }
    }
    out
}

fn frames_text(first: Frame, last: Frame) -> String {
    if first == last {
        format!("on frame {first}")
    } else {
        format!("on frames {first} to {last}")
    }
}

/// The most sentences one kind of fault gets for one leg.
const SHOWN: usize = 4;

fn say(faults: &mut Vec<String>, name: &str, mut sentences: Vec<String>) {
    let more = sentences.len().saturating_sub(SHOWN);
    sentences.truncate(SHOWN);
    faults.append(&mut sentences);
    if more > 0 {
        faults.push(format!("{name}: the same happens {more} more times."));
    }
}

fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

/// Check a bone layer's movement over `frames`. `ground` is the canvas y the
/// feet should stand on; left out, it is where they stand in the rest pose.
/// `None` when the layer is not a bone layer.
pub fn check(
    doc: &Document,
    id: LayerId,
    frames: RangeInclusive<Frame>,
    ground: Option<f32>,
) -> Option<Check> {
    let skeleton = skeleton_of(doc, id)?;
    let poses: Vec<(Frame, Posed)> = frames
        .map(|f| Some((f, posed(doc, id, skeleton, f as f32)?)))
        .collect::<Option<_>>()?;
    let mut rest = posed(doc, id, skeleton, 0.0)?;
    // the rest pose is what the bones are built with, whatever frame 0 shows
    let mut built = Vec::new();
    skeleton.rest_pose(&mut built);
    let world = world_of(doc, id, 0.0)?;
    rest.tips = built
        .iter()
        .zip(&skeleton.bones)
        .map(|(p, b)| world.transform_point2(p.transform_point2(Vec2::new(b.length, 0.0))))
        .collect();
    rest.bones = built.into_iter().map(|p| world * p).collect();

    let parts = rig_parts(skeleton);
    let feet: Vec<Foot> = parts.legs.iter().map(|&l| foot(&rest, l)).collect();
    let mut out = Check::default();
    let size = feet
        .iter()
        .map(|f| f.length)
        .fold(0.0, f32::max)
        .max(
            rest.tips
                .iter()
                .zip(&rest.bones)
                .map(|(t, b)| t.distance(b.translation))
                .fold(0.0, f32::max),
        )
        .max(1.0);

    if feet.is_empty() {
        out.notes
            .push("No legs were found by name (thigh and shin), so feet and knees are not checked.".into());
    } else {
        let ground = ground.unwrap_or_else(|| feet.iter().map(|f| f.lowest_at_rest).fold(f32::MIN, f32::max));
        out.ground = Some(ground);
        check_feet(&mut out, skeleton, &poses, &feet, ground, parts.hips);
        check_knees(&mut out, skeleton, &poses, &feet, world);
    }
    let root = parts.hips.unwrap_or(0);
    check_loop(&mut out, skeleton, &poses, root, size);
    Some(out)
}

fn check_feet(
    out: &mut Check,
    skeleton: &Skeleton,
    poses: &[(Frame, Posed)],
    feet: &[Foot],
    ground: f32,
    hips: Option<usize>,
) {
    let length = feet.iter().map(|f| f.length).fold(1.0, f32::max);
    let touching = 0.02 * length;
    let mut closest = (f32::MAX, 0);
    // per foot: the sideways move of the part on the ground, from the frame before
    let mut moves: Vec<Vec<(Frame, Vec<f32>)>> = Vec::new();
    for foot in feet {
        let name = &skeleton.bones[foot.ankle].name;
        let mut under = Vec::new();
        let mut planted = Vec::new();
        let mut before: Option<Vec<Vec2>> = None;
        for (frame, posed) in poses {
            let soles = foot.soles(posed);
            let lowest = soles.iter().map(|p| p.y).fold(f32::MIN, f32::max);
            if (ground - lowest).max(0.0) < closest.0 {
                closest = ((ground - lowest).max(0.0), *frame);
            }
            if lowest - ground > 0.03 * length {
                under.push((*frame, lowest - ground));
            }
            if let Some(before) = &before {
                let on: Vec<f32> = before
                    .iter()
                    .zip(&soles)
                    .filter(|(a, b)| a.y >= ground - touching && b.y >= ground - touching)
                    .map(|(a, b)| b.x - a.x)
                    .collect();
                if !on.is_empty() {
                    planted.push((*frame, on));
                }
            }
            before = Some(soles);
        }
        say(
            &mut out.faults,
            name,
            runs(&under)
                .into_iter()
                .map(|(a, b, worst, at)| {
                    format!(
                        "\"{name}\" goes below the ground {} (up to {worst:.0} px, on frame {at}).",
                        frames_text(a, b)
                    )
                })
                .collect(),
        );
        moves.push(planted);
    }
    if closest.0 > touching {
        out.faults.push(format!(
            "Neither foot ever reaches the ground: the closest is {:.0} px above it, on frame {}.",
            closest.0, closest.1
        ));
    }

    // on the spot, planted feet slide back together at one speed: that is the walk
    let travel = hips.map_or(0.0, |h| {
        let xs = poses.iter().map(|(_, p)| p.joint(h).x);
        xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min)
    });
    let speeds: Vec<f32> = moves
        .iter()
        .map(|foot| median(foot.iter().map(|(_, on)| on[on.len() / 2]).collect()))
        .collect();
    let mut expected = 0.0;
    if travel < 0.25 * length
        && speeds.len() == 2
        && speeds.iter().all(|s| s.abs() > 0.01 * length)
        && (speeds[0] - speeds[1]).abs() <= 0.3 * speeds[0].abs().max(speeds[1].abs())
    {
        expected = (speeds[0] + speeds[1]) / 2.0;
        out.notes.push(format!(
            "The character moves on the spot, so planted feet should slide back evenly ({:.1} px a frame).",
            expected.abs()
        ));
    }
    for (foot, planted) in feet.iter().zip(&moves) {
        let name = &skeleton.bones[foot.ankle].name;
        // a stretch of planted frames and how far the foot strays in it
        let mut slips: Vec<(Frame, Frame, f32)> = Vec::new();
        let mut run: Option<(Frame, Frame, f32, f32)> = None;
        let mut close = |run: &mut Option<(Frame, Frame, f32, f32)>| {
            if let Some((a, b, _, worst)) = run.take()
                && worst > 0.04 * length
            {
                slips.push((a, b, worst));
            }
        };
        for (frame, on) in planted {
            // the point that stays put is the one the foot is pivoting on
            let stray = on
                .iter()
                .map(|x| x - expected)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                .unwrap_or(0.0);
            if run.is_some_and(|r| r.1 + 1 != *frame) {
                close(&mut run);
            }
            let (first, _, sum, worst) = run.unwrap_or((frame - 1, *frame, 0.0, 0.0));
            let sum = sum + stray;
            run = Some((first, *frame, sum, worst.max(sum.abs())));
        }
        close(&mut run);
        say(
            &mut out.faults,
            name,
            slips
                .into_iter()
                .map(|(a, b, far)| {
                    format!(
                        "\"{name}\" slips {}: it moves {far:.0} px along the ground while planted.",
                        frames_text(a, b)
                    )
                })
                .collect(),
        );
    }
}

fn check_knees(
    out: &mut Check,
    skeleton: &Skeleton,
    poses: &[(Frame, Posed)],
    feet: &[Foot],
    world: Affine2,
) {
    for foot in feet {
        let thigh = &skeleton.bones[foot.limb.upper].name;
        if foot.facing == 0.0 {
            out.notes.push(format!(
                "The foot under \"{thigh}\" points neither left nor right, so its knee is not checked."
            ));
            continue;
        }
        let mut wrong = Vec::new();
        let mut snaps = Vec::new();
        let mut before: Option<f32> = None;
        for (frame, posed) in poses {
            // a layer flipped since the rest pose turns the knees with it
            let mirrored =
                posed.bones[foot.limb.upper].matrix2.determinant() * world.matrix2.determinant() < 0.0;
            let facing = if mirrored { -foot.facing } else { foot.facing };
            let bend = foot.bend(posed, facing).to_degrees();
            if bend < -8.0 {
                wrong.push((*frame, -bend));
            }
            if let Some(was) = before
                && was > 30.0
                && bend.abs() < 4.0
            {
                snaps.push(format!(
                    "The knee of \"{thigh}\" snaps straight on frame {frame} ({was:.0} degrees in one frame)."
                ));
            }
            before = Some(bend);
        }
        say(
            &mut out.faults,
            thigh,
            runs(&wrong)
                .into_iter()
                .map(|(a, b, worst, _)| {
                    format!(
                        "The knee of \"{thigh}\" bends the wrong way {} (up to {worst:.0} degrees).",
                        frames_text(a, b)
                    )
                })
                .collect(),
        );
        say(&mut out.faults, thigh, snaps);
    }
}

/// Whether going from the last frame back to the first is no bigger a step
/// than the movement makes elsewhere. Travel is left out: points are taken
/// from the hips.
fn check_loop(out: &mut Check, skeleton: &Skeleton, poses: &[(Frame, Posed)], root: usize, size: f32) {
    if poses.len() < 3 || root >= skeleton.bones.len() {
        return;
    }
    let step = |a: &Posed, b: &Posed| {
        (0..skeleton.bones.len())
            .map(|i| {
                let from = a.tips[i] - a.joint(root);
                (from.distance(b.tips[i] - b.joint(root)), i)
            })
            .fold((0.0, 0), |m, d| if d.0 > m.0 { d } else { m })
    };
    let usual = poses
        .windows(2)
        .map(|w| step(&w[0].1, &w[1].1).0)
        .fold(0.0, f32::max);
    let (first, last) = (&poses[0], &poses[poses.len() - 1]);
    // a walk across the picture ends somewhere else, so it is not a loop
    if first.1.joint(root).distance(last.1.joint(root)) > 0.5 * size {
        out.notes
            .push("The rig ends somewhere else than it starts, so the loop seam is not checked.".into());
        return;
    }
    let (seam, bone) = step(&last.1, &first.1);
    if seam > usual * 1.5 + 0.03 * size {
        out.faults.push(format!(
            "If this should loop, it does not close: from frame {} back to frame {}, \"{}\" jumps {seam:.0} px \
             (the most it moves in one frame is {usual:.0} px).",
            last.0, first.0, skeleton.bones[bone].name
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{Interpolation, Keying};
    use crate::motion::{WalkOptions, walk};
    use std::f32::consts::FRAC_PI_2;

    /// A side-on rig facing right: hips, and two legs with feet and toes.
    fn legs() -> Document {
        let mut s = Skeleton::default();
        let hips = s.add("hips", None, Vec2::new(200.0, 100.0), 20.0, -FRAC_PI_2);
        for (side, x) in [("L", 4.0), ("R", -4.0)] {
            // local x of a bone pointing up is up, so downwards is half a turn
            let thigh = s.add(
                format!("thigh {side}"),
                Some(hips),
                Vec2::new(0.0, x),
                50.0,
                2.0 * FRAC_PI_2,
            );
            let shin = s.add(
                format!("shin {side}"),
                Some(thigh),
                Vec2::new(50.0, 0.0),
                50.0,
                0.0,
            );
            let foot = s.add(
                format!("foot {side}"),
                Some(shin),
                Vec2::new(50.0, 0.0),
                20.0,
                -FRAC_PI_2,
            );
            s.add(format!("toe {side}"), Some(foot), Vec2::new(20.0, 0.0), 8.0, 0.0);
        }
        let mut doc = Document::new("legs", 800.0, 400.0, 24.0);
        let id = LayerId(1);
        doc.layers.push(Layer::new(
            id,
            "Rig",
            LayerKind::Bone {
                skeleton: s,
                children: Vec::new(),
            },
        ));
        doc
    }

    const RIG: LayerId = LayerId(1);

    fn keying() -> Keying {
        Keying::new(0, Interpolation::Linear)
    }

    fn walked(in_place: bool) -> Document {
        let mut doc = legs();
        let layer = doc.find_mut(RIG).unwrap();
        let LayerKind::Bone { skeleton, .. } = &mut layer.kind else {
            unreachable!()
        };
        let motion = walk(
            skeleton,
            WalkOptions {
                first: 1,
                last: 48,
                cycle: 24,
                stride: 1.1,
                in_place,
            },
        )
        .unwrap();
        for f in &motion.frames {
            for (slot, &bone) in motion.bones.iter().enumerate() {
                skeleton.bones[bone]
                    .angle
                    .write(f.frame, f.angles[slot], keying());
            }
        }
        for f in &motion.frames {
            let p = f.offset;
            layer.transform.position.write(f.frame, p, keying());
        }
        doc
    }

    fn faults(doc: &Document, frames: RangeInclusive<Frame>) -> Vec<String> {
        check(doc, RIG, frames, None).unwrap().faults
    }

    fn key_bone(doc: &mut Document, name: &str, frame: Frame, degrees: f32) {
        let LayerKind::Bone { skeleton, .. } = &mut doc.find_mut(RIG).unwrap().kind else {
            unreachable!()
        };
        let bone = skeleton.bones.iter_mut().find(|b| b.name == name).unwrap();
        bone.angle.write(frame, degrees.to_radians(), keying());
    }

    #[test]
    fn a_good_walk_has_no_faults_travelling_or_on_the_spot() {
        for in_place in [false, true] {
            let doc = walked(in_place);
            assert_eq!(
                faults(&doc, 1..=48),
                Vec::<String>::new(),
                "on the spot: {in_place}"
            );
        }
    }

    #[test]
    fn a_dragged_rig_slips() {
        let mut doc = legs();
        let layer = doc.find_mut(RIG).unwrap();
        layer.transform.position.write(1, Vec2::ZERO, keying());
        layer
            .transform
            .position
            .write(11, Vec2::new(100.0, 0.0), keying());
        let found = faults(&doc, 1..=11);
        assert!(
            found
                .iter()
                .any(|f| f.starts_with("\"foot L\" slips on frames 1 to 11")),
            "{found:?}"
        );
        assert!(
            found.iter().any(|f| f.starts_with("\"foot R\" slips")),
            "{found:?}"
        );
    }

    #[test]
    fn a_sunk_rig_is_below_the_ground() {
        let mut doc = legs();
        let layer = doc.find_mut(RIG).unwrap();
        layer.transform.position.write(5, Vec2::new(0.0, 30.0), keying());
        let found = faults(&doc, 5..=6);
        assert!(
            found
                .iter()
                .any(|f| f.contains("below the ground on frames 5 to 6")),
            "{found:?}"
        );
    }

    #[test]
    fn a_shin_swung_forwards_is_a_backwards_knee() {
        let mut doc = legs();
        key_bone(&mut doc, "shin L", 3, -40.0);
        let found = faults(&doc, 3..=3);
        assert!(
            found
                .iter()
                .any(|f| f.contains("knee of \"thigh L\" bends the wrong way on frame 3")),
            "{found:?}"
        );
        // the other way is a knee bending as it should
        key_bone(&mut doc, "shin L", 3, 40.0);
        let found = faults(&doc, 3..=3);
        assert!(!found.iter().any(|f| f.contains("wrong way")), "{found:?}");
    }

    #[test]
    fn a_walk_cut_mid_step_does_not_loop() {
        let doc = walked(true);
        let found = faults(&doc, 1..=37);
        assert!(found.iter().any(|f| f.contains("does not close")), "{found:?}");
    }

    #[test]
    fn a_walk_across_is_not_taken_for_a_loop() {
        let checked = check(&walked(false), RIG, 1..=37, None).unwrap();
        assert!(checked.faults.is_empty(), "{:?}", checked.faults);
        assert!(checked.notes.iter().any(|n| n.contains("loop seam")));
    }

    #[test]
    fn a_rig_without_legs_says_so_and_other_layers_are_refused() {
        let mut s = Skeleton::default();
        s.add("tail", None, Vec2::ZERO, 10.0, 0.0);
        let mut doc = Document::new("tail", 100.0, 100.0, 24.0);
        doc.layers.push(Layer::new(
            RIG,
            "Rig",
            LayerKind::Bone {
                skeleton: s,
                children: Vec::new(),
            },
        ));
        let checked = check(&doc, RIG, 1..=10, None).unwrap();
        assert!(checked.faults.is_empty() && checked.ground.is_none());
        assert!(checked.notes[0].contains("No legs"));
        assert!(check(&doc, LayerId(9), 1..=10, None).is_none());
    }
}
