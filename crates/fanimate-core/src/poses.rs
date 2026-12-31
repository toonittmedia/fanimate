//! Poses: a whole rig's bone angles at one moment, kept as a one-frame
//! action so they live in the actions list, are inserted at the playhead like
//! any action, and need nothing new in the file format.
//!
//! **Mirroring** turns a pose left to right by the bones' names: a bone named
//! `arm L` swaps with `arm R`, a bone with no side in its name (a spine, a
//! head) stays where it is, and every bone's turn away from its rest angle is
//! reversed, as a reflection in a mirror reverses it. It works from names
//! because that is how animators already name rigs; a bone with a side but no
//! partner is left out and counted, never guessed at.

use crate::actions::{BoneKeys, RigAction};
use crate::anim::Key;
use crate::anim::{Channel, Interpolation};
use crate::bones::Skeleton;
use glam::Vec2;

impl RigAction {
    /// Whether the action is a pose: not driven by a bone, and every key on
    /// its first frame, so it sets angles rather than animating them.
    pub fn is_pose(&self) -> bool {
        self.driver.is_none()
            && self.shapes.is_empty()
            && self
                .bones
                .iter()
                .all(|b| b.angle.keys.iter().all(|k| k.frame == 0))
            && self.bones.iter().any(|b| !b.angle.keys.is_empty())
    }
}

/// The pose of the whole rig on `frame`: every bone's angle there.
pub fn snapshot(skeleton: &Skeleton, name: impl Into<String>, frame: f32) -> RigAction {
    let mut pose = RigAction::new(name, None, 1);
    for (i, bone) in skeleton.bones.iter().enumerate() {
        let angle = bone.angle.sample(frame);
        if angle.is_finite() {
            let mut keys = BoneKeys::new(
                i,
                Channel::new(bone.angle.base).with_key(0, angle, Interpolation::Linear),
            );
            // a pose holds the place and length too, once the bone has them
            if bone.shift.is_animated() {
                keys.shift.set_key(0, bone.shift_at(frame), Interpolation::Linear);
            }
            if bone.stretch.is_animated() {
                keys.stretch
                    .set_key(0, bone.stretch_at(frame), Interpolation::Linear);
            }
            pose.bones.push(keys);
        }
    }
    pose
}

/// What mirroring a pose did.
#[derive(Clone, Debug, PartialEq)]
pub struct Mirrored {
    pub pose: RigAction,
    /// Bones swapped with their opposite side.
    pub swapped: usize,
    /// Bones with no side in their name, turned the other way where they are.
    pub centre: usize,
    /// Bones with a side but no partner bone, left out.
    pub unmatched: usize,
}

/// The pose as seen in a mirror (see the module docs).
pub fn mirror_pose(skeleton: &Skeleton, pose: &RigAction) -> Mirrored {
    let mut out = RigAction::new(
        mirror_name(&pose.name).unwrap_or_else(|| format!("{} (mirrored)", pose.name)),
        None,
        pose.length,
    );
    let (mut swapped, mut centre, mut unmatched) = (0, 0, 0);
    for entry in &pose.bones {
        let Some(bone) = skeleton.bones.get(entry.bone) else {
            continue;
        };
        let Some(value) = entry.angle.keys.first().map(|k| k.value) else {
            continue;
        };
        let target = match mirror_name(&bone.name) {
            None => {
                centre += 1;
                entry.bone
            }
            Some(partner) => match skeleton
                .bones
                .iter()
                .position(|b| b.name.eq_ignore_ascii_case(&partner))
            {
                Some(j) if j != entry.bone => {
                    swapped += 1;
                    j
                }
                _ => {
                    unmatched += 1;
                    continue;
                }
            },
        };
        let rest = skeleton.bones[target].angle.base;
        let turned = rest - (value - bone.angle.base);
        if turned.is_finite() {
            let mut keys = BoneKeys::new(
                target,
                Channel::new(rest).with_key(0, turned, Interpolation::Linear),
            );
            // a move is mirrored as the turn is: across the parent bone, or across the layer for a root
            let root = bone.parent.is_none();
            keys.shift.keys = entry
                .shift
                .keys
                .iter()
                .map(|k| {
                    let v = k.value;
                    let value = if root {
                        Vec2::new(-v.x, v.y)
                    } else {
                        Vec2::new(v.x, -v.y)
                    };
                    Key { value, ..k.clone() }
                })
                .collect();
            keys.stretch.keys = entry.stretch.keys.clone();
            out.bones.push(keys);
        }
    }
    out.bones.sort_by_key(|b| b.bone);
    Mirrored {
        pose: out,
        swapped,
        centre,
        unmatched,
    }
}

