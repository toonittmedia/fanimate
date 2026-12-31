//! Action blocks: placing an action on the timeline as one piece, then moving,
//! repeating, stretching, deleting it or turning it back into keys.

use fanimate_core::actions::{RigAction, sample_keys};
use fanimate_core::anim::{Animatable, Key, set_key_in};
use fanimate_core::blocks::{ActionBlock, MAX_BLOCKS, playing};
use fanimate_core::poses::LibraryPose;
use fanimate_core::{Frame, Interpolation, LayerId, LayerKind, REST_FRAME, Skeleton};

use super::{BoneRef, Editor, StatusKind, TxError};

/// What a drag on a block changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockDragKind {
    /// Where it starts.
    Move,
    /// How long it runs, so a longer block repeats the action.
    Repeat,
    /// How long it runs with the same part of the action, so it plays slower
    /// or faster.
    Stretch,
    /// As `Repeat`, from the other end: the start moves, the end stays.
    RepeatStart,
    /// As `Stretch`, from the other end.
    StretchStart,
}

/// A block being dragged: what it was when the drag began.
#[derive(Clone, Copy, Debug)]
pub(super) struct BlockDrag {
    layer: LayerId,
    index: usize,
    kind: BlockDragKind,
    from: ActionBlock,
    copy: bool,
    /// Whether anything changed yet, and so whether an undo step was made.
    changed: bool,
}

impl Editor {
    /// The blocks of the bone layer `layer`, in the order they were placed.
    pub fn action_blocks(&self, layer: LayerId) -> &[ActionBlock] {
        match self.doc.find(layer).map(|l| &l.kind) {
            Some(LayerKind::Bone { skeleton, .. }) => &skeleton.blocks,
            _ => &[],
        }
    }

    /// The block picked on the timeline.
    pub fn selected_block(&self) -> Option<(LayerId, usize)> {
        self.selected_block
            .filter(|(layer, i)| *i < self.action_blocks(*layer).len())
    }

    /// Pick a block, letting go of any picked keys.
    pub fn select_block(&mut self, layer: LayerId, index: usize) {
        self.clear_key_selection();
        self.set_focus(super::Focus::Timeline);
        if !self.is_selected(layer) {
            self.select(layer, crate::SelectMode::Replace);
        }
        self.selected_block = Some((layer, index));
    }

    fn block_rig(&mut self, layer: LayerId) -> Option<&mut Skeleton> {
        match &mut self.doc.find_mut(layer)?.kind {
            LayerKind::Bone { skeleton, .. } => Some(skeleton),
            _ => None,
        }
    }

    fn blocks_can_change(&mut self) -> Result<(), String> {
        if self.editing_blocked() {
            return Err("Pause the animation to change the timeline.".to_owned());
        }
        if self.editing_action().is_some() {
            return Err("Finish editing the action first.".to_owned());
        }
        Ok(())
    }

    /// Put action `action` of `layer` on the timeline as a block starting on
    /// frame `at`, in the first lane with room. One undo step. Returns the
    /// block's index.
    pub fn place_block(&mut self, layer: LayerId, action: usize, at: Frame) -> Result<usize, String> {
        self.blocks_can_change()?;
        let Some(act) = self.rig_actions(layer).get(action) else {
            return Err("There is no such action.".to_owned());
        };
        if act.driver.is_some() {
            return Err("Smart Bone actions play by themselves when their bone turns".to_owned());
        }
        if act.last_key() == 0 && act.length <= 1 {
            return Err("That is a pose: click it to put it on the current frame.".to_owned());
        }
        // a block on the rest pose would never play
        let mut block = ActionBlock::once(action, at.max(REST_FRAME + 1), act.length);
        block.sanitize();
        if self.action_blocks(layer).len() >= MAX_BLOCKS {
            return Err(format!("A rig has at most {MAX_BLOCKS} action blocks."));
        }
        let Some(lane) = self.rig_mut(layer).and_then(|s| s.free_lane(&block, None)) else {
            return Err("There is no free row for another action at this frame.".to_owned());
        };
        block.lane = lane;
        self.checkpoint("Place action");
        let Some(skeleton) = self.block_rig(layer) else {
            return Err("That is not a bone layer.".to_owned());
        };
        skeleton.blocks.push(block);
        let index = skeleton.blocks.len() - 1;
        self.select_block(layer, index);
        Ok(index)
    }

