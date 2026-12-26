//! Secondary motion: a bone that follows its keyed angle on a spring, and is
//! thrown about by what carries it (the turning of the bones above it, and
//! the travel, bounce and sway of its joint, from bones and layers alike), so
//! a tail, an ear or a scarf swings and settles by itself. It can stop at a
//! floor line and at the body, and can bake a swing that loops. The camera
//! takes no part.
//!
//! The simulation is a [`Stepper`]: where a bone is on frame 80 is a pure
//! function of its settings and the keyed motion, so the playhead may jump
//! anywhere and show the same thing. Its result is meant to be **baked to
//! keys** ([`bake_spring`]): ordinary keys on the bone's angle, one a frame,
//! that the animator can then edit, retime or delete. A baked file needs
//! nothing from this module to play, so projects stay readable by every
//! program that reads bones. [`SpringBake`] remembers how a bake was made, so
//! it can be done again after the body's motion changes.

use glam::{Affine2, Vec2};
use serde::{Deserialize, Serialize};

use crate::anim::{Frame, Interpolation, Key, REST_FRAME, set_key_in};
use crate::bones::Skeleton;
use crate::scene::{Document, Layer, LayerId, LayerKind};
use crate::stateful::{StateCache, Stepper};

/// The longest range baked in one go, in frames (about 14 minutes at 24 a second).
pub const MAX_BAKE_FRAMES: Frame = 20_000;

/// The most body parts a swing is kept out of.
pub const MAX_COLLIDERS: usize = 32;

/// The most substeps a frame is divided into, to keep a stiff spring stable.
const MAX_SUBSTEPS: u32 = 256;

/// The most times a cycle is run while waiting for the swing to repeat.
const MAX_CYCLES: usize = 200;

/// The hardest the travel of a joint throws a bone, and the fastest a bone
/// turns, so a layer that jumps across the page cannot spin it wildly.
const MAX_PUSH: f32 = 1_500.0;
const MAX_TURN_SPEED: f32 = 60.0;

/// How far from its key, in radians, a bone swings before the spring starts to
/// stiffen, so a hard bounce cannot fold a tail back or spin a scarf round.
const EASY_SWING: f32 = 1.1;
const STIFFENING: f32 = 12.0;

/// How a spring behaves.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpringParams {
    /// How hard the bone is pulled back to its keyed angle, in 1/s squared.
    /// 100 is a loose tail, 1000 a stiff one.
    pub stiffness: f32,
    /// How fast the swing dies away, in 1/s. About twice the square root of
    /// the stiffness is the least that stops it overshooting.
    pub damping: f32,
    /// How much the turning of the bones above throws it: 0 none, 1 as a
    /// free weight would be, more for an exaggerated whip.
    pub inertia: f32,
    /// How much the travel of the bone's joint throws it (a body bouncing,
    /// swaying or walking): 0 none, 1 as a free weight would be.
    pub movement: f32,
    /// How hard gravity pulls the bone down the canvas, as a turning
    /// acceleration in 1/s squared: a bone pointing sideways sags towards
    /// hanging, one already hanging is not pulled. 0 is none; 10 droops a
    /// loose tail gently.
    pub gravity: f32,
    /// How hard a steady wind blows the bone to the right (negative, to the
    /// left), in the same units: a bone hanging down is swung out sideways
    /// until the spring holds it.
    pub wind: f32,
}

impl Default for SpringParams {
    fn default() -> Self {
        Self {
            stiffness: 120.0,
            damping: 8.0,
            inertia: 1.0,
            movement: 1.0,
            gravity: 0.0,
            wind: 0.0,
        }
    }
}

impl SpringParams {
    pub const STIFFNESS_RANGE: (f32, f32) = (0.0, 10_000.0);
    pub const DAMPING_RANGE: (f32, f32) = (0.0, 1_000.0);
    pub const INERTIA_RANGE: (f32, f32) = (0.0, 10.0);
    pub const MOVEMENT_RANGE: (f32, f32) = (0.0, 10.0);
    pub const GRAVITY_RANGE: (f32, f32) = (0.0, 200.0);
    pub const WIND_RANGE: (f32, f32) = (-200.0, 200.0);

    /// Whether every value is a number within its range.
    pub fn is_sound(&self) -> bool {
        let within = |v: f32, (lo, hi): (f32, f32)| v.is_finite() && (lo..=hi).contains(&v);
        within(self.stiffness, Self::STIFFNESS_RANGE)
            && within(self.damping, Self::DAMPING_RANGE)
            && within(self.inertia, Self::INERTIA_RANGE)
            && within(self.movement, Self::MOVEMENT_RANGE)
            && within(self.gravity, Self::GRAVITY_RANGE)
            && within(self.wind, Self::WIND_RANGE)
    }

    /// The same, with every value held in its range (a value that is not a
    /// number takes the default).
    pub fn held(self) -> Self {
        let d = Self::default();
        let hold = |v: f32, default: f32, (lo, hi): (f32, f32)| {
            if v.is_finite() { v.clamp(lo, hi) } else { default }
        };
        Self {
            stiffness: hold(self.stiffness, d.stiffness, Self::STIFFNESS_RANGE),
            damping: hold(self.damping, d.damping, Self::DAMPING_RANGE),
            inertia: hold(self.inertia, d.inertia, Self::INERTIA_RANGE),
            movement: hold(self.movement, d.movement, Self::MOVEMENT_RANGE),
            gravity: hold(self.gravity, d.gravity, Self::GRAVITY_RANGE),
            wind: hold(self.wind, d.wind, Self::WIND_RANGE),
        }
    }
}

/// Ready-made settings for the things that usually swing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpringPreset {
    Hair,
    Tail,
    Cloth,
    Ear,
}

impl SpringPreset {
    pub const ALL: [Self; 4] = [Self::Hair, Self::Tail, Self::Cloth, Self::Ear];

    /// The plain name shown to the animator, and taken by scripts in lower case.
    pub fn name(self) -> &'static str {
        match self {
            Self::Hair => "Hair",
            Self::Tail => "Tail",
            Self::Cloth => "Cloth",
            Self::Ear => "Ear",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(name))
    }

    pub fn params(self) -> SpringParams {
        let (stiffness, damping, inertia, movement, gravity) = match self {
            Self::Hair => (110.0, 13.0, 0.7, 0.7, 8.0),
            Self::Tail => (150.0, 13.0, 0.8, 0.7, 0.0),
            Self::Cloth => (70.0, 12.0, 0.6, 0.6, 25.0),
            Self::Ear => (400.0, 20.0, 0.7, 0.6, 0.0),
        };
        SpringParams {
            stiffness,
            damping,
            inertia,
            movement,
            gravity,
            wind: 0.0,
        }
    }
}

/// A part of the body the swinging bones stay out of: a rounded bar along a
/// bone, `radius` document units thick on each side.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collider {
    /// The bone's id.
    pub bone: u32,
    pub radius: f32,
}

/// Everything about a bake but which bones and which frames.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpringSetup {
    pub params: SpringParams,
    /// Bake a swing that repeats without a jump, for walks and idles.
    pub cycle: bool,
    /// The bones stop at this height on the canvas (document y, downwards).
    pub floor: Option<f32>,
    pub colliders: Vec<Collider>,
}

impl SpringSetup {
    pub fn is_sound(&self) -> bool {
        self.params.is_sound()
            && self.floor.is_none_or(f32::is_finite)
            && self.colliders.len() <= MAX_COLLIDERS
            && self
                .colliders
                .iter()
                .all(|c| c.radius.is_finite() && c.radius >= 0.0)
    }
}

/// One bone of a remembered bake.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BakedBone {
    pub bone: u32,
    /// The bone's own angle keys in the range before it was baked: what the
    /// spring follows. Baking again starts from these, never from the swing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source: Vec<Key<f32>>,
}

/// How a swing was baked. The keys themselves are ordinary keys on the bones;
/// this is only for baking again and for telling that the body has moved since.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpringBake {
    pub bones: Vec<BakedBone>,
    #[serde(default)]
    pub settings: SpringParams,
    pub start: Frame,
    pub end: Frame,
    /// The range was the whole animation.
    #[serde(default)]
    pub whole: bool,
    #[serde(default)]
    pub cycle: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<Collider>,
    /// A fingerprint of the motion the swing was made from.
    #[serde(default)]
    pub stamp: u64,
}

impl SpringBake {
    pub fn setup(&self) -> SpringSetup {
        SpringSetup {
            params: self.settings,
            cycle: self.cycle,
            floor: self.floor,
            colliders: self.colliders.clone(),
        }
    }

    pub fn has(&self, bone: u32) -> bool {
        self.bones.iter().any(|b| b.bone == bone)
    }
}