/// The name of the opposite side: `arm L` is `arm R`, `Left Leg` is `Right Leg`,
/// `hand_right` is `hand_left`, `LeftArm` is `RightArm`. Case is kept. `None`
/// when the name has no side in it, or has two (it would not be clear which).
pub fn mirror_name(name: &str) -> Option<String> {
    // words and the separators between them
    let mut parts: Vec<(String, bool)> = Vec::new();
    for c in name.chars() {
        let separator = matches!(c, ' ' | '_' | '-' | '.');
        match parts.last_mut() {
            Some((text, sep)) if *sep == separator && !separator => text.push(c),
            _ => parts.push((c.to_string(), separator)),
        }
    }
    let mut result: Vec<String> = parts.iter().map(|(t, _)| t.clone()).collect();
    let mut sides = 0;
    for (i, (text, separator)) in parts.iter().enumerate() {
        if *separator {
            continue;
        }
        if let Some(swapped) = swap_word(text) {
            result[i] = swapped;
            sides += 1;
        }
    }
    (sides == 1).then(|| result.concat())
}

/// A whole word that is a side, or a side stuck to a camel-case word.
fn swap_word(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    let pair = |from: &str, to: &str, case_of: &str| -> String {
        let _ = from;
        if case_of.chars().all(|c| c.is_ascii_uppercase()) && case_of.len() > 1 {
            to.to_ascii_uppercase()
        } else if case_of.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            let mut t = to.to_owned();
            if let Some(first) = t.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            t
        } else {
            to.to_owned()
        }
    };
    match lower.as_str() {
        "left" => return Some(pair("left", "right", word)),
        "right" => return Some(pair("right", "left", word)),
        "l" => return Some(if word == "L" { "R".into() } else { "r".into() }),
        "r" => return Some(if word == "R" { "L".into() } else { "l".into() }),
        _ => {}
    }
    // LeftArm, RightFoot: the side first, the next word starting a capital
    for (side, other) in [("Left", "Right"), ("Right", "Left")] {
        if let Some(rest) = word.strip_prefix(side)
            && rest.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        {
            return Some(format!("{other}{rest}"));
        }
        if let Some(rest) = word.strip_suffix(side)
            && rest.chars().last().is_some_and(|c| c.is_ascii_lowercase())
        {
            return Some(format!("{rest}{other}"));
        }
    }
    None
}

// ---- the personal library ---------------------------------------------

/// The most poses and actions a personal library holds.
pub const MAX_LIBRARY: usize = 500;
/// The largest library file read, in bytes (checked by whoever reads the file).
pub const MAX_LIBRARY_BYTES: usize = 16 * 1024 * 1024;
/// The format of the library file, for a later Fanimate to tell.
pub const LIBRARY_VERSION: u32 = 1;

/// A pose or action kept outside any project, with the bones it was made on
/// (names and rest angles, no artwork), so it can be put on another rig by
/// bone names exactly as Copy to Rig does.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LibraryPose {
    pub rig: Skeleton,
    pub action: RigAction,
}