    /// Change a block's numbers. A block that would run into another moves to
    /// a free row. One undo step.
    pub fn set_block(&mut self, layer: LayerId, index: usize, to: ActionBlock) -> Result<(), String> {
        self.blocks_can_change()?;
        let Some(from) = self.action_blocks(layer).get(index).copied() else {
            return Err("There is no such block.".to_owned());
        };
        let mut to = ActionBlock {
            action: from.action,
            ..to
        };
        to.sanitize();
        if let Some(s) = self.rig_mut(layer) {
            let taken = s
                .blocks
                .iter()
                .enumerate()
                .any(|(i, b)| i != index && b.lane == to.lane && b.overlaps(&to));
            if taken {
                to.lane = s
                    .free_lane(&to, Some(index))
                    .ok_or("There is no free row for the block there.")?;
            }
        }
        if to == from {
            return Ok(());
        }
        self.checkpoint("Change action block");
        if let Some(b) = self.block_rig(layer).and_then(|s| s.blocks.get_mut(index)) {
            *b = to;
        }
        Ok(())
    }

    pub fn delete_block(&mut self, layer: LayerId, index: usize) -> Result<(), String> {
        self.blocks_can_change()?;
        if index >= self.action_blocks(layer).len() {
            return Err("There is no such block.".to_owned());
        }
        self.checkpoint("Delete action block");
        if let Some(s) = self.block_rig(layer) {
            s.blocks.remove(index);
        }
        self.selected_block = None;
        Ok(())
    }

    /// Replace a block with ordinary keys that move as it did. One undo step.
    pub fn bake_block(&mut self, layer: LayerId, index: usize) -> Result<(), String> {
        self.blocks_can_change()?;
        let Some(block) = self.action_blocks(layer).get(index).copied() else {
            return Err("There is no such block.".to_owned());
        };
        let Some(act) = self.rig_actions(layer).get(block.action).cloned() else {
            return Err("The block's action is missing.".to_owned());
        };
        let interp = self.key_interp;
        self.checkpoint("Turn action block into keys");
        if let Some(skeleton) = self.block_rig(layer) {
            skeleton.blocks.remove(index);
            for keys in &act.bones {
                if let Some(bone) = skeleton.bones.get_mut(keys.bone) {
                    bake(
                        &mut bone.angle.keys,
                        bone.angle.base,
                        &keys.angle.keys,
                        &block,
                        &act,
                        interp,
                    );
                    bake(
                        &mut bone.shift.keys,
                        bone.shift.base,
                        &keys.shift.keys,
                        &block,
                        &act,
                        interp,
                    );
                    bake(
                        &mut bone.stretch.keys,
                        bone.stretch.base,
                        &keys.stretch.keys,
                        &block,
                        &act,
                        interp,
                    );
                }
            }
        }
        for s in &act.shapes {
            let Some(shape) = self.point_shape_mut((s.layer, s.shape)) else {
                continue;
            };
            if !s.path_keys.iter().all(|k| k.value.same_structure(&shape.path)) {
                continue;
            }
            let base = shape.path.clone();
            bake_paths(&mut shape.path_keys, base, &s.path_keys, &block, &act, interp);
        }
        self.selected_block = None;
        Ok(())
    }

    /// Take hold of a block. With `copy` the drag moves a copy and leaves the
    /// block where it is.
    pub fn begin_block_drag(
        &mut self,
        layer: LayerId,
        index: usize,
        kind: BlockDragKind,
        copy: bool,
    ) -> bool {
        if self.blocks_can_change().is_err() {
            return false;
        }
        let Some(from) = self.action_blocks(layer).get(index).copied() else {
            return false;
        };
        self.select_block(layer, index);
        self.block_drag = Some(BlockDrag {
            layer,
            index,
            kind,
            from,
            copy: copy && kind == BlockDragKind::Move,
            changed: false,
        });
        true
    }

