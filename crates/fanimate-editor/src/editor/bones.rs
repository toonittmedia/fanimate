//! Rigging: the bone tools, binding artwork to bones, and weight painting.
//!
//! As in Moho, the bone tools work on the selected bone layer. Bones are
//! shown and picked where they are posed on the current frame. Posing a
//! bone always sets keyframes, even on a bone with none yet: a bone angle's
//! unkeyed value is its rest pose, which bound artwork is measured from, so
//! posing must never change it. The Select Bone tool edits the rest pose.

use std::collections::BTreeSet;

use fanimate_core::bones::{self, Skeleton};
use fanimate_core::bones::{MAX_STRETCH, MIN_STRETCH};
use fanimate_core::{Affine2, Bone, LayerId, LayerKind, Shape, Vec2};

use super::{Editor, StatusKind, labelled};

/// The selected bone: its bone layer and index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoneRef {
    pub layer: LayerId,
    pub bone: usize,
}

/// A bone gesture in progress.
pub(super) enum BoneDrag {
    /// Drawing a new bone from its joint; the tip follows the pointer.
    Add { bone: BoneRef },
    /// Editing the rest pose: moving the joint, or the tip.
    Rest { bone: BoneRef, tip: bool },
    /// Posing: the angles when the drag began and as they are now, and
    /// whether only the one bone turns (forward kinematics) or its chain
    /// follows (inverse).
    Pose {
        bone: BoneRef,
        start: Vec<f32>,
        angles: Vec<f32>,
        /// The point of the bone that follows the pointer, in bone space.
        grip: Vec2,
        /// From the pointer to that point, so taking hold moves nothing.
        offset: Vec2,
        /// Where the pointer was last, in bone layer space.
        last: Vec2,
        fk: bool,
    },
    /// Transform Bone: moving, turning or stretching one bone.
    Transform {
        bone: BoneRef,
        part: BonePart,
        offset: Vec2,
        last: Vec2,
        /// The angle gathered so far, not yet limited or snapped.
        angle: f32,
    },
    /// Painting weights for the selected bone.
    Paint { recorded: bool },
    /// Dragging from a bone to the bone that will be its parent. Nothing
    /// changes until the pointer is let go.
    Reparent { bone: BoneRef },
}

/// Which end of a bone Transform Bone has hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BonePart {
    /// The joint: moves the bone (a key on later frames).
    Joint,
    /// The middle: turns it.
    Middle,
    /// The tip: turns it and changes its length (a key on later frames).
    Tip,
}

/// How much of a bone, from the joint, is too near the pivot to steer by.
const PIVOT_SHARE: f32 = 0.25;
/// A pointer closer than this to a joint gives no steady angle.
const PIVOT_RADIUS: f32 = 1.0;

/// The turn from `from` to `to` about `pivot`, the short way round.
fn turned(pivot: Vec2, from: Vec2, to: Vec2) -> Option<f32> {
    let (a, b) = (from - pivot, to - pivot);
    if a.length() < PIVOT_RADIUS || b.length() < PIVOT_RADIUS {
        return None;
    }
    Some(a.angle_to(b)).filter(|t| t.is_finite())
}

impl Editor {
    /// The bone layer the bone tools work on: the selected one.
    pub fn bone_layer(&self) -> Option<LayerId> {
        let id = self.primary()?;
        matches!(self.doc.find(id)?.kind, LayerKind::Bone { .. }).then_some(id)
    }

    pub fn skeleton(&self, layer: LayerId) -> Option<&Skeleton> {
        match &self.doc.find(layer)?.kind {
            LayerKind::Bone { skeleton, .. } => Some(skeleton),
            _ => None,
        }
    }

    fn skeleton_mut(&mut self, layer: LayerId) -> Option<&mut Skeleton> {
        match &mut self.doc.find_mut(layer)?.kind {
            LayerKind::Bone { skeleton, .. } => Some(skeleton),
            _ => None,
        }
    }

    /// The selected bone, if it still exists.
    pub fn selected_bone(&self) -> Option<BoneRef> {
        let b = self.bone?;
        (self.skeleton(b.layer)?.bones.len() > b.bone).then_some(b)
    }

    /// A bone, for the Properties panel.
    pub fn bone(&self, b: BoneRef) -> Option<&Bone> {
        self.skeleton(b.layer)?.bones.get(b.bone)
    }

    /// Change a bone's settings. Does not checkpoint; callers checkpoint
    /// once per gesture.
    pub fn edit_bone(&mut self, b: BoneRef, f: impl FnOnce(&mut Bone)) {
        if let Some(bone) = self.skeleton_mut(b.layer).and_then(|s| s.bones.get_mut(b.bone)) {
            f(bone);
            self.dirty = true;
        }
    }

    /// Every bone of `layer` in tree order (a bone, then its children), as
    /// (index, depth). Roots and siblings keep the order they have in the
    /// skeleton.
    pub fn bone_rows(&self, layer: LayerId) -> Vec<(usize, usize)> {
        let Some(sk) = self.skeleton(layer) else {
            return Vec::new();
        };
        let n = sk.bones.len();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut roots = Vec::new();
        for (i, bone) in sk.bones.iter().enumerate() {
            match bone.parent.filter(|p| *p < n && *p != i) {
                Some(p) => children[p].push(i),
                None => roots.push(i),
            }
        }
        let mut rows = Vec::with_capacity(n);
        let mut stack: Vec<(usize, usize)> = roots.into_iter().rev().map(|i| (i, 0)).collect();
        while let Some((i, depth)) = stack.pop() {
            rows.push((i, depth));
            stack.extend(children[i].iter().rev().map(|c| (*c, depth + 1)));
        }
        rows
    }

    /// The bones under bone `b`, at any depth (not `b` itself).
    pub fn bone_descendants(&self, b: BoneRef) -> Vec<usize> {
        let Some(sk) = self.skeleton(b.layer) else {
            return Vec::new();
        };
        let mut found = vec![b.bone];
        // parents come before children, so one pass finds them all
        for (i, bone) in sk.bones.iter().enumerate() {
            if bone.parent.is_some_and(|p| found.contains(&p)) {
                found.push(i);
            }
        }
        found.remove(0);
        found
    }

    /// The bones `b` could be given as a parent: any bone but itself and the
    /// bones below it (that would make a loop), and not the one it already has.
    pub fn parent_choices(&self, b: BoneRef) -> Vec<usize> {
        let Some(sk) = self.skeleton(b.layer) else {
            return Vec::new();
        };
        let below = self.bone_descendants(b);
        let current = sk.bones.get(b.bone).and_then(|bone| bone.parent);
        (0..sk.bones.len())
            .filter(|i| *i != b.bone && !below.contains(i) && Some(*i) != current)
            .collect()
    }

    /// Set the parent of bone `b` to `new_parent` (or to none, making it a
    /// root). Refuses a loop (a bone cannot sit under itself or its own
    /// children). The bone stays where it is in the rest pose: its joint and
    /// angle are re-measured from the new parent, and its keys turn by the
    /// same amount. The skeleton keeps parents ahead of children, so the bone
    /// and the bones below it move to just after a parent that came later.
    /// One undo step.
    pub fn set_bone_parent(&mut self, b: BoneRef, new_parent: Option<usize>) -> bool {
        let Some(sk) = self.skeleton(b.layer) else {
            return false;
        };
        let Some(bone) = sk.bones.get(b.bone) else {
            return false;
        };
        if bone.parent == new_parent {
            return false;
        }
        if let Some(np) = new_parent
            && (np >= sk.bones.len() || np == b.bone || self.bone_descendants(b).contains(&np))
        {
            return false;
        }
        let mut rest = Vec::new();
        sk.rest_pose(&mut rest);
        let parent_world = new_parent.map_or(Affine2::IDENTITY, |p| rest[p]);
        let local = parent_world.inverse() * rest[b.bone];
        let angle = local.matrix2.x_axis.y.atan2(local.matrix2.x_axis.x);
        if !angle.is_finite() || !local.translation.is_finite() {
            return false;
        }
        let name = bone.name.clone();
        let turn = angle - bone.angle.base;
        let id = bone.id;

        self.checkpoint("Reparent bone");
        if let Some(skeleton) = self.skeleton_mut(b.layer) {
            skeleton.turn_remembered(id, turn);
        }
        if let Some(bone) = self.skeleton_mut(b.layer).and_then(|s| s.bones.get_mut(b.bone)) {
            bone.parent = new_parent;
            bone.origin = local.translation;
            bone.angle.base = angle;
            for key in &mut bone.angle.keys {
                key.value += turn;
            }
            // moves are in the parent's space, which turned by the same
            for key in &mut bone.shift.keys {
                key.value = Vec2::from_angle(turn).rotate(key.value);
            }
            if let Some([lo, hi]) = &mut bone.limits {
                *lo += turn;
                *hi += turn;
            }
        }
        // a parent that comes later in the list has to come first
        if let Some(np) = new_parent
            && np > b.bone
        {
            let mut moving = self.bone_descendants(b);
            moving.insert(0, b.bone);
            let mut order: Vec<usize> = (0..self.skeleton(b.layer).map_or(0, |s| s.bones.len()))
                .filter(|i| !moving.contains(i))
                .collect();
            let after = order.iter().position(|i| *i == np).map_or(order.len(), |p| p + 1);
            order.splice(after..after, moving);
            self.permute_bones(b.layer, &order);
        }
        self.dirty = true;
        let shown = match new_parent.and_then(|p| {
            self.bone(BoneRef {
                layer: b.layer,
                bone: p,
            })
        }) {
            Some(parent) => format!("\"{name}\" is now a child of \"{}\"", parent.name),
            None => format!("\"{name}\" no longer has a parent"),
        };
        self.set_status(StatusKind::Info, shown);
        true
    }

    /// Move bone at `from` to index `to` within its layer's skeleton, shifting
    /// all parent indices accordingly. Does nothing if `from == to`, out of
    /// range, or the bone would come before its parent (or a child before
    /// it). One undo step.
    pub fn reorder_bone(&mut self, layer: LayerId, from: usize, to: usize) {
        let Some(n) = self.skeleton(layer).map(|s| s.bones.len()) else {
            return;
        };
        if from == to || from >= n || to >= n {
            return;
        }
        let mut order: Vec<usize> = (0..n).collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        if !self.skeleton(layer).is_some_and(|s| parents_first(s, &order)) {
            return;
        }
        self.checkpoint("Reorder bone");
        self.permute_bones(layer, &order);
    }