/// Bone layer space to document space on `frame`: the layer's transform and
/// those of the layers it is in. The camera is not part of it.
pub fn layer_world(doc: &Document, id: LayerId, frame: f32) -> Affine2 {
    fn find(layers: &[Layer], id: LayerId, frame: f32, above: Affine2) -> Option<Affine2> {
        for layer in layers {
            let here = above * layer.transform.sample(frame).to_affine();
            if layer.id == id {
                return Some(here);
            }
            let children = match &layer.kind {
                LayerKind::Group { children }
                | LayerKind::Switch { children, .. }
                | LayerKind::Bone { children, .. } => children,
                _ => continue,
            };
            if let Some(found) = find(children, id, frame, here) {
                return Some(found);
            }
        }
        None
    }
    find(&doc.layers, id, frame, Affine2::IDENTITY).unwrap_or(Affine2::IDENTITY)
}

/// Where a spring is and how fast it is going.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringState {
    pub angle: f32,
    pub velocity: f32,
}

/// A rounded bar, in document units.
#[derive(Clone, Copy, Debug)]
pub struct Capsule {
    pub a: Vec2,
    pub b: Vec2,
    pub radius: f32,
}

impl Capsule {
    /// How far inside the bar `p` is; negative outside.
    fn depth(&self, p: Vec2) -> f32 {
        let along = self.b - self.a;
        let t = if along.length_squared() > 1e-6 {
            ((p - self.a).dot(along) / along.length_squared()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.radius - p.distance(self.a + along * t)
    }
}

/// What is around one swinging bone, one value per frame like the targets.
/// Everything empty (the default) is a bone whose joint never travels and
/// that nothing stops.
#[derive(Clone, Copy, Debug, Default)]
pub struct Surroundings<'a> {
    /// The throw from the travel of the joint, as a force in the units of
    /// gravity, pointing on the canvas.
    pub push: &'a [Vec2],
    /// The joint on the canvas and the bone's length there, which a
    /// stretched bone changes from frame to frame.
    pub joints: &'a [Vec2],
    pub lengths: &'a [f32],
    pub capsules: &'a [Vec<Capsule>],
    pub floor: Option<f32>,
    /// Where the layers above mirror the bone, so its angle runs the other
    /// way; a layer can be flipped part way through.
    pub mirrored: &'a [bool],
}

/// One bone's angle on a spring. `target` is the keyed angle and `drive` the
/// angular acceleration of what is above it, both one value per frame from
/// the frame before the first (index 0) to the frame after the last; with
/// `wrap` they hold one cycle, the first frame at index 0.
pub struct AngleSpring<'a> {
    pub params: SpringParams,
    pub fps: f32,
    /// The first frame that is stepped; `target[0]` is the frame before it.
    pub first: Frame,
    pub target: &'a [f32],
    pub drive: &'a [f32],
    /// The canvas angle of the bone's parent on every frame (the turning of everything above it),
    /// the same length as `target`: with the bone's own angle it says which way the bone points,
    /// which is what gravity and wind push against.
    pub above: &'a [f32],
    /// The angles the bone may not leave, relative to its parent.
    pub limits: Option<[f32; 2]>,
    pub around: Surroundings<'a>,
    /// The inputs repeat: they are one cycle long.
    pub wrap: bool,
}

/// Blend two values of a per-frame list, a missing one being the last.
fn at<T: Copy + Default>(values: &[T], index: usize) -> T {
    values.get(index).or(values.last()).copied().unwrap_or_default()
}

impl AngleSpring<'_> {
    /// How far into the floor or the body the bone is at angle `x`, sampled
    /// at the fractions of its length in `along`.
    fn depth(&self, x: f32, pose: &Pose<'_>, along: &[f32]) -> f32 {
        let turn = if pose.mirrored { -x } else { x };
        let dir = Vec2::from_angle(pose.above + turn);
        let mut deepest = f32::NEG_INFINITY;
        for t in along {
            let p = pose.joint + dir * (pose.length * t);
            if let Some(floor) = self.around.floor {
                deepest = deepest.max(p.y - floor);
            }
            for c in pose.from.iter().zip(pose.to) {
                let (from, to) = c;
                let capsule = Capsule {
                    a: from.a.lerp(to.a, pose.along),
                    b: from.b.lerp(to.b, pose.along),
                    radius: to.radius,
                };
                deepest = deepest.max(capsule.depth(p));
            }
        }
        deepest
    }

    /// Move a bone that has swung into something back to its surface. Returns
    /// the angle it may be at, or `None` when it was clear or cannot get out.
    fn stop(&self, x: f32, before: f32, pose: &Pose<'_>) -> Option<f32> {
        const CLEAR: f32 = 0.01;
        const STEP: f32 = 0.035;
        const WHOLE: [f32; 4] = [0.4, 0.6, 0.8, 1.0];
        const TIP: [f32; 1] = [1.0];
        // a bone whose root is inside the body can still keep its tip out
        for along in [&WHOLE[..], &TIP[..]] {
            if self.depth(x, pose, along) <= CLEAR {
                return None;
            }
            if self.depth(before, pose, along) <= CLEAR {
                let (mut free, mut blocked) = (before, x);
                for _ in 0..12 {
                    let mid = 0.5 * (free + blocked);
                    if self.depth(mid, pose, along) <= CLEAR {
                        free = mid;
                    } else {
                        blocked = mid;
                    }
                }
                return Some(free);
            }
            // something moved into it: the nearest way out from where it was
            for k in 1..=90 {
                let step = STEP * k as f32;
                for candidate in [before + step, before - step] {
                    if self.depth(candidate, pose, along) <= CLEAR {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }
}

/// Where the surroundings are part-way between two frames.
struct Pose<'a> {
    joint: Vec2,
    length: f32,
    above: f32,
    from: &'a [Capsule],
    to: &'a [Capsule],
    along: f32,
    mirrored: bool,
}

impl Stepper for AngleSpring<'_> {
    type State = SpringState;

    fn initial(&self) -> SpringState {
        SpringState {
            angle: at(self.target, 0),
            velocity: 0.0,
        }
    }

    fn step(&self, before: &SpringState, frame: Frame) -> SpringState {
        let p = self.params.held();
        let fps = if self.fps.is_finite() {
            self.fps.clamp(1.0, 480.0)
        } else {
            24.0
        };
        let (i0, i1) = if self.wrap {
            let n = i64::from(u32::try_from(self.target.len().max(1)).unwrap_or(1));
            let i = i64::from(frame) - i64::from(self.first);
            ((i - 1).rem_euclid(n) as usize, i.rem_euclid(n) as usize)
        } else {
            let i = (i64::from(frame) - i64::from(self.first) + 1).max(1) as usize;
            (i - 1, i)
        };
        let (t0, t1) = (at(self.target, i0), at(self.target, i1));
        let (d0, d1) = (at(self.drive, i0), at(self.drive, i1));
        let (w0, w1) = (at(self.above, i0), at(self.above, i1));
        let around = &self.around;
        let (f0, f1) = (at(around.push, i0), at(around.push, i1));
        let (j0, j1) = (at(around.joints, i0), at(around.joints, i1));
        let capsules = |i: usize| {
            around
                .capsules
                .get(i)
                .or(around.capsules.last())
                .map_or(&[][..], Vec::as_slice)
        };
        let (l0, l1) = (at(around.lengths, i0), at(around.lengths, i1));
        let stops = l0.max(l1) > 0.0 && (around.floor.is_some() || !around.capsules.is_empty());
        let mirrored = at(around.mirrored, i1);
        // across a flip the direction above changes at once
        let flips = at(around.mirrored, i0) != mirrored;
        let sign = if mirrored { -1.0 } else { 1.0 };
        let frame_dt = 1.0 / fps;
        // fast springs get shorter steps, so they stay stable
        let past = ((before.angle - at(self.target, i1)).abs() - EASY_SWING).max(0.0);
        let stiffest = p.stiffness * (1.0 + 3.0 * STIFFENING * past * past);
        let fastest = stiffest.sqrt().max(p.damping);
        let substeps = ((fastest * frame_dt / 0.25).ceil() as u32).clamp(1, MAX_SUBSTEPS);
        let dt = frame_dt / substeps as f32;
        let (mut x, mut v) = (before.angle, before.velocity);
        for s in 0..substeps {
            let along = (s as f32 + 1.0) / substeps as f32;
            let target = t0 + (t1 - t0) * along;
            let drive = d0 + (d1 - d0) * along;
            // gravity pulls down the canvas (y grows downwards), wind to the right and a
            // travelling joint against its acceleration: each pushes across the bone, so it
            // turns the bone by the part of the force at right angles to it
            let above = if flips { w1 } else { w0 + (w1 - w0) * along };
            let world = above + sign * x;
            let force = Vec2::new(p.wind, p.gravity) + f0.lerp(f1, along);
            let field = force.y * world.cos() - force.x * world.sin();
            let off = target - x;
            let past = (off.abs() - EASY_SWING).max(0.0);
            let pull = p.stiffness * off * (1.0 + STIFFENING * past * past);
            let a = pull - p.damping * v - p.inertia * drive + sign * field;
            let was = x;
            v = (v + a * dt).clamp(-MAX_TURN_SPEED, MAX_TURN_SPEED);
            x += v * dt;
            if let Some([lo, hi]) = self.limits
                && lo <= hi
            {
                if x < lo {
                    (x, v) = (lo, v.max(0.0));
                } else if x > hi {
                    (x, v) = (hi, v.min(0.0));
                }
            }
            if stops {
                let pose = Pose {
                    joint: j0.lerp(j1, along),
                    length: l0 + (l1 - l0) * along,
                    above,
                    from: capsules(i0),
                    to: capsules(i1),
                    along,
                    mirrored,
                };
                if let Some(free) = self.stop(x, was, &pose) {
                    // the limits hold even against the floor and the body
                    let free = match self.limits {
                        Some([lo, hi]) if lo <= hi => free.clamp(lo, hi),
                        _ => free,
                    };
                    (x, v) = (free, 0.0);
                }
            }
        }
        if x.is_finite() && v.is_finite() {
            SpringState {
                angle: x,
                velocity: v,
            }
        } else {
            // cannot happen with the clamps above; if it ever did, follow the key
            SpringState {
                angle: t1,
                velocity: 0.0,
            }
        }
    }
}

/// Why a bake could not be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BakeError {
    /// A bone that is not in the skeleton.
    NoSuchBone(usize),
    /// The same bone twice.
    RepeatedBone(usize),
    /// The last frame is before the first, or the range is longer than [`MAX_BAKE_FRAMES`].
    BadRange,
    /// The settings are not numbers within their ranges.
    BadSettings,
    /// Nothing to bake.
    NoBones,
}

