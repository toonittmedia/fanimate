//! The rig of a character seen from the side: hips and a spine, near and far
//! limbs stacked on one another, and feet pointing the way it faces.

use std::f32::consts::FRAC_PI_2;

use glam::Vec2;

use super::{
    Bounds, Piece, PlannedBone, RigPlan, Role, Segment, Side, View, along, depth_of, side_of, words,
};

/// Whether a lower leg layer is the foot or shoe alone.
fn is_foot(name: &str) -> bool {
    let w = words(name);
    let any = |stems: &[&str]| w.iter().any(|w| stems.iter().any(|s| w.contains(s)));
    any(&["foot", "feet", "shoe", "toe", "boot"]) && !any(&["shin", "calf", "leg"])
}

/// The boxes of one limb, whichever it has.
#[derive(Clone, Copy, Default)]
struct Parts {
    upper: Option<Bounds>,
    lower: Option<Bounds>,
    foot: Option<Bounds>,
}

struct Limb {
    leg: bool,
    /// Whether this is the near or left one.
    first: bool,
    /// What its bones are called after the part: near, far, L or R.
    label: &'static str,
    parts: Parts,
    pieces: Vec<usize>,
}

fn bone(name: String, parent: usize, from: Vec2, to: Vec2) -> PlannedBone {
    let d = to - from;
    PlannedBone {
        name,
        parent: Some(parent),
        origin: from,
        angle: if d.length() > 1.0e-3 {
            d.y.atan2(d.x)
        } else {
            FRAC_PI_2
        },
        length: d.length().max(1.0),
    }
}

/// The joint at the top of a limb: the middle of its rounded end.
fn top(b: Bounds) -> Vec2 {
    let s = b.size();
    Vec2::new(b.centre().x, b.min.y + 0.5 * s.x.min(s.y))
}

/// +1 when the character faces right: where the shoes stick out, else where
/// the nose or eyes sit on the head, else where the lower legs stick out.
fn facing(pieces: &[Piece], roles: &[Option<Role>], limbs: &[Limb], body: Bounds) -> Option<f32> {
    let least = 0.02 * body.size().x;
    let say = |lean: f32| (lean.abs() > least).then(|| lean.signum());
    let legs = || limbs.iter().filter(|l| l.leg);
    let feet = legs()
        .filter_map(|l| Some(l.parts.foot?.centre().x - l.parts.lower.or(l.parts.upper)?.centre().x))
        .sum::<f32>();
    let head = (0..pieces.len())
        .filter(|&i| roles[i] == Some(Role::Head))
        .fold(None, |acc, i| Bounds::union(acc, &pieces[i]));
    let face = || {
        let head = head?;
        let marks: Vec<f32> = (0..pieces.len())
            .filter(|&i| roles[i] == Some(Role::Head))
            .filter(|&i| {
                words(&pieces[i].name)
                    .iter()
                    .any(|w| ["nose", "eye", "eyes", "mouth", "brow", "face"].contains(&w.as_str()))
            })
            .map(|i| (pieces[i].min.x + pieces[i].max.x) / 2.0 - head.centre().x)
            .collect();
        say(marks.iter().sum::<f32>() / marks.len().max(1) as f32)
    };
    let shins = || {
        say(legs()
            .filter_map(|l| Some(l.parts.lower?.centre().x - l.parts.upper?.centre().x))
            .sum())
    };
    say(feet).or_else(face).or_else(shins)
}