impl LibraryPose {
    /// The action `index` of `skeleton`, ready to keep. `None` for a Smart
    /// Bone action (it only means something on its own rig) or a missing one.
    pub fn keep(skeleton: &Skeleton, index: usize) -> Option<Self> {
        let action = skeleton.actions.get(index)?;
        if action.driver.is_some() {
            return None;
        }
        // only the bones and their rest: the library never holds a rig's other actions or controllers
        let mut rig = Skeleton {
            bones: skeleton.bones.clone(),
            next_bone_id: skeleton.next_bone_id,
            actions: Vec::new(),
            controllers: Vec::new(),
            blocks: Vec::new(),
            springs: Vec::new(),
            gestures: Vec::new(),
        };
        // the rest pose is what the angles are measured from: freeze each bone's own keys away
        for bone in &mut rig.bones {
            bone.angle.keys.clear();
        }
        let mut action = action.clone();
        action.shapes.clear();
        Some(Self { rig, action })
    }

    pub fn name(&self) -> &str {
        &self.action.name
    }

    /// Whether the action is a single pose rather than an animation.
    pub fn is_pose(&self) -> bool {
        self.action.is_pose()
    }

    /// The action as it plays on `rig`: bones paired by name, each bone's
    /// turn from its own rest angle carried over.
    pub fn onto(&self, rig: &Skeleton) -> Result<crate::retarget::Retargeted, String> {
        crate::retarget::retarget(&self.rig, &self.action, rig)
    }
}

/// The user's personal library of poses and actions.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PoseLibrary {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub poses: Vec<LibraryPose>,
}

impl PoseLibrary {
    /// Whether a library read from a file is acceptable: not from a newer Fanimate and not too big.
    pub fn check(&self) -> Result<(), String> {
        if self.version > LIBRARY_VERSION {
            return Err("the pose library was made by a newer Fanimate".to_owned());
        }
        if self.poses.len() > MAX_LIBRARY {
            return Err(format!("the pose library holds more than {MAX_LIBRARY} poses"));
        }
        Ok(())
    }