impl std::fmt::Display for BakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchBone(i) => write!(f, "there is no bone {i}"),
            Self::RepeatedBone(i) => write!(f, "bone {i} was named twice"),
            Self::BadRange => write!(
                f,
                "the frames must run from the first to a later one, at most {MAX_BAKE_FRAMES} of them"
            ),
            Self::BadSettings => write!(f, "the spring settings must be numbers within their ranges"),
            Self::NoBones => write!(f, "choose a bone to bake"),
        }
    }
}

impl std::error::Error for BakeError {}

/// What a bake did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BakeReport {
    pub keys: usize,
    /// False when a looping bake never repeated by itself and had to be
    /// eased into a loop: more damping helps.
    pub settled: bool,
}

/// Where the bone layer is on each frame: bone layer space to document space.
pub type World<'a> = &'a dyn Fn(Frame) -> Affine2;

/// Run the spring on every bone of `bones` (indexes into the skeleton, any
/// order) over frames `first..=last` and write the result as an angle key on
/// every frame, replacing the keys the bone had in that range, for a bone
/// layer that does not move and with nothing to stop at. A bone follows the
/// bones above it in the chain as they were *after* baking, so a tail of
/// several bones whips along its length.
///
/// The keys the bones had before are the spring's targets, so baking the same
/// range twice would spring the spring: [`bake_recorded`] starts again from
/// the old keys. Returns how many keys were written.
pub fn bake_spring(
    skeleton: &mut Skeleton,
    bones: &[usize],
    params: SpringParams,
    fps: f32,
    first: Frame,
    last: Frame,
) -> Result<usize, BakeError> {
    let setup = SpringSetup {
        params,
        ..SpringSetup::default()
    };
    bake_in(skeleton, bones, &setup, fps, first, last, &|_| Affine2::IDENTITY).map(|r| r.keys)
}

fn check(
    skeleton: &Skeleton,
    bones: &[usize],
    setup: &SpringSetup,
    fps: f32,
    first: Frame,
    last: Frame,
) -> Result<Vec<usize>, BakeError> {
    if bones.is_empty() {
        return Err(BakeError::NoBones);
    }
    if !setup.is_sound() || !fps.is_finite() || fps <= 0.0 {
        return Err(BakeError::BadSettings);
    }
    if first < 0 || last < first || last - first >= MAX_BAKE_FRAMES {
        return Err(BakeError::BadRange);
    }
    let mut order: Vec<usize> = Vec::with_capacity(bones.len());
    for &b in bones {
        if b >= skeleton.bones.len() {
            return Err(BakeError::NoSuchBone(b));
        }
        if order.contains(&b) {
            return Err(BakeError::RepeatedBone(b));
        }
        order.push(b);
    }
    // parents come before children in a skeleton, so ascending order bakes a bone after the ones above it
    order.sort_unstable();
    Ok(order)
}

/// How a list changes from one frame to the next, and how that changes: the
/// acceleration. `cycle` treats the list as one turn of a loop.
fn acceleration<T>(values: &[T], fps: f32, cycle: bool, size: impl Fn(T) -> f32) -> Vec<T>
where
    T: Copy
        + Default
        + std::ops::Sub<Output = T>
        + std::ops::Add<Output = T>
        + std::ops::Mul<f32, Output = T>,
{
    let n = values.len();
    let mut out = vec![T::default(); n];
    if n < 3 {
        return out;
    }
    let fps2 = fps * fps;
    if !cycle {
        for i in 1..n - 1 {
            out[i] = (values[i + 1] - values[i] - (values[i] - values[i - 1])) * fps2;
        }
        return out;
    }
    let mut step: Vec<T> = (0..n).map(|i| values[(i + 1) % n] - values[i]).collect();
    // a body that travels jumps back to where it started; that jump is not a movement
    let largest = step[..n - 1].iter().map(|s| size(*s)).fold(0.0f32, f32::max);
    if size(step[n - 1]) > largest * 3.0 + 1e-3 {
        step[n - 1] = (step[n - 2] + step[0]) * 0.5;
    }
    for i in 0..n {
        out[i] = (step[i] - step[(i + n - 1) % n]) * fps2;
    }
    out
}

/// The bones above `bone`, itself not among them.
fn ancestors(skeleton: &Skeleton, bone: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut up = skeleton.bones[bone].parent;
    while let Some(p) = up.filter(|&p| p < skeleton.bones.len() && out.len() < skeleton.bones.len()) {
        out.push(p);
        up = skeleton.bones[p].parent;
    }
    out
}

/// Every bone posed in bone layer space on `frame` (moved and stretched as
/// keyed there), with `angle` giving each bone's angle.
fn posed(skeleton: &Skeleton, frame: Frame, angle: impl Fn(usize) -> f32) -> Vec<Affine2> {
    let angles: Vec<f32> = (0..skeleton.bones.len()).map(angle).collect();
    let mut poses = Vec::with_capacity(angles.len());
    skeleton.pose_from_at(&angles, frame as f32, &mut poses);
    poses
}

/// Whether the motion around the bones ends where it starts, so the last
/// frame is the first one again.
fn closes(skeleton: &Skeleton, first: Frame, last: Frame, world: World<'_>) -> bool {
    let same = |a: Frame, b: Frame| {
        world(a).abs_diff_eq(world(b), 1e-3)
            && skeleton.bones.iter().all(|bone| {
                let (a, b) = (a as f32, b as f32);
                (bone.angle.sample(a) - bone.angle.sample(b)).abs() < 1e-4
                    && bone.shift_at(a).abs_diff_eq(bone.shift_at(b), 1e-3)
                    && (bone.stretch_at(a) - bone.stretch_at(b)).abs() < 1e-4
            })
    };
    last - first >= 2 && same(first, last) && (first + 1..last).any(|f| !same(first, f))
}