    /// Move the block held by `by` frames from where the drag began.
    pub fn drag_block(&mut self, by: Frame) {
        let Some(mut drag) = self.block_drag else {
            return;
        };
        let from = drag.from;
        let mut to = from;
        match drag.kind {
            BlockDragKind::Move => to.start = from.start.saturating_add(by),
            BlockDragKind::Repeat => to.length = from.length.saturating_add(by),
            BlockDragKind::Stretch => {
                to.length = from.length.saturating_add(by).max(1);
                to.speed = from.speed * from.length as f32 / to.length as f32;
            }
            BlockDragKind::RepeatStart | BlockDragKind::StretchStart => {
                // never onto the rest pose, never past its own end
                let end = from.end();
                to.start = from.start.saturating_add(by).clamp(1, (end - 1).max(1));
                to.length = end - to.start;
                if drag.kind == BlockDragKind::StretchStart {
                    to.speed = from.speed * from.length as f32 / to.length.max(1) as f32;
                }
            }
        }
        to.sanitize();
        if !drag.changed {
            if to == from {
                return;
            }
            self.checkpoint("Move action block");
            drag.changed = true;
            if drag.copy
                && let Some(s) = self.block_rig(drag.layer)
                && s.blocks.len() < MAX_BLOCKS
            {
                s.blocks.push(from);
                drag.index = s.blocks.len() - 1;
                self.selected_block = Some((drag.layer, drag.index));
            }
            self.block_drag = Some(drag);
        }
        if let Some(s) = self.block_rig(drag.layer) {
            // its own row while there is room, else the first free one
            let clear = |lane: u8, s: &Skeleton| {
                let mut at = to;
                at.lane = lane;
                !s.blocks
                    .iter()
                    .enumerate()
                    .any(|(i, b)| i != drag.index && b.lane == lane && b.overlaps(&at))
            };
            to.lane = if clear(from.lane, s) {
                from.lane
            } else {
                s.free_lane(&to, Some(drag.index)).unwrap_or(from.lane)
            };
            if let Some(b) = s.blocks.get_mut(drag.index) {
                *b = to;
            }
        }
    }

    pub fn end_block_drag(&mut self) {
        self.block_drag = None;
    }

    pub fn is_dragging_block(&self) -> bool {
        self.block_drag.is_some()
    }

    /// Use a pose or movement from the personal library: add it to the rig
    /// (unless the rig already has this very one) and put it on the current
    /// frame. One undo step. Returns what to tell the user.
    pub fn use_library_pose(&mut self, layer: LayerId, pose: &LibraryPose) -> Result<String, String> {
        self.blocks_can_change()?;
        let Some(LayerKind::Bone { skeleton, .. }) = self.doc.find(layer).map(|l| &l.kind) else {
            return Err("Select a bone layer to put the pose on.".to_owned());
        };
        let made = pose.onto(skeleton)?.action;
        let held = skeleton
            .actions
            .iter()
            .position(|a| a.name == made.name && a.bones == made.bones);
        let at = self.current_frame();
        self.transaction("Use from My Poses", |ed| {
            let (index, note) = match held {
                Some(index) => (index, String::new()),
                None => ed.insert_library_pose(layer, pose)?,
            };
            let act = ed.rig_actions(layer)[index].clone();
            if act.is_pose() {
                ed.insert_action_on(layer, index, at)?;
            } else {
                ed.place_block(layer, index, at)?;
            }
            Ok::<_, String>(format!("Put \"{}\" at frame {at}{note}", act.name))
        })
        .map_err(|e| match e {
            TxError::Playing => "Pause the animation first.".to_owned(),
            TxError::Failed(e) => e,
        })
    }

    /// The name of the action whose block has hold of `bone` on the current
    /// frame, if one does.
    pub fn block_holding(&self, bone: BoneRef) -> Option<&str> {
        let Some(LayerKind::Bone { skeleton, .. }) = self.doc.find(bone.layer).map(|l| &l.kind) else {
            return None;
        };
        playing(&skeleton.blocks, &skeleton.actions, self.current_frame() as f32)
            .filter(|(_, act, ..)| act.bones.iter().any(|k| k.bone == bone.bone))
            .last()
            .map(|(_, act, ..)| act.name.as_str())
    }

    /// Say why a pose just made does not show, when a block has the bone.
    pub(super) fn warn_bone_in_block(&mut self, bone: BoneRef) {
        if let Some(name) = self.block_holding(bone) {
            let message = format!("The \"{name}\" block moves this bone here. Your key shows outside it.");
            self.set_status(StatusKind::Info, message);
        }
    }
}

/// Write `source` (a block's action keys) over `keys` for the block's frames.
fn bake<T: Animatable>(
    keys: &mut Vec<Key<T>>,
    base: T,
    source: &[Key<T>],
    block: &ActionBlock,
    act: &RigAction,
    interp: Interpolation,
) {
    if source.is_empty() {
        return;
    }
    let sample = |local| fanimate_core::anim::sample_in(base, source, local);
    place_keys(keys, base, source, sample, block, act.length, interp);
}

