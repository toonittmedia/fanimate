//! Short guides a script or a model reads when a job starts, through the
//! `guide` call. They add to the assistant's main instructions and do not
//! repeat them. A name in backticks is a call (a test checks each one).

/// Each guide, by its topic.
pub const TOPICS: &[(&str, &str)] = &[
    ("rigging", RIGGING),
    ("walk", WALK),
    ("run", RUN),
    ("check", CHECK),
];

const RIGGING: &str = "\
Rigging a character.
1. `add_bone_layer`, then `add_bone` for each part, parents first: hips, spine, head, then thigh L, shin L, foot L, toe L, arm L, forearm L, hand L, and the same with R. The walk and wave find bones by these names.
2. A new bone points the way its parent does (a root points right). Turn it on frame 0 with `set_bone_angle`: 90 is down, -90 is up, measured from the parent.
3. Check joints and tips with `bones` before going on. Fix a mistake with `set_bone_shape`, `set_bone_parent` or `remove_bone`.
4. Put the artwork in the rig with `move_layer` (into), then `bind_layer`: with a bone for a rigid part, without one for a part that bends.
5. Stop knees and elbows bending backwards with `set_bone_limits`. `set_bone_pinned` stops `reach` at that bone.
6. Cut-out parts moved as layers need their pivot at the joint: `set_layer_pivot`.
Turn one limb and look with `render_frame` to see that the artwork follows.";

const WALK: &str = "\
Walking.
1. Call `walk`. It needs thigh and shin bones named with L and R; foot and toe bones let the feet roll.
For running, jumping, standing and gestures, read the run guide.
2. For longer or quicker steps, or walking on the spot, call `walk` again with stride, cycle or in_place.
3. To change one pose, read the keys with `curves`, then `set_bone_keys` for angles, `set_bone_shape` on a frame to move the hips, or `reach` with a shin to place an ankle.
4. By hand, the poses of one step are contact, down, passing and up. The second step is the first with L and R swapped. Arms swing against the legs. The hips are lowest just after contact and highest after passing.
5. Then read the check guide.";

const RUN: &str = "\
Running and other movements.
1. Call `run` for a run that winds up and stops, or with in_place for a loop. It needs hips and thigh and shin bones named with L and R.
2. `jump` jumps on the spot with its crouch and landing; height changes how high.
3. `idle` keeps a standing character alive as a loop. It needs a spine bone.
4. `talk_gesture` moves a hand while someone speaks; beats is how many points it makes, side picks the hand.
5. `wave` waves a hand. All of them write ordinary keys, and calling one again from the same frame replaces it.
6. Then read the check guide.";

const CHECK: &str = "\
Checking a movement.
1. `measure_motion` over the whole range. Fix each fault on the frames it names, then call it again.
2. `render_frame` with several frames to judge poses, with onion for spacing and with trails for arcs.
3. A loop: compare the first and last frames.
4. If a fault is left, say which and on which frames.";