/// [`bake_spring`] with the bone layer moving as `world` says, stopping at
/// the floor and body parts of `setup`, and looping if it asks for it.
pub fn bake_in(
    skeleton: &mut Skeleton,
    bones: &[usize],
    setup: &SpringSetup,
    fps: f32,
    first: Frame,
    last: Frame,
    world: World<'_>,
) -> Result<BakeReport, BakeError> {
    let order = check(skeleton, bones, setup, fps, first, last)?;
    let frames = (last - first + 1) as usize;
    let original = skeleton.clone();
    let cycle = setup.cycle && frames >= 3;
    let period = if cycle && closes(&original, first, last, world) {
        frames - 1
    } else {
        frames
    };
    // a loop holds one cycle; otherwise one value per frame from the one before the first to the
    // one after the last. Frame 0 is the rest pose, so it is never "the frame before".
    let len = if cycle { period } else { frames + 2 };
    let frame_of = |i: usize| {
        if cycle {
            first + i as Frame
        } else {
            (first - 1 + i as Frame).max(first.min(1))
        }
    };
    let worlds: Vec<Affine2> = (0..len).map(|i| world(frame_of(i))).collect();
    let mirrored: Vec<bool> = worlds.iter().map(|w| w.matrix2.determinant() < 0.0).collect();
    let sign: Vec<f32> = mirrored.iter().map(|&m| if m { -1.0 } else { 1.0 }).collect();
    let mut layer_turn: Vec<f32> = worlds.iter().map(|w| w.matrix2.x_axis.to_angle()).collect();
    for i in 1..len {
        let step = layer_turn[i] - layer_turn[i - 1];
        layer_turn[i] -= (step / std::f32::consts::TAU).round() * std::f32::consts::TAU;
    }
    // how the layers turn the bone, in the bone's own direction: a flip is not a turn
    let mut spin: Vec<f32> = vec![sign[0] * layer_turn[0]];
    for i in 1..len {
        let step = if mirrored[i] == mirrored[i - 1] {
            sign[i] * (layer_turn[i] - layer_turn[i - 1])
        } else {
            0.0
        };
        spin.push(spin[i - 1] + step);
    }

    let mut baked: Vec<Option<Vec<f32>>> = vec![None; original.bones.len()];
    let mut report = BakeReport {
        keys: 0,
        settled: true,
    };

    for &bone in &order {
        let angle = |b: usize, i: usize| {
            baked[b].as_ref().map_or_else(
                || original.bones[b].angle.sample(frame_of(i) as f32),
                |sim| sim[i],
            )
        };
        let target: Vec<f32> = (0..len)
            .map(|i| original.bones[bone].angle.sample(frame_of(i) as f32))
            .collect();
        let up = ancestors(&original, bone);
        let local: Vec<f32> = (0..len).map(|i| up.iter().map(|&p| angle(p, i)).sum()).collect();
        let above: Vec<f32> = (0..len).map(|i| layer_turn[i] + sign[i] * local[i]).collect();
        // the turning of everything above, in the bone's own direction
        let turning: Vec<f32> = (0..len).map(|i| local[i] + spin[i]).collect();
        let mut drive = acceleration(&turning, fps, cycle, f32::abs);
        let keyed = |i: usize, k: usize| original.bones[k].angle.sample(frame_of(i) as f32);
        let joint_on = |i: usize, turn: &dyn Fn(usize) -> f32| {
            worlds[i].transform_point2(posed(&original, frame_of(i), turn)[bone].translation)
        };
        let joints: Vec<Vec2> = (0..len).map(|i| joint_on(i, &|k| angle(k, i))).collect();
        let keyed_joints: Vec<Vec2> = (0..len).map(|i| joint_on(i, &|k| keyed(i, k))).collect();
        let lengths: Vec<f32> = (0..len)
            .map(|i| {
                let b = &original.bones[bone];
                b.length.abs() * b.stretch_at(frame_of(i) as f32) * worlds[i].matrix2.x_axis.length()
            })
            .collect();
        // what throws the bone: the travel of its joint as the body is keyed. The swing of
        // sprung bones above is left out, their turning already whips it
        let mut travel = acceleration(&keyed_joints, fps, cycle, Vec2::length);
        if !cycle && len > 3 {
            drive[0] = drive[1];
            drive[len - 1] = drive[len - 2];
            // the body was already moving before the range and goes on after it
            travel[1] = Vec2::ZERO;
            travel[len - 2] = Vec2::ZERO;
        }
        // the joint leaping to the other side in a flip throws nothing
        for i in 1..len {
            if mirrored[i] != mirrored[i - 1] {
                travel[i - 1] = Vec2::ZERO;
                travel[i] = Vec2::ZERO;
            }
        }
        let push: Vec<Vec2> = travel
            .iter()
            .zip(&lengths)
            .map(|(a, length)| (*a * (-setup.params.movement / length.max(10.0))).clamp_length_max(MAX_PUSH))
            .collect();
        // a bone does not run into itself or what hangs from it
        let hard: Vec<(usize, f32)> = setup
            .colliders
            .iter()
            .filter_map(|c| Some((original.index_of(c.bone)?, c.radius)))
            .filter(|(c, _)| *c != bone && !ancestors(&original, *c).contains(&bone))
            .collect();
        let capsules: Vec<Vec<Capsule>> = if hard.is_empty() {
            Vec::new()
        } else {
            (0..len)
                .map(|i| {
                    hard.iter()
                        .map(|&(c, radius)| {
                            let pose = posed(&original, frame_of(i), |k| angle(k, i))[c];
                            let long =
                                original.bones[c].length * original.bones[c].stretch_at(frame_of(i) as f32);
                            let tip = pose.transform_point2(Vec2::new(long, 0.0));
                            Capsule {
                                a: worlds[i].transform_point2(pose.translation),
                                b: worlds[i].transform_point2(tip),
                                radius,
                            }
                        })
                        .collect()
                })
                .collect()
        };

        let spring = AngleSpring {
            params: setup.params,
            fps,
            first,
            target: &target,
            drive: &drive,
            above: &above,
            limits: original.bones[bone].limits,
            around: Surroundings {
                push: &push,
                joints: &joints,
                lengths: &lengths,
                capsules: &capsules,
                floor: setup.floor,
                mirrored: &mirrored,
            },
            wrap: cycle,
        };
        let sim = if cycle {
            let (sim, settled) = looped(&spring, first, period);
            report.settled &= settled;
            sim
        } else {
            let mut cache = StateCache::new(24);
            let mut sim = vec![0.0f32; len];
            sim[0] = target[0];
            // one frame past the end too, so what hangs below does not see the
            // bone leap back to its key there
            for j in 0..len - 1 {
                sim[j + 1] = cache.state_at(&spring, 0, first, first + j as Frame).angle;
            }
            sim
        };
        // replace the bone's keys in the range with one a frame
        let channel = &mut skeleton.bones[bone].angle;
        let rest = channel.sample(REST_FRAME as f32);
        let seeds = first > REST_FRAME && !channel.keys.iter().any(|k| k.frame < first);
        channel.keys.retain(|k| k.frame < first || k.frame > last);
        for j in 0..frames {
            let value = if cycle { sim[j % period] } else { sim[j + 1] };
            set_key_in(
                &mut channel.keys,
                first + j as Frame,
                value,
                Interpolation::Linear,
            );
            report.keys += 1;
        }
        // the rest pose on frame 0 stays as it was (see `Channel::write`)
        if seeds && (channel.sample(REST_FRAME as f32) - rest).abs() > 1e-4 {
            set_key_in(&mut channel.keys, REST_FRAME, rest, Interpolation::Linear);
        }
        baked[bone] = Some(sim);
    }
    Ok(report)
}

/// Run a cycle until it repeats and return one turn of it. What is left of a
/// difference between its end and its start is shared over the turn, so the
/// loop never jumps.
fn looped(spring: &AngleSpring<'_>, first: Frame, period: usize) -> (Vec<f32>, bool) {
    let mut state = spring.initial();
    let mut frame = first;
    let mut run = |state: &mut SpringState, out: Option<&mut Vec<f32>>| {
        let mut out = out;
        for _ in 0..period {
            *state = spring.step(state, frame);
            if let Some(out) = out.as_deref_mut() {
                out.push(state.angle);
            }
            // only the place in the cycle matters, so the count never runs away
            frame += 1;
            if frame >= first + period as Frame {
                frame = first;
            }
        }
    };
    // never more steps than a long bake takes
    let cycles = (MAX_BAKE_FRAMES as usize * 4 / period.max(1)).clamp(2, MAX_CYCLES);
    let mut settled = false;
    for _ in 0..cycles {
        let before = state;
        run(&mut state, None);
        if (state.angle - before.angle).abs() < 2e-3 && (state.velocity - before.velocity).abs() < 5e-2 {
            settled = true;
            break;
        }
    }
    let start = state;
    let mut turn = Vec::with_capacity(period);
    run(&mut state, Some(&mut turn));
    let drift = state.angle - start.angle;
    for (i, angle) in turn.iter_mut().enumerate() {
        *angle -= drift * (i + 1) as f32 / period as f32;
    }
    (turn, settled)
}

/// A fingerprint of everything a swing is made from. It only has to differ
/// when the motion differs, and to be the same on every run.
fn stamp(
    skeleton: &Skeleton,
    setup: &SpringSetup,
    fps: f32,
    first: Frame,
    last: Frame,
    world: World<'_>,
) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut add = |value: f32| {
        // coarse, so rounding differences between computers do not count
        for byte in ((f64::from(value) * 500.0).round() as i64).to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let p = setup.params;
    for v in [
        p.stiffness,
        p.damping,
        p.inertia,
        p.movement,
        p.gravity,
        p.wind,
        fps,
    ] {
        add(v);
    }
    add(if setup.cycle { 1.0 } else { 0.0 });
    add(setup.floor.unwrap_or(f32::MIN));
    for c in &setup.colliders {
        add(c.bone as f32);
        add(c.radius);
    }
    for b in &skeleton.bones {
        for v in [b.origin.x, b.origin.y, b.length] {
            add(v);
        }
        for v in b.limits.unwrap_or_default() {
            add(v);
        }
    }
    for frame in first..=last {
        for v in world(frame).to_cols_array() {
            add(v);
        }
        for b in &skeleton.bones {
            add(b.angle.sample(frame as f32));
            // only bones that move or stretch, so older swings keep their fingerprint
            if b.moves() {
                let shift = b.shift_at(frame as f32);
                add(shift.x);
                add(shift.y);
                add(b.stretch_at(frame as f32));
            }
        }
    }
    // small enough for every JSON reader to keep it exactly
    hash >> 12
}