fn bake_paths(
    keys: &mut Vec<Key<fanimate_core::Path>>,
    base: fanimate_core::Path,
    source: &[Key<fanimate_core::Path>],
    block: &ActionBlock,
    act: &RigAction,
    interp: Interpolation,
) {
    if source.is_empty() {
        return;
    }
    let sample = |local| sample_keys(source, local).map_or_else(|| base.clone(), |p| p.into_owned());
    place_keys(keys, base.clone(), source, sample, block, act.length, interp);
}

/// Replace the keys inside the block's span with `source` repeated through it.
fn place_keys<T: Clone>(
    keys: &mut Vec<Key<T>>,
    base: T,
    source: &[Key<T>],
    sample: impl Fn(f32) -> T,
    block: &ActionBlock,
    length: Frame,
    interp: Interpolation,
) {
    let (start, end) = (block.start, block.end());
    keys.retain(|k| k.frame < start || k.frame > end);
    // a rest key, so the frames before the block keep the pose they had
    if keys.is_empty() {
        set_key_in(keys, REST_FRAME, base, interp);
    }
    let pass = f64::from(length.max(1));
    let speed = f64::from(block.speed);
    for n in 0.. {
        let pass_start = start as f64 + f64::from(n) * pass / speed;
        if pass_start >= f64::from(end) {
            break;
        }
        // where one pass meets the next, the frame before holds the end of the first
        let meet = pass_start.round() as Frame;
        if n > 0 && meet - 1 > start && keys.binary_search_by_key(&meet, |k| k.frame).is_ok() {
            let before = (pass - speed) as f32;
            set_key_in(keys, meet - 1, sample(before), interp);
        }
        for k in source {
            let frame = (pass_start + f64::from(k.frame) / speed).round() as Frame;
            if frame <= end {
                set_key_in(keys, frame, k.value.clone(), k.interp);
            }
        }
    }
    if keys.binary_search_by_key(&end, |k| k.frame).is_err() {
        let local = block.sample(length, end as f32).map_or(0.0, |(local, _)| local);
        set_key_in(keys, end, sample(local), interp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Tool};
    use fanimate_core::{Document, Vec2, evaluate};

    /// A rig with one bone and a ten-frame action that turns it from 1 to 2.
    fn rig() -> (Editor, LayerId) {
        let mut doc = Document::new("t", 400.0, 400.0, 24.0);
        let mut skeleton = Skeleton::default();
        skeleton.add("arm", None, Vec2::new(100.0, 100.0), 50.0, 0.0);
        let mut act = RigAction::new("raise", None, 10);
        act.bones.push(fanimate_core::actions::BoneKeys::new(
            0,
            fanimate_core::Channel::new(0.0)
                .with_key(0, 1.0, Interpolation::Linear)
                .with_key(10, 2.0, Interpolation::Linear),
        ));
        skeleton.actions.push(act);
        let layer = doc.new_layer(
            "rig",
            LayerKind::Bone {
                skeleton,
                children: vec![],
            },
        );
        let id = layer.id;
        doc.layers = vec![layer];
        let mut ed = Editor::new(doc);
        ed.selection = vec![id];
        (ed, id)
    }

    fn angle(ed: &Editor, rig: LayerId, frame: f32) -> f32 {
        let (joint, tip) = fanimate_core::measure::bone_points(&ed.doc, rig, frame).unwrap()[0];
        (tip - joint).to_angle()
    }

    #[test]
    fn a_movement_is_placed_as_a_block_that_moves_the_rig_without_keys() {
        let (mut ed, rig) = rig();
        ed.go_to(5);
        ed.run(Action::InsertAction(0));
        assert_eq!(ed.action_blocks(rig).len(), 1);
        assert!(ed.key_frames(rig).is_empty());
        assert!((angle(&ed, rig, 10.0) - 1.5).abs() < 1e-4);
        assert!(angle(&ed, rig, 20.0).abs() < 1e-4, "the keys again after it");
        assert!(fanimate_fnm::required_features(&ed.doc).contains(&"action-blocks@1".to_owned()));
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
        let _ = evaluate(&ed.doc, 10.0);
        ed.run(Action::Delete);
        assert!(
            ed.action_blocks(rig).is_empty(),
            "Delete removes the picked block"
        );
        ed.run(Action::Undo);
        assert_eq!(ed.action_blocks(rig).len(), 1);
    }

    #[test]
    fn a_drag_is_one_undo_step_and_overlapping_blocks_take_rows() {
        let (mut ed, rig) = rig();
        ed.place_block(rig, 0, 1).unwrap();
        ed.place_block(rig, 0, 20).unwrap();
        assert!(ed.begin_block_drag(rig, 1, BlockDragKind::Move, false));
        ed.drag_block(-5);
        ed.drag_block(-15);
        ed.end_block_drag();
        let b = ed.action_blocks(rig)[1];
        assert_eq!((b.start, b.lane), (5, 1));
        ed.run(Action::Undo);
        assert_eq!(ed.action_blocks(rig)[1].start, 20);

        // the left end moves the start and leaves the end where it is
        let before = ed.action_blocks(rig)[1];
        assert!(ed.begin_block_drag(rig, 1, BlockDragKind::RepeatStart, false));
        ed.drag_block(-1000);
        ed.end_block_drag();
        let after = ed.action_blocks(rig)[1];
        assert_eq!((after.start, after.end()), (1, before.end()));
        ed.undo();
        assert!(ed.begin_block_drag(rig, 0, BlockDragKind::Stretch, false));
        ed.drag_block(10);
        ed.end_block_drag();
        let b = ed.action_blocks(rig)[0];
        assert_eq!((b.length, b.speed), (20, 0.5));

        assert!(ed.begin_block_drag(rig, 0, BlockDragKind::Move, true));
        ed.drag_block(60);
        ed.end_block_drag();
        assert_eq!(ed.action_blocks(rig).len(), 3);
        assert_eq!(ed.action_blocks(rig)[0].start, 1, "the original stayed");
    }

    #[test]
    fn a_block_turns_into_keys_that_move_the_same_way() {
        let (mut ed, rig) = rig();
        ed.place_block(rig, 0, 5).unwrap();
        let mut b = ed.action_blocks(rig)[0];
        (b.ease_in, b.ease_out, b.length) = (0, 0, 25);
        ed.set_block(rig, 0, b).unwrap();
        let before: Vec<f32> = [5, 10, 14, 20, 27, 30]
            .iter()
            .map(|f| angle(&ed, rig, *f as f32))
            .collect();
        ed.bake_block(rig, 0).unwrap();
        assert!(ed.action_blocks(rig).is_empty());
        for (f, was) in [5, 10, 14, 20, 27, 30].iter().zip(before) {
            // a key on the frame where one pass ends and the next begins holds one of the two
            if *f != 15 && *f != 25 {
                assert!((angle(&ed, rig, *f as f32) - was).abs() < 0.11, "frame {f}");
            }
        }
        assert_eq!(ed.key_frames(rig).first(), Some(&0), "the rest pose is kept");
    }

    #[test]
    fn a_pose_goes_on_the_frame_as_smooth_keys_and_leaves_earlier_frames_alone() {
        let (mut ed, rig) = rig();
        ed.save_pose_named(rig, "up").unwrap();
        ed.go_to(12);
        ed.tool = Tool::ManipulateBones;
        ed.run(Action::InsertAction(1));
        assert!(ed.action_blocks(rig).is_empty(), "a pose is keys, not a block");
        let keys = &ed.bone(BoneRef { layer: rig, bone: 0 }).unwrap().angle.keys;
        assert_eq!(keys.iter().map(|k| k.frame).collect::<Vec<_>>(), [0, 12]);
        assert!(keys.iter().all(|k| k.interp == Interpolation::Smooth));
    }

    #[test]
    fn a_library_pose_is_applied_once_and_not_copied_again() {
        let (mut ed, rig) = rig();
        ed.save_pose_named(rig, "up").unwrap();
        let pose = ed.pose_for_library(rig, 1).unwrap();
        ed.go_to(8);
        ed.use_library_pose(rig, &pose).unwrap();
        ed.use_library_pose(rig, &pose).unwrap();
        assert_eq!(ed.rig_actions(rig).len(), 2, "no second copy");
        assert!(ed.key_frames(rig).contains(&8));
    }

    #[test]
    fn a_bone_under_a_block_says_so() {
        let (mut ed, rig) = rig();
        ed.place_block(rig, 0, 1).unwrap();
        ed.go_to(5);
        assert_eq!(ed.block_holding(BoneRef { layer: rig, bone: 0 }), Some("raise"));
        ed.go_to(30);
        assert_eq!(ed.block_holding(BoneRef { layer: rig, bone: 0 }), None);
    }
}
