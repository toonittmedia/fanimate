//! Secondary motion: Bake Spring Motion on the selected bone and the bones
//! below it. The simulation is in `fanimate_core::physics`; this is how the
//! user, a script or a tool runs it as one undo step.

use fanimate_core::physics::{self, BakeReport, Collider, SpringBake, SpringParams, SpringSetup};
use fanimate_core::{Frame, LayerId, LayerKind};

use super::{BoneRef, Editor, StatusKind};

/// What the Secondary motion panel holds besides the spring itself.
#[derive(Clone, Debug, Default)]
pub struct SpringExtra {
    /// Bake a swing that loops.
    pub cycle: bool,
    pub floor: Option<f32>,
    pub colliders: Vec<Collider>,
    /// The bone whose remembered settings were last shown.
    loaded: Option<(LayerId, u32)>,
    /// Whether that bone's swing is out of date, as of a revision.
    stale: Option<(u64, LayerId, u32, bool)>,
}

impl Editor {
    /// The bone and every bone below it, as indexes in its skeleton.
    pub fn bone_and_descendants(&self, b: BoneRef) -> Vec<usize> {
        let Some(skeleton) = self.skeleton(b.layer) else {
            return Vec::new();
        };
        if b.bone >= skeleton.bones.len() {
            return Vec::new();
        }
        let mut below = vec![b.bone];
        // parents come before children, so one pass in order finds every descendant
        for (i, bone) in skeleton.bones.iter().enumerate().skip(b.bone + 1) {
            if bone.parent.is_some_and(|p| below.contains(&p)) {
                below.push(i);
            }
        }
        below
    }

    /// The settings the next bake uses.
    pub fn spring_setup(&self) -> SpringSetup {
        SpringSetup {
            params: self.spring,
            cycle: self.spring_extra.cycle,
            floor: self.spring_extra.floor,
            colliders: self.spring_extra.colliders.clone(),
        }
    }

    fn selected_bone_id(&self) -> Option<(LayerId, u32)> {
        let b = self.selected_bone()?;
        Some((b.layer, self.skeleton(b.layer)?.bones.get(b.bone)?.id))
    }

    /// The remembered swing the selected bone is part of.
    pub fn selected_swing(&self) -> Option<(LayerId, &SpringBake)> {
        let (layer, id) = self.selected_bone_id()?;
        let record = self.skeleton(layer)?.springs.iter().find(|r| r.has(id))?;
        Some((layer, record))
    }

    /// When another bone with a swing is selected, take its settings, so
    /// baking again does what was done before.
    pub fn load_spring_setup(&mut self) {
        let now = self.selected_bone_id();
        if now == self.spring_extra.loaded {
            return;
        }
        self.spring_extra.loaded = now;
        if let Some(setup) = self.selected_swing().map(|(_, r)| r.setup()) {
            self.spring = setup.params;
            self.spring_extra.cycle = setup.cycle;
            self.spring_extra.floor = setup.floor;
            self.spring_extra.colliders = setup.colliders;
        }
    }

    /// Whether the selected bone's swing was baked from motion that has since
    /// changed. Worked out once for each change to the document; while
    /// `busy` (a drag) the last answer is kept.
    pub fn selected_swing_out_of_date(&mut self, busy: bool) -> bool {
        let Some((layer, id)) = self.selected_bone_id() else {
            return false;
        };
        let revision = self.revision();
        if let Some((at, l, b, stale)) = self.spring_extra.stale
            && (l, b) == (layer, id)
            && (busy || at == revision)
        {
            if busy {
                // look again once the drag is over
                self.spring_extra.stale = Some((u64::MAX, l, b, stale));
            }
            return stale;
        }
        let stale = !busy
            && self
                .selected_swing()
                .is_some_and(|(_, record)| self.swing_out_of_date(layer, record));
        if !busy {
            self.spring_extra.stale = Some((revision, layer, id, stale));
        }
        stale
    }

    /// Whether `record`, a swing on `layer`, no longer matches the motion.
    pub fn swing_out_of_date(&self, layer: LayerId, record: &SpringBake) -> bool {
        let Some(skeleton) = self.skeleton(layer) else {
            return false;
        };
        physics::is_out_of_date(
            skeleton,
            record,
            self.doc.fps,
            (self.doc.start, self.doc.end),
            &|frame| physics::layer_world(&self.doc, layer, frame as f32),
        )
    }