    /// Put the bones of `layer` in a new order: `order[new] = old`. Parent
    /// numbers, actions, bound artwork and the selected bone follow. The
    /// order must keep every parent ahead of its children.
    fn permute_bones(&mut self, layer: LayerId, order: &[usize]) {
        let Some(skeleton) = self.skeleton_mut(layer) else {
            return;
        };
        let n = skeleton.bones.len();
        if order.len() != n || !parents_first(skeleton, order) {
            return;
        }
        // where each old bone went
        let mut map: Vec<Option<usize>> = vec![None; n];
        for (new, &old) in order.iter().enumerate() {
            map[old] = Some(new);
        }
        let mut slots: Vec<Option<Bone>> = std::mem::take(&mut skeleton.bones)
            .into_iter()
            .map(Some)
            .collect();
        skeleton.bones = order.iter().filter_map(|&old| slots[old].take()).collect();
        for b in &mut skeleton.bones {
            b.parent = b.parent.and_then(|p| map.get(p).copied().flatten());
        }
        skeleton.actions.retain_mut(|a| a.renumber(&map));
        if let Some(layer_node) = self.doc.find_mut(layer)
            && let LayerKind::Bone { children, .. } = &mut layer_node.kind
        {
            children.iter_mut().for_each(|c| renumber_bones(c, &map));
        }
        if let Some(sel) = &mut self.bone
            && sel.layer == layer
            && let Some(Some(new_i)) = map.get(sel.bone)
        {
            sel.bone = *new_i;
        }
        self.dirty = true;
    }

    /// Each bone of `layer` as posed now: (index, joint, tip) in document
    /// space.
    pub fn bone_positions(&self, layer: LayerId) -> Vec<(usize, Vec2, Vec2)> {
        let Some(skeleton) = self.skeleton(layer) else {
            return Vec::new();
        };
        let world = self.world(layer);
        let mut poses = Vec::new();
        skeleton.pose(self.current_frame() as f32, &mut poses);
        (0..skeleton.bones.len())
            .map(|i| {
                let joint = world.transform_point2(poses[i].transform_point2(Vec2::ZERO));
                (
                    i,
                    joint,
                    world.transform_point2(skeleton.tip_at(&poses, i, self.current_frame() as f32)),
                )
            })
            .collect()
    }

    /// The bone of the bone layer nearest `p` (document space), within
    /// `tolerance`.
    pub fn bone_at(&self, p: Vec2, tolerance: f32) -> Option<BoneRef> {
        let layer = self.bone_layer()?;
        self.bone_positions(layer)
            .into_iter()
            .map(|(i, a, b)| (i, segment_distance(p, a, b)))
            .filter(|(_, d)| *d <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(bone, _)| BoneRef { layer, bone })
    }

    pub fn select_bone(&mut self, bone: Option<BoneRef>) {
        self.bone = bone;
    }

    /// Document space to the bone layer's space, now.
    fn to_rig(&self, layer: LayerId) -> Affine2 {
        self.world(layer).inverse()
    }

    // ------------------------------------------------------------------
    // Add Bone

    /// Add Bone, drag start at `at`: a new bone there, child of the selected
    /// bone, with no length yet. With no bone layer selected, a new one is
    /// made. One undo step with the drag.
    pub fn begin_add_bone(&mut self, at: Vec2) -> bool {
        if !at.is_finite() {
            return false;
        }
        self.checkpoint("Add bone");
        let layer = match self.bone_layer() {
            Some(l) => l,
            None => {
                let name = self.unused_name("Bones");
                let new = labelled(self.doc.new_layer(
                    name,
                    LayerKind::Bone {
                        skeleton: Skeleton::default(),
                        children: vec![],
                    },
                ));
                let id = new.id;
                let (parent, index) = self.insertion_point();
                self.doc.insert(parent, index, new);
                self.selection = vec![id];
                self.bone = None;
                id
            }
        };
        let local = self.to_rig(layer).transform_point2(at);
        if !local.is_finite() {
            return false;
        }
        let parent = self.selected_bone().filter(|b| b.layer == layer).map(|b| b.bone);
        let frame = self.current_frame() as f32;
        let Some(skeleton) = self.skeleton_mut(layer) else {
            return false;
        };
        let mut poses = Vec::new();
        skeleton.pose(frame, &mut poses);
        let parent_world = parent.map_or(Affine2::IDENTITY, |p| poses[p]);
        let mut origin = parent_world.inverse().transform_point2(local);
        // the joint is kept in its parent's unstretched length
        origin.x /= parent.map_or(1.0, |p| skeleton.bones[p].stretch_at(frame));
        let n = skeleton.bones.len() + 1;
        let index = skeleton.add(format!("Bone {n}"), parent, origin, 0.0, 0.0);
        let bone = BoneRef { layer, bone: index };
        self.bone = Some(bone);
        self.bone_drag = Some(BoneDrag::Add { bone });
        true
    }

    // ------------------------------------------------------------------
    // Reparent Bone

    /// Reparent Bone, drag start at `at`: pick the bone under it, the one
    /// that will get a new parent. Nothing changes until it is let go.
    pub fn begin_reparent(&mut self, at: Vec2, tolerance: f32) -> bool {
        let Some(bone) = self.bone_at(at, tolerance) else {
            return false;
        };
        self.bone = Some(bone);
        self.bone_drag = Some(BoneDrag::Reparent { bone });
        true
    }

    /// The bone being dragged to a new parent, if a Reparent Bone drag is on.
    pub fn reparenting(&self) -> Option<BoneRef> {
        match self.bone_drag {
            Some(BoneDrag::Reparent { bone }) => Some(bone),
            _ => None,
        }
    }