/// Put the keys a bake replaced back on one bone.
fn put_back(skeleton: &mut Skeleton, baked: &BakedBone, first: Frame, last: Frame) {
    let Some(i) = skeleton.index_of(baked.bone) else {
        return;
    };
    let keys = &mut skeleton.bones[i].angle.keys;
    keys.retain(|k| k.frame < first || k.frame > last);
    keys.extend(baked.source.iter().cloned());
    keys.sort_by_key(|k| k.frame);
    keys.dedup_by_key(|k| k.frame);
    // the key a bake leaves on frame 0 to hold the rest pose says nothing now
    let channel = &mut skeleton.bones[i].angle;
    let seeded = |k: &Key<f32>| k.frame == REST_FRAME && k.interp == Interpolation::Linear;
    if first > REST_FRAME && channel.keys.first().is_some_and(seeded) {
        let held = channel.keys.get(1).map_or(channel.base, |k| k.value);
        let alone = channel.keys.get(1).is_none_or(|k| k.frame >= first);
        if alone && (channel.keys[0].value - held).abs() < 1e-6 {
            channel.keys.remove(0);
        }
    }
}

/// Whether the bone still carries a swing: a key on most frames of the range.
/// One that was keyed again by hand since does not.
fn still_baked(skeleton: &Skeleton, bone: u32, first: Frame, last: Frame) -> bool {
    skeleton.index_of(bone).is_some_and(|i| {
        let keys = skeleton.bones[i]
            .angle
            .keys
            .iter()
            .filter(|k| (first..=last).contains(&k.frame))
            .count();
        keys * 2 > (last - first + 1).max(0) as usize
    })
}

/// Take the swing off `bones` (ids): their keys from before the bake come
/// back and the bake is forgotten for them. Returns how many bones changed.
pub fn remove_swing(skeleton: &mut Skeleton, bones: &[u32]) -> usize {
    let mut springs = std::mem::take(&mut skeleton.springs);
    let mut changed = 0;
    for record in &mut springs {
        for baked in record.bones.iter().filter(|b| bones.contains(&b.bone)) {
            put_back(skeleton, baked, record.start, record.end);
            changed += 1;
        }
        record.bones.retain(|b| !bones.contains(&b.bone));
    }
    springs.retain(|r| !r.bones.is_empty());
    skeleton.springs = springs;
    changed
}

/// Bake the bones named by id and remember how, so it can be done again. A
/// bone that already has a swing starts from the keys it had before it, so
/// baking twice never springs the spring. Nothing changes when it fails.
#[allow(clippy::too_many_arguments)]
pub fn bake_recorded(
    skeleton: &mut Skeleton,
    bones: &[u32],
    setup: &SpringSetup,
    fps: f32,
    first: Frame,
    last: Frame,
    whole: bool,
    world: World<'_>,
) -> Result<BakeReport, BakeError> {
    let mut indexes = Vec::with_capacity(bones.len());
    for &id in bones {
        indexes.push(skeleton.index_of(id).ok_or(BakeError::NoSuchBone(id as usize))?);
    }
    check(skeleton, &indexes, setup, fps, first, last)?;
    let mut work = skeleton.clone();
    let old: Vec<u32> = work
        .springs
        .iter()
        .flat_map(|r| {
            r.bones
                .iter()
                .filter(|b| bones.contains(&b.bone) && still_baked(&work, b.bone, r.start, r.end))
                .map(|b| b.bone)
        })
        .collect();
    remove_swing(&mut work, &old);
    // a swing that was keyed over by hand is simply forgotten
    for record in &mut work.springs {
        record.bones.retain(|b| !bones.contains(&b.bone));
    }
    work.springs.retain(|r| !r.bones.is_empty());

    let mut order = indexes.clone();
    order.sort_unstable();
    let baked: Vec<BakedBone> = order
        .iter()
        .map(|&i| BakedBone {
            bone: work.bones[i].id,
            source: work.bones[i]
                .angle
                .keys
                .iter()
                .filter(|k| (first..=last).contains(&k.frame))
                .cloned()
                .collect(),
        })
        .collect();
    let made_from = stamp(&work, setup, fps, first, last, world);
    let report = bake_in(&mut work, &indexes, setup, fps, first, last, world)?;
    work.springs.push(SpringBake {
        bones: baked,
        settings: setup.params,
        start: first,
        end: last,
        whole,
        cycle: setup.cycle,
        floor: setup.floor,
        colliders: setup.colliders.clone(),
        stamp: made_from,
    });
    *skeleton = work;
    Ok(report)
}