    /// Bake Spring Motion in the menu: the selected bone and those below it
    /// (the same bones as before when it already has a swing), over the whole
    /// animation, with the settings in [`Editor::spring_setup`].
    pub(super) fn bake_spring_selected(&mut self) {
        let Some(b) = self.selected_bone() else {
            self.set_status(StatusKind::Info, "Select a bone first.");
            return;
        };
        self.load_spring_setup();
        let ids: Vec<u32> = if let Some((_, record)) = self.selected_swing() {
            record.bones.iter().map(|b| b.bone).collect()
        } else {
            let Some(skeleton) = self.skeleton(b.layer) else {
                return;
            };
            self.bone_and_descendants(b)
                .into_iter()
                .map(|i| skeleton.bones[i].id)
                .collect()
        };
        let (first, last) = (self.doc.start, self.doc.end);
        let setup = self.spring_setup();
        match self.bake_spring_with(b.layer, &ids, &setup, first, last) {
            Ok(report) if !report.settled => self.set_status(
                StatusKind::Info,
                "The swing did not repeat by itself, so it was eased into a loop. Try more damping.",
            ),
            Ok(_) => self.set_status(
                StatusKind::Success,
                if ids.len() == 1 {
                    "Baked the swing on 1 bone".to_owned()
                } else {
                    format!("Baked the swing on {} bones", ids.len())
                },
            ),
            Err(e) => self.set_status(StatusKind::Error, e),
        }
    }

    /// Remove Spring Motion in the menu: the selected bone's swing comes off
    /// and the keys it had before come back.
    pub(super) fn remove_spring_selected(&mut self) {
        let Some((layer, record)) = self.selected_swing() else {
            return;
        };
        let ids: Vec<u32> = record.bones.iter().map(|b| b.bone).collect();
        match self.remove_spring(layer, &ids) {
            Ok(_) => self.set_status(StatusKind::Success, "Removed the swing"),
            Err(e) => self.set_status(StatusKind::Error, e),
        }
    }

    /// Take the swing off the bones named by id, one undo step (see
    /// [`physics::remove_swing`]). Returns how many bones changed.
    pub fn remove_spring(&mut self, layer: LayerId, bone_ids: &[u32]) -> Result<usize, String> {
        if self.editing_blocked() {
            return Err("Pause the animation first.".to_owned());
        }
        let Some(mut skeleton) = self.skeleton(layer).cloned() else {
            return Err("That is not a bone layer.".to_owned());
        };
        let changed = physics::remove_swing(&mut skeleton, bone_ids);
        if changed == 0 {
            return Err("Those bones have no baked swing.".to_owned());
        }
        self.checkpoint("Remove spring motion");
        if let Some(LayerKind::Bone { skeleton: live, .. }) = self.doc.find_mut(layer).map(|l| &mut l.kind) {
            *live = skeleton;
        }
        Ok(changed)
    }

    /// Run the spring on the bones named by id on `layer` over `first..=last`
    /// and write the result as keys, replacing their keys in that range (see
    /// [`physics::bake_spring`]). One undo step; nothing changes when it
    /// fails. Returns how many keys were written.
    pub fn bake_spring(
        &mut self,
        layer: LayerId,
        bone_ids: &[u32],
        params: SpringParams,
        first: Frame,
        last: Frame,
    ) -> Result<usize, String> {
        let setup = SpringSetup {
            params,
            ..SpringSetup::default()
        };
        self.bake_spring_with(layer, bone_ids, &setup, first, last)
            .map(|report| report.keys)
    }