    /// Add `pose`, giving it a name no other has (a number is added). Fails when full.
    pub fn add(&mut self, mut pose: LibraryPose) -> Result<usize, String> {
        if self.poses.len() >= MAX_LIBRARY {
            return Err(format!("The library holds at most {MAX_LIBRARY} poses."));
        }
        let base = pose.action.name.trim().to_owned();
        let base = if base.is_empty() { "Pose".to_owned() } else { base };
        let mut name = base.clone();
        let mut n = 2;
        while self.poses.iter().any(|p| p.name().eq_ignore_ascii_case(&name)) {
            name = format!("{base} {n}");
            n += 1;
        }
        pose.action.name = name;
        self.poses.push(pose);
        Ok(self.poses.len() - 1)
    }

    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.poses.len() {
            self.poses.remove(index);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    fn rig(names: &[&str]) -> Skeleton {
        let mut s = Skeleton::default();
        for (i, name) in names.iter().enumerate() {
            s.add(*name, i.checked_sub(1), Vec2::ZERO, 10.0, 0.0);
        }
        s
    }

    #[test]
    fn a_side_in_a_name_is_swapped_and_its_case_kept() {
        for (from, to) in [
            ("arm L", "arm R"),
            ("arm R", "arm L"),
            ("L arm", "R arm"),
            ("arm_l", "arm_r"),
            ("Left Leg", "Right Leg"),
            ("right hand", "left hand"),
            ("hand.LEFT", "hand.RIGHT"),
            ("LeftArm", "RightArm"),
            ("armRight", "armLeft"),
            ("upper-arm-L", "upper-arm-R"),
        ] {
            assert_eq!(mirror_name(from).as_deref(), Some(to), "{from}");
        }
    }

    #[test]
    fn a_name_with_no_side_or_two_is_not_mirrored_and_other_words_are_not_taken_for_sides() {
        for name in [
            "spine",
            "head",
            "",
            "Rightsize",
            "Leftover",
            "lobster",
            "Rail",
            "left arm right",
            "L R",
        ] {
            assert_eq!(mirror_name(name), None, "{name:?}");
        }
        // mirroring twice is the way back
        for name in ["arm L", "Left Leg", "LeftArm", "hand_right"] {
            let there = mirror_name(name).unwrap();
            assert_eq!(mirror_name(&there).as_deref(), Some(name));
        }
    }

    #[test]
    fn a_pose_holds_every_bones_angle_on_the_frame_and_is_recognised_as_a_pose() {
        let mut s = rig(&["spine", "arm L", "arm R"]);
        s.bones[1].angle.set_key(1, 0.0, Interpolation::Linear);
        s.bones[1].angle.set_key(11, 1.0, Interpolation::Linear);
        let pose = snapshot(&s, "Wave", 6.0);
        assert_eq!(pose.bones.len(), 3);
        let angle = |bone: usize| pose.bones.iter().find(|b| b.bone == bone).unwrap().angle.keys[0].value;
        assert!((angle(1) - 0.5).abs() < 1e-5, "halfway between the keys");
        assert!(pose.is_pose());
        // an action that animates is not a pose, nor is a Smart Bone action or an empty one
        let mut moving = pose.clone();
        moving.bones[0].angle.set_key(5, 1.0, Interpolation::Linear);
        assert!(!moving.is_pose());
        let mut smart = pose.clone();
        smart.driver = Some(0);
        assert!(!smart.is_pose());
        assert!(!RigAction::new("empty", None, 1).is_pose());
    }

    #[test]
    fn mirroring_swaps_the_sides_and_reverses_each_turn_from_rest() {
        let mut s = rig(&["spine", "arm L", "arm R", "tail"]);
        s.bones[1].angle.base = 0.2;
        s.bones[2].angle.base = -0.2;
        let mut pose = RigAction::new("Reach L", None, 1);
        let mut key = |bone: usize, value: f32| {
            pose.bones.push(BoneKeys::new(
                bone,
                Channel::new(s.bones[bone].angle.base).with_key(0, value, Interpolation::Linear),
            ));
        };
        key(0, 0.3); // the spine leans
        key(1, 1.2); // the left arm, a turn of 1.0 from its rest
        key(3, -0.4);
        let m = mirror_pose(&s, &pose);
        assert_eq!((m.swapped, m.centre, m.unmatched), (1, 2, 0));
        assert_eq!(m.pose.name, "Reach R");
        let value = |bone: usize| m.pose.bones.iter().find(|b| b.bone == bone).unwrap().angle.keys[0].value;
        assert!((value(0) + 0.3).abs() < 1e-5, "the spine leans the other way");
        assert!(
            (value(2) - (-0.2 - 1.0)).abs() < 1e-5,
            "the right arm turns the other way from its rest: {}",
            value(2)
        );
        assert!((value(3) - 0.4).abs() < 1e-5);
        assert!(
            m.pose.bones.iter().all(|b| b.bone != 1),
            "the left arm is not in the mirrored pose"
        );
        // and mirroring that gives the original back
        let back = mirror_pose(&s, &m.pose);
        assert_eq!(back.pose.name, "Reach L");
        for entry in &pose.bones {
            let v = back
                .pose
                .bones
                .iter()
                .find(|b| b.bone == entry.bone)
                .unwrap()
                .angle
                .keys[0]
                .value;
            assert!((v - entry.angle.keys[0].value).abs() < 1e-5);
        }
    }

    #[test]
    fn a_bone_with_a_side_and_no_partner_is_left_out_and_counted_not_guessed() {
        let s = rig(&["spine", "wing L"]);
        let pose = snapshot(&s, "Flap", 1.0);
        let m = mirror_pose(&s, &pose);
        assert_eq!((m.swapped, m.centre, m.unmatched), (0, 1, 1));
        assert_eq!(m.pose.bones.len(), 1);
        assert_eq!(m.pose.name, "Flap (mirrored)");
        // a pose that names bones that are gone is read as far as it can be
        let mut stale = snapshot(&s, "Old", 1.0);
        stale.bones.push(BoneKeys::new(
            99,
            Channel::new(0.0).with_key(0, 1.0, Interpolation::Linear),
        ));
        assert_eq!(mirror_pose(&s, &stale).pose.bones.len(), 1);
    }
}

#[cfg(test)]
mod library_tests {
    use super::*;
    use glam::Vec2;