/// Whether the motion a swing was made from has changed since it was baked.
/// `range` is the animation's first and last frame.
pub fn is_out_of_date(
    skeleton: &Skeleton,
    record: &SpringBake,
    fps: f32,
    range: (Frame, Frame),
    world: World<'_>,
) -> bool {
    if record.whole && range != (record.start, record.end) {
        return true;
    }
    if record.start < 0 || record.end < record.start || record.end - record.start >= MAX_BAKE_FRAMES {
        return true;
    }
    let mut work = skeleton.clone();
    for baked in &record.bones {
        put_back(&mut work, baked, record.start, record.end);
    }
    stamp(&work, &record.setup(), fps, record.start, record.end, world) != record.stamp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bones::Bone;
    use glam::Vec2;

    fn chain(n: usize) -> Skeleton {
        let mut s = Skeleton::default();
        for i in 0..n {
            let mut b = Bone {
                id: 0,
                name: format!("b{i}"),
                parent: i.checked_sub(1),
                origin: Vec2::new(if i == 0 { 0.0 } else { 50.0 }, 0.0),
                length: 50.0,
                angle: crate::anim::Channel::new(0.0),
                shift: crate::bones::no_shift(),
                stretch: crate::bones::no_stretch(),
                limits: None,
                pinned: false,
                strength: None,
            };
            b.id = 0;
            s.bones.push(b);
        }
        s.ensure_ids();
        s
    }

    fn angle_at(s: &Skeleton, bone: usize, frame: Frame) -> f32 {
        s.bones[bone].angle.sample(frame as f32)
    }

    #[test]
    fn a_bone_on_a_still_key_does_not_move() {
        let mut s = chain(1);
        s.bones[0].angle.base = 0.4;
        bake_spring(&mut s, &[0], SpringParams::default(), 24.0, 1, 48).unwrap();
        for f in 1..=48 {
            assert!((angle_at(&s, 0, f) - 0.4).abs() < 1e-6, "frame {f}");
        }
    }

    #[test]
    fn a_step_in_the_key_is_followed_late_overshoots_and_settles() {
        let mut s = chain(1);
        s.bones[0].angle.set_key(1, 0.0, Interpolation::Step);
        s.bones[0].angle.set_key(11, 1.0, Interpolation::Step);
        let params = SpringParams {
            stiffness: 300.0,
            damping: 6.0,
            inertia: 0.0,
            ..SpringParams::default()
        };
        bake_spring(&mut s, &[0], params, 24.0, 1, 120).unwrap();
        assert!(angle_at(&s, 0, 10) < 0.01, "nothing before the key");
        let peak = (11..60).map(|f| angle_at(&s, 0, f)).fold(f32::MIN, f32::max);
        assert!(peak > 1.05, "a loose spring overshoots: {peak}");
        assert!(
            (angle_at(&s, 0, 120) - 1.0).abs() < 0.01,
            "and settles on the key"
        );
        // a critically damped one does not overshoot
        let mut t = chain(1);
        t.bones[0].angle.set_key(1, 0.0, Interpolation::Step);
        t.bones[0].angle.set_key(11, 1.0, Interpolation::Step);
        let critical = SpringParams {
            stiffness: 100.0,
            damping: 20.0,
            inertia: 0.0,
            ..SpringParams::default()
        };
        bake_spring(&mut t, &[0], critical, 24.0, 1, 120).unwrap();
        let peak = (11..120).map(|f| angle_at(&t, 0, f)).fold(f32::MIN, f32::max);
        assert!(peak <= 1.001, "{peak}");
    }

    #[test]
    fn the_state_after_a_frame_is_the_same_whatever_order_it_is_asked_in() {
        let target: Vec<f32> = (0..62).map(|i| if i > 10 { 1.0 } else { 0.0 }).collect();
        let drive = vec![0.0; 62];
        let above = vec![0.0; 62];
        let spring = AngleSpring {
            params: SpringParams {
                stiffness: 200.0,
                damping: 5.0,
                inertia: 0.0,
                ..SpringParams::default()
            },
            fps: 24.0,
            first: 1,
            target: &target,
            drive: &drive,
            above: &above,
            limits: None,
            around: Surroundings::default(),
            wrap: false,
        };
        let mut straight = StateCache::new(8);
        let in_order: Vec<_> = (1..=60).map(|f| straight.state_at(&spring, 7, 1, f)).collect();
        let mut jumpy = StateCache::new(8);
        for f in [60, 3, 33, 59, 1, 45, 12, 60, 2] {
            assert_eq!(
                jumpy.state_at(&spring, 7, 1, f),
                in_order[(f - 1) as usize],
                "frame {f}"
            );
        }
    }

    #[test]
    fn a_bone_below_a_turning_parent_is_thrown_the_other_way_then_settles() {
        let mut s = chain(2);
        // the parent turns a quarter turn between frames 5 and 15 and stops
        s.bones[0].angle.set_key(1, 0.0, Interpolation::Linear);
        s.bones[0].angle.set_key(5, 0.0, Interpolation::Linear);
        s.bones[0].angle.set_key(15, 1.5, Interpolation::Linear);
        s.bones[0].angle.set_key(60, 1.5, Interpolation::Linear);
        let params = SpringParams {
            stiffness: 150.0,
            damping: 4.0,
            inertia: 1.0,
            ..SpringParams::default()
        };
        bake_spring(&mut s, &[1], params, 24.0, 1, 100).unwrap();
        let swing: Vec<f32> = (1..=100).map(|f| angle_at(&s, 1, f)).collect();
        let (min, max) = swing
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!(min < -0.02 || max > 0.02, "the tail swings: {min} {max}");
        assert!(
            swing[99].abs() < 0.02,
            "and settles back on its key: {}",
            swing[99]
        );
        // with no inertia the same parent motion moves it not at all
        let mut calm = chain(2);
        calm.bones[0].angle = s.bones[0].angle.clone();
        bake_spring(
            &mut calm,
            &[1],
            SpringParams {
                inertia: 0.0,
                movement: 0.0,
                ..params
            },
            24.0,
            1,
            100,
        )
        .unwrap();
        assert!((1..=100).all(|f| angle_at(&calm, 1, f).abs() < 1e-5));
    }

    #[test]
    fn a_chain_bakes_from_the_top_so_the_whip_runs_down_its_length() {
        let mut s = chain(3);
        s.bones[0].angle.set_key(1, 0.0, Interpolation::Linear);
        s.bones[0].angle.set_key(8, 1.0, Interpolation::Linear);
        s.bones[0].angle.set_key(40, 1.0, Interpolation::Linear);
        let params = SpringParams::default();
        // asked for in the wrong order and with the root left out
        let written = bake_spring(&mut s, &[2, 1], params, 24.0, 1, 72).unwrap();
        assert_eq!(written, 144);
        let reach = |bone: usize| {
            (1..=72)
                .map(|f| angle_at(&s, bone, f).abs())
                .fold(0.0f32, f32::max)
        };
        assert!(reach(1) > 0.01, "the middle bone swings");
        assert!(reach(2) > 0.0, "and the tip follows");
        assert_eq!(s.bones[0].angle.keys.len(), 3, "the root was not touched");
    }

    #[test]
    fn keys_outside_the_range_stay_and_ones_inside_are_replaced_by_one_a_frame() {
        let mut s = chain(1);
        s.bones[0].angle.set_key(1, 0.0, Interpolation::Linear);
        s.bones[0].angle.set_key(30, 0.5, Interpolation::Linear);
        s.bones[0].angle.set_key(90, 0.2, Interpolation::Linear);
        bake_spring(&mut s, &[0], SpringParams::default(), 24.0, 20, 40).unwrap();
        let frames: Vec<Frame> = s.bones[0].angle.keys.iter().map(|k| k.frame).collect();
        assert!(frames.contains(&1) && frames.contains(&90));
        assert_eq!(frames.iter().filter(|f| (20..=40).contains(*f)).count(), 21);
        assert!(
            !s.bones[0]
                .angle
                .keys
                .iter()
                .any(|k| k.frame == 30 && k.interp != Interpolation::Linear)
        );
    }

    #[test]
    fn limits_hold_and_hostile_settings_are_refused_or_held() {
        let mut s = chain(1);
        s.bones[0].limits = Some([-0.3, 0.3]);
        s.bones[0].angle.set_key(1, 0.0, Interpolation::Step);
        s.bones[0].angle.set_key(10, 0.3, Interpolation::Step);
        let wild = SpringParams {
            stiffness: 5000.0,
            damping: 1.0,
            inertia: 0.0,
            ..SpringParams::default()
        };
        bake_spring(&mut s, &[0], wild, 24.0, 1, 100).unwrap();
        assert!((1..=100).all(|f| (-0.3 - 1e-4..=0.3 + 1e-4).contains(&angle_at(&s, 0, f))));
        let bad = [
            SpringParams {
                stiffness: f32::NAN,
                ..SpringParams::default()
            },
            SpringParams {
                damping: -1.0,
                ..SpringParams::default()
            },
            SpringParams {
                inertia: 1.0e9,
                ..SpringParams::default()
            },
        ];
        for p in bad {
            assert_eq!(
                bake_spring(&mut s, &[0], p, 24.0, 1, 10),
                Err(BakeError::BadSettings)
            );
            assert!(p.held().is_sound());
        }
        assert_eq!(
            bake_spring(&mut s, &[], SpringParams::default(), 24.0, 1, 10),
            Err(BakeError::NoBones)
        );
        assert_eq!(
            bake_spring(&mut s, &[5], SpringParams::default(), 24.0, 1, 10),
            Err(BakeError::NoSuchBone(5))
        );
        assert_eq!(
            bake_spring(&mut s, &[0, 0], SpringParams::default(), 24.0, 1, 10),
            Err(BakeError::RepeatedBone(0))
        );
        assert_eq!(
            bake_spring(&mut s, &[0], SpringParams::default(), 24.0, 10, 5),
            Err(BakeError::BadRange)
        );
        assert_eq!(
            bake_spring(&mut s, &[0], SpringParams::default(), 24.0, -3, 5),
            Err(BakeError::BadRange)
        );
        assert_eq!(
            bake_spring(
                &mut s,
                &[0],
                SpringParams::default(),
                24.0,
                0,
                MAX_BAKE_FRAMES + 5
            ),
            Err(BakeError::BadRange)
        );
        assert_eq!(
            bake_spring(&mut s, &[0], SpringParams::default(), 0.0, 1, 5),
            Err(BakeError::BadSettings)
        );
    }

    #[test]
    fn baking_is_deterministic() {
        let make = || {
            let mut s = chain(3);
            s.bones[0].angle.set_key(1, 0.0, Interpolation::Smooth);
            s.bones[0].angle.set_key(20, 2.0, Interpolation::Smooth);
            bake_spring(&mut s, &[1, 2], SpringParams::default(), 30.0, 1, 90).unwrap();
            s
        };
        assert_eq!(make(), make());
    }

    fn held_still(angle: f32) -> Skeleton {
        let mut s = chain(1);
        s.bones[0].angle.base = angle;
        s
    }

    #[test]
    fn gravity_sags_a_bone_that_points_sideways_and_leaves_one_that_hangs() {
        let loose = SpringParams {
            stiffness: 100.0,
            damping: 12.0,
            inertia: 0.0,
            gravity: 30.0,
            ..SpringParams::default()
        };
        let mut sideways = held_still(0.0);
        bake_spring(&mut sideways, &[0], loose, 24.0, 1, 200).unwrap();
        let sag = angle_at(&sideways, 0, 200);
        // the spring balances the pull: about gravity / stiffness, a little less as the bone turns
        assert!(sag > 0.2 && sag < 0.32, "{sag}");
        let mut hanging = held_still(std::f32::consts::FRAC_PI_2);
        bake_spring(&mut hanging, &[0], loose, 24.0, 1, 200).unwrap();
        assert!(
            (angle_at(&hanging, 0, 200) - std::f32::consts::FRAC_PI_2).abs() < 0.01,
            "a hanging bone is not pulled"
        );
        // none is the old behaviour
        let mut none = held_still(0.0);
        bake_spring(
            &mut none,
            &[0],
            SpringParams {
                gravity: 0.0,
                ..loose
            },
            24.0,
            1,
            100,
        )
        .unwrap();
        assert!(angle_at(&none, 0, 100).abs() < 1e-6);
    }

    #[test]
    fn wind_swings_a_hanging_bone_out_to_the_side_it_blows_towards() {
        let hang = std::f32::consts::FRAC_PI_2;
        let calm = SpringParams {
            stiffness: 100.0,
            damping: 12.0,
            inertia: 0.0,
            ..SpringParams::default()
        };
        let blow = |wind: f32| {
            let mut s = held_still(hang);
            bake_spring(&mut s, &[0], SpringParams { wind, ..calm }, 24.0, 1, 200).unwrap();
            angle_at(&s, 0, 200)
        };
        // a wind to the right turns the hanging bone so its tip goes right (a smaller angle),
        // one to the left the other way
        assert!(blow(30.0) < hang - 0.2, "{}", blow(30.0));
        assert!(blow(-30.0) > hang + 0.2, "{}", blow(-30.0));
        assert!((blow(0.0) - hang).abs() < 1e-6);
    }

    #[test]
    fn gravity_and_wind_are_scrub_safe_held_and_refused_when_not_numbers() {
        let params = SpringParams {
            gravity: 20.0,
            wind: -10.0,
            ..SpringParams::default()
        };
        let target: Vec<f32> = (0..62).map(|i| if i > 10 { 0.8 } else { 0.0 }).collect();
        let drive = vec![0.0; 62];
        let above: Vec<f32> = (0..62).map(|i| i as f32 * 0.01).collect();
        let spring = AngleSpring {
            params,
            fps: 24.0,
            first: 1,
            target: &target,
            drive: &drive,
            above: &above,
            limits: None,
            around: Surroundings::default(),
            wrap: false,
        };
        let mut straight = StateCache::new(8);
        let in_order: Vec<_> = (1..=60).map(|f| straight.state_at(&spring, 3, 1, f)).collect();
        let mut jumpy = StateCache::new(8);
        for f in [60, 5, 31, 1, 59, 17] {
            assert_eq!(
                jumpy.state_at(&spring, 3, 1, f),
                in_order[(f - 1) as usize],
                "frame {f}"
            );
        }
        let mut s = held_still(0.0);
        for bad in [
            SpringParams {
                gravity: f32::NAN,
                ..params
            },
            SpringParams {
                gravity: -1.0,
                ..params
            },
            SpringParams {
                wind: 1.0e9,
                ..params
            },
            SpringParams {
                wind: f32::INFINITY,
                ..params
            },
        ] {
            assert_eq!(
                bake_spring(&mut s, &[0], bad, 24.0, 1, 10),
                Err(BakeError::BadSettings)
            );
            assert!(bad.held().is_sound());
        }
    }

    const STILL: fn(Frame) -> Affine2 = |_| Affine2::IDENTITY;

    /// A layer that bounces up and down, 40 units, once every 24 frames.
    fn bouncing(f: Frame) -> Affine2 {
        let y = -40.0 * ((f - 1) as f32 / 24.0 * std::f32::consts::TAU).sin().abs();
        Affine2::from_translation(Vec2::new(0.0, y))
    }

    fn values(s: &Skeleton, bone: usize, last: Frame) -> Vec<f32> {
        (1..=last).map(|f| angle_at(s, bone, f)).collect()
    }

    fn reach(v: &[f32], rest: f32) -> f32 {
        v.iter().map(|a| (a - rest).abs()).fold(0.0, f32::max)
    }

    fn loose() -> SpringSetup {
        SpringSetup {
            params: SpringParams {
                stiffness: 100.0,
                damping: 8.0,
                ..SpringParams::default()
            },
            ..SpringSetup::default()
        }
    }

    #[test]
    fn a_bouncing_layer_throws_a_tail_that_never_turned() {
        let mut s = chain(1);
        let r = bake_in(&mut s, &[0], &loose(), 24.0, 1, 72, &bouncing).unwrap();
        assert_eq!(r.keys, 72);
        let swung = reach(&values(&s, 0, 72), 0.0);
        assert!(swung > 0.15, "the bounce throws it: {swung}");
        // none with movement turned off
        let mut calm = chain(1);
        let mut setup = loose();
        setup.params.movement = 0.0;
        bake_in(&mut calm, &[0], &setup, 24.0, 1, 72, &bouncing).unwrap();
        assert!(reach(&values(&calm, 0, 72), 0.0) < 1e-5);
    }

    #[test]
    fn steady_travel_does_not_throw_and_starting_and_stopping_does() {
        let steady = |f: Frame| Affine2::from_translation(Vec2::new(10.0 * f as f32, 0.0));
        let mut s = chain(1);
        s.bones[0].angle.base = std::f32::consts::FRAC_PI_2;
        bake_in(&mut s, &[0], &loose(), 24.0, 1, 48, &steady).unwrap();
        assert!(reach(&values(&s, 0, 48), std::f32::consts::FRAC_PI_2) < 1e-4);
        let stops = |f: Frame| Affine2::from_translation(Vec2::new(10.0 * f.min(20) as f32, 0.0));
        let mut s = chain(1);
        s.bones[0].angle.base = std::f32::consts::FRAC_PI_2;
        bake_in(&mut s, &[0], &loose(), 24.0, 1, 48, &stops).unwrap();
        // hanging, a body stopping short swings the tail on forwards: a smaller angle
        let after: Vec<f32> = (21..=30).map(|f| angle_at(&s, 0, f)).collect();
        assert!(
            after.iter().any(|a| *a < std::f32::consts::FRAC_PI_2 - 0.2),
            "{after:?}"
        );
    }

    #[test]
    fn a_moving_parent_bone_throws_the_joint_as_well_as_turning_it() {
        // the root swings while the middle bone is held level, so only the joint's travel moves it
        let mut s = chain(2);
        for f in 1..=72 {
            let a = 0.6 * (f as f32 / 24.0 * std::f32::consts::TAU).sin();
            s.bones[0].angle.set_key(f, a, Interpolation::Linear);
        }
        let mut setup = loose();
        setup.params.inertia = 0.0;
        bake_in(&mut s, &[1], &setup, 24.0, 1, 72, &STILL).unwrap();
        assert!(reach(&values(&s, 1, 72), 0.0) > 0.05);
    }

    #[test]
    fn a_body_that_bounces_by_moving_its_bone_throws_the_tail_too() {
        let mut s = chain(2);
        for f in 1..=72 {
            let y = -40.0 * ((f - 1) as f32 / 24.0 * std::f32::consts::TAU).sin().abs();
            s.bones[0]
                .shift
                .set_key(f, Vec2::new(0.0, y), Interpolation::Linear);
        }
        bake_in(&mut s, &[1], &loose(), 24.0, 1, 72, &STILL).unwrap();
        assert!(reach(&values(&s, 1, 72), 0.0) > 0.1);
    }

    #[test]
    fn a_looped_bake_joins_its_end_to_its_start() {
        let setup = SpringSetup {
            cycle: true,
            ..loose()
        };
        // 24 frames make one bounce, so frame 25 would be frame 1 again
        let mut s = chain(2);
        let r = bake_in(&mut s, &[0, 1], &setup, 24.0, 1, 24, &bouncing).unwrap();
        assert!(r.settled);
        for bone in 0..2 {
            let v = values(&s, bone, 24);
            let seam = (v[0] - v[23]).abs();
            let biggest = v.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(
                seam <= biggest * 1.5 + 1e-3,
                "bone {bone}: {seam} against {biggest}"
            );
            assert!(reach(&v, v[0]) > 0.05, "it still swings");
        }
        // baking two turns in one go gives the same swing twice
        let mut twice = chain(2);
        bake_in(&mut twice, &[0, 1], &setup, 24.0, 1, 48, &bouncing).unwrap();
        for f in 1..=24 {
            assert!(
                (angle_at(&twice, 1, f) - angle_at(&twice, 1, f + 24)).abs() < 0.02,
                "frame {f}"
            );
        }
    }

    #[test]
    fn a_keyed_cycle_that_repeats_its_first_frame_at_the_end_ends_as_it_starts() {
        let mut s = chain(2);
        for (f, a) in [(1, 0.0), (7, 0.5), (13, 0.0), (19, -0.5), (25, 0.0)] {
            s.bones[0].angle.set_key(f, a, Interpolation::Smooth);
        }
        let setup = SpringSetup {
            cycle: true,
            ..loose()
        };
        bake_in(&mut s, &[1], &setup, 24.0, 1, 25, &STILL).unwrap();
        assert_eq!(angle_at(&s, 1, 1), angle_at(&s, 1, 25));
    }

    #[test]
    fn a_swing_stops_at_the_floor() {
        // a level bone 50 long, 20 above the floor, with gravity pulling it down
        let mut setup = loose();
        setup.params.gravity = 200.0;
        setup.params.stiffness = 20.0;
        let tip = |s: &Skeleton, f| 50.0 * angle_at(s, 0, f).sin();
        let mut free = chain(1);
        bake_in(&mut free, &[0], &setup, 24.0, 1, 96, &STILL).unwrap();
        assert!((1..=96).any(|f| tip(&free, f) > 30.0), "it would fall past");
        setup.floor = Some(20.0);
        let mut s = chain(1);
        bake_in(&mut s, &[0], &setup, 24.0, 1, 96, &STILL).unwrap();
        assert!((1..=96).all(|f| tip(&s, f) <= 20.1));
        assert!(tip(&s, 96) > 19.0, "and rests on it");
    }

    #[test]
    fn a_stretched_bone_stops_at_the_floor_with_the_length_it_has_then() {
        // level over a floor 60 below its joint, falling under gravity: built 50 long it
        // never reaches, stretched to 100 from frame 10 on it must stop on it
        let mut s = held_still(0.0);
        s.bones[0].stretch.set_key(1, 1.0, Interpolation::Step);
        s.bones[0].stretch.set_key(10, 2.0, Interpolation::Step);
        let setup = SpringSetup {
            params: SpringParams {
                stiffness: 40.0,
                damping: 12.0,
                gravity: 40.0,
                ..SpringParams::default()
            },
            floor: Some(60.0),
            ..SpringSetup::default()
        };
        let world = |_: Frame| Affine2::IDENTITY;
        // without the floor the long bone does sag through it
        let mut free = s.clone();
        let open = SpringSetup {
            floor: None,
            ..setup.clone()
        };
        bake_in(&mut free, &[0], &open, 24.0, 1, 60, &world).unwrap();
        assert!(angle_at(&free, 0, 60).sin() * 100.0 > 65.0);
        bake_in(&mut s, &[0], &setup, 24.0, 1, 60, &world).unwrap();
        for frame in 12..=60 {
            let low = angle_at(&s, 0, frame).sin() * 100.0;
            assert!(low < 61.0, "frame {frame}: the tip is {low} down");
        }
    }

    #[test]
    fn a_swing_stops_at_a_body_part_and_does_not_pass_through() {
        // a post hanging under the joint, and wind blowing a hanging bone across it
        let mut base = chain(1);
        base.bones[0].angle.base = std::f32::consts::FRAC_PI_2;
        let post = base.add(
            "post",
            None,
            Vec2::new(30.0, 0.0),
            80.0,
            std::f32::consts::FRAC_PI_2,
        );
        let id = base.bones[post].id;
        let mut setup = loose();
        setup.params.wind = 200.0;
        setup.params.stiffness = 20.0;
        let tip_x = |s: &Skeleton, f| 50.0 * angle_at(s, 0, f).cos();
        let mut free = base.clone();
        bake_in(&mut free, &[0], &setup, 24.0, 1, 96, &STILL).unwrap();
        assert!((1..=96).any(|f| tip_x(&free, f) > 35.0), "it would blow through");
        setup.colliders = vec![Collider {
            bone: id,
            radius: 8.0,
        }];
        let mut s = base.clone();
        bake_in(&mut s, &[0], &setup, 24.0, 1, 96, &STILL).unwrap();
        for f in 1..=96 {
            assert!(tip_x(&s, f) <= 22.2, "frame {f}: {}", tip_x(&s, f));
        }
        assert!(tip_x(&s, 96) > 18.0, "it leans on the post");
        // the same every time
        let mut again = base.clone();
        bake_in(&mut again, &[0], &setup, 24.0, 1, 96, &STILL).unwrap();
        assert_eq!(s, again);
    }

    #[test]
    fn baking_again_starts_from_the_old_keys_and_remove_brings_them_back() {
        let mut s = chain(2);
        s.bones[0].angle.set_key(1, 0.0, Interpolation::Smooth);
        s.bones[0].angle.set_key(12, 1.0, Interpolation::Smooth);
        s.bones[1].angle.set_key(1, 0.2, Interpolation::Smooth);
        let before = s.clone();
        let ids = [s.bones[1].id];
        let go = |s: &mut Skeleton| {
            bake_recorded(s, &ids, &loose(), 24.0, 1, 48, true, &STILL).unwrap();
        };
        go(&mut s);
        let once = s.clone();
        go(&mut s);
        assert_eq!(s, once, "a second bake does not spring the spring");
        assert_eq!(s.springs.len(), 1);
        assert!(!is_out_of_date(&s, &s.springs[0], 24.0, (1, 48), &STILL));
        assert!(
            is_out_of_date(&s, &s.springs[0], 24.0, (1, 60), &STILL),
            "a longer animation"
        );
        assert!(
            is_out_of_date(&s, &s.springs[0], 24.0, (1, 48), &bouncing),
            "the body moved"
        );
        let mut posed = s.clone();
        posed.bones[0].angle.set_key(12, 1.5, Interpolation::Smooth);
        assert!(is_out_of_date(&posed, &posed.springs[0], 24.0, (1, 48), &STILL));
        assert_eq!(remove_swing(&mut s, &ids), 1);
        assert_eq!(s.bones, before.bones);
        assert!(s.springs.is_empty());
    }

    #[test]
    fn a_hard_bounce_cannot_fold_or_spin_a_chain() {
        let s = chain(4);
        let hard = |f: Frame| {
            let y = -55.0 * ((f - 1) as f32 / 24.0 * std::f32::consts::TAU).sin().abs();
            Affine2::from_translation(Vec2::new(0.0, y))
        };
        for preset in SpringPreset::ALL {
            let setup = SpringSetup {
                params: preset.params(),
                cycle: true,
                ..SpringSetup::default()
            };
            let mut t = s.clone();
            bake_in(&mut t, &[0, 1, 2, 3], &setup, 24.0, 1, 24, &hard).unwrap();
            for bone in 0..4 {
                let r = reach(&values(&t, bone, 24), 0.0);
                assert!(r < 1.9, "{} bone {bone}: {r}", preset.name());
            }
        }
    }

    #[test]
    fn presets_are_sound_and_named() {
        for p in SpringPreset::ALL {
            assert!(p.params().is_sound());
            assert_eq!(SpringPreset::from_name(&p.name().to_lowercase()), Some(p));
        }
    }

    #[test]
    fn a_bake_leaves_the_rest_pose_on_frame_0() {
        let mut s = chain(1);
        let params = SpringParams {
            gravity: 25.0,
            ..SpringParams::default()
        };
        bake_spring(&mut s, &[0], params, 24.0, 1, 48).unwrap();
        assert!(angle_at(&s, 0, 48) > 0.05, "it sags");
        assert!(angle_at(&s, 0, 0).abs() < 1e-6, "{}", angle_at(&s, 0, 0));
    }

    #[test]
    fn the_last_frame_of_a_chain_is_the_one_a_longer_bake_has_there() {
        let params = SpringParams {
            gravity: 25.0,
            stiffness: 70.0,
            ..SpringParams::default()
        };
        let bake = |last| {
            let mut s = chain(2);
            bake_spring(&mut s, &[0, 1], params, 24.0, 1, last).unwrap();
            angle_at(&s, 1, 12)
        };
        let (short, long) = (bake(12), bake(48));
        assert!((short - long).abs() < 0.01, "{short} against {long}");
    }

    #[test]
    fn gravity_still_pulls_down_after_the_layer_is_flipped() {
        let mut s = chain(1);
        let setup = SpringSetup {
            params: SpringParams {
                gravity: 25.0,
                ..SpringParams::default()
            },
            ..SpringSetup::default()
        };
        let flips = |f: Frame| Affine2::from_scale(Vec2::new(if f < 30 { 1.0 } else { -1.0 }, 1.0));
        bake_in(&mut s, &[0], &setup, 24.0, 1, 90, &flips).unwrap();
        let settled = angle_at(&s, 0, 25);
        assert!(settled > 0.05, "{settled}");
        for f in 30..=90 {
            let a = angle_at(&s, 0, f);
            assert!((a - settled).abs() < 0.1, "{a} on {f}, was {settled}");
        }
    }

    #[test]
    fn a_floor_cannot_push_a_bone_past_its_limits() {
        let mut s = chain(1);
        s.bones[0].angle.base = 0.5;
        s.bones[0].limits = Some([0.3, 0.8]);
        let setup = SpringSetup {
            params: SpringParams {
                gravity: 25.0,
                ..SpringParams::default()
            },
            floor: Some(5.0),
            ..SpringSetup::default()
        };
        bake_in(&mut s, &[0], &setup, 24.0, 1, 48, &|_| Affine2::IDENTITY).unwrap();
        for f in 1..=48 {
            let a = angle_at(&s, 0, f);
            assert!((0.3 - 1e-4..=0.8 + 1e-4).contains(&a), "{a} on {f}");
        }
    }
}