    /// [`bake_spring`](Self::bake_spring) with looping, a floor and body
    /// parts. The bake is remembered on the layer, so it can be done again.
    pub fn bake_spring_with(
        &mut self,
        layer: LayerId,
        bone_ids: &[u32],
        setup: &SpringSetup,
        first: Frame,
        last: Frame,
    ) -> Result<BakeReport, String> {
        if self.editing_blocked() {
            return Err("Pause the animation to bake.".to_owned());
        }
        let fps = self.doc.fps;
        // work on a copy, so a failure leaves the document and the undo history alone
        let mut skeleton = match self.skeleton(layer) {
            Some(s) => s.clone(),
            None => return Err("That is not a bone layer.".to_owned()),
        };
        let mut indexes = Vec::with_capacity(bone_ids.len());
        for id in bone_ids {
            match skeleton.index_of(*id) {
                Some(i) => indexes.push(i),
                None => return Err(format!("There is no bone {id} on that layer.")),
            }
        }
        let world = |frame: Frame| physics::layer_world(&self.doc, layer, frame as f32);
        // inside an action the keys are the action's, not the timeline's: nothing to remember
        let report = if self.doc.action_edit.is_some() {
            physics::bake_in(&mut skeleton, &indexes, setup, fps, first, last, &world)
        } else {
            let whole = (first, last) == (self.doc.start, self.doc.end);
            physics::bake_recorded(&mut skeleton, bone_ids, setup, fps, first, last, whole, &world)
        }
        .map_err(|e| e.to_string())?;
        self.checkpoint("Bake spring motion");
        if let Some(LayerKind::Bone { skeleton: live, .. }) = self.doc.find_mut(layer).map(|l| &mut l.kind) {
            *live = skeleton;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;
    use fanimate_core::{Document, Interpolation, LayerKind, Skeleton};

    /// A bone layer with a three bone tail whose root swings.
    fn rig() -> (Editor, LayerId, Vec<u32>) {
        let mut doc = Document::new("t", 800.0, 600.0, 24.0);
        let mut skeleton = Skeleton::default();
        let root = skeleton.add("root", None, fanimate_core::Vec2::ZERO, 60.0, 0.0);
        let mid = skeleton.add("mid", Some(root), fanimate_core::Vec2::new(60.0, 0.0), 60.0, 0.0);
        skeleton.add("tip", Some(mid), fanimate_core::Vec2::new(60.0, 0.0), 60.0, 0.0);
        skeleton.bones[root].angle.set_key(1, 0.0, Interpolation::Linear);
        skeleton.bones[root].angle.set_key(10, 1.2, Interpolation::Linear);
        skeleton.bones[root].angle.set_key(40, 1.2, Interpolation::Linear);
        let ids = skeleton.bones.iter().map(|b| b.id).collect();
        let layer = doc.new_layer(
            "Rig",
            LayerKind::Bone {
                skeleton,
                children: vec![],
            },
        );
        let id = layer.id;
        doc.layers.push(layer);
        (Editor::new(doc), id, ids)
    }

    fn keys_of(ed: &Editor, layer: LayerId, bone: usize) -> usize {
        ed.skeleton(layer).unwrap().bones[bone].angle.keys.len()
    }

    #[test]
    fn baking_writes_a_key_a_frame_on_the_chosen_bones_in_one_undo_step() {
        let (mut ed, layer, ids) = rig();
        let before = keys_of(&ed, layer, 1);
        let params = SpringParams::default();
        let written = ed.bake_spring(layer, &ids[1..], params, 1, 48).unwrap();
        assert_eq!(written, 96);
        let baked = |ed: &Editor, bone: usize| {
            let keys = &ed.skeleton(layer).unwrap().bones[bone].angle.keys;
            keys.iter().filter(|k| k.frame >= 1).count()
        };
        assert_eq!(baked(&ed, 1), 48);
        let rest = ed.skeleton(layer).unwrap().bones[1].angle.sample(0.0);
        assert_eq!(rest, 0.0, "frame 0 keeps the rest pose");
        assert_eq!(keys_of(&ed, layer, 0), 3, "the root keeps its own keys");
        assert!(ed.dirty);
        ed.run(Action::Undo);
        assert_eq!(keys_of(&ed, layer, 1), before);
        ed.run(Action::Redo);
        assert_eq!(baked(&ed, 2), 48);
    }

    #[test]
    fn a_bad_request_changes_nothing_and_leaves_no_undo_step() {
        let (mut ed, layer, ids) = rig();
        let revision = ed.revision();
        let p = SpringParams::default();
        assert!(
            ed.bake_spring(layer, &[999], p, 1, 10)
                .unwrap_err()
                .contains("no bone")
        );
        assert!(ed.bake_spring(LayerId(9999), &ids, p, 1, 10).is_err());
        assert!(ed.bake_spring(layer, &ids, p, 20, 10).is_err());
        let bad = SpringParams {
            stiffness: f32::NAN,
            ..p
        };
        assert!(ed.bake_spring(layer, &ids, bad, 1, 10).is_err());
        assert_eq!(ed.revision(), revision);
        ed.playing = true;
        assert!(ed.bake_spring(layer, &ids, p, 1, 10).is_err());
        assert_eq!(keys_of(&ed, layer, 1), 0);
    }

    #[test]
    fn a_swing_is_remembered_flagged_when_the_body_moves_and_baked_again_in_one_step() {
        let (mut ed, layer, _) = rig();
        ed.bone = Some(BoneRef { layer, bone: 1 });
        ed.spring = fanimate_core::physics::SpringPreset::Tail.params();
        ed.spring_extra.cycle = true;
        ed.run(Action::BakeSpring);
        assert!(ed.can_run(Action::RemoveSpring));
        assert!(!ed.selected_swing_out_of_date(false));
        ed.checkpoint("Move");
        let position = &mut ed.doc.find_mut(layer).unwrap().transform.position;
        position.set_key(1, fanimate_core::Vec2::ZERO, Interpolation::Smooth);
        position.set_key(20, fanimate_core::Vec2::new(0.0, 90.0), Interpolation::Smooth);
        assert!(ed.selected_swing_out_of_date(false), "the layer moves now");
        // another bone's settings replace these, coming back brings them again
        ed.bone = Some(BoneRef { layer, bone: 0 });
        ed.load_spring_setup();
        ed.spring = SpringParams::default();
        ed.spring_extra.cycle = false;
        ed.bone = Some(BoneRef { layer, bone: 2 });
        ed.load_spring_setup();
        assert!(ed.spring_extra.cycle);
        assert_eq!(ed.spring, fanimate_core::physics::SpringPreset::Tail.params());
        ed.run(Action::BakeSpring);
        assert_eq!(ed.skeleton(layer).unwrap().springs.len(), 1);
        assert_eq!(ed.skeleton(layer).unwrap().springs[0].bones.len(), 2);
        assert!(!ed.selected_swing_out_of_date(false));
        ed.run(Action::RemoveSpring);
        assert_eq!(keys_of(&ed, layer, 1), 0);
        assert!(ed.skeleton(layer).unwrap().springs.is_empty());
        ed.run(Action::Undo);
        assert!(keys_of(&ed, layer, 1) > 40);
    }

    #[test]
    fn the_menu_command_bakes_the_selected_bone_and_everything_below_it() {
        let (mut ed, layer, _) = rig();
        assert!(!ed.can_run(Action::BakeSpring), "needs a bone");
        ed.bone = Some(BoneRef { layer, bone: 1 });
        assert!(ed.can_run(Action::BakeSpring));
        assert_eq!(ed.bone_and_descendants(BoneRef { layer, bone: 1 }), vec![1, 2]);
        assert_eq!(ed.bone_and_descendants(BoneRef { layer, bone: 0 }), vec![0, 1, 2]);
        assert!(ed.bone_and_descendants(BoneRef { layer, bone: 9 }).is_empty());
        ed.run(Action::BakeSpring);
        assert!(keys_of(&ed, layer, 1) > 40 && keys_of(&ed, layer, 2) > 40);
        assert_eq!(keys_of(&ed, layer, 0), 3, "not the root");
        // the settings in the editor are the ones used: a stiffer spring swings less
        let (mut stiff, layer2, _) = rig();
        stiff.spring = SpringParams {
            stiffness: 3000.0,
            damping: 120.0,
            inertia: 0.2,
            ..SpringParams::default()
        };
        stiff.bone = Some(BoneRef {
            layer: layer2,
            bone: 1,
        });
        stiff.run(Action::BakeSpring);
        let reach = |e: &Editor, l| {
            e.skeleton(l).unwrap().bones[1]
                .angle
                .keys
                .iter()
                .map(|k| k.value.abs())
                .fold(0.0f32, f32::max)
        };
        assert!(reach(&stiff, layer2) < reach(&ed, layer));
    }
}