    fn rig(names: &[&str], rest: f32) -> Skeleton {
        let mut s = Skeleton::default();
        for (i, name) in names.iter().enumerate() {
            s.add(*name, i.checked_sub(1), Vec2::ZERO, 10.0, rest);
        }
        s
    }

    fn with_pose(mut s: Skeleton, turn: f32) -> Skeleton {
        let at = snapshot(&s, "wave", 0.0);
        let mut pose = at;
        for b in &mut pose.bones {
            let rest = s.bones[b.bone].angle.base;
            b.angle = Channel::new(rest).with_key(0, rest + turn, Interpolation::Linear);
        }
        s.actions.push(pose);
        s
    }

    #[test]
    fn a_kept_pose_lands_on_another_rig_by_name_keeping_the_turn_from_rest() {
        let source = with_pose(rig(&["body", "arm L"], 0.0), 0.5);
        let kept = LibraryPose::keep(&source, 0).unwrap();
        assert!(kept.is_pose());
        // a different rig with other rest angles and an extra bone
        let other = rig(&["Body", "arm.l", "tail"], 1.0);
        let made = kept.onto(&other).unwrap();
        assert_eq!(made.matched, 2);
        for entry in &made.action.bones {
            // rest 1.0 plus the 0.5 turn
            assert!((entry.angle.keys[0].value - 1.5).abs() < 1.0e-6);
        }
    }

    #[test]
    fn what_is_kept_has_no_other_actions_artwork_keys_or_smart_bones() {
        let mut source = with_pose(rig(&["body"], 0.0), 0.2);
        source.actions.push(RigAction::new("smart", Some(0), 10));
        assert!(
            LibraryPose::keep(&source, 1).is_none(),
            "a Smart Bone action stays on its rig"
        );
        assert!(LibraryPose::keep(&source, 9).is_none());
        let kept = LibraryPose::keep(&source, 0).unwrap();
        assert!(kept.rig.actions.is_empty() && kept.rig.controllers.is_empty());
    }

    #[test]
    fn the_library_names_poses_uniquely_removes_and_checks() {
        let source = with_pose(rig(&["body", "arm L"], 0.0), 0.5);
        let mut lib = PoseLibrary::default();
        assert_eq!(lib.add(LibraryPose::keep(&source, 0).unwrap()), Ok(0));
        assert_eq!(lib.add(LibraryPose::keep(&source, 0).unwrap()), Ok(1));
        assert_eq!(lib.poses[0].name(), "wave");
        assert_eq!(lib.poses[1].name(), "wave 2");
        assert!(lib.check().is_ok());
        lib.version = LIBRARY_VERSION + 1;
        assert!(lib.check().unwrap_err().contains("newer"));
        assert!(lib.remove(0) && !lib.remove(5));
        assert_eq!(lib.poses.len(), 1);
    }

    #[test]
    fn a_full_library_refuses_one_more() {
        let source = with_pose(rig(&["body"], 0.0), 0.5);
        let mut lib = PoseLibrary::default();
        for _ in 0..MAX_LIBRARY {
            lib.add(LibraryPose::keep(&source, 0).unwrap()).unwrap();
        }
        assert!(lib.add(LibraryPose::keep(&source, 0).unwrap()).is_err());
    }
}