pub(super) fn plan(pieces: &[Piece], roles: &[Option<Role>], body: Bounds) -> RigPlan {
    let first_body = roles.iter().position(|r| *r == Some(Role::Body)).unwrap_or(0);

    // the limbs, each with the layers that are its parts
    let mut limbs: Vec<Limb> = Vec::new();
    for (i, role) in roles.iter().enumerate() {
        let (leg, segment) = match role {
            Some(Role::Arm(s)) => (false, *s),
            Some(Role::Leg(s)) => (true, *s),
            _ => continue,
        };
        let name = &pieces[i].name;
        let (first, label) = match (depth_of(name), side_of(name)) {
            (Some(Side::L), _) => (true, "near"),
            (Some(Side::R), _) => (false, "far"),
            (None, Some(Side::L)) => (true, "L"),
            (None, Some(Side::R)) => (false, "R"),
            // unnamed: what is drawn over the torso is the near one
            (None, None) if i > first_body => (true, "near"),
            (None, None) => (false, "far"),
        };
        let at = limbs
            .iter()
            .position(|l| l.leg == leg && l.first == first)
            .unwrap_or_else(|| {
                limbs.push(Limb {
                    leg,
                    first,
                    label,
                    parts: Parts::default(),
                    pieces: Vec::new(),
                });
                limbs.len() - 1
            });
        let limb = &mut limbs[at];
        let slot = match segment {
            Segment::Upper => &mut limb.parts.upper,
            Segment::Lower if leg && is_foot(name) => &mut limb.parts.foot,
            Segment::Lower => &mut limb.parts.lower,
        };
        *slot = Bounds::union(*slot, &pieces[i]);
        limb.pieces.push(i);
    }
    // arms before legs, the near one first
    limbs.sort_by_key(|l| (l.leg, !l.first));

    let mut notes = Vec::new();
    let way = facing(pieces, roles, &limbs, body).unwrap_or_else(|| {
        notes.push("nothing shows which way it faces, so it was taken to face right".to_owned());
        1.0
    });

    let size = body.size();
    let hip_joints: Vec<Vec2> = limbs
        .iter()
        .filter(|l| l.leg)
        .filter_map(|l| l.parts.upper.map(top))
        .collect();
    let pelvis = if hip_joints.is_empty() {
        Vec2::new(body.centre().x, body.max.y - 0.1 * size.y)
    } else {
        hip_joints.iter().sum::<Vec2>() / hip_joints.len() as f32
    };
    let waist = Vec2::new(body.centre().x, pelvis.y - (0.15 * size.y).max(1.0));
    let mut bones = vec![
        PlannedBone {
            parent: None,
            ..bone("hips".into(), 0, pelvis, waist)
        },
        bone(
            "spine".into(),
            0,
            waist,
            Vec2::new(waist.x, body.min.y.min(waist.y - 1.0)),
        ),
    ];
    let (hips, spine) = (0, 1);
    let mut binding: Vec<Option<usize>> = vec![None; pieces.len()];
    for (i, role) in roles.iter().enumerate() {
        if *role == Some(Role::Body) {
            let low = words(&pieces[i].name)
                .iter()
                .any(|w| ["hip", "hips", "pelvis"].contains(&w.as_str()));
            binding[i] = Some(if low { hips } else { spine });
        }
    }

    let union_of = |want: Role| {
        (0..pieces.len())
            .filter(|&i| roles[i] == Some(want))
            .fold(None, |acc, i| Bounds::union(acc, &pieces[i]))
    };
    if let Some(head) = union_of(Role::Head) {
        let neck = Vec2::new(head.centre().x, head.max.y);
        let at = bones.len();
        bones.push(bone("head".into(), spine, neck, Vec2::new(neck.x, head.min.y)));
        for (i, role) in roles.iter().enumerate() {
            if *role == Some(Role::Head) {
                binding[i] = Some(at);
            }
        }
    }

    let mut unfooted = false;
    for limb in &limbs {
        let Parts { upper, lower, foot } = limb.parts;
        // a limb missing its upper part hangs what it has from the body
        let Some(first) = upper.or(lower).or(foot) else {
            continue;
        };
        let parent = if limb.leg { hips } else { spine };
        let (names, label) = if limb.leg {
            (["leg", "shin"], limb.label)
        } else {
            (["arm", "forearm"], limb.label)
        };
        let below = upper.and(lower);
        let width = first.size().x;

        // the joint between the halves, where they overlap
        let root = top(first);
        let joint = below.map(|l| {
            let x = if limb.leg && foot.is_none() {
                first.centre().x
            } else {
                (first.centre().x + l.centre().x) / 2.0
            };
            Vec2::new(x, (first.max.y + l.min.y) / 2.0)
        });
        let last = below.unwrap_or(first);
        // where the last bone of the leg or arm ends: the ankle or the hand
        let end = match (limb.leg, foot) {
            (true, Some(f)) if upper.is_some() || lower.is_some() => Vec2::new(
                last.centre().x,
                ((last.max.y + f.min.y) / 2.0).clamp(f.min.y, f.max.y),
            ),
            (true, _) => Vec2::new(
                joint.unwrap_or(root).x,
                last.max.y - 0.5 * width.min(last.size().y),
            ),
            (false, _) => Vec2::new(last.centre().x, last.max.y),
        };

        let top_name = if upper.is_some() { names[0] } else { names[1] };
        let at = bones.len();
        let sideways = !limb.leg && width > first.size().y * 1.3;
        if sideways {
            let (o, angle, length) = along(first, body.centre().x);
            bones.push(PlannedBone {
                name: format!("{top_name} {label}"),
                parent: Some(parent),
                origin: o,
                angle,
                length: below
                    .map_or(length, |l| o.distance(along(l, body.centre().x).0))
                    .max(1.0),
            });
        } else {
            bones.push(bone(
                format!("{top_name} {label}"),
                parent,
                root,
                joint.unwrap_or(end),
            ));
        }
        let lower_at = below.map(|l| {
            let index = bones.len();
            let name = format!("{} {label}", names[1]);
            if sideways {
                let (o, angle, length) = along(l, body.centre().x);
                bones.push(PlannedBone {
                    name,
                    parent: Some(at),
                    origin: o,
                    angle,
                    length: length.max(1.0),
                });
            } else {
                bones.push(bone(name, at, joint.unwrap_or(root), end));
            }
            index
        });
        let foot_at = limb.leg.then(|| {
            let index = bones.len();
            // along the sole, nearly to the toe, so the shoe does not dig in
            let (ankle, tip) = match foot {
                Some(f) => {
                    let toe = if way > 0.0 { f.max.x } else { f.min.x };
                    (end, Vec2::new(end.x + 0.92 * (toe - end.x), f.max.y))
                }
                None => {
                    unfooted = true;
                    (end, end + Vec2::new(way * 0.8 * width, last.max.y - end.y))
                }
            };
            bones.push(bone(format!("foot {label}"), lower_at.unwrap_or(at), ankle, tip));
            index
        });
        for &i in &limb.pieces {
            binding[i] = Some(match roles[i] {
                Some(Role::Leg(Segment::Lower)) if is_foot(&pieces[i].name) => foot_at.unwrap_or(at),
                Some(Role::Arm(Segment::Lower) | Role::Leg(Segment::Lower)) => lower_at.unwrap_or(at),
                _ => at,
            });
        }
    }
    if unfooted {
        notes.push("no foot layers, so the shoes turn with the shins".to_owned());
    }

    if let Some(tail) = union_of(Role::Tail) {
        let (origin, angle, length) = along(tail, body.centre().x);
        let at = bones.len();
        bones.push(PlannedBone {
            name: "tail".into(),
            parent: Some(hips),
            origin,
            angle,
            length: length.max(1.0),
        });
        for (i, role) in roles.iter().enumerate() {
            if *role == Some(Role::Tail) {
                binding[i] = Some(at);
            }
        }
    }

    RigPlan {
        bones,
        binding,
        view: View::Side,
        faces_left: way < 0.0,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{plan, plan_as};
    use super::*;
    use crate::motion;

    fn piece(name: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> Piece {
        Piece {
            name: name.into(),
            min: Vec2::new(x0, y0),
            max: Vec2::new(x1, y1),
        }
    }

    /// A side view, bottom of the stack first: far limbs, torso and head, near
    /// limbs. `way` is which way it faces.
    fn character(names: [&str; 2], way: f32) -> Vec<Piece> {
        let limb = |side: &str, part: &str| format!("{part} {side}");
        let mut out = Vec::new();
        for (n, side) in [(1, names[1]), (0, names[0])] {
            if n == 0 {
                out.push(piece("torso", 360.0, 280.0, 440.0, 470.0));
                out.push(piece("head", 355.0, 170.0, 445.0, 285.0));
                let nose = 400.0 + way * 45.0;
                out.push(piece("nose", nose - 8.0, 225.0, nose + 8.0, 245.0));
            }
            out.push(piece(&limb(side, "upper arm"), 385.0, 290.0, 415.0, 390.0));
            out.push(piece(&limb(side, "forearm"), 388.0, 370.0, 412.0, 465.0));
            out.push(piece(&limb(side, "thigh"), 380.0, 440.0, 420.0, 560.0));
            out.push(piece(&limb(side, "shin"), 384.0, 540.0, 416.0, 650.0));
            let toe = 400.0 + way * 45.0;
            let heel = 400.0 - way * 18.0;
            out.push(piece(
                &limb(side, "foot"),
                toe.min(heel),
                634.0,
                toe.max(heel),
                660.0,
            ));
        }
        out
    }

    fn named<'a>(plan: &'a RigPlan, name: &str) -> &'a PlannedBone {
        plan.bones
            .iter()
            .find(|b| b.name == name)
            .unwrap_or_else(|| panic!("no bone {name}"))
    }

    #[test]
    fn near_and_far_or_stacked_limbs_are_read_as_a_side_view() {
        for names in [["near", "far"], ["L", "R"], ["front", "back"]] {
            let p = plan(&character(names, 1.0)).unwrap();
            assert_eq!(p.view, View::Side, "{names:?}");
            assert!(!p.faces_left);
            assert!(p.binding.iter().all(Option::is_some), "{names:?}");
        }
        let p = plan(&character(["near", "far"], 1.0)).unwrap();
        let all: Vec<&str> = p.bones.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(
            all,
            [
                "hips",
                "spine",
                "head",
                "arm near",
                "forearm near",
                "arm far",
                "forearm far",
                "leg near",
                "shin near",
                "foot near",
                "leg far",
                "shin far",
                "foot far"
            ]
        );
        // the knee is where thigh and shin overlap, and the legs hang straight
        let knee = named(&p, "shin near").origin;
        assert!((knee.y - 550.0).abs() < 1.0e-3 && (knee.x - 400.0).abs() < 1.0e-3);
        assert!((named(&p, "leg near").angle - FRAC_PI_2).abs() < 1.0e-6);
        // the foot points to the toe
        assert!(named(&p, "foot near").angle.cos() > 0.5);
    }

    #[test]
    fn layers_named_alike_are_told_apart_by_the_torso_between_them() {
        let mut pieces = character(["near", "far"], 1.0);
        for p in &mut pieces {
            p.name = p.name.replace(" near", "").replace(" far", "");
        }
        let p = plan(&pieces).unwrap();
        assert_eq!(p.view, View::Side);
        assert_eq!(p.bones[p.binding[0].unwrap()].name, "arm far");
        assert_eq!(
            p.bones[*p.binding.last().unwrap().as_ref().unwrap()].name,
            "foot near"
        );
    }

    #[test]
    fn a_front_view_stays_a_front_view_unless_the_other_is_asked_for() {
        let pieces = vec![
            piece("torso", 350.0, 300.0, 450.0, 520.0),
            piece("arm L", 300.0, 310.0, 350.0, 420.0),
            piece("arm R", 450.0, 310.0, 500.0, 420.0),
            piece("leg L", 355.0, 520.0, 395.0, 700.0),
            piece("leg R", 405.0, 520.0, 445.0, 700.0),
        ];
        assert_eq!(plan(&pieces).unwrap().view, View::Front);
        assert_eq!(plan_as(&pieces, Some(View::Side)).unwrap().view, View::Side);
        let side = character(["near", "far"], 1.0);
        assert_eq!(plan_as(&side, Some(View::Front)).unwrap().view, View::Front);
    }

    /// Walk, run and jump on the planned skeleton: the knee and the elbow go
    /// the way a person's do, whichever way it faces.
    #[test]
    fn the_movements_bend_knees_and_elbows_the_right_way_both_ways() {
        for way in [1.0f32, -1.0] {
            let p = plan(&character(["near", "far"], way)).unwrap();
            assert_eq!(p.faces_left, way < 0.0);
            let skeleton = p.skeleton();
            let walk = motion::walk(
                &skeleton,
                motion::WalkOptions {
                    first: 1,
                    last: 48,
                    cycle: 24,
                    stride: 1.1,
                    in_place: false,
                },
            )
            .unwrap();
            assert!(walk.notes.is_empty(), "{:?}", walk.notes);
            assert!(walk.frames.last().unwrap().offset.x * way > 100.0);
            let run = motion::run(
                &skeleton,
                motion::RunOptions {
                    first: 1,
                    last: 72,
                    cycle: 16,
                    stride: 2.1,
                    in_place: false,
                },
            )
            .unwrap();
            let jump = motion::jump(&skeleton, 1, 0.3, 1.0).unwrap();
            let wave = motion::wave(&skeleton, 1, 2, true, 1.0).unwrap();
            for (what, m) in [("walk", &walk), ("run", &run), ("jump", &jump)] {
                for (slot, &b) in m.bones.iter().enumerate() {
                    let name = &skeleton.bones[b].name;
                    let base = skeleton.bones[b].angle.base;
                    // a knee turns the shin back, an elbow brings the forearm on
                    let turns = m.frames.iter().map(|f| (f.angles[slot] - base) * way);
                    if name.starts_with("shin") {
                        assert!(
                            turns.clone().all(|t| t > -0.05),
                            "{what} {way}: {name} bends back"
                        );
                    }
                    if name.starts_with("forearm") {
                        assert!(turns.clone().all(|t| t < 0.15), "{what} {way}: {name} bends back");
                    }
                }
            }
            // the waving hand goes forward and up, on either way of facing
            let mut posed = skeleton.clone();
            let top = &wave.frames[3];
            for (&b, &a) in wave.bones.iter().zip(&top.angles) {
                posed.bones[b].angle.base = a;
            }
            let mut rest = Vec::new();
            posed.rest_pose(&mut rest);
            let hand = posed.tip(&rest, wave.bones[1]);
            let shoulder = rest[wave.bones[0]].translation;
            assert!(
                (hand.x - shoulder.x) * way > 0.0 && hand.y < shoulder.y,
                "{way}: {hand}"
            );
        }
    }

    #[test]
    fn shoes_drawn_into_the_shins_still_get_feet_that_point_forward() {
        let pieces: Vec<Piece> = character(["near", "far"], -1.0)
            .into_iter()
            .filter(|p| !p.name.starts_with("foot"))
            .collect();
        let p = plan(&pieces).unwrap();
        assert!(p.faces_left, "the nose says so");
        assert!(named(&p, "foot far").angle.cos() < -0.5);
        assert!(p.notes.iter().any(|n| n.contains("foot")), "{:?}", p.notes);
    }
}