    /// The bone that would become the parent if the pointer were let go at
    /// `at`: the nearest bone within `tolerance` that is a valid choice (not
    /// the dragged bone, nor one below it, nor its parent already).
    pub fn reparent_target(&self, at: Vec2, tolerance: f32) -> Option<usize> {
        let bone = self.reparenting()?;
        let choices = self.parent_choices(bone);
        self.bone_positions(bone.layer)
            .into_iter()
            .filter(|(i, _, _)| choices.contains(i))
            .map(|(i, a, b)| (i, segment_distance(at, a, b)))
            .filter(|(_, d)| *d <= tolerance)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Let go of a Reparent Bone drag at `at`, as in Moho: over a bone, that
    /// bone becomes the parent; over empty space the bone is left with no
    /// parent. Returns whether the rig changed.
    pub fn finish_reparent(&mut self, at: Vec2, tolerance: f32) -> bool {
        let Some(bone) = self.reparenting() else {
            return false;
        };
        let target = self.reparent_target(at, tolerance);
        let over_a_bone = self.bone_at(at, tolerance).is_some();
        self.bone_drag = None;
        match target {
            Some(parent) => self.set_bone_parent(bone, Some(parent)),
            // let go on the bone itself, one below it, or its parent already:
            // not a parent to give, so nothing changes (a wobble is not a drag
            // to empty space)
            None if over_a_bone => {
                self.set_status(
                    StatusKind::Info,
                    "That bone cannot be its parent. Nothing changed",
                );
                false
            }
            None => {
                let changed = self.set_bone_parent(bone, None);
                if !changed {
                    self.set_status(
                        StatusKind::Info,
                        "Drop it on a bone to make that bone its parent, or on empty space for no parent",
                    );
                }
                changed
            }
        }
    }

    // ------------------------------------------------------------------
    // Select Bone: the rest pose

    /// Select Bone, drag start at `at`: grab the selected bone's tip (to
    /// change its length and rest angle) or joint (to move it). Returns
    /// false when neither is within `tolerance`.
    pub fn begin_bone_edit(&mut self, at: Vec2, tolerance: f32) -> bool {
        let Some(bone) = self.selected_bone() else {
            return false;
        };
        let Some(&(_, joint, tip)) = self.bone_positions(bone.layer).get(bone.bone) else {
            return false;
        };
        let on_tip = tip.distance(at) <= tolerance;
        if !on_tip && joint.distance(at) > tolerance {
            return false;
        }
        self.checkpoint("Edit bone");
        self.bone_drag = Some(BoneDrag::Rest { bone, tip: on_tip });
        true
    }

    // ------------------------------------------------------------------
    // Manipulate Bones: posing

    /// Manipulate Bones, drag start at `at` on a bone: select it and start
    /// posing. `fk` turns only that bone.
    pub fn begin_pose(&mut self, at: Vec2, tolerance: f32, fk: bool) -> bool {
        let Some(bone) = self.bone_at(at, tolerance) else {
            return false;
        };
        let grab = self.to_rig(bone.layer).transform_point2(at);
        let frame = self.current_frame() as f32;
        let Some(skeleton) = self.skeleton(bone.layer) else {
            return false;
        };
        let mut start = Vec::new();
        skeleton.angles(frame, &mut start);
        let mut poses = Vec::new();
        skeleton.pose_from_at(&start, frame, &mut poses);
        let taken = &skeleton.bones[bone.bone];
        let length = taken.length * taken.stretch_at(frame);
        // the point taken hold of, but never one close to the joint, where a
        // small move of the pointer would swing the bone wildly
        let mut grip = poses[bone.bone].inverse().transform_point2(grab);
        grip.x = grip.x.clamp(length * PIVOT_SHARE, length.max(0.0));
        let offset = poses[bone.bone].transform_point2(grip) - grab;
        if !grip.is_finite() || !offset.is_finite() {
            return false;
        }
        self.checkpoint("Pose bones");
        self.bone = Some(bone);
        self.bone_drag = Some(BoneDrag::Pose {
            bone,
            angles: start.clone(),
            start,
            grip,
            offset,
            last: grab,
            fk,
        });
        true
    }

    // ------------------------------------------------------------------
    // Transform Bone

    /// The bone Transform Bone would take hold of at `at`, and by which part.
    /// The selected bone wins where bones meet, so what is chosen stays chosen.
    pub fn transform_bone_at(&self, at: Vec2, tolerance: f32) -> Option<(BoneRef, BonePart)> {
        let layer = self.bone_layer()?;
        let positions = self.bone_positions(layer);
        let selected = self.selected_bone().filter(|b| {
            b.layer == layer
                && positions
                    .get(b.bone)
                    .is_some_and(|&(_, a, z)| segment_distance(at, a, z) <= tolerance)
        });
        let bone = selected.or_else(|| self.bone_at(at, tolerance))?;
        let &(_, joint, tip) = positions.get(bone.bone)?;
        // on a short bone the two ends overlap: the nearer one is meant
        let (to_joint, to_tip) = (joint.distance(at), tip.distance(at));
        let reach = tolerance.min(joint.distance(tip) / 3.0).max(tolerance / 2.0);
        let part = if to_joint <= reach && to_joint <= to_tip {
            BonePart::Joint
        } else if to_tip <= reach {
            BonePart::Tip
        } else {
            BonePart::Middle
        };
        Some((bone, part))
    }

    /// Whether an edit here changes the rest pose (how the rig is built)
    /// rather than keying a pose.
    pub fn on_rest_frame(&self) -> bool {
        self.current_frame() <= fanimate_core::REST_FRAME && self.doc.action_edit.is_none()
    }

    /// Transform Bone, drag start at `at`: select the bone and take hold.
    /// The joint moves it, the rest of it turns it, and the tip changes its
    /// length too. On frame 0 that is how the rig is built; on any later
    /// frame it keys the pose.
    pub fn begin_transform_bone(&mut self, at: Vec2, tolerance: f32) -> bool {
        let Some((bone, part)) = self.transform_bone_at(at, tolerance) else {
            return false;
        };
        self.bone = Some(bone);
        let Some(&(_, joint, tip)) = self.bone_positions(bone.layer).get(bone.bone) else {
            return false;
        };
        let to_rig = self.to_rig(bone.layer);
        let grab = to_rig.transform_point2(at);
        let held = match part {
            BonePart::Joint => joint,
            BonePart::Tip => tip,
            BonePart::Middle => at,
        };
        let offset = to_rig.transform_point2(held) - grab;
        let angle = self.bone_angle(bone).unwrap_or(0.0);
        if !offset.is_finite() || !angle.is_finite() {
            return false;
        }
        self.checkpoint("Transform bone");
        self.bone_drag = Some(BoneDrag::Transform {
            bone,
            part,
            offset,
            last: grab,
            angle,
        });
        true
    }

    /// Continue a Transform Bone drag with the pointer at `to`. `snap` is
    /// the angle step (degrees) when the angle is held to steps.
    pub fn drag_transform_bone(&mut self, to: Vec2, snap: Option<f32>) {
        let Some(BoneDrag::Transform {
            bone,
            part,
            offset,
            mut last,
            mut angle,
        }) = self.bone_drag.take()
        else {
            return;
        };
        let now = self.to_rig(bone.layer).transform_point2(to);
        let held = |angle: f32| snap.map_or(angle, |step| crate::snap::snap_angle(angle, step));
        if now.is_finite() {
            match part {
                BonePart::Joint => {
                    if let Some(parent) = self.bone_parent_world(bone) {
                        let mut to = parent.inverse().transform_point2(now + offset);
                        to.x /= self.parent_stretch(bone);
                        self.set_bone_origin(bone, to);
                    }
                    last = now;
                }
                BonePart::Tip => {
                    let parent = self.bone_parent_world(bone);
                    let joint = self
                        .bone_positions(bone.layer)
                        .get(bone.bone)
                        .map(|p| self.to_rig(bone.layer).transform_point2(p.1));
                    if let (Some(parent), Some(joint)) = (parent, joint) {
                        let back = parent.inverse();
                        let v = back.transform_point2(now + offset) - back.transform_point2(joint);
                        if v.is_finite() && v.length() >= PIVOT_RADIUS {
                            // the short way from where it was, so the angle
                            // never comes back a whole turn away
                            angle += Vec2::from_angle(angle).angle_to(v);
                            self.set_bone_length(bone, v.length());
                            self.set_bone_angle_now(bone, held(angle));
                        }
                    }
                    last = now;
                }
                BonePart::Middle => {
                    let joint = self
                        .bone_positions(bone.layer)
                        .get(bone.bone)
                        .map(|p| self.to_rig(bone.layer).transform_point2(p.1));
                    if let Some(turn) = joint.and_then(|j| turned(j, last, now)) {
                        angle += turn;
                        last = now;
                        self.set_bone_angle_now(bone, held(angle));
                    }
                }
            }
        }
        self.bone_drag = Some(BoneDrag::Transform {
            bone,
            part,
            offset,
            last,
            angle,
        });
    }

    /// The pose of the parent of `b` in bone layer space, now.
    fn bone_parent_world(&self, b: BoneRef) -> Option<Affine2> {
        let skeleton = self.skeleton(b.layer)?;
        let mut poses = Vec::new();
        skeleton.pose(self.current_frame() as f32, &mut poses);
        (b.bone < poses.len()).then(|| poses_parent(skeleton, &poses, b.bone).unwrap_or(Affine2::IDENTITY))
    }

    /// The angle of `b` on the current frame, from its parent, in radians.
    pub fn bone_angle(&self, b: BoneRef) -> Option<f32> {
        let bone = self.bone(b)?;
        Some(bone.clamp(bone.angle.sample(self.current_frame() as f32)))
    }

    /// How much the parent of `b` is stretched on the current frame.
    fn parent_stretch(&self, b: BoneRef) -> f32 {
        let frame = self.current_frame() as f32;
        self.skeleton(b.layer)
            .and_then(|s| Some(s.bones.get(s.bones.get(b.bone)?.parent?)?.stretch_at(frame)))
            .unwrap_or(1.0)
    }

    /// Where the joint of `b` is on the current frame, from its parent.
    pub fn bone_place(&self, b: BoneRef) -> Option<Vec2> {
        let bone = self.bone(b)?;
        Some(bone.origin + bone.shift_at(self.current_frame() as f32))
    }

    /// How long `b` is on the current frame.
    pub fn bone_length(&self, b: BoneRef) -> Option<f32> {
        let bone = self.bone(b)?;
        Some(bone.length * bone.stretch_at(self.current_frame() as f32))
    }

    /// Put the joint of `b` at `place`, measured from its parent: where it is
    /// built on frame 0, a movement key on any later frame. Does not
    /// checkpoint.
    pub fn set_bone_origin(&mut self, b: BoneRef, place: Vec2) {
        let Some(now) = self.bone_place(b) else {
            return;
        };
        if !place.is_finite() || place.distance(now) <= 1e-4 {
            return;
        }
        let rest = self.on_rest_frame();
        let frame = self.current_frame();
        let keying = self.keying();
        self.edit_bone(b, |bone| {
            if rest {
                bone.origin = place - bone.shift_at(frame as f32);
            } else if frame > keying.base {
                bone.shift.write(frame, place - bone.origin, keying);
            } else {
                // movement without keys is always none
                bone.shift.set_key(frame, place - bone.origin, keying.interp);
            }
        });
    }

    /// Make `b` `length` long: its built length on frame 0, a stretch key on
    /// any later frame. Does not checkpoint.
    pub fn set_bone_length(&mut self, b: BoneRef, length: f32) {
        let Some(now) = self.bone_length(b) else {
            return;
        };
        if !length.is_finite() || length < PIVOT_RADIUS || (length - now).abs() <= 1e-4 {
            return;
        }
        let rest = self.on_rest_frame();
        let frame = self.current_frame();
        let keying = self.keying();
        self.edit_bone(b, |bone| {
            if rest {
                bone.length = length / bone.stretch_at(frame as f32);
                return;
            }
            // a bone built with no length has nothing to stretch
            if bone.length < 1e-4 {
                return;
            }
            let by = (length / bone.length).clamp(MIN_STRETCH, MAX_STRETCH);
            if frame > keying.base {
                bone.stretch.write(frame, by, keying);
            } else {
                bone.stretch.set_key(frame, by, keying.interp);
            }
        });
    }

    /// Turn `b` to `angle` from its parent, within its limits: the rest angle
    /// on frame 0, a key on any later frame. Does not checkpoint.
    pub fn set_bone_angle_now(&mut self, b: BoneRef, angle: f32) {
        if !angle.is_finite() {
            return;
        }
        let rest = self.on_rest_frame();
        let frame = self.current_frame();
        let keying = self.keying();
        self.edit_bone(b, |bone| {
            if rest {
                refit(bone, angle, frame);
            } else {
                bone.angle.write(frame, bone.clamp(angle), keying);
            }
        });
    }

    /// Continue the bone gesture with the pointer at `to` (document space).
    pub fn drag_bone(&mut self, to: Vec2) {
        if matches!(self.bone_drag, Some(BoneDrag::Transform { .. })) {
            return self.drag_transform_bone(to, None);
        }
        let Some(mut drag) = self.bone_drag.take() else {
            return;
        };
        match &mut drag {
            BoneDrag::Add { bone } | BoneDrag::Rest { bone, tip: true } => self.set_tip(*bone, to),
            BoneDrag::Rest { bone, tip: false } => self.set_joint(*bone, to),
            BoneDrag::Pose {
                bone,
                start,
                angles,
                grip,
                offset,
                last,
                fk,
            } => self.pose(*bone, start, angles, *grip, *offset, last, to, *fk),
            BoneDrag::Transform { .. } | BoneDrag::Paint { .. } | BoneDrag::Reparent { .. } => {}
        }
        self.bone_drag = Some(drag);
    }

    /// End the bone gesture. A new bone left with no length is removed.
    pub fn end_bone_drag(&mut self) {
        if matches!(self.bone_drag, Some(BoneDrag::Pose { .. }))
            && let Some(bone) = self.bone
        {
            self.warn_bone_in_block(bone);
        }
        if let Some(BoneDrag::Add { bone }) = self.bone_drag.take()
            && self.bone(bone).is_some_and(|b| b.length < 0.5)
        {
            self.remove_bone(bone);
            self.bone = bone_parent(self, bone);
        }
    }

    pub fn is_dragging_bone(&self) -> bool {
        self.bone_drag.is_some()
    }

    /// During an AddBone drag, the joint (origin) of the bone being drawn,
    /// in document space. Used for angle snapping.
    pub fn bone_drag_joint(&self) -> Option<Vec2> {
        if let Some(BoneDrag::Add { bone }) = self.bone_drag {
            let positions = self.bone_positions(bone.layer);
            positions
                .into_iter()
                .find(|(i, _, _)| *i == bone.bone)
                .map(|(_, joint, _)| joint)
        } else {
            None
        }
    }

    /// Point bone `b`'s tip at `to`: length and rest angle.
    fn set_tip(&mut self, b: BoneRef, to: Vec2) {
        let local = self.to_rig(b.layer).transform_point2(to);
        let frame = self.current_frame() as f32;
        let Some(skeleton) = self.skeleton_mut(b.layer) else {
            return;
        };
        let mut poses = Vec::new();
        skeleton.pose(frame, &mut poses);
        if b.bone >= poses.len() {
            return;
        }
        // in the bone's parent space, where its origin and angle are
        let parent = poses_parent(skeleton, &poses, b.bone).unwrap_or(Affine2::IDENTITY);
        let back = parent.inverse();
        let v =
            back.transform_point2(local) - back.transform_point2(poses[b.bone].transform_point2(Vec2::ZERO));
        if !v.is_finite() || v.length() < 1e-4 {
            return;
        }
        let bone = &mut skeleton.bones[b.bone];
        bone.length = v.length() / bone.stretch_at(frame);
        refit(bone, v.to_angle(), frame as i32);
        self.dirty = true;
    }

    fn set_joint(&mut self, b: BoneRef, to: Vec2) {
        let local = self.to_rig(b.layer).transform_point2(to);
        let frame = self.current_frame() as f32;
        let Some(skeleton) = self.skeleton_mut(b.layer) else {
            return;
        };
        let mut poses = Vec::new();
        skeleton.pose(frame, &mut poses);
        let parent = poses_parent(skeleton, &poses, b.bone).unwrap_or(Affine2::IDENTITY);
        let mut origin = parent.inverse().transform_point2(local);
        let above = skeleton.bones.get(b.bone).and_then(|bone| bone.parent);
        origin.x /= above.map_or(1.0, |p| skeleton.bones[p].stretch_at(frame));
        if origin.is_finite() {
            origin -= skeleton.bones[b.bone].shift_at(frame);
            skeleton.bones[b.bone].origin = origin;
            self.dirty = true;
        }
    }

    /// One step of posing. It carries on from the pose of the step before, so
    /// the limb does not jump between two answers as the pointer moves.
    #[allow(clippy::too_many_arguments)]
    fn pose(
        &mut self,
        b: BoneRef,
        start: &[f32],
        angles: &mut [f32],
        grip: Vec2,
        offset: Vec2,
        last: &mut Vec2,
        to: Vec2,
        fk: bool,
    ) {
        let local = self.to_rig(b.layer).transform_point2(to);
        if !local.is_finite() {
            return;
        }
        let frame = self.current_frame();
        let keying = self.keying();
        let Some(skeleton) = self.skeleton_mut(b.layer) else {
            return;
        };
        if fk {
            let mut poses = Vec::new();
            skeleton.pose_from_at(start, frame as f32, &mut poses);
            let joint = poses[b.bone].transform_point2(Vec2::ZERO);
            if let Some(turn) = turned(joint, *last, local) {
                // gathered unlimited, so coming back off a limit is exact
                angles[b.bone] += turn;
                *last = local;
            }
        } else {
            skeleton.solve_ik_at(angles, frame as f32, b.bone, grip, local + offset);
            *last = local;
        }
        for (i, bone) in skeleton.bones.iter_mut().enumerate() {
            let angle = bone.clamp(angles[i]);
            if (angle - start[i]).abs() <= 1e-6 && !bone.angle.keys.iter().any(|k| k.frame == frame) {
                continue;
            }
            if frame > keying.base {
                // seeds a key on frame 0, so the earlier frames stay put
                bone.angle.write(frame, angle, keying);
            } else {
                // never the rest angle: bound artwork is measured from it
                bone.angle.set_key(frame, angle, keying.interp);
            }
        }
        self.dirty = true;
    }

    /// Remove a bone: its children join its parent, and artwork bound to
    /// it is released. Smart Bone actions it drove are removed too.
    pub(super) fn remove_bone(&mut self, b: BoneRef) {
        let Some(skeleton) = self.skeleton_mut(b.layer) else {
            return;
        };
        let map = skeleton.remove(b.bone);
        if let Some(layer) = self.doc.find_mut(b.layer) {
            renumber_bones(layer, &map);
        }
    }

    /// Delete the selected bone, as one undo step.
    pub(super) fn delete_selected_bone(&mut self) -> bool {
        let Some(b) = self.selected_bone() else {
            return false;
        };
        let name = self.bone(b).map(|b| b.name.clone()).unwrap_or_default();
        self.checkpoint("Delete bone");
        self.bone = bone_parent(self, b);
        self.remove_bone(b);
        self.set_status(StatusKind::Info, format!("Deleted bone \"{name}\""));
        true
    }

    /// Delete bone `b`, as one undo step: its children join its parent and
    /// artwork bound to it is released.
    pub fn delete_bone(&mut self, b: BoneRef) {
        if self.bone(b).is_none() {
            return;
        }
        self.checkpoint("Delete bone");
        // the indices after it change, so no selection is kept
        self.bone = None;
        self.remove_bone(b);
    }

    /// Put the tip of bone `b` at `target` (the rig's space) on `frame` by
    /// inverse kinematics, as dragging it does: the chain stops at a pinned
    /// or branching bone and limits hold. Every bone of the chain is keyed by
    /// the keying rule (on the first frame with a key, never the rest angle,
    /// which bound artwork is measured from). Returns where the tip got to
    /// and the chain's angles. Does not checkpoint.
    pub fn reach_bone(&mut self, b: BoneRef, target: Vec2, frame: i32) -> Option<(Vec2, Vec<(usize, f32)>)> {
        let keying = self.keying();
        let at = frame as f32;
        let skeleton = self.skeleton_mut(b.layer)?;
        let bone = skeleton.bones.get(b.bone)?;
        let grip = Vec2::new(bone.length * bone.stretch_at(at), 0.0);
        let mut angles = Vec::new();
        skeleton.angles(at, &mut angles);
        // a second go gets closer when the first had far to travel
        for _ in 0..2 {
            skeleton.solve_ik_at(&mut angles, at, b.bone, grip, target);
        }
        let turned: Vec<(usize, f32)> = skeleton.chain(b.bone).iter().map(|&i| (i, angles[i])).collect();
        for &(i, angle) in &turned {
            let channel = &mut skeleton.bones[i].angle;
            if frame > keying.base {
                channel.write(frame, angle, keying);
            } else {
                channel.set_key(frame, angle, keying.interp);
            }
        }
        let mut poses = Vec::new();
        skeleton.pose_from_at(&angles, at, &mut poses);
        let tip = skeleton.tip_at(&poses, b.bone, at);
        self.dirty = true;
        Some((tip, turned))
    }

    // ------------------------------------------------------------------
    // Binding

    /// The shapes a bind command acts on: those with selected points, or
    /// every shape of the selected vector layers. With the bone layer
    /// enclosing each.
    fn bind_targets(&self) -> Vec<(LayerId, LayerId, Vec<usize>)> {
        let mut out = Vec::new();
        let with_points: BTreeSet<(LayerId, usize)> =
            self.points.iter().map(|p| (p.layer, p.shape)).collect();
        for &id in &self.selection {
            let Some(shapes) = self.layer_shapes(id) else {
                continue;
            };
            let Some(rig) = self.enclosing_rig(id) else {
                continue;
            };
            let picked: Vec<usize> = if with_points.iter().any(|(l, _)| *l == id) {
                with_points
                    .iter()
                    .filter(|(l, _)| *l == id)
                    .map(|(_, s)| *s)
                    .collect()
            } else {
                (0..shapes.len()).collect()
            };
            out.push((id, rig, picked));
        }
        out
    }

    /// Selected image layers inside a bone layer, with that bone layer.
    fn image_targets(&self) -> Vec<(LayerId, LayerId)> {
        self.selection
            .iter()
            .filter(|id| matches!(self.doc.find(**id).map(|l| &l.kind), Some(LayerKind::Image(_))))
            .filter_map(|id| Some((*id, self.enclosing_rig(*id)?)))
            .collect()
    }

    fn image_mut(&mut self, id: LayerId) -> Option<&mut fanimate_core::Image> {
        match &mut self.doc.find_mut(id)?.kind {
            LayerKind::Image(img) => Some(img),
            _ => None,
        }
    }

    /// The nearest bone layer around `id`.
    pub fn enclosing_rig(&self, id: LayerId) -> Option<LayerId> {
        let mut current = self.doc.locate(id).and_then(|(p, _)| p);
        while let Some(c) = current {
            if matches!(self.doc.find(c)?.kind, LayerKind::Bone { .. }) {
                return Some(c);
            }
            current = self.doc.locate(c).and_then(|(p, _)| p);
        }
        None
    }

    /// The transform from layer `id`'s space to its bone layer's space,
    /// now. Bound points are stored as they would be in the rest pose.
    fn layer_to_rig(&self, id: LayerId, rig: LayerId) -> Affine2 {
        self.world(rig).inverse() * self.world(id)
    }

    /// Bind the target shapes rigidly to the selected bone. They stay where
    /// they are on screen.
    pub(super) fn bind_to_bone(&mut self) -> bool {
        let Some(bone) = self.selected_bone() else {
            self.set_status(StatusKind::Info, "Select a bone first, with the Select Bone tool");
            return false;
        };
        let targets: Vec<_> = self
            .bind_targets()
            .into_iter()
            .filter(|t| t.1 == bone.layer)
            .collect();
        let images: Vec<LayerId> = self
            .image_targets()
            .into_iter()
            .filter(|t| t.1 == bone.layer)
            .map(|t| t.0)
            .collect();
        if targets.is_empty() && images.is_empty() {
            self.set_status(
                StatusKind::Info,
                "Select a vector or image layer inside the bone layer, or points on its shapes",
            );
            return false;
        }
        let frame = self.current_frame() as f32;
        let Some(skeleton) = self.skeleton(bone.layer) else {
            return false;
        };
        let (mut pose, mut rest) = (Vec::new(), Vec::new());
        skeleton.pose(frame, &mut pose);
        skeleton.rest_pose(&mut rest);
        let stretch = skeleton.bones[bone.bone].stretch_at(frame);
        let skin = Skeleton::skin(pose[bone.bone], rest[bone.bone], stretch);
        let moves: Vec<(LayerId, Vec<usize>, Affine2)> = targets
            .into_iter()
            .map(|(id, rig, shapes)| {
                let rel = self.layer_to_rig(id, rig);
                // stored so the bone's movement puts them where they are now
                (id, shapes, rel.inverse() * skin.inverse() * rel)
            })
            .collect();
        self.checkpoint("Bind to bone");
        // pictures cannot be re-drawn in the rest pose, so they bind as
        // they are in it
        for id in images {
            if let Some(img) = self.image_mut(id) {
                img.bone = Some(bone.bone);
                img.skin = None;
            }
        }
        let mut n = 0;
        for (id, shapes, to_rest) in moves {
            for_shapes(self, id, &shapes, |s| {
                if to_rest.is_finite() {
                    let mut path = s.path.clone();
                    path.transform(to_rest);
                    s.carry_gradient(&path, to_rest);
                    s.path = path;
                    for k in &mut s.path_keys {
                        k.value.transform(to_rest);
                    }
                }
                s.bone = Some(bone.bone);
                s.skin = None;
                n += 1;
            });
        }
        self.set_status(
            StatusKind::Info,
            format!("Bound {n} shape{} to the bone", super::plural(n)),
        );
        true
    }

    /// Bind the artwork in layer `id` (in all its layers, for a group) to
    /// bone `bone` of the rig around it, or smoothly to the bones near each
    /// point, as drawn in the rest pose. The selection and the playhead stay
    /// as they are. Returns how many layers were bound.
    pub fn bind_layer(&mut self, id: LayerId, bone: Option<usize>) -> Result<usize, String> {
        let Some(rig) = self.enclosing_rig(id) else {
            return Err("the layer is not inside a bone layer".to_owned());
        };
        let mut inside = Vec::new();
        self.doc.walk(|l| {
            if matches!(l.kind, LayerKind::Vector { .. } | LayerKind::Image(_)) {
                inside.push(l.id);
            }
        });
        // a rig within the group keeps its own artwork
        inside.retain(|l| self.doc.is_within(*l, id) && self.enclosing_rig(*l) == Some(rig));
        if inside.is_empty() {
            return Err("there is no vector or image layer to bind".to_owned());
        }
        let count = inside.len();
        let selection = std::mem::replace(&mut self.selection, inside);
        let points = std::mem::take(&mut self.points);
        let frame = std::mem::replace(&mut self.frame, 0.0);
        let chosen = self.bone;
        let bound = match bone {
            Some(bone) => {
                self.bone = Some(BoneRef { layer: rig, bone });
                self.bind_to_bone()
            }
            None => self.bind_smoothly(),
        };
        self.bone = chosen;
        self.frame = frame;
        self.points = points;
        self.selection = selection;
        if bound {
            Ok(count)
        } else {
            Err("the bone layer has no bones yet, or the artwork is empty".to_owned())
        }
    }

    /// Bind the target shapes smoothly: each point follows the bones near
    /// it in the rest pose, with weights made automatically.
    pub(super) fn bind_smoothly(&mut self) -> bool {
        let targets = self.bind_targets();
        let images = self.image_targets();
        if targets.is_empty() && images.is_empty() {
            self.set_status(
                StatusKind::Info,
                "Select a vector or image layer inside a bone layer, or points on its shapes",
            );
            return false;
        }
        // pictures bend on a mesh: 8 by 8 cells unless set already
        let mut image_weights: Vec<(LayerId, [u32; 2], bones::Skin)> = Vec::new();
        for (id, rig) in &images {
            let Some(skeleton) = self.skeleton(*rig) else {
                continue;
            };
            let Some(LayerKind::Image(img)) = self.doc.find(*id).map(|l| &l.kind) else {
                continue;
            };
            if skeleton.bones.is_empty() {
                continue;
            }
            let mut img = img.clone();
            if img.cells() == [1, 1] {
                img.grid = [8, 8];
            }
            let rel = self.layer_to_rig(*id, *rig);
            let pts: Vec<Vec2> = img
                .vertices()
                .iter()
                .map(|(p, _)| rel.transform_point2(*p))
                .collect();
            image_weights.push((*id, img.cells(), bones::auto_weights(skeleton, &pts, 3)));
        }
        let mut weights: Vec<(LayerId, usize, bones::Skin)> = Vec::new();
        for (id, rig, shapes) in &targets {
            let Some(skeleton) = self.skeleton(*rig) else {
                continue;
            };
            if skeleton.bones.is_empty() {
                continue;
            }
            let rel = self.layer_to_rig(*id, *rig);
            for &i in shapes {
                let Some(shape) = self.point_shape((*id, i)) else {
                    continue;
                };
                let pts: Vec<Vec2> = shape
                    .path
                    .on_curve_points()
                    .iter()
                    .map(|p| rel.transform_point2(*p))
                    .collect();
                weights.push((*id, i, bones::auto_weights(skeleton, &pts, 3)));
            }
        }
        if weights.is_empty() && image_weights.is_empty() {
            self.set_status(StatusKind::Info, "The bone layer has no bones yet");
            return false;
        }
        self.checkpoint("Bind smoothly");
        let n = weights.len() + image_weights.len();
        for (id, grid, w) in image_weights {
            if let Some(img) = self.image_mut(id) {
                img.grid = grid;
                img.skin = Some(w);
                img.bone = None;
            }
        }
        for (id, i, w) in weights {
            if let Some(s) = self.point_shape_mut((id, i)) {
                s.skin = Some(w);
                s.bone = None;
            }
        }
        self.set_status(
            StatusKind::Info,
            format!("Bound {n} shape{} to the bones around them", super::plural(n)),
        );
        true
    }

    pub(super) fn unbind(&mut self) -> bool {
        let targets = self.bind_targets();
        let images = self.image_targets();
        let bound = targets.iter().any(|(id, _, shapes)| {
            shapes.iter().any(|&i| {
                self.point_shape((*id, i))
                    .is_some_and(|s| s.bone.is_some() || s.skin.is_some())
            })
        }) || images.iter().any(|(id, _)| {
            matches!(self.doc.find(*id).map(|l| &l.kind), Some(LayerKind::Image(i)) if i.bone.is_some() || i.skin.is_some())
        });
        if !bound {
            return false;
        }
        self.checkpoint("Release from bones");
        for (id, _) in images {
            if let Some(img) = self.image_mut(id) {
                img.bone = None;
                img.skin = None;
            }
        }
        for (id, _, shapes) in targets {
            for_shapes(self, id, &shapes, |s| {
                s.bone = None;
                s.skin = None;
            });
        }
        true
    }

    pub(super) fn can_bind(&self) -> bool {
        !self.bind_targets().is_empty() || !self.image_targets().is_empty()
    }

    // ------------------------------------------------------------------
    // Paint Weights

    pub fn begin_paint_weights(&mut self) -> bool {
        if self.selected_bone().is_none() {
            self.set_status(StatusKind::Info, "Select a bone first, with the Select Bone tool");
            return false;
        }
        if self
            .point_layer()
            .is_none_or(|l| Some(l) != self.points_layer_in_rig())
        {
            self.set_status(
                StatusKind::Info,
                "Select a vector layer inside the selected bone's layer",
            );
            return false;
        }
        self.bone_drag = Some(BoneDrag::Paint { recorded: false });
        true
    }

    /// The selected vector layer, if it is inside the selected bone's layer.
    fn points_layer_in_rig(&self) -> Option<LayerId> {
        let layer = self.point_layer()?;
        let bone = self.bone?;
        (self.enclosing_rig(layer) == Some(bone.layer)).then_some(layer)
    }

    /// Brush weights at `at` (document space): points within `radius` follow
    /// the selected bone more (or less, with `away`) by up to `amount`.
    pub fn paint_weights(&mut self, at: Vec2, radius: f32, amount: f32, away: bool) {
        let Some(bone) = self.selected_bone() else { return };
        let Some(layer) = self.points_layer_in_rig() else {
            return;
        };
        let touched: Vec<(usize, usize, f32)> = self
            .point_positions()
            .into_iter()
            .filter_map(|(r, p)| {
                let d = p.distance(at);
                (d < radius).then(|| (r.shape, r.point, amount * (1.0 - d / radius)))
            })
            .collect();
        if touched.is_empty() {
            return;
        }
        if let Some(BoneDrag::Paint { recorded }) = &mut self.bone_drag
            && !*recorded
        {
            *recorded = true;
            self.checkpoint("Paint weights");
        }
        for (shape, point, strength) in touched {
            let Some(s) = self.point_shape_mut((layer, shape)) else {
                continue;
            };
            let n = s.path.on_curve_count();
            if s.valid_skin().is_none() {
                // start from what the shape follows now
                let from = s.bone.map_or_else(Vec::new, |b| vec![(b, 1.0)]);
                s.skin = Some(vec![from; n]);
                s.bone = None;
            }
            if let Some(skin) = s.skin.as_mut()
                && let Some(w) = skin.get_mut(point)
            {
                paint(w, bone.bone, strength, away);
            }
        }
        self.dirty = true;
    }

    pub fn end_paint_weights(&mut self) {
        if matches!(self.bone_drag, Some(BoneDrag::Paint { .. })) {
            self.bone_drag = None;
        }
    }

    /// How much each point of the point layer follows the selected bone, for
    /// drawing: (position, weight 0 to 1).
    pub fn bone_weights(&self) -> Vec<(Vec2, f32)> {
        let Some(bone) = self.selected_bone() else {
            return Vec::new();
        };
        let Some(layer) = self.points_layer_in_rig() else {
            return Vec::new();
        };
        self.point_positions()
            .into_iter()
            .map(|(r, p)| {
                let w = self
                    .point_shape((layer, r.shape))
                    .map_or(0.0, |s| match s.valid_skin() {
                        Some(skin) => {
                            let ws = &skin[r.point];
                            let total: f32 = ws.iter().map(|x| x.1).sum();
                            let mine: f32 = ws.iter().filter(|x| x.0 == bone.bone).map(|x| x.1).sum();
                            if total > 0.0 { mine / total } else { 0.0 }
                        }
                        None => f32::from(s.bone == Some(bone.bone)),
                    });
                (p, w)
            })
            .collect()
    }
}

/// Add `strength` of `bone` to a point's weights (or take it away), keeping
/// the total at 1.
fn paint(weights: &mut Vec<(usize, f32)>, bone: usize, strength: f32, away: bool) {
    let total: f32 = weights.iter().map(|w| w.1).sum();
    if total > 0.0 {
        for w in weights.iter_mut() {
            w.1 /= total;
        }
    }
    let current = weights.iter().find(|w| w.0 == bone).map_or(0.0, |w| w.1);
    let target = if away {
        (current - strength).max(0.0)
    } else {
        (current + strength).min(1.0)
    };
    let others = 1.0 - current;
    let left = 1.0 - target;
    for w in weights.iter_mut() {
        if w.0 != bone {
            w.1 = if others > 0.0 { w.1 / others * left } else { 0.0 };
        }
    }
    match weights.iter_mut().find(|w| w.0 == bone) {
        Some(w) => w.1 = target,
        None => weights.push((bone, target)),
    }
    // a point with no other bone keeps following this one
    if weights.iter().all(|w| w.1 <= 0.0) {
        for w in weights.iter_mut() {
            if w.0 == bone {
                w.1 = 1.0;
            }
        }
    }
    weights.retain(|w| w.1 > 1e-4);
}

fn poses_parent(skeleton: &Skeleton, poses: &[Affine2], bone: usize) -> Option<Affine2> {
    skeleton.bones[bone].parent.and_then(|p| poses.get(p)).copied()
}

fn bone_parent(ed: &Editor, b: BoneRef) -> Option<BoneRef> {
    let p = ed.bone(b)?.parent?;
    Some(BoneRef {
        layer: b.layer,
        bone: p,
    })
}

fn for_shapes(ed: &mut Editor, id: LayerId, shapes: &[usize], mut f: impl FnMut(&mut Shape)) {
    if let Some(all) = ed.layer_shapes_mut(id) {
        for &i in shapes {
            if let Some(s) = all.get_mut(i) {
                f(s);
            }
        }
    }
}

fn renumber_shape(s: &mut Shape, map: &[Option<usize>]) {
    s.bone = s.bone.and_then(|b| map.get(b).copied().flatten());
    if let Some(skin) = &mut s.skin {
        for point in skin.iter_mut() {
            point.retain_mut(|(b, _)| match map.get(*b).copied().flatten() {
                Some(n) => {
                    *b = n;
                    true
                }
                None => false,
            });
        }
    }
}

/// Turn a bone's rest pose so it shows `angle` on `frame`. Its keys and
/// limits turn with it, so bound artwork does not move and the animation
/// still does what it did, also when the bone shows a key and not the rest.
fn refit(bone: &mut Bone, angle: f32, frame: i32) {
    let turn = angle - bone.clamp(bone.angle.sample(frame as f32));
    if !turn.is_finite() {
        return;
    }
    bone.angle.base += turn;
    for key in &mut bone.angle.keys {
        key.value += turn;
    }
    if let Some([lo, hi]) = &mut bone.limits {
        *lo += turn;
        *hi += turn;
    }
}

/// Whether putting the bones in `order` (`order[new] = old`) keeps every
/// bone after its parent.
fn parents_first(skeleton: &Skeleton, order: &[usize]) -> bool {
    let mut place = vec![usize::MAX; skeleton.bones.len()];
    for (new, &old) in order.iter().enumerate() {
        match place.get_mut(old) {
            Some(slot) => *slot = new,
            None => return false,
        }
    }
    skeleton.bones.iter().enumerate().all(|(old, bone)| {
        bone.parent
            .is_none_or(|p| place.get(p).is_some_and(|pp| *pp < place[old]))
    })
}

/// Renumber bone references in the shapes inside a bone layer after a bone
/// is removed; references to the removed bone are dropped.
fn renumber_bones(layer: &mut fanimate_core::Layer, map: &[Option<usize>]) {
    fn go(layer: &mut fanimate_core::Layer, map: &[Option<usize>]) {
        match &mut layer.kind {
            LayerKind::Frames { cels } => {
                for s in cels.iter_mut().flat_map(|c| c.shapes_mut()) {
                    renumber_shape(s, map);
                }
            }
            LayerKind::Vector { shapes } => {
                for s in shapes {
                    s.bone = s.bone.and_then(|b| map.get(b).copied().flatten());
                    if let Some(skin) = &mut s.skin {
                        for point in skin.iter_mut() {
                            point.retain_mut(|(b, _)| match map.get(*b).copied().flatten() {
                                Some(n) => {
                                    *b = n;
                                    true
                                }
                                None => false,
                            });
                        }
                    }
                }
            }
            LayerKind::Image(img) => {
                img.bone = img.bone.and_then(|b| map.get(b).copied().flatten());
                if let Some(skin) = &mut img.skin {
                    for point in skin.iter_mut() {
                        point.retain_mut(|(b, _)| match map.get(*b).copied().flatten() {
                            Some(n) => {
                                *b = n;
                                true
                            }
                            None => false,
                        });
                    }
                }
            }
            // a nested bone layer's shapes refer to its own bones
            LayerKind::Bone { .. } | LayerKind::Audio(_) | LayerKind::Text(_) | LayerKind::Video(_) => {}
            LayerKind::Group { children } | LayerKind::Switch { children, .. } => {
                children.iter_mut().for_each(|c| go(c, map))
            }
        }
    }
    if let LayerKind::Bone { children, .. } = &mut layer.kind {
        children.iter_mut().for_each(|c| go(c, map));
    }
}

fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Tool};
    use fanimate_core::{Document, evaluate};

    /// A bone layer with a two-bone arm along x from (100, 100): 50 + 50,
    /// holding an empty vector layer.
    fn rig() -> (Editor, LayerId, LayerId) {
        let mut doc = Document::new("t", 400.0, 400.0, 24.0);
        let art = doc.new_layer("art", LayerKind::vector(vec![]));
        let art_id = art.id;
        let rig = doc.new_layer(
            "rig",
            LayerKind::Bone {
                skeleton: Skeleton::default(),
                children: vec![art],
            },
        );
        let rig_id = rig.id;
        doc.layers.push(rig);
        let mut ed = Editor::new(doc);
        ed.selection = vec![rig_id];
        ed.tool = Tool::AddBone;
        for (from, to) in [(100.0, 150.0), (150.0, 200.0)] {
            assert!(ed.begin_add_bone(Vec2::new(from, 100.0)));
            ed.drag_bone(Vec2::new(to, 100.0));
            ed.end_bone_drag();
        }
        (ed, rig_id, art_id)
    }

    fn skeleton(ed: &Editor, id: LayerId) -> Skeleton {
        ed.skeleton(id).unwrap().clone()
    }

    #[test]
    fn add_bone_builds_a_chain_from_the_selected_bone() {
        let (mut ed, rig, _) = rig();
        let s = skeleton(&ed, rig);
        assert_eq!(s.bones.len(), 2);
        assert_eq!(s.bones[1].parent, Some(0));
        assert!((s.bones[0].length - 50.0).abs() < 1e-3);
        let pos = ed.bone_positions(rig);
        assert!(pos[1].2.abs_diff_eq(Vec2::new(200.0, 100.0), 1e-3));
        // a click with no drag leaves no bone
        assert!(ed.begin_add_bone(Vec2::new(300.0, 300.0)));
        ed.end_bone_drag();
        assert_eq!(skeleton(&ed, rig).bones.len(), 2);
        // each bone is one undo step
        ed.run(Action::Undo);
        ed.run(Action::Undo);
        assert_eq!(skeleton(&ed, rig).bones.len(), 1);
    }

    #[test]
    fn add_bone_with_no_bone_layer_makes_one() {
        let mut ed = Editor::untitled();
        assert!(ed.begin_add_bone(Vec2::ZERO));
        ed.drag_bone(Vec2::new(0.0, 40.0));
        ed.end_bone_drag();
        let rig = ed.bone_layer().unwrap();
        assert_eq!(skeleton(&ed, rig).bones.len(), 1);
    }

    #[test]
    fn posing_with_ik_keys_the_chain_and_fk_turns_one_bone() {
        let (mut ed, rig, _) = rig();
        ed.tool = Tool::ManipulateBones;
        ed.go_to(10);
        assert!(ed.begin_pose(Vec2::new(200.0, 100.0), 3.0, false));
        ed.drag_bone(Vec2::new(150.0, 160.0));
        ed.end_bone_drag();
        let pos = ed.bone_positions(rig);
        assert!(pos[1].2.distance(Vec2::new(150.0, 160.0)) < 1.0, "{:?}", pos[1].2);
        let s = skeleton(&ed, rig);
        assert!(s.bones.iter().all(|b| b.angle.keys.iter().any(|k| k.frame == 10)));
        // the rest pose is untouched
        assert!(s.bones.iter().all(|b| b.angle.base == 0.0));
        ed.run(Action::Undo);
        assert!(skeleton(&ed, rig).bones.iter().all(|b| b.angle.keys.is_empty()));

        assert!(ed.begin_pose(Vec2::new(190.0, 100.0), 3.0, true));
        ed.drag_bone(Vec2::new(150.0, 150.0));
        ed.end_bone_drag();
        let s = skeleton(&ed, rig);
        assert!(s.bones[0].angle.keys.is_empty());
        assert!(!s.bones[1].angle.keys.is_empty());
    }

    fn tip(ed: &Editor, rig: LayerId, bone: usize) -> Vec2 {
        ed.bone_positions(rig)[bone].2
    }

    #[test]
    fn taking_hold_of_a_bone_moves_nothing() {
        let (mut ed, rig, _) = rig();
        ed.tool = Tool::ManipulateBones;
        ed.go_to(10);
        for fk in [false, true] {
            // by its middle, a little off the line
            let at = Vec2::new(175.0, 102.0);
            assert!(ed.begin_pose(at, 3.0, fk));
            ed.drag_bone(at);
            assert!(tip(&ed, rig, 1).distance(Vec2::new(200.0, 100.0)) < 0.05);
            // and a small move of the pointer is a small move of the bone
            ed.drag_bone(at + Vec2::new(0.0, 2.0));
            assert!(tip(&ed, rig, 1).distance(Vec2::new(200.0, 100.0)) < 6.0);
            ed.end_bone_drag();
            ed.run(Action::Undo);
        }
    }

    #[test]
    fn posing_a_later_frame_leaves_the_earlier_ones() {
        let (mut ed, rig, _) = rig();
        ed.tool = Tool::ManipulateBones;
        ed.go_to(10);
        assert!(ed.begin_pose(Vec2::new(200.0, 100.0), 3.0, false));
        ed.drag_bone(Vec2::new(160.0, 160.0));
        ed.end_bone_drag();
        ed.go_to(0);
        assert!(tip(&ed, rig, 1).distance(Vec2::new(200.0, 100.0)) < 0.05);
    }

    #[test]
    fn a_turn_past_half_way_does_not_spin_back() {
        let (mut ed, rig, _) = rig();
        ed.tool = Tool::ManipulateBones;
        ed.go_to(10);
        assert!(ed.begin_pose(Vec2::new(200.0, 100.0), 3.0, true));
        // round the joint at (150, 100), past straight back
        for degrees in [60.0_f32, 120.0, 170.0, 200.0, 250.0] {
            let v = Vec2::from_angle(degrees.to_radians()) * 50.0;
            ed.drag_bone(Vec2::new(150.0, 100.0) + v);
        }
        ed.end_bone_drag();
        let angle = ed.bone_angle(BoneRef { layer: rig, bone: 1 }).unwrap();
        assert!((angle - 250.0_f32.to_radians()).abs() < 1e-3, "{angle}");
    }

    #[test]
    fn transform_bone_moves_turns_and_stretches_on_frame_0() {
        let (mut ed, rig, _) = rig();
        ed.tool = Tool::TransformBone;
        let second = BoneRef { layer: rig, bone: 1 };
        // the middle turns it and keeps its length; the first bone stays
        assert!(ed.begin_transform_bone(Vec2::new(175.0, 100.0), 6.0));
        ed.drag_bone(Vec2::new(150.0, 125.0));
        ed.end_bone_drag();
        assert!(tip(&ed, rig, 1).distance(Vec2::new(150.0, 150.0)) < 0.05);
        assert!(tip(&ed, rig, 0).distance(Vec2::new(150.0, 100.0)) < 0.05);
        assert!(ed.bone(second).unwrap().angle.keys.is_empty());
        ed.run(Action::Undo);
        // the tip, taken 2 units off, keeps that offset
        assert!(ed.begin_transform_bone(Vec2::new(202.0, 100.0), 6.0));
        ed.drag_bone(Vec2::new(232.0, 100.0));
        ed.end_bone_drag();
        assert!((ed.bone(second).unwrap().length - 80.0).abs() < 1e-3);
        ed.run(Action::Undo);
        // the joint moves it, with no jump
        ed.select_bone(Some(second));
        assert!(ed.begin_transform_bone(Vec2::new(151.0, 101.0), 6.0));
        ed.drag_bone(Vec2::new(151.0, 121.0));
        ed.end_bone_drag();
        assert!(tip(&ed, rig, 1).distance(Vec2::new(200.0, 120.0)) < 0.05);
        assert_eq!(ed.history.undo_label(), Some("Transform bone"));
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
    }

    #[test]
    fn refitting_a_keyed_bone_on_frame_0_leaves_the_artwork() {
        let (mut ed, rig, art) = rig();
        ed.selection = vec![art];
        ed.add_drag_shape(
            Tool::Rectangle,
            Vec2::new(160.0, 90.0),
            Vec2::new(190.0, 110.0),
            false,
            false,
            1.0,
        );
        let second = BoneRef { layer: rig, bone: 1 };
        ed.select_bone(Some(second));
        ed.run(Action::BindToBone);
        ed.selection = vec![rig];
        // keys from frame 1 on, none on frame 0, as an animated walk has
        ed.edit_bone(second, |b| {
            b.angle.set_key(1, 0.5, fanimate_core::Interpolation::Linear);
            b.angle.set_key(10, 1.0, fanimate_core::Interpolation::Linear);
        });
        let art_at = |ed: &Editor, frame: f32| {
            let i = &evaluate(&ed.doc, frame)[0];
            i.transform.transform_point2(i.shape.path.on_curve_points()[0])
        };
        let before = [art_at(&ed, 0.0), art_at(&ed, 10.0)];
        ed.tool = Tool::TransformBone;
        let at = tip(&ed, rig, 1);
        assert!(ed.begin_transform_bone(at, 6.0));
        let to = Vec2::new(150.0, 160.0);
        ed.drag_bone(to);
        ed.end_bone_drag();
        assert!(tip(&ed, rig, 1).distance(to) < 0.05, "the bone follows");
        assert!(art_at(&ed, 0.0).distance(before[0]) < 0.05);
        assert!(art_at(&ed, 10.0).distance(before[1]) < 0.05);
    }

    #[test]
    fn transform_bone_on_a_later_frame_keys_moves_turns_and_stretches() {
        let (mut ed, rig, art) = rig();
        ed.selection = vec![art];
        ed.add_drag_shape(
            Tool::Rectangle,
            Vec2::new(160.0, 90.0),
            Vec2::new(190.0, 110.0),
            false,
            false,
            1.0,
        );
        let second = BoneRef { layer: rig, bone: 1 };
        ed.select_bone(Some(second));
        ed.run(Action::BindToBone);
        ed.selection = vec![rig];
        ed.tool = Tool::TransformBone;
        let corner = |ed: &Editor, frame: f32| {
            let i = &evaluate(&ed.doc, frame)[0];
            i.transform.transform_point2(i.shape.path.on_curve_points()[0])
        };
        let built = corner(&ed, 0.0);
        ed.go_to(10);
        // the joint moves, and the bound art goes with it
        assert!(ed.begin_transform_bone(Vec2::new(150.0, 100.0), 6.0));
        ed.drag_bone(Vec2::new(150.0, 130.0));
        ed.end_bone_drag();
        let bone = ed.bone(second).unwrap().clone();
        assert_eq!((bone.origin, bone.length), (Vec2::new(50.0, 0.0), 50.0));
        assert_eq!(
            bone.shift.keys.iter().map(|k| k.frame).collect::<Vec<_>>(),
            [0, 10]
        );
        assert!(tip(&ed, rig, 1).distance(Vec2::new(200.0, 130.0)) < 0.05);
        assert!(corner(&ed, 10.0).distance(built + Vec2::new(0.0, 30.0)) < 0.05);
        assert!(corner(&ed, 0.0).distance(built) < 0.05, "frame 0 is as built");
        // the tip stretches it, and the art stretches along the bone
        assert!(ed.begin_transform_bone(Vec2::new(200.0, 130.0), 6.0));
        ed.drag_bone(Vec2::new(250.0, 130.0));
        ed.end_bone_drag();
        let bone = ed.bone(second).unwrap().clone();
        assert_eq!(bone.length, 50.0, "the built length stays");
        assert!((bone.stretch.sample(10.0) - 2.0).abs() < 1e-3);
        assert!(tip(&ed, rig, 1).distance(Vec2::new(250.0, 130.0)) < 0.05);
        let along = Vec2::new((built.x - 150.0) * 2.0 + 150.0, built.y + 30.0);
        assert!(corner(&ed, 10.0).distance(along) < 0.05);
        assert!(corner(&ed, 0.0).distance(built) < 0.05);
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
        // one gesture, one step
        ed.run(Action::Undo);
        assert!(ed.bone(second).unwrap().stretch.keys.is_empty());
        ed.run(Action::Undo);
        assert!(!ed.bone(second).unwrap().moves());
    }

    #[test]
    fn a_stretched_parent_carries_its_child_and_posing_uses_the_length_shown() {
        let (mut ed, rig, _) = rig();
        let first = BoneRef { layer: rig, bone: 0 };
        ed.go_to(10);
        ed.set_bone_length(first, 100.0);
        assert!(tip(&ed, rig, 0).distance(Vec2::new(200.0, 100.0)) < 0.05);
        assert!(tip(&ed, rig, 1).distance(Vec2::new(250.0, 100.0)) < 0.05);
        // taking hold of the longer bone moves nothing
        ed.tool = Tool::ManipulateBones;
        assert!(ed.begin_pose(Vec2::new(250.0, 100.0), 3.0, false));
        ed.drag_bone(Vec2::new(250.0, 100.0));
        ed.end_bone_drag();
        assert!(tip(&ed, rig, 1).distance(Vec2::new(250.0, 100.0)) < 0.05);
        // moving the child on a later frame is measured in the parent's own length
        ed.tool = Tool::TransformBone;
        let second = BoneRef { layer: rig, bone: 1 };
        ed.select_bone(Some(second));
        assert!(ed.begin_transform_bone(Vec2::new(200.0, 100.0), 6.0));
        ed.drag_bone(Vec2::new(220.0, 100.0));
        ed.end_bone_drag();
        assert!((ed.bone_place(second).unwrap().x - 60.0).abs() < 1e-3);
        assert!(tip(&ed, rig, 1).distance(Vec2::new(270.0, 100.0)) < 0.05);
    }

    #[test]
    fn select_bone_edits_the_rest_pose() {
        let (mut ed, rig, _) = rig();
        ed.select_bone(Some(BoneRef { layer: rig, bone: 1 }));
        assert!(!ed.begin_bone_edit(Vec2::new(175.0, 100.0), 3.0));
        assert!(ed.begin_bone_edit(Vec2::new(200.0, 100.0), 3.0));
        ed.drag_bone(Vec2::new(150.0, 180.0));
        ed.end_bone_drag();
        let b = &skeleton(&ed, rig).bones[1];
        assert!((b.length - 80.0).abs() < 1e-3);
        assert!((b.angle.base - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert!(b.angle.keys.is_empty());
    }

    #[test]
    fn deleting_a_bone_releases_what_it_held() {
        let (mut ed, rig, art) = rig();
        ed.tool = Tool::SelectBone;
        ed.select_bone(Some(BoneRef { layer: rig, bone: 0 }));
        if let Some(LayerKind::Vector { shapes }) = ed.doc.find_mut(art).map(|l| &mut l.kind) {
            let mut a = Shape::new(
                "a",
                fanimate_core::Path::circle(Vec2::ZERO, 1.0),
                Default::default(),
            );
            a.bone = Some(0);
            let mut b = a.clone();
            b.bone = Some(1);
            shapes.extend([a, b]);
        }
        ed.run(Action::Delete);
        assert_eq!(skeleton(&ed, rig).bones.len(), 1);
        let shapes = match &ed.doc.find(art).unwrap().kind {
            LayerKind::Vector { shapes } => shapes.clone(),
            _ => unreachable!(),
        };
        assert_eq!(shapes[0].bone, None);
        assert_eq!(shapes[1].bone, Some(0));
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
    }

    #[test]
    fn binding_keeps_artwork_in_place_and_it_then_follows() {
        let (mut ed, rig, art) = rig();
        ed.selection = vec![art];
        ed.add_drag_shape(
            Tool::Rectangle,
            Vec2::new(160.0, 90.0),
            Vec2::new(190.0, 110.0),
            false,
            false,
            1.0,
        );
        ed.select_bone(Some(BoneRef { layer: rig, bone: 1 }));
        ed.run(Action::BindToBone);
        let before: Vec<Vec2> = evaluate(&ed.doc, 0.0)[0].shape.path.on_curve_points();
        assert_eq!(before[0], Vec2::new(160.0, 90.0));
        // pose the lower arm: the rectangle turns with it
        ed.selection = vec![rig];
        ed.go_to(5);
        assert!(ed.begin_pose(Vec2::new(195.0, 100.0), 3.0, true));
        ed.drag_bone(Vec2::new(150.0, 150.0));
        ed.end_bone_drag();
        let items = evaluate(&ed.doc, 5.0);
        let p = items[0]
            .transform
            .transform_point2(items[0].shape.path.on_curve_points()[0]);
        assert!(p.distance(Vec2::new(160.0, 90.0)) > 5.0);
    }

    #[test]
    fn smooth_binding_and_weight_painting() {
        let (mut ed, rig, art) = rig();
        ed.selection = vec![art];
        ed.add_drag_shape(
            Tool::Rectangle,
            Vec2::new(110.0, 90.0),
            Vec2::new(190.0, 110.0),
            false,
            false,
            1.0,
        );
        ed.run(Action::BindSmoothly);
        let skin = |ed: &Editor| ed.point_shape((art, 0)).unwrap().skin.clone().unwrap();
        assert_eq!(skin(&ed).len(), 4);
        ed.select_bone(Some(BoneRef { layer: rig, bone: 0 }));
        ed.tool = Tool::PaintWeights;
        assert!(ed.begin_paint_weights());
        let before = ed.bone_weights();
        ed.paint_weights(Vec2::new(190.0, 90.0), 5.0, 0.5, false);
        ed.end_paint_weights();
        let after = ed.bone_weights();
        let i = after
            .iter()
            .position(|(p, _)| p.distance(Vec2::new(190.0, 90.0)) < 1.0)
            .unwrap();
        assert!(after[i].1 > before[i].1);
        for point in skin(&ed) {
            let total: f32 = point.iter().map(|w| w.1).sum();
            assert!((total - 1.0).abs() < 1e-4);
        }
        assert_eq!(ed.history.undo_label(), Some("Paint weights"));
        ed.run(Action::Unbind);
        assert!(ed.point_shape((art, 0)).unwrap().skin.is_none());
    }

    #[test]
    fn pictures_bind_on_a_mesh_and_bend() {
        let (mut ed, rig, _) = rig();
        // a picture over the arm, inside the bone layer
        let png = {
            let img = image::RgbaImage::from_pixel(100, 20, image::Rgba([1, 2, 3, 255]));
            let mut b = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png)
                .unwrap();
            b
        };
        ed.selection = vec![rig];
        let id = ed.import_picture("arm.png", png).unwrap();
        ed.doc.find_mut(id).unwrap().transform.position.base = Vec2::new(100.0, 90.0);
        ed.run(Action::BindSmoothly);
        let LayerKind::Image(img) = &ed.doc.find(id).unwrap().kind else {
            panic!()
        };
        assert_eq!(img.cells(), [8, 8]);
        assert!(img.valid_skin().is_some());
        // bend the elbow: the picture's far end moves, its near end stays
        ed.selection = vec![rig];
        ed.go_to(3);
        assert!(ed.begin_pose(Vec2::new(195.0, 100.0), 3.0, true));
        ed.drag_bone(Vec2::new(150.0, 150.0));
        ed.end_bone_drag();
        let items = evaluate(&ed.doc, 3.0);
        let pic = items.iter().find(|i| i.layer == id).unwrap();
        let verts = &pic.image.as_ref().unwrap().vertices;
        let world = |p: Vec2| pic.transform.transform_point2(p);
        assert!(world(verts[0].0).distance(Vec2::new(100.0, 90.0)) < 0.5);
        assert!(world(verts[8].0).distance(Vec2::new(200.0, 90.0)) > 20.0);
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
        ed.selection = vec![id];
        ed.run(Action::Unbind);
        let LayerKind::Image(img) = &ed.doc.find(id).unwrap().kind else {
            panic!()
        };
        assert!(img.skin.is_none());
    }

    #[test]
    fn painting_weights_shifts_and_renormalises() {
        let mut w = vec![(0, 1.0)];
        paint(&mut w, 1, 0.25, false);
        assert_eq!(w, vec![(0, 0.75), (1, 0.25)]);
        paint(&mut w, 1, 1.0, true);
        assert_eq!(w, vec![(0, 1.0)]);
    }

    /// Three bones on a row: root a (0..50), b (50..100) under a, c (100..150) under b.
    fn chain() -> (Editor, LayerId) {
        let (mut ed, rig, _) = rig();
        assert!(ed.begin_add_bone(Vec2::new(200.0, 100.0)));
        ed.drag_bone(Vec2::new(250.0, 100.0));
        ed.end_bone_drag();
        (ed, rig)
    }

    fn rest_tips(ed: &Editor, rig: LayerId) -> Vec<(usize, Vec2, Vec2)> {
        ed.bone_positions(rig)
    }

    #[test]
    fn reparenting_keeps_the_bone_where_it_is_and_is_one_undo_step() {
        let (mut ed, rig) = chain();
        let before = rest_tips(&ed, rig);
        assert_eq!(ed.skeleton(rig).unwrap().bones.len(), 3);
        // the third bone moves from under the second to be a root
        let c = BoneRef { layer: rig, bone: 2 };
        assert!(ed.set_bone_parent(c, None));
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, None);
        for (a, b) in before.iter().zip(rest_tips(&ed, rig)) {
            assert!(
                a.1.distance(b.1) < 1e-3 && a.2.distance(b.2) < 1e-3,
                "{a:?} {b:?}"
            );
        }
        // and back under the first bone, still in place
        assert!(ed.set_bone_parent(c, Some(0)));
        for (a, b) in before.iter().zip(rest_tips(&ed, rig)) {
            assert!(
                a.1.distance(b.1) < 1e-3 && a.2.distance(b.2) < 1e-3,
                "{a:?} {b:?}"
            );
        }
        ed.run(Action::Undo);
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, None);
        ed.run(Action::Undo);
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, Some(1));
        // the same parent is no change, and makes no undo step
        let revision = ed.revision();
        assert!(!ed.set_bone_parent(c, Some(1)));
        assert_eq!(ed.revision(), revision);
    }

    #[test]
    fn a_bone_cannot_become_its_own_ancestor() {
        let (mut ed, rig) = chain();
        let a = BoneRef { layer: rig, bone: 0 };
        assert!(!ed.set_bone_parent(a, Some(0)));
        assert!(!ed.set_bone_parent(a, Some(1)), "a child");
        assert!(!ed.set_bone_parent(a, Some(2)), "a grandchild");
        assert!(!ed.set_bone_parent(a, Some(9)), "no such bone");
        assert_eq!(ed.parent_choices(a), Vec::<usize>::new());
        assert_eq!(ed.parent_choices(BoneRef { layer: rig, bone: 2 }), [0]);
        assert_eq!(ed.skeleton(rig).unwrap().bones[0].parent, None);
    }

    #[test]
    fn a_parent_that_comes_later_moves_the_bone_after_it() {
        let (mut ed, rig) = chain();
        ed.select_bone(Some(BoneRef { layer: rig, bone: 1 }));
        // the root goes under the third bone: it and its children follow the parent
        assert!(!ed.set_bone_parent(BoneRef { layer: rig, bone: 1 }, Some(2)));
        let before = rest_tips(&ed, rig);
        // bone 0 can go under the new bone 2 once it is not an ancestor of it: first free bone 2
        assert!(ed.set_bone_parent(BoneRef { layer: rig, bone: 2 }, None));
        assert!(ed.set_bone_parent(BoneRef { layer: rig, bone: 0 }, Some(2)));
        let sk = ed.skeleton(rig).unwrap();
        for (i, bone) in sk.bones.iter().enumerate() {
            assert!(
                bone.parent.is_none_or(|p| p < i),
                "bone {i} comes before its parent"
            );
        }
        assert_eq!(sk.bones.len(), 3);
        // every bone is still in place (they were renumbered, so compare as a set)
        let after = rest_tips(&ed, rig);
        for (_, joint, tip) in &before {
            assert!(
                after
                    .iter()
                    .any(|(_, j, t)| j.distance(*joint) < 1e-3 && t.distance(*tip) < 1e-3),
                "{joint:?} {tip:?} moved"
            );
        }
        // the bone that was selected is still selected, under its new number
        let sel = ed.selected_bone().unwrap();
        assert_eq!(ed.bone(sel).unwrap().name, "Bone 2");
    }

    #[test]
    fn bones_list_in_tree_order_with_their_depth() {
        let (mut ed, rig) = chain();
        // make the fourth... free the third and hang it under the first: a has two children
        assert!(ed.set_bone_parent(BoneRef { layer: rig, bone: 2 }, Some(0)));
        assert_eq!(ed.bone_rows(rig), [(0, 0), (1, 1), (2, 1)]);
        // the third has a child of its own
        assert!(ed.begin_add_bone(Vec2::new(300.0, 100.0)));
        ed.drag_bone(Vec2::new(350.0, 100.0));
        ed.end_bone_drag();
        assert_eq!(ed.bone_rows(rig).len(), 4);
        assert_eq!(ed.bone_descendants(BoneRef { layer: rig, bone: 0 }), [1, 2, 3]);
    }

    #[test]
    fn reordering_never_puts_a_bone_before_its_parent() {
        let (mut ed, rig) = chain();
        let revision = ed.revision();
        ed.reorder_bone(rig, 1, 0);
        assert_eq!(ed.skeleton(rig).unwrap().bones[0].name, "Bone 1");
        assert_eq!(ed.revision(), revision, "refused, so no undo step");
    }

    #[test]
    fn dragging_from_a_bone_to_another_reparents_it() {
        let (mut ed, rig) = chain();
        ed.tool = Tool::ReparentBone;
        // the third bone (200 to 250) is picked by its middle, and let go over the first (100 to 150)
        assert!(ed.begin_reparent(Vec2::new(225.0, 100.0), 4.0));
        assert_eq!(ed.reparenting(), Some(BoneRef { layer: rig, bone: 2 }));
        // over the bone it is on already, or nothing, there is no target
        assert_eq!(ed.reparent_target(Vec2::new(225.0, 100.0), 4.0), None);
        assert_eq!(ed.reparent_target(Vec2::new(125.0, 100.0), 4.0), Some(0));
        let revision = ed.revision();
        assert!(ed.finish_reparent(Vec2::new(125.0, 100.0), 4.0));
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, Some(0));
        assert_ne!(ed.revision(), revision);
        assert!(ed.reparenting().is_none());
        // let go on its own bone, nothing changes
        assert!(ed.begin_reparent(Vec2::new(225.0, 100.0), 4.0));
        assert!(!ed.finish_reparent(Vec2::new(226.0, 100.0), 4.0));
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, Some(0));
        // let go over empty space: the bone has no parent, as in Moho
        assert!(ed.begin_reparent(Vec2::new(225.0, 100.0), 4.0));
        assert!(ed.finish_reparent(Vec2::new(300.0, 300.0), 4.0));
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, None);
        // and a root bone let go over empty space stays as it is, saying so
        let revision = ed.revision();
        assert!(ed.begin_reparent(Vec2::new(225.0, 100.0), 4.0));
        assert!(!ed.finish_reparent(Vec2::new(300.0, 300.0), 4.0));
        assert_eq!(ed.revision(), revision);
        assert_eq!(ed.skeleton(rig).unwrap().bones[2].parent, None);
    }

    /// The reason bones have ids: reparenting reorders the list, so an index
    /// held by a script goes stale, and the id does not.
    #[test]
    fn a_bone_keeps_its_id_when_reparenting_moves_it_in_the_list() {
        let (mut ed, rig) = chain();
        let ids = |ed: &Editor| {
            let sk = ed.skeleton(rig).unwrap();
            sk.bones
                .iter()
                .map(|b| (b.name.clone(), b.id))
                .collect::<Vec<_>>()
        };
        let before = ids(&ed);
        assert_eq!(before.iter().map(|b| b.1).collect::<Vec<_>>(), [1, 2, 3]);
        // free the last bone, then hang the root under it: the list is reordered
        assert!(ed.set_bone_parent(BoneRef { layer: rig, bone: 2 }, None));
        assert!(ed.set_bone_parent(BoneRef { layer: rig, bone: 0 }, Some(2)));
        let after = ids(&ed);
        assert_ne!(
            after.iter().map(|b| &b.0).collect::<Vec<_>>(),
            before.iter().map(|b| &b.0).collect::<Vec<_>>(),
            "the order changed"
        );
        for (name, id) in &before {
            assert!(
                after.contains(&(name.clone(), *id)),
                "{name} lost its id: {after:?}"
            );
        }
        let sk = ed.skeleton(rig).unwrap();
        assert!(sk.ids_are_sound());
        let first = before[0].1;
        assert_eq!(sk.bones[sk.index_of(first).unwrap()].name, before[0].0);
        // undo puts the list back, ids with it
        ed.run(Action::Undo);
        ed.run(Action::Undo);
        assert_eq!(ids(&ed), before);
    }
}
