//! The Fanimate scripting API, as Rust.
//!
//! Scripts, plugins, the headless mode and the AI tools need to name what
//! they change ("layer 7"), where the interface works on what is selected.
//! This crate is that surface: explicit-target queries and commands over an
//! [`Editor`], with no UI toolkit in sight. Every command runs through
//! [`Editor::transaction`], so a call is one undo step, all or nothing, and
//! refused while the animation plays. The Python, TypeScript and WASM hosts
//! (Phase 2, WS6) are thin layers over this crate and speak its data as JSON.
//!
//! The data types mirror the project file format ([`fanimate_fnm`]) rather
//! than the engine's internals, so a plugin author reads one specification.
//! No egui, wgpu or winit type ever appears here: their versions are coupled
//! to Fanimate's and change with it.
//!
//! **The API is unstable until Fanimate 1.0** ([`API_VERSION`] ends in
//! `-unstable`). Changing it is a visible diff: `api-surface.txt` lists the
//! public surface, and a test fails until the file is updated on purpose.

use std::fmt;

pub mod guides;
pub mod permissions;
pub mod rpc;

pub use permissions::{MAX_MANIFEST_BYTES, Manifest, Permission, Permissions};

use fanimate_core::autorig::View;
use fanimate_core::bones::{MAX_STRETCH, MIN_STRETCH};
use fanimate_core::measure;
use fanimate_core::{Blend, Composite, Layer, LayerId, LayerKind, MaskRole, Provenance, Skeleton};
use fanimate_editor::{BoneRef, Editor, TxError};
use serde::{Deserialize, Serialize};

/// The API's own version, not Fanimate's. `0.x` is unstable; the freeze at
/// 1.0 makes it `1.0.0`, after which changes follow semantic versioning and
/// deprecated calls keep working for two major releases.
pub const API_VERSION: &str = "0.1.0-unstable";

/// The largest picture file `import_ora` takes, in bytes.
pub const MAX_IMPORT_BYTES: usize = 256 * 1024 * 1024;

/// The longest layer name the API accepts, in characters.
pub const MAX_NAME_CHARS: usize = 200;

/// The longest stretch of frames `measure_motion` checks in one call.
pub const MAX_MEASURED_FRAMES: i32 = 600;

/// Why a call failed. The strings from [`ErrorCode::as_str`] are part of the
/// API: scripts match on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// Nothing has the id the call named.
    NotFound,
    /// An argument is empty, too long or otherwise unusable.
    InvalidArgument,
    /// The animation is playing, and nothing is edited then.
    Playing,
    /// A file could not be read or written.
    Io,
    /// The host refused the call: a connection that has not shown the right token.
    Unauthorized,
    /// The client was not given the permission the call needs (see [`Permissions`]).
    PermissionDenied,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InvalidArgument => "invalid_argument",
            Self::Playing => "playing",
            Self::Io => "io_error",
            Self::Unauthorized => "unauthorized",
            Self::PermissionDenied => "permission_denied",
        }
    }
}

/// A failed call: a stable code for programs and a message for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn no_layer(id: u32) -> Self {
        Self::new(ErrorCode::NotFound, format!("there is no layer {id}"))
    }

    fn no_bone(layer: u32, bone: u32) -> Self {
        Self::new(ErrorCode::NotFound, format!("layer {layer} has no bone {bone}"))
    }
}

fn invalid(message: String) -> ApiError {
    ApiError::new(ErrorCode::InvalidArgument, message)
}

/// Whether the right of the screen is meant.
fn right_side(side: Option<&str>) -> Result<Option<bool>, ApiError> {
    match side {
        None => Ok(None),
        Some("right") => Ok(Some(true)),
        Some("left") => Ok(Some(false)),
        Some(other) => Err(invalid(format!(
            "a side is \"left\" or \"right\", not \"{other}\""
        ))),
    }
}

fn check_frame(frame: i32) -> Result<i32, ApiError> {
    if (0..=MAX_FRAME).contains(&frame) {
        return Ok(frame);
    }
    Err(invalid(format!(
        "a frame is from 0 (the rest pose) to {MAX_FRAME}"
    )))
}

/// A name as the API takes it: trimmed, not empty, not too long.
fn check_name<'n>(name: &'n str, what: &str) -> Result<&'n str, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("{what} name cannot be empty"),
        ));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("{what} name has at most {MAX_NAME_CHARS} characters"),
        ));
    }
    Ok(name)
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for ApiError {}

/// The project as a whole.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DocumentInfo {
    pub name: String,
    pub width: f32,
    pub height: f32,
    pub fps: f32,
    /// First and last frame that plays; frames count from 1.
    pub start: i32,
    pub end: i32,
    /// Top-level layers, not counting those inside groups.
    pub layers: usize,
    /// The `.fnm` format version this build writes.
    pub format_version: u32,
    pub api_version: &'static str,
}

/// A sound layer's timing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AudioInfo {
    pub id: u32,
    /// The frame the sound starts on.
    pub start: i32,
    pub volume: f32,
    /// How long the sound is; none when its file cannot be read.
    pub seconds: Option<f32>,
}

/// A video layer's clip and timing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VideoInfo {
    pub id: u32,
    /// Where the file was when it was imported.
    pub source: String,
    /// Size in document units.
    pub width: f32,
    pub height: f32,
    /// The file's picture size in pixels, and its frame rate.
    pub pixels: [u32; 2],
    pub fps: f32,
    /// The whole clip's length, and the part shown, in seconds.
    pub duration: f32,
    pub trim_in: f32,
    pub trim_out: f32,
    /// The first and last project frames that show it.
    pub start: i32,
    pub last: i32,
    pub sound: bool,
    pub volume: f32,
}

/// One layer, wherever it sits in the tree.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerInfo {
    pub id: u32,
    pub name: String,
    /// The layer's type in the file format: `"vector"`, `"group"`, `"bone"`,
    /// `"image"`, `"frames"`, `"switch"`, `"audio"`, `"text"` or `"video"`.
    pub kind: &'static str,
    /// The group, bone layer or switch layer holding it; `null` at the top.
    pub parent: Option<u32>,
    pub visible: bool,
    pub locked: bool,
    /// False for a reference layer that exports and renders leave out.
    pub render: bool,
    /// Layers directly inside it.
    pub children: usize,
    /// What made its content, when a tool rather than the artist did.
    pub provenance: Option<Provenance>,
    /// Where a picture found online came from, with its licence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credit: Option<fanimate_core::Credit>,
    /// How it is mixed with the others: `blend` (`"normal"`, `"multiply"`,
    /// `"screen"`, `"add"`), `mask` (`"none"`, `"add"`, `"subtract"`),
    /// `unmasked`, `clip` and `flatten`. Settings that are off are left out, and
    /// a layer with none set has no `composite` at all.
    #[serde(skip_serializing_if = "Composite::is_plain")]
    pub composite: Composite,
}

/// A change to how a layer is mixed with the others. A field left out is left
/// as it is.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CompositeChange {
    pub blend: Option<Blend>,
    pub mask: Option<MaskRole>,
    pub unmasked: Option<bool>,
    pub clip: Option<bool>,
    pub flatten: Option<bool>,
}

/// Where a bone layer's bones are over a range of frames, and what is wrong
/// with the movement. Positions are canvas pixels, y down, without the camera.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MotionReport {
    /// The first and last frame checked.
    pub first: i32,
    pub last: i32,
    /// The canvas y the feet stand on; `null` for a rig without legs.
    pub ground: Option<f32>,
    /// What is wrong, one sentence each with frame numbers. Empty when the
    /// checks found nothing.
    pub faults: Vec<String>,
    /// What was not checked, and why.
    pub notes: Vec<String>,
    /// The frames the positions below are for.
    pub frames: Vec<i32>,
    pub bones: Vec<BoneTrack>,
}

/// One bone's joint and tip, as `[x, y]`, on each of the report's frames.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoneTrack {
    pub id: u32,
    pub name: String,
    pub joint: Vec<[f32; 2]>,
    pub tip: Vec<[f32; 2]>,
}

/// One bone of a bone layer. Bones are named by `id`, which never changes,
/// not by their place in the list, which does when a bone is reparented.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoneInfo {
    pub id: u32,
    pub name: String,
    /// The parent bone's id; `null` for a root bone.
    pub parent: Option<u32>,
    /// The length the bone is built with.
    pub length: f32,
    /// What the length is multiplied by on the frame asked for (1 when the
    /// bone does not stretch).
    pub stretch: f32,
    /// Where the joint is on the frame asked for, in the bone layer's space.
    pub x: f32,
    pub y: f32,
    /// Where the bone's far end is.
    pub tip_x: f32,
    pub tip_y: f32,
    /// The angle from its parent in the rest pose, degrees (what
    /// [`Api::set_bone_angle`] takes).
    pub rest_degrees: f32,
    /// The angle from its parent on the frame asked for.
    pub degrees: f32,
    /// The lowest and highest angle from its parent the bone may turn to,
    /// degrees; `null` when it may turn any way.
    pub limits: Option<[f32; 2]>,
    /// Dragging a bone further down the chain leaves a pinned bone still.
    pub pinned: bool,
}

/// The font families a text layer can name.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FontsInfo {
    /// The ones Fanimate ships, which look the same on every computer.
    pub bundled: Vec<String>,
    /// The ones installed on this computer (empty in a program that has not
    /// installed them, and in the browser), sorted. A project that names one
    /// is set in the default font on a computer without it.
    pub installed: Vec<String>,
}

/// A text layer's words and how they are set.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextInfo {
    pub content: String,
    pub family: String,
    pub size: f32,
    pub weight: f32,
    /// Extra space after every character, in thousandths of the size.
    pub tracking: f32,
    pub line_height: f32,
    /// The wrap width; `null` for text that only breaks where the words do.
    pub width: Option<f32>,
    pub characters: usize,
    pub words: usize,
    pub lines: usize,
    pub animators: Vec<AnimatorInfo>,
    /// Whether the text runs along a path (see `set_text_path`).
    pub on_path: bool,
}

/// The highest frame the API takes: a day at 24 frames a second, more than any
/// animation needs and far short of what overflows a frame number.
pub const MAX_FRAME: i32 = 2_000_000;

/// Changes to the project as a whole. A field left out is left as it is.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct DocumentSettings {
    pub name: Option<String>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub fps: Option<f32>,
    /// The first and last frame that plays; frames count from 1.
    pub start: Option<i32>,
    pub end: Option<i32>,
}

/// Changes to a layer's transform and opacity. A field left out is left as it
/// is; the angle is in degrees, clockwise on screen.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct TransformChange {
    /// The frame to set it on; 0, the rest pose, when left out.
    pub frame: Option<i32>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub rotation: Option<f32>,
    pub scale_x: Option<f32>,
    pub scale_y: Option<f32>,
    /// From 0 (clear) to 1 (opaque).
    pub opacity: Option<f32>,
}

/// One key for [`Api::set_layer_keys`]: a change, and how the curve leaves it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct TransformKey {
    #[serde(flatten)]
    pub change: TransformChange,
    pub interp: Option<serde_json::Value>,
}

/// One key for [`Api::set_bone_keys`].
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoneKey {
    pub bone: u32,
    /// The angle relative to the bone's parent.
    pub degrees: f32,
    /// 0, the rest pose, when left out.
    pub frame: Option<i32>,
    pub interp: Option<serde_json::Value>,
}

/// A path for [`Api::add_path`].
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathSpec {
    /// SVG path data.
    pub d: String,
    pub name: Option<String>,
    /// A colour like `#RRGGBB` or `#RRGGBBAA`; black when there is no stroke either.
    pub fill: Option<String>,
    pub stroke: Option<String>,
    /// The outline width, 4 when there is a stroke colour and no width.
    pub stroke_width: Option<f32>,
}

/// A shape to draw on a vector layer: its box, and how it looks.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShapeSpec {
    /// `"rectangle"` or `"ellipse"`.
    pub kind: String,
    pub name: Option<String>,
    /// The box's top left, in the layer's space, and its size.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// The corner radius of a rectangle.
    pub radius: Option<f32>,
    /// A colour like `#RRGGBB` or `#RRGGBBAA`; black when there is no stroke either.
    pub fill: Option<String>,
    pub stroke: Option<String>,
    /// The outline width, 4 when there is a stroke colour and no width.
    pub stroke_width: Option<f32>,
}

/// One shape of a vector layer, as [`Api::shapes`] lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ShapeInfo {
    /// Its place in the layer, back to front.
    pub index: usize,
    pub name: String,
    /// The box of its outline in the layer's space.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Its colours on the playhead frame, `null` for none.
    pub fill: Option<String>,
    pub stroke: Option<String>,
    pub stroke_width: Option<f32>,
}

/// What [`Api::set_shape`] changes. A field left out is left as it is.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShapeChange {
    pub name: Option<String>,
    /// A colour like `#RRGGBB`, or `"none"`.
    pub fill: Option<String>,
    pub stroke: Option<String>,
    pub stroke_width: Option<f32>,
    /// The box the outline is moved and stretched into.
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// A new outline as SVG path data, in place of the old one.
    pub path: Option<String>,
}

/// Where [`Api::reach`] got to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReachInfo {
    /// The bone's tip on the canvas, in pixels.
    pub x: f32,
    pub y: f32,
    /// How far that is from the point asked for, in pixels.
    pub off: f32,
    /// The bones that were keyed, the bone itself first.
    pub bones: Vec<BoneTurn>,
}

/// One bone's angle from its parent after [`Api::reach`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoneTurn {
    pub bone: u32,
    pub degrees: f32,
}

/// A gradient for [`Api::set_gradient`].
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GradientSpec {
    /// `"linear"` or `"radial"`.
    pub kind: String,
    /// Two or more colours and where they are.
    pub stops: Vec<GradientStopSpec>,
    /// The way a linear gradient runs in degrees: 0 left to right, 90 (when
    /// nothing says otherwise) top to bottom.
    pub angle: Option<f32>,
    /// Where it starts and ends in place of `angle`, or a radial one's centre
    /// and a point on its edge: fractions of the shape's box, `[0, 0]` its
    /// top left and `[1, 1]` its bottom right.
    pub start: Option<[f32; 2]>,
    pub end: Option<[f32; 2]>,
}

/// One colour of a [`GradientSpec`].
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradientStopSpec {
    /// From 0, the start (or centre), to 1, the end (or edge).
    pub at: f32,
    /// A colour like `#RRGGBB` or `#RRGGBBAA`.
    pub color: String,
}

/// A value for `set_text_animator_value`: a number, a pair `[x, y]`, or a
/// colour like `"#RRGGBB"`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(untagged)]
pub enum AnimatorValue {
    Number(f32),
    Pair([f32; 2]),
    Colour(String),
}

/// One of a bone layer's actions.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActionInfo {
    pub index: usize,
    pub name: String,
    /// `"action"`, `"pose"` (a one-frame action) or `"smart_bone"`.
    pub kind: &'static str,
    pub length: i32,
}

/// An action placed on the timeline as one block.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ActionBlockInfo {
    /// The block's index, what the block calls take.
    pub index: usize,
    /// The action's index in `actions`, and its name.
    pub action: usize,
    pub name: String,
    /// The row it sits in under the rig, from 0. A lower row wins.
    pub lane: u8,
    /// The first frame it plays on, and how many frames it runs after that.
    pub start: i32,
    pub length: i32,
    /// Action frames per timeline frame.
    pub speed: f32,
    pub ease_in: i32,
    pub ease_out: i32,
}

/// What to change about a block. A field left out is left as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionBlockChange {
    pub start: Option<i32>,
    pub length: Option<i32>,
    pub lane: Option<u8>,
    pub speed: Option<f32>,
    pub ease_in: Option<i32>,
    pub ease_out: Option<i32>,
}

/// One key of a curve.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KeyInfo {
    pub frame: i32,
    /// In the units the graph shows: degrees for angles, a percentage for
    /// opacity, the file's own numbers for the rest.
    pub value: f32,
    /// How the curve leaves this key, as the project file writes it:
    /// `"linear"`, `{"ease":"bounce"}`, `{"bezier":[250,100,750,1000]}`.
    pub interp: serde_json::Value,
}

/// One curve of a keyed property: a number a property holds, against frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurveInfo {
    /// `"position"`, `"rotation"`, `"scale"`, `"opacity"`, `"order"` or
    /// `"bone:<id>"`.
    pub channel: String,
    /// 0 for a number, 0 (x) or 1 (y) for a pair.
    pub component: usize,
    pub keys: Vec<KeyInfo>,
}

/// One master controller of a bone layer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ControllerInfo {
    pub index: usize,
    pub name: String,
    /// `"slider"` or `"pad"`.
    pub kind: &'static str,
    /// The values, 0 to 1, on the frame asked for.
    pub x: f32,
    pub y: f32,
    pub links: Vec<ControllerLinkInfo>,
}

/// A controller's hold on an action.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ControllerLinkInfo {
    /// The action's index in `actions`.
    pub action: usize,
    /// `"x"` or `"y"`.
    pub axis: &'static str,
    pub from: f32,
    pub to: f32,
}

fn axis_of(axis: &str) -> Result<fanimate_core::actions::ControllerAxis, ApiError> {
    match axis {
        "x" => Ok(fanimate_core::actions::ControllerAxis::X),
        "y" => Ok(fanimate_core::actions::ControllerAxis::Y),
        other => Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("an axis is \"x\" or \"y\", not \"{other}\""),
        )),
    }
}

/// The most bones a bone layer takes through the API.
pub const MAX_BONES: usize = 2_000;

/// How a spring behaves; a field left out takes the preset's value, or the
/// default (stiffness 120, damping 8, inertia 1, movement 1) without one.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct SpringSettings {
    /// How hard a bone is pulled back to its key, 0 to 10000.
    pub stiffness: Option<f32>,
    /// How fast the swing dies away, 0 to 1000.
    pub damping: Option<f32>,
    /// How much the bones above throw it, 0 to 10.
    pub inertia: Option<f32>,
    /// How hard gravity pulls bones down the canvas, 0 to 200 (10 droops a loose tail gently).
    pub gravity: Option<f32>,
    /// How hard a steady wind blows bones to the right, -200 to 200 (negative blows left).
    pub wind: Option<f32>,
    /// How much the travel of a bone's joint throws it (bouncing, walking), 0 to 10.
    pub movement: Option<f32>,
    /// `hair`, `tail`, `cloth` or `ear`.
    pub preset: Option<String>,
    /// Bake a swing that loops.
    pub cycle: Option<bool>,
    /// The bones stop at this height on the canvas (document y, downwards).
    pub floor: Option<f32>,
    /// Body parts the bones stay out of: `{"bone": id, "radius": number}`.
    pub colliders: Option<Vec<fanimate_core::physics::Collider>>,
}

/// A swing that was baked on a bone layer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpringInfo {
    /// The ids of the bones that carry it.
    pub bones: Vec<u32>,
    pub start: i32,
    pub end: i32,
    pub cycle: bool,
    pub floor: Option<f32>,
    pub colliders: Vec<fanimate_core::physics::Collider>,
    pub stiffness: f32,
    pub damping: f32,
    pub inertia: f32,
    pub movement: f32,
    pub gravity: f32,
    pub wind: f32,
    /// The motion it was baked from has changed since: bake it again.
    pub out_of_date: bool,
}

/// What importing captions made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CaptionInfo {
    /// The switch layer holding the captions.
    pub layer: u32,
    pub captions: usize,
    /// Captions in the file that could not be read (a bad time or no words).
    pub skipped: usize,
    /// Captions past the limit of 50,000 that were not read.
    pub cut_off: usize,
}

/// One of a text layer's animators.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnimatorInfo {
    pub name: String,
    /// What it acts on: `"character"`, `"word"` or `"line"`.
    pub unit: &'static str,
    /// The first and last frame its keys run over (the range stick on the
    /// timeline), leaving out the rest pose; `None` when it has no keys.
    pub key_range: Option<[i32; 2]>,
}

/// Changes to a text layer's look. A field left out is left as it is; the
/// numbers must be numbers (they are refused otherwise, not held in range).
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextStyle {
    pub family: Option<String>,
    pub size: Option<f32>,
    pub weight: Option<f32>,
    pub tracking: Option<f32>,
    pub line_height: Option<f32>,
    /// Wrap lines at this width.
    pub width: Option<f32>,
    /// `false` turns wrapping off (a missing value cannot say so in JSON: `null`
    /// and left out are the same thing).
    pub wrap: Option<bool>,
    /// The colour of the letters, `#RRGGBB` or `#RRGGBBAA`.
    pub color: Option<String>,
}
/// A colour of the project and how many paints show it (see [`Api::palette`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PaletteColour {
    pub color: String,
    pub count: usize,
}

/// What [`Api::clean_up_lines`] did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CleanedLines {
    /// Shapes refitted.
    pub shapes: usize,
    /// Shapes left as they were.
    pub skipped: usize,
    /// On-curve points before and after, over the shapes refitted.
    pub points_before: usize,
    pub points_after: usize,
}

/// What [`Api::suggest_inbetween`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Inbetween {
    /// The frame the new drawing starts on.
    pub frame: fanimate_core::Frame,
    pub blended: usize,
    /// Shapes with no partner, held as drawn.
    pub held: usize,
    /// Shapes of the next drawing that nothing matched, left out.
    pub left_out: usize,
}

/// What [`Api::auto_rig`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AutoRigged {
    /// The new bone layer's id.
    pub layer: u32,
    pub bones: usize,
    /// Layers bound to a bone.
    pub bound: usize,
    /// Names of layers that said no body part and were left where they were.
    pub left_out: Vec<String>,
    /// How the character was read: `front` or `side`.
    pub view: &'static str,
    /// For a side view, the way it faces: `left` or `right`.
    pub facing: Option<&'static str>,
    /// What had to be assumed, as sentences.
    pub notes: Vec<String>,
}

/// The camera on one frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CameraInfo {
    /// How far the middle of the picture is from the middle of the canvas.
    pub x: f32,
    pub y: f32,
    /// 1 sees the whole canvas, 2 half of it.
    pub zoom: f32,
    /// Degrees, positive clockwise.
    pub roll: f32,
    /// Frames with a camera key.
    pub keys: Vec<i32>,
}

/// One camera key: a value left out keeps what the camera has there.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraKeySpec {
    pub frame: i32,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub zoom: Option<f32>,
    pub roll: Option<f32>,
    pub interp: Option<serde_json::Value>,
}

/// From `frame` on, the switch layer shows the child named `show`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchKeySpec {
    pub frame: i32,
    pub show: String,
}

/// A mouth shape (Rhubarb's A to H and X) starting `time` seconds into the line.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueSpec {
    pub time: f32,
    pub shape: String,
}

/// A saved style of the project.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StyleInfo {
    pub name: String,
    pub line: String,
    pub width: f32,
    pub fill: Option<String>,
    pub outline: bool,
}

/// What a ready-made movement keyed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MovementInfo {
    pub first: i32,
    pub last: i32,
    /// What could not be done and why.
    pub notes: Vec<String>,
}

/// A handle on an editor that scripts act through.
pub struct Api<'a> {
    editor: &'a mut Editor,
    /// Put on every layer a call creates (see [`Api::with_provenance`]).
    stamp: Option<Provenance>,
}

impl<'a> Api<'a> {
    pub fn new(editor: &'a mut Editor) -> Self {
        Self { editor, stamp: None }
    }

    /// An API whose calls label what they make: every layer a call creates
    /// gets `provenance`, inside the same undo step as the layer, so a tool
    /// that is a model can never forget to say so. A layer that already has a
    /// record keeps it. Used by the assistant.
    pub fn with_provenance(editor: &'a mut Editor, provenance: Provenance) -> Self {
        Self {
            editor,
            stamp: Some(provenance),
        }
    }

    // ------------------------------------------------------------------
    // Queries: nothing changes

    pub fn document(&self) -> DocumentInfo {
        let doc = &self.editor.doc;
        DocumentInfo {
            name: doc.name.clone(),
            width: doc.width,
            height: doc.height,
            fps: doc.fps,
            start: doc.start,
            end: doc.end,
            layers: doc.layers.len(),
            format_version: fanimate_fnm::FORMAT_VERSION,
            api_version: API_VERSION,
        }
    }

    /// Every layer, depth first, a layer before the layers inside it.
    pub fn layers(&self) -> Vec<LayerInfo> {
        let mut out = Vec::new();
        for layer in &self.editor.doc.layers {
            collect(layer, None, &mut out);
        }
        out
    }

    pub fn video(&self, id: u32) -> Result<VideoInfo, ApiError> {
        self.require(id)?;
        let Some(LayerKind::Video(v)) = self.editor.doc.find(LayerId(id)).map(|l| &l.kind) else {
            return Err(invalid(format!("layer {id} is not a video layer")));
        };
        Ok(VideoInfo {
            id,
            source: v.source.clone(),
            width: v.width,
            height: v.height,
            pixels: v.pixels,
            fps: v.source_fps,
            duration: v.duration,
            trim_in: v.trim_in,
            trim_out: v.trim_out,
            start: v.start,
            last: v.last_frame(self.editor.doc.fps),
            sound: v.sound,
            volume: v.volume,
        })
    }

    /// A sound layer's start frame, volume and length.
    pub fn audio(&self, id: u32) -> Result<AudioInfo, ApiError> {
        self.require(id)?;
        let Some(LayerKind::Audio(a)) = self.editor.doc.find(LayerId(id)).map(|l| &l.kind) else {
            return Err(invalid(format!("layer {id} is not a sound layer")));
        };
        let seconds = self
            .editor
            .doc
            .media
            .get(&a.media)
            .and_then(|f| fanimate_editor::sound_info(&f.bytes).ok())
            .map(|i| i.seconds);
        Ok(AudioInfo {
            id,
            start: a.start,
            volume: a.volume,
            seconds,
        })
    }

    /// Move a sound layer to a start frame or change its volume (0 to 2):
    /// what is left out stays.
    pub fn set_audio(
        &mut self,
        id: u32,
        start: Option<i32>,
        volume: Option<f32>,
    ) -> Result<AudioInfo, ApiError> {
        let now = self.audio(id)?;
        if volume.is_some_and(|v| !v.is_finite()) {
            return Err(invalid("volume is a number".into()));
        }
        self.edit("Change sound", |ed| {
            ed.checkpoint("Change sound");
            ed.set_audio(
                LayerId(id),
                start.unwrap_or(now.start),
                volume.unwrap_or(now.volume),
            );
            Ok(())
        })?;
        self.audio(id)
    }

    /// Move, trim or turn up a video layer: what is left out stays. The trim
    /// is in seconds of the clip and is kept inside it.
    pub fn set_video(
        &mut self,
        id: u32,
        start: Option<i32>,
        trim_in: Option<f32>,
        trim_out: Option<f32>,
        volume: Option<f32>,
    ) -> Result<VideoInfo, ApiError> {
        let now = self.video(id)?;
        if [trim_in, trim_out, volume]
            .iter()
            .flatten()
            .any(|v| !v.is_finite())
        {
            return Err(invalid("trim_in, trim_out and volume are numbers".into()));
        }
        self.edit("Change video", |ed| {
            ed.checkpoint("Change video");
            ed.set_video(
                LayerId(id),
                start.unwrap_or(now.start),
                trim_in.unwrap_or(now.trim_in),
                trim_out.unwrap_or(now.trim_out),
                volume.unwrap_or(now.volume),
            );
            Ok(())
        })?;
        self.video(id)
    }

    pub fn layer(&self, id: u32) -> Result<LayerInfo, ApiError> {
        self.layers()
            .into_iter()
            .find(|l| l.id == id)
            .ok_or_else(|| ApiError::no_layer(id))
    }

    /// The bones of a bone layer, parents before children, each named by its
    /// id, as posed on the playhead frame. Fails with `not_found` if the
    /// layer is not a bone layer.
    pub fn bones(&self, layer: u32) -> Result<Vec<BoneInfo>, ApiError> {
        self.bones_at(layer, None)
    }

    /// [`bones`](Self::bones) on a given frame (the playhead when left out).
    pub fn bones_at(&self, layer: u32, frame: Option<i32>) -> Result<Vec<BoneInfo>, ApiError> {
        let at = match frame {
            Some(frame) => check_frame(frame)? as f32,
            None => self.editor.frame,
        };
        let skeleton = self.skeleton(layer)?;
        let (mut angles, mut poses) = (Vec::new(), Vec::new());
        skeleton.angles(at, &mut angles);
        skeleton.pose_from_at(&angles, at, &mut poses);
        Ok(skeleton
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let joint = poses[i].translation;
                let tip = skeleton.tip_at(&poses, i, at);
                BoneInfo {
                    id: b.id,
                    name: b.name.clone(),
                    parent: b.parent.and_then(|p| skeleton.bones.get(p)).map(|p| p.id),
                    length: b.length,
                    stretch: b.stretch_at(at),
                    x: joint.x,
                    y: joint.y,
                    tip_x: tip.x,
                    tip_y: tip.y,
                    rest_degrees: b.angle.base.to_degrees(),
                    degrees: angles[i].to_degrees(),
                    limits: b.limits.map(|l| l.map(f32::to_degrees)),
                    pinned: b.pinned,
                }
            })
            .collect())
    }

    /// Where every joint and tip of a bone layer is over a range of frames,
    /// in canvas pixels, and what is wrong with the movement. Every frame is
    /// checked; `step` only thins the positions given back.
    pub fn measure_motion(
        &self,
        layer: u32,
        start: Option<i32>,
        end: Option<i32>,
        step: Option<u32>,
        bones: Option<Vec<u32>>,
        ground: Option<f32>,
    ) -> Result<MotionReport, ApiError> {
        let skeleton = self.skeleton(layer)?;
        let doc = &self.editor.doc;
        let first = check_frame(start.unwrap_or(doc.start))?;
        let last = check_frame(end.unwrap_or_else(|| doc.end.max(first)))?;
        if last < first || last - first >= MAX_MEASURED_FRAMES {
            return Err(invalid(format!(
                "end comes after start, with at most {MAX_MEASURED_FRAMES} frames between them"
            )));
        }
        if ground.is_some_and(|g| !g.is_finite()) {
            return Err(invalid("ground is a height on the canvas, in pixels".into()));
        }
        let wanted: Vec<usize> = match bones {
            None => (0..skeleton.bones.len()).collect(),
            Some(ids) => ids
                .iter()
                .map(|&id| skeleton.index_of(id).ok_or_else(|| ApiError::no_bone(layer, id)))
                .collect::<Result<_, _>>()?,
        };
        // at most 24 frames of positions unless the caller asks for more
        let count = (last - first + 1) as u32;
        let step = step.unwrap_or_else(|| count.div_ceil(24)).max(1);
        let mut frames: Vec<i32> = (first..=last).step_by(step as usize).collect();
        if frames.last() != Some(&last) {
            frames.push(last);
        }
        let mut tracks: Vec<BoneTrack> = wanted
            .iter()
            .map(|&i| BoneTrack {
                id: skeleton.bones[i].id,
                name: skeleton.bones[i].name.clone(),
                joint: Vec::new(),
                tip: Vec::new(),
            })
            .collect();
        let tenth = |v: f32| (v * 10.0).round() / 10.0;
        for &frame in &frames {
            let points = measure::bone_points(doc, LayerId(layer), frame as f32)
                .ok_or_else(|| ApiError::no_layer(layer))?;
            for (track, &i) in tracks.iter_mut().zip(&wanted) {
                let (joint, tip) = points[i];
                track.joint.push([tenth(joint.x), tenth(joint.y)]);
                track.tip.push([tenth(tip.x), tenth(tip.y)]);
            }
        }
        let checked = measure::check(doc, LayerId(layer), first..=last, ground)
            .ok_or_else(|| ApiError::no_layer(layer))?;
        Ok(MotionReport {
            first,
            last,
            ground: checked.ground.map(tenth),
            faults: checked.faults,
            notes: checked.notes,
            frames,
            bones: tracks,
        })
    }

    /// The font families a text layer can use: the shipped ones and the ones
    /// installed on this computer.
    pub fn fonts(&self) -> FontsInfo {
        FontsInfo {
            bundled: fanimate_core::text::families()
                .into_iter()
                .map(str::to_owned)
                .collect(),
            installed: fanimate_core::text::system_families(),
        }
    }

    /// The words and look of a text layer, and its animators.
    pub fn text(&self, layer: u32) -> Result<TextInfo, ApiError> {
        let text = self
            .editor
            .text(LayerId(layer))
            .ok_or_else(|| self.not_text(layer))?;
        let look = text.look();
        let built = text.built();
        Ok(TextInfo {
            content: look.content.clone(),
            family: look.family.clone(),
            size: look.size,
            weight: look.weight,
            tracking: look.tracking,
            line_height: look.line_height,
            width: look.width,
            characters: built.count(fanimate_core::TextUnit::Character),
            words: built.count(fanimate_core::TextUnit::Word),
            lines: built.count(fanimate_core::TextUnit::Line),
            on_path: look.path.is_some(),
            animators: text
                .animators
                .iter()
                .map(|a| AnimatorInfo {
                    name: a.name.clone(),
                    unit: match a.unit {
                        fanimate_core::TextUnit::Character => "character",
                        fanimate_core::TextUnit::Word => "word",
                        fanimate_core::TextUnit::Line => "line",
                    },
                    key_range: a.key_range().map(|(first, last)| [first, last]),
                })
                .collect(),
        })
    }

    // ------------------------------------------------------------------
    // Commands: each is one undo step, all or nothing

    pub fn rename_layer(&mut self, id: u32, name: &str) -> Result<(), ApiError> {
        let name = check_name(name, "a layer")?;
        self.require(id)?;
        self.edit("Rename layer", |ed| {
            ed.rename(LayerId(id), name);
            Ok(())
        })
    }

    /// Rename a bone, named by the id `bones` gave it.
    pub fn rename_bone(&mut self, layer: u32, bone: u32, name: &str) -> Result<(), ApiError> {
        let name = check_name(name, "a bone")?;
        if self.skeleton(layer)?.index_of(bone).is_none() {
            return Err(ApiError::no_bone(layer, bone));
        }
        self.edit("Rename bone", |ed| {
            if let Some(LayerKind::Bone { skeleton, .. }) =
                ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind)
                && let Some(i) = skeleton.index_of(bone)
            {
                skeleton.bones[i].name = name.to_owned();
            }
            Ok(())
        })
    }

    pub fn set_layer_visible(&mut self, id: u32, visible: bool) -> Result<(), ApiError> {
        self.require(id)?;
        self.edit(if visible { "Show layer" } else { "Hide layer" }, |ed| {
            ed.set_visible(LayerId(id), visible);
            Ok(())
        })
    }

    /// Leave a layer out of renders and exports (`render` false), or put it
    /// back. It stays on the canvas either way.
    pub fn set_layer_render(&mut self, id: u32, render: bool) -> Result<(), ApiError> {
        self.require(id)?;
        self.edit(
            if render {
                "Render layer"
            } else {
                "Do not render layer"
            },
            |ed| {
                ed.set_render(LayerId(id), render);
                Ok(())
            },
        )
    }

    /// Record what made a layer's content, or clear the record with `None`.
    /// The tools that generate layers call this so the file says so.
    pub fn set_layer_provenance(&mut self, id: u32, provenance: Option<Provenance>) -> Result<(), ApiError> {
        if provenance.as_ref().is_some_and(|p| !p.is_sound()) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "a provenance record needs a tool, text no longer than 200 characters and a date like 2026-10-30",
            ));
        }
        self.require(id)?;
        self.edit("Set provenance", |ed| {
            if let Some(layer) = ed.doc.find_mut(LayerId(id)) {
                layer.provenance = provenance;
            }
            Ok(())
        })
    }

    /// Add a text layer with its box's top left at (`x`, `y`) in the document.
    /// Returns its id.
    pub fn add_text_layer(&mut self, content: &str, x: f32, y: f32) -> Result<u32, ApiError> {
        if !(x.is_finite() && y.is_finite()) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "a position must be numbers",
            ));
        }
        self.edit("New text layer", |ed| {
            ed.add_text_layer(fanimate_core::Vec2::new(x, y), content)
                .map(|id| id.0)
                .ok_or_else(|| ApiError::new(ErrorCode::InvalidArgument, "the text layer could not be made"))
        })
    }

    /// Replace the words of a text layer.
    pub fn set_text_content(&mut self, layer: u32, content: &str) -> Result<(), ApiError> {
        self.require_text(layer)?;
        self.edit("Edit text", |ed| {
            ed.edit_text(LayerId(layer), "Edit text", |l| l.content = content.to_owned());
            Ok(())
        })
    }

    /// Change how a text layer is set. Numbers that are not numbers are
    /// refused; ones out of range are held within it.
    pub fn set_text_style(&mut self, layer: u32, style: TextStyle) -> Result<(), ApiError> {
        self.require_text(layer)?;
        let numbers = [
            style.size,
            style.weight,
            style.tracking,
            style.line_height,
            style.width,
        ];
        if numbers.iter().flatten().any(|n| !n.is_finite()) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "the text style needs numbers",
            ));
        }
        let fill = colour(style.color.as_deref(), "text colour")?;
        self.edit("Change text", |ed| {
            ed.edit_text(LayerId(layer), "Change text", |l| {
                l.fill = fill.unwrap_or(l.fill);
                if let Some(family) = style.family {
                    l.family = family;
                }
                l.size = style.size.unwrap_or(l.size);
                l.weight = style.weight.unwrap_or(l.weight);
                l.tracking = style.tracking.unwrap_or(l.tracking);
                l.line_height = style.line_height.unwrap_or(l.line_height);
                if let Some(width) = style.width {
                    l.width = Some(width);
                }
                if style.wrap == Some(false) {
                    l.width = None;
                }
            });
            Ok(())
        })
    }

    /// Put a ready-made animator on a text layer, named by one of
    /// `"fade_in"`, `"typewriter"`, `"rise_in"`, `"pop_in"` and `"wave"`. It
    /// starts on the playhead frame and runs for a second. Returns its index.
    pub fn add_text_animator(&mut self, layer: u32, preset: &str) -> Result<usize, ApiError> {
        let preset = match preset {
            "fade_in" => fanimate_core::TextPreset::FadeIn,
            "typewriter" => fanimate_core::TextPreset::Typewriter,
            "rise_in" => fanimate_core::TextPreset::RiseIn,
            "pop_in" => fanimate_core::TextPreset::PopIn,
            "wave" => fanimate_core::TextPreset::Wave,
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("there is no animator preset \"{other}\""),
                ));
            }
        };
        self.require_text(layer)?;
        self.edit("Add text animator", |ed| {
            ed.add_text_animator(LayerId(layer), preset).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidArgument,
                    "a text layer has at most 64 animators",
                )
            })
        })
    }

    /// Put a text animator's keys over frames `first` to `last` (its range
    /// stick on the timeline): moved when the two are as far apart as the keys
    /// were, stretched or squeezed when not. The rest pose keeps its keys.
    pub fn set_text_animator_range(
        &mut self,
        layer: u32,
        index: usize,
        first: i32,
        last: i32,
    ) -> Result<(), ApiError> {
        self.require_animator(layer, index)?;
        if !(1..=MAX_FRAME).contains(&first) || !(first..=MAX_FRAME).contains(&last) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("frames run from 1 to {MAX_FRAME}, and the last is not before the first"),
            ));
        }
        self.edit("Move text animator keys", |ed| {
            ed.begin_animator_drag(LayerId(layer), index).ok_or_else(|| {
                ApiError::new(ErrorCode::InvalidArgument, "that animator has no keys to move")
            })?;
            ed.drag_animator_range(first, last);
            ed.end_animator_drag();
            Ok(())
        })
    }

    /// Change how every key of a text animator moves on to the next, written
    /// as in `set_key_interpolation`. Returns whether anything changed.
    pub fn set_text_animator_interpolation(
        &mut self,
        layer: u32,
        index: usize,
        interp: serde_json::Value,
    ) -> Result<bool, ApiError> {
        self.require_animator(layer, index)?;
        let interp = parse_interpolation(interp)?;
        self.edit("Change animator keys", |ed| {
            Ok(ed.set_animator_interpolation(LayerId(layer), index, interp))
        })
    }

    /// Change how a layer is mixed with the others (blend mode, mask role,
    /// unmasked, clip, flatten; see the file format's `composite`). Fields
    /// left out stay as they are. Returns whether anything changed.
    pub fn set_layer_composite(&mut self, layer: u32, change: CompositeChange) -> Result<bool, ApiError> {
        self.require(layer)?;
        let mut composite = self
            .editor
            .doc
            .find(LayerId(layer))
            .map(|l| l.composite)
            .unwrap_or_default();
        if let Some(blend) = change.blend {
            composite.blend = blend;
        }
        if let Some(mask) = change.mask {
            composite.mask = mask;
        }
        if let Some(unmasked) = change.unmasked {
            composite.unmasked = unmasked;
        }
        if let Some(clip) = change.clip {
            composite.clip = clip;
        }
        if let Some(flatten) = change.flatten {
            composite.flatten = flatten;
        }
        self.edit("Change layer compositing", |ed| {
            Ok(ed.set_layer_composite(LayerId(layer), composite))
        })
    }

    /// Remove a text layer's animator, by its place in its list.
    pub fn remove_text_animator(&mut self, layer: u32, index: usize) -> Result<(), ApiError> {
        self.require_animator(layer, index)?;
        self.edit("Remove text animator", |ed| {
            ed.remove_text_animator(LayerId(layer), index);
            Ok(())
        })
    }

    /// Copy a text layer's animator, keys and all, to just after the original.
    /// Returns the copy's index.
    pub fn duplicate_text_animator(&mut self, layer: u32, index: usize) -> Result<usize, ApiError> {
        self.require_animator(layer, index)?;
        self.edit("Duplicate text animator", |ed| {
            ed.duplicate_text_animator(LayerId(layer), index).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidArgument,
                    "a text layer has at most 64 animators",
                )
            })
        })
    }

    /// Move a text layer's animator `by` places down its list (negative: up).
    /// Animators are applied in list order. Returns its new index.
    pub fn move_text_animator(&mut self, layer: u32, index: usize, by: i32) -> Result<usize, ApiError> {
        self.require_animator(layer, index)?;
        self.edit("Move text animator", |ed| {
            ed.move_text_animator(LayerId(layer), index, by as isize)
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("animator {index} cannot move by {by}: it would leave the list"),
                    )
                })
        })
    }

    fn require_animator(&self, layer: u32, index: usize) -> Result<(), ApiError> {
        self.require_text(layer)?;
        let count = self.editor.text(LayerId(layer)).map_or(0, |t| t.animators.len());
        if index >= count {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                format!("layer {layer} has no animator {index} (it has {count})"),
            ));
        }
        Ok(())
    }

    /// Read an SRT or WebVTT file's text into a new layer of captions: a
    /// switch layer holding one text layer per caption, shown at its time.
    /// The animation is lengthened to the last caption if it is shorter.
    /// One undo step.
    pub fn import_captions(&mut self, content: &str, name: &str) -> Result<CaptionInfo, ApiError> {
        let name = if name.trim().is_empty() {
            "Captions"
        } else {
            check_name(name, "a layer")?
        };
        self.edit("Import captions", |ed| {
            ed.import_captions(content, name)
                .map(|made| CaptionInfo {
                    layer: made.layer.0,
                    captions: made.cues,
                    skipped: made.skipped,
                    cut_off: made.cut_off,
                })
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Make every other caption in the set that holds the text layer `layer`
    /// look like it (the look, the animators and where it stands, not the
    /// words), as one undo step. Returns how many captions changed.
    pub fn restyle_captions(&mut self, layer: u32) -> Result<u32, ApiError> {
        self.require_text(layer)?;
        self.edit("Restyle captions", |ed| {
            ed.restyle_captions(LayerId(layer))
                .map(|n| n as u32)
                .map_err(|m| ApiError::new(ErrorCode::InvalidArgument, m))
        })
    }

    /// The captions of a layer made by `import_captions` as text in the
    /// named format, `"srt"` or `"vtt"`.
    pub fn export_captions(&self, layer: u32, format: &str) -> Result<String, ApiError> {
        let webvtt = match format {
            "srt" => false,
            "vtt" => true,
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("there is no caption format \"{other}\"; use \"srt\" or \"vtt\""),
                ));
            }
        };
        self.require(layer)?;
        self.editor
            .export_captions(LayerId(layer), webvtt)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("layer {layer} shows no captions"),
                )
            })
    }

    /// Add an empty layer of `kind` (`"vector"`, `"group"` or `"switch"`)
    /// called `name`, on top of the layers beside it: at the top level, or
    /// inside `parent` when that is a group or a switch layer. Returns its id.
    pub fn add_layer(&mut self, kind: &str, name: &str, parent: Option<u32>) -> Result<u32, ApiError> {
        let name = check_name(name, "a layer")?;
        let kind = match kind {
            "vector" => LayerKind::vector(vec![]),
            "group" => LayerKind::Group { children: vec![] },
            "switch" => LayerKind::Switch {
                children: vec![],
                switch: vec![],
            },
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("a layer is added as \"vector\", \"group\" or \"switch\", not \"{other}\""),
                ));
            }
        };
        if let Some(parent) = parent {
            match self.editor.doc.find(LayerId(parent)).map(|l| &l.kind) {
                Some(LayerKind::Group { .. } | LayerKind::Switch { .. }) => {}
                Some(_) => {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("layer {parent} cannot hold layers: only groups and switch layers can"),
                    ));
                }
                None => return Err(ApiError::no_layer(parent)),
            }
        }
        self.edit("Add layer", |ed| {
            let mut layer = ed.doc.new_layer(name, kind);
            layer.label = Some(fanimate_core::Label::for_id(layer.id));
            let id = layer.id;
            let parent = parent.map(LayerId);
            let at = match parent {
                Some(p) => ed.doc.find(p).and_then(|l| l.kind.children()).map_or(0, Vec::len),
                None => ed.doc.layers.len(),
            };
            ed.doc.insert(parent, at, layer);
            Ok(id.0)
        })
    }

    /// Delete a layer and everything inside it.
    pub fn delete_layer(&mut self, id: u32) -> Result<(), ApiError> {
        self.require(id)?;
        self.edit("Delete layer", |ed| {
            ed.doc.remove(LayerId(id));
            ed.selection.retain(|s| ed.doc.find(*s).is_some());
            Ok(())
        })
    }

    /// Change the project's name, size, frame rate or frame range. A field
    /// left out is left as it is.
    pub fn set_document(&mut self, settings: DocumentSettings) -> Result<(), ApiError> {
        let doc = &self.editor.doc;
        let (width, height) = (
            settings.width.unwrap_or(doc.width),
            settings.height.unwrap_or(doc.height),
        );
        let fps = settings.fps.unwrap_or(doc.fps);
        let (start, end) = (
            settings.start.unwrap_or(doc.start),
            settings.end.unwrap_or(doc.end),
        );
        let sized = |v: f32| v.is_finite() && (1.0..=16384.0).contains(&v);
        if !(sized(width) && sized(height)) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "the width and height are between 1 and 16384",
            ));
        }
        if !(fps.is_finite() && (1.0..=240.0).contains(&fps)) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "the frame rate is between 1 and 240",
            ));
        }
        if !(1..=MAX_FRAME).contains(&start) || !(start..=MAX_FRAME).contains(&end) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "frames count from 1, the end is not before the start, and neither passes {MAX_FRAME}"
                ),
            ));
        }
        let name = match &settings.name {
            Some(name) => Some(check_name(name, "a project")?.to_owned()),
            None => None,
        };
        self.edit("Change project settings", |ed| {
            if let Some(name) = name {
                ed.doc.name = name;
            }
            (ed.doc.width, ed.doc.height, ed.doc.fps) = (width, height, fps);
            (ed.doc.start, ed.doc.end) = (start, end);
            Ok(())
        })
    }

    /// Move, turn, scale or fade a layer on `frame` (the rest pose, frame 0,
    /// when none is given), by the keying rule: on frame 0 the value itself
    /// changes, on a later frame a key is set and one is seeded on frame 0.
    /// Angles are in degrees, clockwise on screen. A field left out is left
    /// as it is.
    pub fn set_layer_transform(&mut self, id: u32, change: TransformChange) -> Result<(), ApiError> {
        self.require(id)?;
        check_transform(&change)?;
        self.check_unlocked(id)?;
        self.edit("Transform layer", |ed| write_transform(ed, id, &change))
    }

    /// Set many keys of a layer's transform in one call, one undo step. Each
    /// key is what [`set_layer_transform`](Self::set_layer_transform) takes,
    /// with how the curve leaves it. If one is wrong, none is set. Returns
    /// how many were set.
    pub fn set_layer_keys(&mut self, id: u32, keys: Vec<TransformKey>) -> Result<usize, ApiError> {
        self.require(id)?;
        check_key_count(keys.len())?;
        self.check_unlocked(id)?;
        let mut ready = Vec::with_capacity(keys.len());
        for key in keys {
            let TransformKey { change, interp } = key;
            check_transform(&change)?;
            ready.push((change, interp.map(parse_interpolation).transpose()?));
        }
        let channels = ["position", "rotation", "scale", "opacity"]
            .map(|name| self.channel_of(id, name))
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        self.edit("Set keys", |ed| {
            for (change, interp) in &ready {
                write_transform(ed, id, change)?;
                let Some(interp) = interp else { continue };
                let set = [
                    change.x.is_some() || change.y.is_some(),
                    change.rotation.is_some(),
                    change.scale_x.is_some() || change.scale_y.is_some(),
                    change.opacity.is_some(),
                ];
                for (&channel, _) in channels.iter().zip(set).filter(|(_, set)| *set) {
                    ease_key(ed, id, channel, change.frame.unwrap_or(0), *interp);
                }
            }
            Ok(ready.len())
        })
    }

    /// Put a layer directly above or below `target` in the stack, or on top
    /// of the layers inside it (`place` is `"above"`, `"below"` or
    /// `"into"`). The order is changed for the whole animation, wherever the
    /// playhead is.
    pub fn move_layer(&mut self, id: u32, target: u32, place: &str) -> Result<(), ApiError> {
        self.require(id)?;
        self.require(target)?;
        self.check_unlocked(id)?;
        let place = match place {
            "above" => fanimate_editor::Placement::Above,
            "below" => fanimate_editor::Placement::Below,
            "into" => fanimate_editor::Placement::Into,
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("a layer goes \"above\", \"below\" or \"into\" another, not \"{other}\""),
                ));
            }
        };
        self.edit("Move layer", |ed| {
            ed.place_layer(LayerId(id), LayerId(target), place)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Attach artwork inside a bone layer to its bones: to one bone, or with
    /// no `bone` to the bones around each point, so it bends smoothly. A
    /// group attaches everything in it. Returns how many layers it covered.
    pub fn bind_layer(&mut self, id: u32, bone: Option<u32>) -> Result<usize, ApiError> {
        self.require(id)?;
        self.check_unlocked(id)?;
        let index = match bone {
            None => None,
            Some(bone) => {
                let rig = self.editor.enclosing_rig(LayerId(id)).ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("layer {id} is not inside a bone layer"),
                    )
                })?;
                Some(
                    self.skeleton(rig.0)?
                        .index_of(bone)
                        .ok_or_else(|| ApiError::no_bone(rig.0, bone))?,
                )
            }
        };
        self.edit("Bind layer", |ed| {
            ed.bind_layer(LayerId(id), index)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    fn check_unlocked(&self, id: u32) -> Result<(), ApiError> {
        if self.editor.is_locked(LayerId(id)) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("layer {id} is locked"),
            ));
        }
        Ok(())
    }

    /// Draw a shape on a vector layer, on top of its others. Returns its
    /// index in the layer.
    pub fn add_shape(&mut self, layer: u32, shape: ShapeSpec) -> Result<usize, ApiError> {
        self.require_vector(layer)?;
        let fill = colour(shape.fill.as_deref(), "fill")?;
        let stroke = colour(shape.stroke.as_deref(), "stroke")?;
        let width = shape
            .stroke_width
            .unwrap_or(if stroke.is_some() { 4.0 } else { 0.0 });
        let numbers = [
            shape.x,
            shape.y,
            shape.width,
            shape.height,
            width,
            shape.radius.unwrap_or(0.0),
        ];
        if numbers.iter().any(|n| !n.is_finite() || n.abs() > 1.0e6)
            || shape.width <= 0.0
            || shape.height <= 0.0
            || width < 0.0
        {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "a shape needs a position, a positive width and height, and a stroke width that is not negative",
            ));
        }
        let style = fanimate_core::Style {
            fill: fill.or(if stroke.is_none() {
                Some(fanimate_core::Color::BLACK)
            } else {
                None
            }),
            stroke: stroke.map(|color| fanimate_core::Stroke { color, width }),
        };
        let min = fanimate_core::Vec2::new(shape.x, shape.y);
        let size = fanimate_core::Vec2::new(shape.width, shape.height);
        let built = match shape.kind.as_str() {
            "rectangle" => fanimate_core::Shape::rectangle(
                shape.name.clone().unwrap_or_else(|| "Rectangle".into()),
                min,
                size,
                shape.radius.unwrap_or(0.0).max(0.0),
                style,
            ),
            "ellipse" => fanimate_core::Shape::new(
                shape.name.clone().unwrap_or_else(|| "Ellipse".into()),
                fanimate_core::Path::ellipse(min + size * 0.5, size * 0.5),
                style,
            ),
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("a shape is a \"rectangle\" or an \"ellipse\", not \"{other}\""),
                ));
            }
        };
        self.push_shape(layer, built)
    }

    /// Draw a path of straight lines and curves on a vector layer, written as
    /// SVG path data (`M`, `L`, `C`, `Q`, `A`, `Z` and the rest), in the
    /// layer's space. Returns its index.
    pub fn add_path(&mut self, layer: u32, path: PathSpec) -> Result<usize, ApiError> {
        self.require_vector(layer)?;
        let fill = colour(path.fill.as_deref(), "fill")?;
        let stroke = colour(path.stroke.as_deref(), "stroke")?;
        let width = path.stroke_width.unwrap_or(4.0);
        if !width.is_finite() || !(0.0..=1.0e6).contains(&width) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "a stroke width is a number that is not negative",
            ));
        }
        let name = match &path.name {
            Some(name) => check_name(name, "a shape")?.to_owned(),
            None => "Path".to_owned(),
        };
        let outline = fanimate_editor::path_from_svg(&path.d)
            .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))?;
        let style = fanimate_core::Style {
            fill: fill.or(stroke.is_none().then_some(fanimate_core::Color::BLACK)),
            stroke: stroke.map(|color| fanimate_core::Stroke { color, width }),
        };
        self.push_shape(layer, fanimate_core::Shape::new(name, outline, style))
    }

    /// Fill shape `index` of vector layer `layer` with a gradient in place of
    /// its colour. It is the same on every frame.
    pub fn set_gradient(&mut self, layer: u32, index: usize, gradient: GradientSpec) -> Result<(), ApiError> {
        let bad = |what: &str| ApiError::new(ErrorCode::InvalidArgument, what);
        let mut stops = Vec::with_capacity(gradient.stops.len());
        for s in &gradient.stops {
            let color = colour(Some(&s.color), "color")?.ok_or_else(|| bad("a stop needs a colour"))?;
            stops.push(fanimate_core::GradientStop { at: s.at, color });
        }
        stops.sort_by(|a, b| a.at.total_cmp(&b.at));
        let mut made = match gradient.kind.as_str() {
            "linear" => fanimate_core::Gradient::linear(
                fanimate_core::Vec2::new(0.5, 0.0),
                fanimate_core::Vec2::new(0.5, 1.0),
                stops,
            ),
            "radial" => fanimate_core::Gradient::radial(stops),
            other => {
                return Err(bad(&format!(
                    "a gradient is \"linear\" or \"radial\", not \"{other}\""
                )));
            }
        };
        if let Some(problem) = made.problem() {
            return Err(bad(&format!("the gradient {problem}")));
        }
        self.require_vector(layer)?;
        self.edit("Set gradient", |ed| {
            let Some(outline) = ed
                .layer_shapes(LayerId(layer))
                .and_then(|s| s.get(index))
                .map(|s| s.path.tight_box())
            else {
                return Err(bad(&format!("there is no shape {index} on layer {layer}")));
            };
            let outline = outline.ok_or_else(|| bad("that shape has no outline to fill"))?;
            if let Some(degrees) = gradient.angle {
                if made.kind != fanimate_core::GradientKind::Linear {
                    return Err(bad("only a linear gradient has an angle"));
                }
                made.set_angle(degrees.to_radians(), outline);
            }
            if gradient.start.is_some() || gradient.end.is_some() {
                let start = gradient.start.map_or(made.start, Into::into);
                let end = gradient.end.map_or(made.end, Into::into);
                if start == end {
                    return Err(bad("a gradient's start and end are two different points"));
                }
                made.set_line(start, end, outline);
            }
            if let Some(problem) = made.problem() {
                return Err(bad(&format!("the gradient {problem}")));
            }
            ed.set_gradient(LayerId(layer), index, Some(made));
            Ok(())
        })
    }

    /// Take the gradient off shape `index` of `layer`, leaving it filled with
    /// the one colour closest to it. Returns whether it had one.
    pub fn remove_gradient(&mut self, layer: u32, index: usize) -> Result<bool, ApiError> {
        self.require_vector(layer)?;
        self.edit("Remove gradient", |ed| {
            let had = match ed.layer_shapes(LayerId(layer)).and_then(|s| s.get(index)) {
                Some(shape) => shape.gradient().is_some(),
                None => {
                    return Err(ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("there is no shape {index} on layer {layer}"),
                    ));
                }
            };
            if had {
                ed.set_gradient(LayerId(layer), index, None);
            }
            Ok(had)
        })
    }

    fn push_shape(&mut self, layer: u32, built: fanimate_core::Shape) -> Result<usize, ApiError> {
        self.edit("Add shape", |ed| {
            match ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind) {
                Some(LayerKind::Vector { shapes }) => {
                    shapes.push(built);
                    Ok(shapes.len() - 1)
                }
                _ => Err(ApiError::no_layer(layer)),
            }
        })
    }

    fn require_vector(&self, layer: u32) -> Result<(), ApiError> {
        match self.editor.doc.find(LayerId(layer)).map(|l| &l.kind) {
            Some(LayerKind::Vector { .. }) => Ok(()),
            Some(_) => Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("layer {layer} is not a vector layer"),
            )),
            None => Err(ApiError::no_layer(layer)),
        }
    }

    /// Offset Path: add a shape `distance` outside shape `index` of `layer`
    /// (inside when negative) as a new shape just above it, with its style.
    /// Returns the new shape's index.
    pub fn offset_shape(&mut self, layer: u32, index: usize, distance: f32) -> Result<usize, ApiError> {
        self.edit("Offset path", |ed| {
            ed.offset_shape(LayerId(layer), index, distance)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// The colours the project's artwork uses (fills, strokes, colour keys and the
    /// page), most used first, each as `#RRGGBB` (`#RRGGBBAA` when see-through) with
    /// how many paints show it.
    pub fn palette(&self) -> Vec<PaletteColour> {
        self.editor
            .palette()
            .into_iter()
            .map(|e| PaletteColour {
                color: e.color.to_hex(),
                count: e.count,
            })
            .collect()
    }

    /// Replace the colour `from` with `to` everywhere it is used (see [`palette`](Self::palette)),
    /// as one undo step. Returns how many paints changed.
    pub fn replace_colour(&mut self, from: &str, to: &str) -> Result<usize, ApiError> {
        let parse = |hex: &str| {
            fanimate_core::Color::from_hex(hex).map_err(|_| {
                ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("\"{hex}\" is not a colour like #e63946"),
                )
            })
        };
        let (from, to) = (parse(from)?, parse(to)?);
        self.edit("Replace colour", |ed| Ok(ed.replace_colour(from, to)))
    }

    /// Add an empty raster layer called `name` (a layer to paint pixels on) at the top
    /// level, and return its id. See [`paint`](Self::paint).
    pub fn add_raster_layer(&mut self, name: &str) -> Result<u32, ApiError> {
        let name = check_name(name, "a layer")?;
        self.edit("Add raster layer", |ed| {
            let mut layer = ed.doc.new_layer(name, LayerKind::Group { children: vec![] });
            layer.raster = Some(fanimate_core::raster::RasterInfo::default());
            layer.label = Some(fanimate_core::Label::for_id(layer.id));
            let id = layer.id;
            let at = ed.doc.layers.len();
            ed.doc.insert(None, at, layer);
            Ok(id.0)
        })
    }

    /// Paint round dabs along `points` (document units, at least one) on raster layer
    /// `layer`: `color` as `#RRGGBB` (black by default), `size` in pixels (12 by
    /// default, 1 to 2000), `hardness` of the edge 0 to 1 (0.8), `flow` 0 to 1 (1), `spacing` between dabs as a fraction of the size, 0.05 to 1 (0.25), or take
    /// paint away with `erase`. `smudge` 0 to 1 (0) drags the paint under the stroke along it instead of laying `color`. Returns how many tiles changed.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        layer: u32,
        points: Vec<[f32; 2]>,
        color: Option<String>,
        size: Option<f32>,
        hardness: Option<f32>,
        flow: Option<f32>,
        erase: bool,
        spacing: Option<f32>,
        smudge: Option<f32>,
    ) -> Result<usize, ApiError> {
        if self.editor.doc.find(LayerId(layer)).is_none() {
            return Err(ApiError::no_layer(layer));
        }
        let rgb = match color {
            Some(hex) => {
                let c = fanimate_core::Color::from_hex(&hex).map_err(|_| {
                    ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("\"{hex}\" is not a colour like #e63946"),
                    )
                })?;
                let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                [q(c.r), q(c.g), q(c.b)]
            }
            None => [0, 0, 0],
        };
        let brush = fanimate_core::raster::Brush {
            color: rgb,
            size: size.unwrap_or(12.0),
            hardness: hardness.unwrap_or(0.8),
            flow: flow.unwrap_or(1.0),
            erase,
            spacing: spacing.unwrap_or(0.25),
            flow_pressure: 0.0,
            smudge: smudge.unwrap_or(0.0),
        };
        let points: Vec<fanimate_core::Vec2> = points
            .into_iter()
            .map(|[x, y]| fanimate_core::Vec2::new(x, y))
            .collect();
        self.edit("Paint", |ed| {
            ed.paint_raster(LayerId(layer), &points, brush)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Paint Bucket on raster layer `layer`: fill the area joined to the point (`x`, `y`)
    /// in document units, whose pixels look like the one there, with `color` (`#RRGGBB`),
    /// stopping at the lines around it and at the edge of the page. `tolerance` 0 to 1 is how
    /// far a pixel's colour may differ and still be filled (0.1 by default). `gap` (0 to 8, 0 by
    /// default) keeps the paint in across breaks in a line up to about twice that many pixels wide. Returns how many
    /// pixels changed: 0 when the point is off the page or already that colour.
    pub fn fill(
        &mut self,
        layer: u32,
        x: f32,
        y: f32,
        color: String,
        tolerance: Option<f32>,
        gap: Option<u32>,
    ) -> Result<usize, ApiError> {
        if self.editor.doc.find(LayerId(layer)).is_none() {
            return Err(ApiError::no_layer(layer));
        }
        let color = fanimate_core::Color::from_hex(&color).map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidArgument,
                format!("\"{color}\" is not a colour like #e63946"),
            )
        })?;
        let tolerance = tolerance.unwrap_or(0.1);
        if !(0.0..=1.0).contains(&tolerance) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "the tolerance is a number from 0 to 1",
            ));
        }
        let gap = gap.unwrap_or(0);
        if gap > 8 {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "the gap is a whole number of pixels from 0 to 8",
            ));
        }
        self.edit("Fill", |ed| {
            ed.fill_raster_closing(
                LayerId(layer),
                fanimate_core::Vec2::new(x, y),
                color,
                tolerance,
                gap,
            )
            .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Line clean-up: refit the lines of a vector or frame-by-frame layer's
    /// shapes (those in `shapes`, or all) with the fewest smooth curves that
    /// stay within `tolerance` document units (0.01 to 100, 1.5 by default).
    /// Shapes with point keys, hidden edges or a skin are left alone, and so
    /// is any shape that would not get smaller. The layer is marked as made
    /// with the `line-clean-up` tool unless it already says something.
    pub fn clean_up_lines(
        &mut self,
        layer: u32,
        shapes: Option<Vec<usize>>,
        tolerance: Option<f32>,
    ) -> Result<CleanedLines, ApiError> {
        let mut options = fanimate_core::cleanup::CleanOptions::default();
        if let Some(t) = tolerance {
            if !(0.01..=100.0).contains(&t) {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    "the tolerance is a number from 0.01 to 100",
                ));
            }
            options.tolerance = t;
        }
        if self.editor.doc.find(LayerId(layer)).is_none() {
            return Err(ApiError::no_layer(layer));
        }
        self.edit("Clean up lines", |ed| {
            ed.clean_up_lines(LayerId(layer), shapes.as_deref(), options)
                .map(|s| CleanedLines {
                    shapes: s.shapes,
                    skipped: s.skipped,
                    points_before: s.before,
                    points_after: s.after,
                })
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Inbetween assist: add a drawing to a frame-by-frame layer between the
    /// one shown at the playhead and the next, blended along arcs. At the
    /// first drawing's own frame it goes halfway; on a later frame, there.
    /// The layer is marked with the `inbetween-assist` tool.
    pub fn suggest_inbetween(&mut self, layer: u32) -> Result<Inbetween, ApiError> {
        if self.editor.doc.find(LayerId(layer)).is_none() {
            return Err(ApiError::no_layer(layer));
        }
        self.edit("Suggest inbetween", |ed| {
            ed.suggest_inbetween(LayerId(layer))
                .map(|s| Inbetween {
                    frame: s.frame,
                    blended: s.blended,
                    held: s.held,
                    left_out: s.left_out,
                })
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Auto-rig: build a skeleton for vector `layers` (all in one list) from
    /// their names and places, bind each to the bone of its part, and put
    /// them in a new bone layer. A layer named like no body part stays where
    /// it is. The new layer is marked with the `auto-rig` tool. `view` is
    /// `front` or `side`; left out, it is worked out from the layers (a side
    /// view names its limbs near and far, or stacks them). The layers are
    /// given in any order: the order they are stacked in is what counts.
    pub fn auto_rig(&mut self, layers: Vec<u32>, view: Option<&str>) -> Result<AutoRigged, ApiError> {
        let view = match view {
            None => None,
            Some("front") => Some(View::Front),
            Some("side") => Some(View::Side),
            Some(other) => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("the view is \"front\" or \"side\", not \"{other}\""),
                ));
            }
        };
        for id in &layers {
            if self.editor.doc.find(LayerId(*id)).is_none() {
                return Err(ApiError::no_layer(*id));
            }
        }
        let ids: Vec<LayerId> = layers.into_iter().map(LayerId).collect();
        self.edit("Auto-rig", |ed| {
            ed.auto_rig_as(&ids, view)
                .map(|s| AutoRigged {
                    layer: s.layer.0,
                    bones: s.bones,
                    bound: s.bound,
                    left_out: s.unbound,
                    view: s.view.name(),
                    facing: (s.view == View::Side).then_some(if s.faces_left { "left" } else { "right" }),
                    notes: s.notes,
                })
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Add an empty bone layer called `name`, on top of the layers beside it.
    /// Returns its id.
    pub fn add_bone_layer(&mut self, name: &str) -> Result<u32, ApiError> {
        let name = check_name(name, "a layer")?;
        self.edit("Add bone layer", |ed| {
            let mut layer = ed.doc.new_layer(
                name,
                LayerKind::Bone {
                    skeleton: Skeleton::default(),
                    children: vec![],
                },
            );
            layer.label = Some(fanimate_core::Label::for_id(layer.id));
            let id = layer.id;
            let at = ed.doc.layers.len();
            ed.doc.insert(None, at, layer);
            Ok(id.0)
        })
    }

    /// Add a bone to a bone layer: under `parent` (a bone id) or as a root,
    /// its joint at (`x`, `y`) in the parent's space (the layer's for a root)
    /// and `length` long, pointing along the parent's direction. Returns its id.
    pub fn add_bone(
        &mut self,
        layer: u32,
        name: &str,
        parent: Option<u32>,
        x: f32,
        y: f32,
        length: f32,
    ) -> Result<u32, ApiError> {
        let name = check_name(name, "a bone")?;
        if !(x.is_finite() && y.is_finite() && length.is_finite() && x.abs() < 1.0e6 && y.abs() < 1.0e6)
            || !(0.0..=1.0e6).contains(&length)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "a bone needs a position and a length that are numbers, the length not negative",
            ));
        }
        let skeleton = self.skeleton(layer)?;
        if skeleton.bones.len() >= MAX_BONES {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a bone layer has at most {MAX_BONES} bones"),
            ));
        }
        let parent_index = match parent {
            Some(id) => Some(
                skeleton
                    .index_of(id)
                    .ok_or_else(|| ApiError::no_bone(layer, id))?,
            ),
            None => None,
        };
        self.edit("Add bone", |ed| {
            match ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind) {
                Some(LayerKind::Bone { skeleton, .. }) => {
                    let i = skeleton.add(name, parent_index, fanimate_core::Vec2::new(x, y), length, 0.0);
                    Ok(skeleton.bones[i].id)
                }
                _ => Err(ApiError::no_layer(layer)),
            }
        })
    }

    /// Turn a bone to `degrees` relative to its parent (clockwise on screen) on
    /// `frame` (the rest pose, frame 0, when none is given), by the keying rule.
    pub fn set_bone_angle(
        &mut self,
        layer: u32,
        bone: u32,
        degrees: f32,
        frame: Option<i32>,
    ) -> Result<(), ApiError> {
        let frame = frame.unwrap_or(0);
        if !degrees.is_finite() || !(0..=MAX_FRAME).contains(&frame) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("an angle must be a number, on a frame from 0 to {MAX_FRAME}"),
            ));
        }
        let index = self
            .skeleton(layer)?
            .index_of(bone)
            .ok_or_else(|| ApiError::no_bone(layer, bone))?;
        self.edit("Turn bone", |ed| {
            let keying = ed.keying();
            if let Some(LayerKind::Bone { skeleton, .. }) =
                ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind)
            {
                skeleton.bones[index]
                    .angle
                    .write(frame, degrees.to_radians(), keying);
            }
            Ok(())
        })
    }

    /// Put a bone's joint at `x`, `y` (in the parent's space, the layer's for
    /// a root) and make it `length` long. A value left out stays as it is.
    /// Without a `frame`, or on frame 0, this changes how the bone is built;
    /// on a later frame it keys the movement and the stretch.
    pub fn set_bone_shape(
        &mut self,
        layer: u32,
        bone: u32,
        x: Option<f32>,
        y: Option<f32>,
        length: Option<f32>,
        frame: Option<i32>,
    ) -> Result<(), ApiError> {
        let frame = frame.map(check_frame).transpose()?.unwrap_or(0);
        let fits = |v: Option<f32>| v.is_none_or(|v| v.is_finite() && v.abs() < 1.0e6);
        if !(fits(x) && fits(y) && fits(length)) || length.is_some_and(|l| l < 0.0) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "a bone needs a position and a length that are numbers, the length not negative",
            ));
        }
        let index = self
            .skeleton(layer)?
            .index_of(bone)
            .ok_or_else(|| ApiError::no_bone(layer, bone))?;
        self.edit("Transform bone", |ed| {
            let keying = ed.keying();
            if let Some(LayerKind::Bone { skeleton, .. }) =
                ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind)
            {
                let b = &mut skeleton.bones[index];
                let at = frame as f32;
                let mut place = b.origin + b.shift_at(at);
                place.x = x.unwrap_or(place.x);
                place.y = y.unwrap_or(place.y);
                if frame <= keying.base {
                    b.origin = place - b.shift_at(at);
                    if let Some(length) = length {
                        b.length = length / b.stretch_at(at);
                    }
                } else {
                    if x.is_some() || y.is_some() {
                        b.shift.write(frame, place - b.origin, keying);
                    }
                    // a bone built with no length has nothing to stretch
                    if let Some(length) = length
                        && b.length >= 1e-4
                    {
                        let by = (length / b.length).clamp(MIN_STRETCH, MAX_STRETCH);
                        b.stretch.write(frame, by, keying);
                    }
                }
            }
            Ok(())
        })
    }

    /// Set many bone angles in one call, one undo step: a whole walk, or a
    /// pose of every bone. If one is wrong, none is set. Returns how many
    /// were set.
    pub fn set_bone_keys(&mut self, layer: u32, keys: Vec<BoneKey>) -> Result<usize, ApiError> {
        check_key_count(keys.len())?;
        let mut ready = Vec::with_capacity(keys.len());
        for key in keys {
            let frame = key.frame.unwrap_or(0);
            if !key.degrees.is_finite() || !(0..=MAX_FRAME).contains(&frame) {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("an angle must be a number, on a frame from 0 to {MAX_FRAME}"),
                ));
            }
            let index = self
                .skeleton(layer)?
                .index_of(key.bone)
                .ok_or_else(|| ApiError::no_bone(layer, key.bone))?;
            let ease = match key.interp {
                Some(interp) => Some((
                    self.channel_of(layer, &format!("bone:{}", key.bone))?,
                    parse_interpolation(interp)?,
                )),
                None => None,
            };
            ready.push((index, frame, key.degrees.to_radians(), ease));
        }
        self.edit("Set bone keys", |ed| {
            let keying = ed.keying();
            for (index, frame, angle, ease) in &ready {
                if let Some(LayerKind::Bone { skeleton, .. }) =
                    ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind)
                {
                    skeleton.bones[*index].angle.write(*frame, *angle, keying);
                }
                if let Some((channel, interp)) = ease {
                    ease_key(ed, layer, *channel, *frame, *interp);
                }
            }
            Ok(ready.len())
        })
    }

    /// Make bones follow their keys on a spring, thrown about by the turning
    /// and travel of what carries them, and write the swing as keys on every frame from `start` to
    /// `end` (the whole animation when left out), replacing their keys there.
    /// Bones are named by id; order does not matter. Returns how many keys
    /// were written.
    pub fn bake_spring(
        &mut self,
        layer: u32,
        bones: &[u32],
        settings: SpringSettings,
        start: Option<i32>,
        end: Option<i32>,
    ) -> Result<usize, ApiError> {
        self.skeleton(layer)?;
        let base = match &settings.preset {
            Some(name) => fanimate_core::physics::SpringPreset::from_name(name)
                .ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("a preset is hair, tail, cloth or ear, not \"{name}\""),
                    )
                })?
                .params(),
            None => fanimate_core::physics::SpringParams::default(),
        };
        let setup = fanimate_core::physics::SpringSetup {
            params: fanimate_core::physics::SpringParams {
                stiffness: settings.stiffness.unwrap_or(base.stiffness),
                damping: settings.damping.unwrap_or(base.damping),
                inertia: settings.inertia.unwrap_or(base.inertia),
                movement: settings.movement.unwrap_or(base.movement),
                gravity: settings.gravity.unwrap_or(base.gravity),
                wind: settings.wind.unwrap_or(base.wind),
            },
            cycle: settings.cycle.unwrap_or(false),
            floor: settings.floor,
            colliders: settings.colliders.unwrap_or_default(),
        };
        if !setup.is_sound() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "the stiffness is 0 to 10000, the damping 0 to 1000, the inertia and movement 0 to 10, the gravity 0 to 200, the wind -200 to 200, and there are at most 32 colliders with a radius of 0 or more",
            ));
        }
        for c in &setup.colliders {
            if self.skeleton(layer)?.index_of(c.bone).is_none() {
                return Err(ApiError::no_bone(layer, c.bone));
            }
        }
        let (first, last) = (
            start.unwrap_or(self.editor.doc.start),
            end.unwrap_or(self.editor.doc.end),
        );
        self.edit("Bake spring motion", |ed| {
            ed.bake_spring_with(LayerId(layer), bones, &setup, first, last)
                .map(|report| report.keys)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// The swings baked on a bone layer, and whether each is out of date.
    pub fn springs(&self, layer: u32) -> Result<Vec<SpringInfo>, ApiError> {
        Ok(self
            .skeleton(layer)?
            .springs
            .iter()
            .map(|r| SpringInfo {
                bones: r.bones.iter().map(|b| b.bone).collect(),
                start: r.start,
                end: r.end,
                cycle: r.cycle,
                floor: r.floor,
                colliders: r.colliders.clone(),
                stiffness: r.settings.stiffness,
                damping: r.settings.damping,
                inertia: r.settings.inertia,
                movement: r.settings.movement,
                gravity: r.settings.gravity,
                wind: r.settings.wind,
                out_of_date: self.editor.swing_out_of_date(LayerId(layer), r),
            })
            .collect())
    }

    /// Take the baked swing off bones named by id: the keys they had before
    /// the bake come back. Returns how many bones changed.
    pub fn remove_spring(&mut self, layer: u32, bones: &[u32]) -> Result<usize, ApiError> {
        self.skeleton(layer)?;
        self.edit("Remove spring motion", |ed| {
            ed.remove_spring(LayerId(layer), bones)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Hold a bone between two angles from its parent, in degrees, or free it
    /// by leaving both out. Posing, IK and springs keep inside them.
    pub fn set_bone_limits(
        &mut self,
        layer: u32,
        bone: u32,
        min: Option<f32>,
        max: Option<f32>,
    ) -> Result<(), ApiError> {
        let limits = match (min, max) {
            (None, None) => None,
            (Some(lo), Some(hi)) if (-360.0..=360.0).contains(&lo) && (lo..=360.0).contains(&hi) => {
                Some([lo.to_radians(), hi.to_radians()])
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    "give both min and max, from -360 to 360 with min not above max, or neither",
                ));
            }
        };
        self.change_bone(layer, bone, "Change bone limits", |b| b.limits = limits)
    }

    /// Pin a bone so that dragging the bones below it leaves it still.
    pub fn set_bone_pinned(&mut self, layer: u32, bone: u32, pinned: bool) -> Result<(), ApiError> {
        self.change_bone(layer, bone, "Pin bone", |b| b.pinned = pinned)
    }

    fn change_bone(
        &mut self,
        layer: u32,
        bone: u32,
        label: &str,
        change: impl FnOnce(&mut fanimate_core::Bone),
    ) -> Result<(), ApiError> {
        let index = self
            .skeleton(layer)?
            .index_of(bone)
            .ok_or_else(|| ApiError::no_bone(layer, bone))?;
        self.edit(label, |ed| {
            if let Some(LayerKind::Bone { skeleton, .. }) =
                ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind)
            {
                change(&mut skeleton.bones[index]);
            }
            Ok(())
        })
    }

    /// The actions and poses of a bone layer, in order.
    pub fn actions(&self, layer: u32) -> Result<Vec<ActionInfo>, ApiError> {
        let skeleton = self.skeleton(layer)?;
        Ok(skeleton
            .actions
            .iter()
            .enumerate()
            .map(|(index, a)| ActionInfo {
                index,
                name: a.name.clone(),
                kind: if a.driver.is_some() {
                    "smart_bone"
                } else if a.is_pose() {
                    "pose"
                } else {
                    "action"
                },
                length: a.length,
            })
            .collect())
    }

    /// Save the rig of a bone layer as it is on `frame` (the rest pose, frame 0,
    /// when none is given) as a pose named `name` (or "Pose N" when left out).
    /// Returns the pose's index in `actions`.
    pub fn save_pose(
        &mut self,
        layer: u32,
        name: Option<&str>,
        frame: Option<i32>,
    ) -> Result<usize, ApiError> {
        self.skeleton(layer)?;
        let name = match name {
            Some(n) => check_name(n, "a pose")?,
            None => "",
        };
        let frame = frame.unwrap_or(0);
        if !(0..=MAX_FRAME).contains(&frame) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a frame is from 0 (the rest pose) to {MAX_FRAME}"),
            ));
        }
        self.edit("Save pose", |ed| {
            let before = ed.frame;
            ed.frame = frame as f32;
            let made = ed.save_pose_named(LayerId(layer), name);
            ed.frame = before;
            made.map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Make the left-for-right mirror image of pose `index` as a new pose
    /// after it, by the bones' names (`arm L` swaps with `arm R`). Returns its
    /// index.
    pub fn mirror_pose(&mut self, layer: u32, index: usize) -> Result<usize, ApiError> {
        self.skeleton(layer)?;
        self.edit("Mirror pose", |ed| {
            ed.mirror_pose_at(LayerId(layer), index)
                .map(|(i, _)| i)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Put the keys of action or pose `index` into the timeline starting on
    /// `frame`. A Smart Bone action cannot be inserted: it plays by itself.
    pub fn insert_action(&mut self, layer: u32, index: usize, frame: i32) -> Result<(), ApiError> {
        self.skeleton(layer)?;
        if !(0..=MAX_FRAME).contains(&frame) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a frame is from 0 to {MAX_FRAME}"),
            ));
        }
        let count = self.skeleton(layer)?.actions.len();
        if index >= count {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                format!("layer {layer} has no action {index} (it has {count})"),
            ));
        }
        self.edit("Insert action", |ed| {
            ed.insert_action_on(LayerId(layer), index, frame)
                .map(|_| ())
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// The action blocks of a bone layer, in the order they were placed.
    pub fn action_blocks(&self, layer: u32) -> Result<Vec<ActionBlockInfo>, ApiError> {
        let skeleton = self.skeleton(layer)?;
        Ok(skeleton
            .blocks
            .iter()
            .enumerate()
            .map(|(index, b)| ActionBlockInfo {
                index,
                action: b.action,
                name: skeleton
                    .actions
                    .get(b.action)
                    .map_or_else(String::new, |a| a.name.clone()),
                lane: b.lane,
                start: b.start,
                length: b.length,
                speed: b.speed,
                ease_in: b.ease_in,
                ease_out: b.ease_out,
            })
            .collect())
    }

    /// Put action `index` on the timeline as a block starting on `frame`: it
    /// moves the rig without writing keys, so editing the action changes it.
    /// Poses and Smart Bone actions cannot be blocks. Returns the block's index.
    pub fn place_action_block(&mut self, layer: u32, index: usize, frame: i32) -> Result<usize, ApiError> {
        self.require_action(layer, index)?;
        if !(0..=MAX_FRAME).contains(&frame) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a frame is from 0 to {MAX_FRAME}"),
            ));
        }
        self.edit("Place action", |ed| {
            ed.place_block(LayerId(layer), index, frame)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Move, lengthen, speed up or ease a block. Numbers out of range are held
    /// within it, and a block that would run into another moves to a free row.
    pub fn set_action_block(
        &mut self,
        layer: u32,
        block: usize,
        change: ActionBlockChange,
    ) -> Result<(), ApiError> {
        let mut to = self.action_block(layer, block)?;
        to.start = change.start.unwrap_or(to.start);
        to.length = change.length.unwrap_or(to.length);
        to.lane = change.lane.unwrap_or(to.lane);
        to.speed = change.speed.unwrap_or(to.speed);
        to.ease_in = change.ease_in.unwrap_or(to.ease_in);
        to.ease_out = change.ease_out.unwrap_or(to.ease_out);
        self.edit("Change action block", |ed| {
            ed.set_block(LayerId(layer), block, to)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Take a block off the timeline. Its action stays.
    pub fn remove_action_block(&mut self, layer: u32, block: usize) -> Result<(), ApiError> {
        self.action_block(layer, block)?;
        self.edit("Delete action block", |ed| {
            ed.delete_block(LayerId(layer), block)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Replace a block with ordinary keys that move as it did.
    pub fn bake_action_block(&mut self, layer: u32, block: usize) -> Result<(), ApiError> {
        self.action_block(layer, block)?;
        self.edit("Turn action block into keys", |ed| {
            ed.bake_block(LayerId(layer), block)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Set how many frames action `index` lasts. It is never cut shorter than
    /// its last key; returns the length it has now.
    pub fn set_action_length(&mut self, layer: u32, index: usize, length: i32) -> Result<i32, ApiError> {
        self.require_action(layer, index)?;
        self.edit("Change action length", |ed| {
            ed.change_action_length(LayerId(layer), index, length);
            Ok(())
        })?;
        Ok(self.skeleton(layer)?.actions[index].length)
    }

    fn require_action(&self, layer: u32, index: usize) -> Result<(), ApiError> {
        let count = self.skeleton(layer)?.actions.len();
        if index >= count {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                format!("layer {layer} has no action {index} (it has {count})"),
            ));
        }
        Ok(())
    }

    fn action_block(&self, layer: u32, block: usize) -> Result<fanimate_core::blocks::ActionBlock, ApiError> {
        let blocks = &self.skeleton(layer)?.blocks;
        blocks.get(block).copied().ok_or_else(|| {
            ApiError::new(
                ErrorCode::NotFound,
                format!(
                    "layer {layer} has no action block {block} (it has {})",
                    blocks.len()
                ),
            )
        })
    }

    /// Import the text of an SVG file as layers, centred on the canvas: each
    /// top-level group becomes a vector layer, and `<text>` elements become text
    /// layers (with their font, size, colour, anchor and transform). `name`
    /// names the group the layers go in. Returns the new layer's id.
    pub fn import_svg(&mut self, svg: &str, name: &str) -> Result<u32, ApiError> {
        let name = check_name(name, "an import")?;
        self.edit("Import SVG file", |ed| {
            ed.import_svg(name, svg.as_bytes())
                .map(|id| id.0)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Import an OpenRaster file (the bytes of a `.ora`, as Krita, MyPaint and
    /// GIMP save it) as a group of image layers named after `name`, groups
    /// kept, each layer with its place, opacity and visibility. Returns the
    /// group's id. A file that is not OpenRaster, or too large, is refused.
    pub fn import_ora(&mut self, name: &str, bytes: &[u8]) -> Result<u32, ApiError> {
        let name = check_name(name, "an import")?;
        if bytes.len() > MAX_IMPORT_BYTES {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("the file is larger than {} MB", MAX_IMPORT_BYTES / (1024 * 1024)),
            ));
        }
        self.edit("Import OpenRaster file", |ed| {
            ed.import_ora(name, bytes)
                .map(|id| id.0)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// The master controllers of a bone layer, with their values on `frame`
    /// (the rest pose, frame 0, when none is given).
    pub fn controllers(&self, layer: u32, frame: Option<i32>) -> Result<Vec<ControllerInfo>, ApiError> {
        let skeleton = self.skeleton(layer)?;
        let frame = frame.unwrap_or(0) as f32;
        Ok(skeleton
            .controllers
            .iter()
            .enumerate()
            .map(|(index, c)| ControllerInfo {
                index,
                name: c.name.clone(),
                kind: match c.kind {
                    fanimate_core::actions::ControllerKind::Slider => "slider",
                    fanimate_core::actions::ControllerKind::Pad => "pad",
                },
                x: c.value(fanimate_core::actions::ControllerAxis::X, frame),
                y: c.value(fanimate_core::actions::ControllerAxis::Y, frame),
                links: c
                    .links
                    .iter()
                    .map(|l| ControllerLinkInfo {
                        action: l.action,
                        axis: if l.axis == fanimate_core::actions::ControllerAxis::X {
                            "x"
                        } else {
                            "y"
                        },
                        from: l.from,
                        to: l.to,
                    })
                    .collect(),
            })
            .collect())
    }

    /// Add a master controller to a bone layer: `kind` is `"slider"` (one
    /// value) or `"pad"` (two). Returns its index.
    pub fn add_controller(&mut self, layer: u32, name: &str, kind: &str) -> Result<usize, ApiError> {
        let kind = match kind {
            "slider" => fanimate_core::actions::ControllerKind::Slider,
            "pad" => fanimate_core::actions::ControllerKind::Pad,
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("a controller is a \"slider\" or a \"pad\", not \"{other}\""),
                ));
            }
        };
        self.skeleton(layer)?;
        self.edit("Add controller", |ed| {
            ed.add_controller(LayerId(layer), name, kind)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Every keyed curve of a layer: the transform, opacity and layer order,
    /// and the bones' angles, one curve per number (a position is two).
    pub fn curves(&self, layer: u32) -> Result<Vec<CurveInfo>, ApiError> {
        self.require(layer)?;
        let id = LayerId(layer);
        let mut out = Vec::new();
        for (ch, n) in self.editor.graph_channels(id) {
            let Some(name) = self.channel_name(layer, ch) else {
                continue;
            };
            let scale = fanimate_core::graph::display_scale(ch);
            for component in 0..n {
                let keys = self.editor.curve_keys(id, ch, component);
                if keys.is_empty() {
                    continue;
                }
                out.push(CurveInfo {
                    channel: name.clone(),
                    component,
                    keys: keys
                        .into_iter()
                        .map(|k| KeyInfo {
                            frame: k.frame,
                            value: k.value * scale,
                            interp: serde_json::to_value(k.interp).unwrap_or(serde_json::Value::Null),
                        })
                        .collect(),
                });
            }
        }
        Ok(out)
    }

    /// Move the key on `frame` of a property to `to_frame` and set curve
    /// `component` of it to `value` (in the units `curves` reports). The key
    /// keeps to the room between its neighbours; the frame it ended on is
    /// returned.
    pub fn move_key(
        &mut self,
        layer: u32,
        channel: &str,
        component: usize,
        frame: i32,
        to_frame: i32,
        value: f32,
    ) -> Result<i32, ApiError> {
        self.require(layer)?;
        let ch = self.channel_of(layer, channel)?;
        let scale = fanimate_core::graph::display_scale(ch);
        if !value.is_finite() || !(-MAX_FRAME..=MAX_FRAME).contains(&to_frame) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a value must be a number, on a frame within {MAX_FRAME} of 0"),
            ));
        }
        self.edit("Move key", |ed| {
            ed.change_key(LayerId(layer), ch, component, frame, to_frame, value / scale)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Work out an expression (see the scripting guide for the language) on
    /// every frame from `first` to `last` and write the answers as one key a
    /// frame on curve `component` of `channel` (as `curves` names them), replacing
    /// the keys in that range. `value` in the expression is what the curve has
    /// on that frame, in the units `curves` reports (degrees, percent). One
    /// undo step; a bad expression or a frame with no answer changes nothing.
    /// Returns how many keys were written.
    pub fn bake_expression(
        &mut self,
        layer: u32,
        channel: &str,
        component: usize,
        expression: &str,
        first: i32,
        last: i32,
    ) -> Result<u32, ApiError> {
        self.require(layer)?;
        let ch = self.channel_of(layer, channel)?;
        if !(-MAX_FRAME..=MAX_FRAME).contains(&first) || !(-MAX_FRAME..=MAX_FRAME).contains(&last) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a frame must be within {MAX_FRAME} of 0"),
            ));
        }
        self.edit("Bake expression", |ed| {
            ed.bake_expression(LayerId(layer), ch, component, expression, first, last)
                .map(|n| n as u32)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Change how the curve leaves the key on `frame` of a property:
    /// `interp` is written as in the project file (`"smooth"`, `"linear"`,
    /// `{"ease":"overshoot"}`, `{"bezier":[x1, y1, x2, y2]}`); the curve's numbers
    /// are fractions, as in CSS, or thousandths, as in the file.
    /// Returns whether it changed.
    pub fn set_key_interpolation(
        &mut self,
        layer: u32,
        channel: &str,
        frame: i32,
        interp: serde_json::Value,
    ) -> Result<bool, ApiError> {
        self.require(layer)?;
        let ch = self.channel_of(layer, channel)?;
        let interp = parse_interpolation(interp)?;
        self.edit("Change key curve", |ed| {
            ed.change_key_curve(LayerId(layer), ch, frame, interp)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// The property a name stands for on a layer (see [`CurveInfo::channel`]).
    fn channel_of(&self, layer: u32, name: &str) -> Result<fanimate_core::ChannelId, ApiError> {
        use fanimate_core::ChannelId;
        Ok(match name {
            "position" => ChannelId::Position,
            "rotation" => ChannelId::Rotation,
            "scale" => ChannelId::Scale,
            "opacity" => ChannelId::Opacity,
            "order" => ChannelId::Order,
            other => {
                let bad = || {
                    ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "\"{other}\" is not a property: use position, rotation, scale, opacity, order, bone:<id>, bonemove:<id> or bonestretch:<id>"
                        ),
                    )
                };
                let (kind, id) = other.split_once(':').ok_or_else(bad)?;
                let channel: fn(usize) -> ChannelId = match kind {
                    "bone" => ChannelId::Bone,
                    "bonemove" => ChannelId::BoneMove,
                    "bonestretch" => ChannelId::BoneStretch,
                    _ => return Err(bad()),
                };
                let id: u32 = id.parse().map_err(|_| bad())?;
                let index = self
                    .skeleton(layer)?
                    .index_of(id)
                    .ok_or_else(|| ApiError::no_bone(layer, id))?;
                channel(index)
            }
        })
    }

    /// The name of a property on a layer, or `None` for one the API does not name.
    fn channel_name(&self, layer: u32, ch: fanimate_core::ChannelId) -> Option<String> {
        use fanimate_core::ChannelId;
        Some(match ch {
            ChannelId::Position => "position".to_owned(),
            ChannelId::Rotation => "rotation".to_owned(),
            ChannelId::Scale => "scale".to_owned(),
            ChannelId::Opacity => "opacity".to_owned(),
            ChannelId::Order => "order".to_owned(),
            ChannelId::Bone(i) => format!("bone:{}", self.skeleton(layer).ok()?.bones.get(i)?.id),
            ChannelId::BoneMove(i) => format!("bonemove:{}", self.skeleton(layer).ok()?.bones.get(i)?.id),
            ChannelId::BoneStretch(i) => {
                format!("bonestretch:{}", self.skeleton(layer).ok()?.bones.get(i)?.id)
            }
            _ => return None,
        })
    }

    /// Copy action `action` of bone layer `from` onto bone layer `to` by bone
    /// names (case, spaces, dots and underscores do not matter), keeping each
    /// bone's turn from its own rest angle. Returns the new action's index in
    /// `to`. Bones with no match and shapes' point keys are left out.
    pub fn retarget_action(&mut self, from: u32, action: usize, to: u32) -> Result<usize, ApiError> {
        self.skeleton(from)?;
        self.skeleton(to)?;
        self.edit("Copy action to rig", |ed| {
            ed.retarget_action_to(LayerId(from), action, LayerId(to))
                .map(|(index, _)| index)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Rename a master controller (1 to 200 characters).
    pub fn rename_controller(&mut self, layer: u32, index: usize, name: &str) -> Result<(), ApiError> {
        let name = check_name(name, "a controller")?;
        self.skeleton(layer)?;
        self.edit("Rename controller", |ed| {
            ed.rename_controller(LayerId(layer), index, name)
                .map(|_| ())
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Remove a master controller.
    pub fn remove_controller(&mut self, layer: u32, index: usize) -> Result<(), ApiError> {
        self.skeleton(layer)?;
        self.edit("Remove controller", |ed| {
            ed.remove_controller(LayerId(layer), index)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Make controller `controller` play action `action` (an index in
    /// `actions`) as its `axis` (`"x"` or `"y"`) goes from `from` (the action
    /// on its first frame) to `to` (its last). Linking the same action and
    /// axis again replaces the link.
    pub fn link_controller(
        &mut self,
        layer: u32,
        controller: usize,
        action: usize,
        axis: &str,
        from: f32,
        to: f32,
    ) -> Result<(), ApiError> {
        let axis = axis_of(axis)?;
        self.skeleton(layer)?;
        self.edit("Link controller", |ed| {
            ed.link_controller(LayerId(layer), controller, action, axis, from, to)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Take away a controller's hold on an action. Returns whether it had one.
    pub fn unlink_controller(
        &mut self,
        layer: u32,
        controller: usize,
        action: usize,
    ) -> Result<bool, ApiError> {
        self.skeleton(layer)?;
        self.edit("Unlink controller", |ed| {
            ed.unlink_controller(LayerId(layer), controller, action)
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Set one value of a controller, 0 to 1, on `frame` (the rest pose when
    /// none is given) by the keying rule.
    pub fn set_controller_value(
        &mut self,
        layer: u32,
        controller: usize,
        axis: &str,
        value: f32,
        frame: Option<i32>,
    ) -> Result<(), ApiError> {
        let axis = axis_of(axis)?;
        self.skeleton(layer)?;
        let frame = frame.unwrap_or(0);
        if !(0..=MAX_FRAME).contains(&frame) || !value.is_finite() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a value is a number, on a frame from 0 (the rest pose) to {MAX_FRAME}"),
            ));
        }
        self.edit("Set controller", |ed| {
            let before = ed.frame;
            ed.frame = frame as f32;
            let result = ed.set_controller_value(LayerId(layer), controller, axis, value);
            ed.frame = before;
            result
                .map(|_| ())
                .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))
        })
    }

    /// Undo the last step. Returns whether there was one to undo; refused
    /// while the animation plays.
    pub fn undo(&mut self) -> Result<bool, ApiError> {
        self.history_step(fanimate_editor::Action::Undo)
    }

    /// Redo the last undone step. Returns whether there was one.
    pub fn redo(&mut self) -> Result<bool, ApiError> {
        self.history_step(fanimate_editor::Action::Redo)
    }

    fn history_step(&mut self, action: fanimate_editor::Action) -> Result<bool, ApiError> {
        if self.editor.playing {
            return Err(ApiError::new(ErrorCode::Playing, fanimate_editor::PAUSE_TO_EDIT));
        }
        if !self.editor.can_run(action) {
            return Ok(false);
        }
        self.editor.run(action);
        Ok(true)
    }

    /// Set one value of a text animator on `frame` (the rest pose, frame 0, when
    /// none is given), by the keying rule. `property` is one of
    /// `"range_start"`, `"range_end"`, `"range_offset"` (percent of the text),
    /// `"position"` and `"anchor"` (a pair of document units), `"rotation"`
    /// (degrees), `"scale"` (a pair, 1 is no change), `"opacity"` (a multiplier,
    /// 1 is no change), `"tracking"` (thousandths of the size),
    /// `"stroke_width"` (added to the outline), and `"fill"` and
    /// `"stroke_color"` (colours like `#RRGGBB`).
    pub fn set_text_animator_value(
        &mut self,
        layer: u32,
        index: usize,
        property: &str,
        value: AnimatorValue,
        frame: Option<i32>,
    ) -> Result<(), ApiError> {
        use fanimate_editor::{AnimatorProp as P, PropValue as V};
        self.require_text(layer)?;
        let frame = frame.unwrap_or(0);
        if !(0..=MAX_FRAME).contains(&frame) {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                format!("a frame is from 0 (the rest pose) to {MAX_FRAME}"),
            ));
        }
        let count = self.editor.text(LayerId(layer)).map_or(0, |t| t.animators.len());
        if index >= count {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                format!("layer {layer} has no animator {index} (it has {count})"),
            ));
        }
        let (prop, kind) = match property {
            "range_start" => (P::RangeStart, 'n'),
            "range_end" => (P::RangeEnd, 'n'),
            "range_offset" => (P::RangeOffset, 'n'),
            "position" => (P::Position, 'p'),
            "anchor" => (P::Anchor, 'p'),
            "rotation" => (P::Rotation, 'r'),
            "scale" => (P::Scale, 'p'),
            "opacity" => (P::Opacity, 'n'),
            "tracking" => (P::Tracking, 'n'),
            "stroke_width" => (P::StrokeWidth, 'n'),
            "fill" => (P::Fill, 'c'),
            "stroke_color" => (P::StrokeColour, 'c'),
            other => {
                return Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("a text animator has no property \"{other}\""),
                ));
            }
        };
        let wrong = || {
            ApiError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "\"{property}\" takes {}",
                    match kind {
                        'p' => "a pair of numbers, [x, y]",
                        'c' => "a colour like \"#RRGGBB\"",
                        _ => "a number",
                    }
                ),
            )
        };
        let value = match (kind, value) {
            ('n', AnimatorValue::Number(n)) => V::Number(n),
            ('r', AnimatorValue::Number(degrees)) => V::Number(degrees.to_radians()),
            ('p', AnimatorValue::Pair([x, y])) => V::Pair(fanimate_core::Vec2::new(x, y)),
            ('c', AnimatorValue::Colour(hex)) => {
                V::Colour(fanimate_core::Color::from_hex(&hex).map_err(|_| {
                    ApiError::new(
                        ErrorCode::InvalidArgument,
                        format!("\"{hex}\" is not a colour like #RRGGBB or #RRGGBBAA"),
                    )
                })?)
            }
            _ => return Err(wrong()),
        };
        let finite = match value {
            V::Number(n) => n.is_finite(),
            V::Pair(p) => p.is_finite(),
            V::Colour(_) => true,
        };
        if !finite {
            return Err(wrong());
        }
        self.edit("Set text animator value", |ed| {
            let before = ed.frame;
            ed.frame = frame as f32;
            ed.set_animator_value(LayerId(layer), index, prop, value);
            ed.frame = before;
            Ok(())
        })
    }

    /// Make a text layer run along the first shape of a vector layer, as it
    /// stands on the playhead frame. The path is copied, and stays where it
    /// is on the canvas.
    pub fn set_text_path(&mut self, layer: u32, shape_layer: u32) -> Result<(), ApiError> {
        self.require_text(layer)?;
        self.require(shape_layer)?;
        self.edit("Set text path", |ed| {
            if ed.set_text_path_from(LayerId(layer), LayerId(shape_layer)) {
                Ok(())
            } else {
                Err(ApiError::new(
                    ErrorCode::InvalidArgument,
                    format!("layer {shape_layer} has no shape the text can follow"),
                ))
            }
        })
    }

    /// Set a text layer straight again. Nothing to do is not an error.
    pub fn clear_text_path(&mut self, layer: u32) -> Result<(), ApiError> {
        self.require_text(layer)?;
        self.edit("Remove text path", |ed| {
            ed.clear_text_path(LayerId(layer));
            Ok(())
        })
    }

    /// Where along its path the text starts, as a percentage of the path's
    /// length, on the playhead frame (keyed like any animated value).
    pub fn set_text_path_offset(&mut self, layer: u32, percent: f32) -> Result<(), ApiError> {
        self.require_text(layer)?;
        if !percent.is_finite() {
            return Err(ApiError::new(
                ErrorCode::InvalidArgument,
                "an offset must be a number",
            ));
        }
        self.edit("Set text path offset", |ed| {
            ed.set_text_path_offset(LayerId(layer), percent);
            Ok(())
        })
    }

    // ------------------------------------------------------------------
    // The camera, switch layers, lip sync, styles, keys

    /// The camera on a frame (the rest pose when left out), and where it has keys.
    pub fn camera(&self, frame: Option<i32>) -> Result<CameraInfo, ApiError> {
        let at = check_frame(frame.unwrap_or(0))? as f32;
        let camera = &self.editor.doc.camera;
        let position = camera.position.sample(at);
        Ok(CameraInfo {
            x: position.x,
            y: position.y,
            zoom: camera.zoom.sample(at),
            roll: camera.roll.sample(at).to_degrees(),
            keys: camera.key_frames(),
        })
    }

    /// Key the camera; one undo step.
    pub fn set_camera_keys(&mut self, keys: Vec<CameraKeySpec>) -> Result<usize, ApiError> {
        check_key_count(keys.len())?;
        let mut ready = Vec::with_capacity(keys.len());
        for key in keys {
            ready.push(fanimate_editor::CameraKey {
                frame: check_frame(key.frame)?,
                x: key.x,
                y: key.y,
                zoom: key.zoom,
                roll: key.roll.map(f32::to_radians),
                interp: key.interp.map(parse_interpolation).transpose()?,
            });
        }
        self.edit("Camera keys", |ed| {
            ed.set_camera_keys(&ready).map_err(invalid)?;
            Ok(ready.len())
        })
    }

    /// Key which child a switch layer shows from each frame on.
    pub fn set_switch_keys(&mut self, layer: u32, keys: Vec<SwitchKeySpec>) -> Result<usize, ApiError> {
        self.require(layer)?;
        check_key_count(keys.len())?;
        let mut ready = Vec::with_capacity(keys.len());
        for key in keys {
            ready.push((check_frame(key.frame)?, key.show));
        }
        self.edit("Switch layer", |ed| {
            ed.set_switch_keys(LayerId(layer), &ready).map_err(invalid)?;
            Ok(ready.len())
        })
    }

    /// Insert a switch layer of drawn mouth shapes, named for lip sync, in the
    /// middle of the page. `set` is one of the names in the `mouths` guide.
    /// Returns the switch layer's id.
    pub fn add_mouth_set(&mut self, set: &str) -> Result<u32, ApiError> {
        let index = fanimate_editor::MOUTH_SET_NAMES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(set))
            .ok_or_else(|| {
                invalid(format!(
                    "there is no mouth set \"{set}\"; the sets are {}",
                    fanimate_editor::MOUTH_SET_NAMES.join("; ")
                ))
            })?;
        self.edit("Add mouth set", |ed| {
            ed.add_mouth_set(index)
                .map(|id| id.0)
                .ok_or_else(|| invalid("the mouth set could not be added".into()))
        })
    }

    /// Mirror a layer (a group, rig or switch included) "horizontal" or
    /// "vertical", about its own middle. On the first frame the whole
    /// animation is mirrored; later, the layer turns on that `frame`.
    /// Returns whether it was flipped.
    pub fn flip_layer(&mut self, id: u32, axis: &str, frame: Option<i32>) -> Result<bool, ApiError> {
        self.require(id)?;
        let horizontal = match axis {
            "horizontal" => true,
            "vertical" => false,
            _ => return Err(invalid("axis is \"horizontal\" or \"vertical\"".into())),
        };
        let frame = check_frame(frame.unwrap_or(self.editor.doc.start))?;
        self.edit("Flip", |ed| {
            let (selection, at) = (
                std::mem::replace(&mut ed.selection, vec![LayerId(id)]),
                ed.current_frame(),
            );
            ed.go_to(frame);
            let flipped = ed.flip_layers(horizontal) == 1;
            ed.go_to(at);
            ed.selection = selection;
            Ok(flipped)
        })
    }

    /// Delete the keys on frames `from` to `to`, of one layer and everything
    /// in it, or of the whole project and its camera when `layer` is left out.
    /// The rest pose on frame 0 stays. Returns how many keys went.
    pub fn clear_keys(&mut self, layer: Option<u32>, from: i32, to: i32) -> Result<usize, ApiError> {
        if let Some(layer) = layer {
            self.require(layer)?;
        }
        let (from, to) = (check_frame(from)?, check_frame(to)?);
        if to < from {
            return Err(invalid("\"to\" is before \"from\"".into()));
        }
        self.edit("Clear keyframes", |ed| {
            let chosen = layer.map(|l| vec![LayerId(l)]).unwrap_or_default();
            let selection = std::mem::replace(&mut ed.selection, chosen);
            let cleared = ed.clear_keys(layer.is_none(), from, to);
            ed.selection = selection;
            Ok(cleared)
        })
    }

    /// Key a switch layer of mouth shapes: from `cues` when given, else from
    /// how loud the sound layer `audio` is (the app's Lip Sync with Rhubarb
    /// reads the sounds themselves and is better). Starts on frame `start`
    /// (the sound's own start when left out). Returns how many cues named a
    /// mouth the switch does not have.
    pub fn lip_sync(
        &mut self,
        layer: u32,
        audio: Option<u32>,
        cues: Option<Vec<CueSpec>>,
        start: Option<i32>,
    ) -> Result<usize, ApiError> {
        self.require(layer)?;
        let (cues, from) = match (cues, audio) {
            (Some(cues), _) => {
                check_key_count(cues.len())?;
                if cues.iter().any(|c| !(0.0..=3600.0).contains(&c.time)) {
                    return Err(invalid("a cue's time is 0 to 3600 seconds".into()));
                }
                let mut cues: Vec<_> = cues
                    .into_iter()
                    .map(|c| fanimate_editor::MouthCue {
                        start: c.time,
                        value: c.shape,
                    })
                    .collect();
                cues.sort_by(|a, b| a.start.total_cmp(&b.start));
                let from = audio.and_then(|a| match &self.editor.doc.find(LayerId(a))?.kind {
                    LayerKind::Audio(sound) => Some(sound.start),
                    _ => None,
                });
                (cues, from.unwrap_or(1))
            }
            (None, Some(audio)) => {
                self.require(audio)?;
                self.editor.loudness_cues(LayerId(audio)).map_err(invalid)?
            }
            (None, None) => return Err(invalid("lip sync needs \"cues\" or \"audio\"".into())),
        };
        let start = check_frame(start.unwrap_or(from))?;
        self.edit("Lip sync", |ed| {
            ed.apply_lip_sync(LayerId(layer), &cues, start).map_err(invalid)
        })
    }

    /// The styles saved with the project.
    pub fn styles(&self) -> Vec<StyleInfo> {
        self.editor
            .doc
            .styles
            .iter()
            .map(|s| StyleInfo {
                name: s.name.clone(),
                line: s.line.to_hex(),
                width: s.width,
                fill: s.fill.map(|c| c.to_hex()),
                outline: s.outline,
            })
            .collect()
    }

    /// Give a vector layer's shapes (or one of them) a saved style by name.
    /// Returns how many changed.
    pub fn apply_style(&mut self, layer: u32, style: &str, index: Option<usize>) -> Result<usize, ApiError> {
        self.require_vector(layer)?;
        let preset = self
            .editor
            .doc
            .styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(style))
            .cloned()
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, format!("there is no style \"{style}\"")))?;
        self.edit("Apply style", |ed| {
            ed.apply_style(LayerId(layer), index, &preset).map_err(invalid)
        })
    }

    /// Delete the keys on `frames` of a layer (the camera when `layer` is left
    /// out), in one property or all of them. Returns how many keys went.
    pub fn delete_keys(
        &mut self,
        layer: Option<u32>,
        channel: Option<&str>,
        frames: Vec<i32>,
    ) -> Result<usize, ApiError> {
        use fanimate_core::ChannelId;
        check_key_count(frames.len())?;
        let channel = match (layer, channel) {
            (_, None) => None,
            (Some(layer), Some(name)) => {
                self.require(layer)?;
                Some(self.channel_of(layer, name)?)
            }
            (None, Some("position")) => Some(ChannelId::CameraPosition),
            (None, Some("zoom")) => Some(ChannelId::CameraZoom),
            (None, Some("roll")) => Some(ChannelId::CameraRoll),
            (None, Some(other)) => {
                return Err(invalid(format!(
                    "the camera has position, zoom and roll, not \"{other}\""
                )));
            }
        };
        if let Some(layer) = layer {
            self.require(layer)?;
        }
        self.edit("Delete keyframes", |ed| {
            ed.delete_keys(layer.map(LayerId), channel, &frames)
                .map_err(invalid)
        })
    }

    // ------------------------------------------------------------------
    // Posing, rigging and editing what is there

    /// A guide on how to do something in Fanimate, or the list of guides
    /// when no topic is named.
    pub fn guide(&self, topic: Option<&str>) -> Result<String, ApiError> {
        let Some(topic) = topic else {
            let names: Vec<&str> = guides::TOPICS.iter().map(|(name, _)| *name).collect();
            return Ok(format!("The guides: {}.", names.join(", ")));
        };
        guides::TOPICS
            .iter()
            .find(|(name, _)| *name == topic)
            .map(|(_, text)| (*text).to_owned())
            .ok_or_else(|| invalid(format!("there is no guide \"{topic}\"")))
    }

    /// The shapes of a vector layer, back to front.
    pub fn shapes(&self, layer: u32) -> Result<Vec<ShapeInfo>, ApiError> {
        self.require_vector(layer)?;
        let at = self.editor.frame;
        let Some(LayerKind::Vector { shapes }) = self.editor.doc.find(LayerId(layer)).map(|l| &l.kind) else {
            return Ok(Vec::new());
        };
        Ok(shapes
            .iter()
            .enumerate()
            .map(|(index, s)| {
                let style = s.style_at(at);
                let (min, max) = s
                    .path_at(at)
                    .tight_box()
                    .map_or_else(Default::default, |b| (b.min, b.max));
                ShapeInfo {
                    index,
                    name: s.name.clone(),
                    x: min.x,
                    y: min.y,
                    width: max.x - min.x,
                    height: max.y - min.y,
                    fill: style.fill.map(|c| c.to_hex()),
                    stroke: style.stroke.map(|s| s.color.to_hex()),
                    stroke_width: style.stroke.map(|s| s.width),
                }
            })
            .collect())
    }

    /// Draw several rectangles and ellipses in one undo step. If one is
    /// wrong, none is drawn. Returns their indices.
    pub fn add_shapes(&mut self, layer: u32, shapes: Vec<ShapeSpec>) -> Result<Vec<usize>, ApiError> {
        check_key_count(shapes.len()).map_err(|_| invalid(format!("a call draws 1 to {MAX_KEYS} shapes")))?;
        self.require_vector(layer)?;
        let stamp = self.stamp.clone();
        self.editor
            .transaction("Add shapes", |ed| {
                let mut api = Api { editor: ed, stamp };
                shapes.into_iter().map(|s| api.add_shape(layer, s)).collect()
            })
            .map_err(|e| match e {
                TxError::Playing => ApiError::new(ErrorCode::Playing, fanimate_editor::PAUSE_TO_EDIT),
                TxError::Failed(e) => e,
            })
    }

    /// Change a shape that is already drawn. Colours follow the keying rule
    /// on `frame` (0 when left out); the rest is the same on every frame.
    pub fn set_shape(
        &mut self,
        layer: u32,
        index: usize,
        change: ShapeChange,
        frame: Option<i32>,
    ) -> Result<(), ApiError> {
        self.require_vector(layer)?;
        self.check_unlocked(layer)?;
        let frame = frame.map(check_frame).transpose()?.unwrap_or(0);
        let paint = |value: &Option<String>, what: &str| match value.as_deref() {
            None => Ok(None),
            Some("none") => Ok(Some(None)),
            Some(hex) => colour(Some(hex), what).map(Some),
        };
        let fill = paint(&change.fill, "fill")?;
        let stroke = paint(&change.stroke, "stroke")?;
        let numbers = [
            change.x,
            change.y,
            change.width,
            change.height,
            change.stroke_width,
        ];
        if numbers
            .iter()
            .flatten()
            .any(|n| !n.is_finite() || n.abs() > 1.0e6)
            || [change.width, change.height].iter().flatten().any(|n| *n <= 0.0)
            || change.stroke_width.is_some_and(|w| w < 0.0)
        {
            return Err(invalid(
                "a shape needs numbers, a positive width and height, and a stroke width that is not negative"
                    .into(),
            ));
        }
        let name = match &change.name {
            Some(name) => Some(check_name(name, "a shape")?.to_owned()),
            None => None,
        };
        let outline = change
            .path
            .as_deref()
            .map(fanimate_editor::path_from_svg)
            .transpose()
            .map_err(|e| ApiError::new(ErrorCode::InvalidArgument, e))?;
        self.edit("Change shape", |ed| {
            let keying = ed.keying();
            let Some(LayerKind::Vector { shapes }) = ed.doc.find_mut(LayerId(layer)).map(|l| &mut l.kind)
            else {
                return Err(ApiError::no_layer(layer));
            };
            let shape = shapes
                .get_mut(index)
                .ok_or_else(|| invalid(format!("there is no shape {index} on layer {layer}")))?;
            if let Some(name) = name {
                shape.name = name;
            }
            if let Some(path) = outline {
                if !shape.path_keys.is_empty() || shape.skin.is_some() {
                    return Err(invalid(
                        "that shape has point keys or is bound point by point: remove it and draw another"
                            .into(),
                    ));
                }
                shape.recut(path);
                shape.widths = None;
                shape.hidden_edge_flags.clear();
            }
            if change.x.is_some() || change.y.is_some() || change.width.is_some() || change.height.is_some() {
                let old = shape
                    .path
                    .tight_box()
                    .ok_or_else(|| invalid("that shape has no outline".into()))?;
                let size = old.max - old.min;
                // a flat side cannot be stretched
                let scale = |to: Option<f32>, was: f32| to.filter(|_| was > 1e-4).map_or(1.0, |to| to / was);
                let by = fanimate_core::Vec2::new(scale(change.width, size.x), scale(change.height, size.y));
                let min =
                    fanimate_core::Vec2::new(change.x.unwrap_or(old.min.x), change.y.unwrap_or(old.min.y));
                let width = shape.style.stroke.map(|s| s.width);
                shape.transform(
                    fanimate_core::Affine2::from_translation(min)
                        * fanimate_core::Affine2::from_scale(by)
                        * fanimate_core::Affine2::from_translation(-old.min),
                );
                // resizing a box leaves its outline as thick as it was
                if let (Some(stroke), Some(width)) = (&mut shape.style.stroke, width) {
                    stroke.width = width;
                }
            }
            match fill {
                Some(None) => {
                    shape.style.fill = None;
                    shape.fill_keys.clear();
                }
                Some(Some(color)) if shape.gradient().is_some() || shape.style.fill.is_none() => {
                    shape.set_gradient(None);
                    shape.fill_keys.clear();
                    shape.style.fill = Some(color);
                }
                Some(Some(color)) => shape.set_fill_at(frame, color, keying),
                None => {}
            }
            match stroke {
                Some(None) => {
                    shape.style.stroke = None;
                    shape.stroke_keys.clear();
                }
                Some(Some(color)) if shape.style.stroke.is_none() => {
                    let width = change.stroke_width.unwrap_or(4.0);
                    shape.style.stroke = Some(fanimate_core::Stroke { color, width });
                }
                Some(Some(color)) => shape.set_stroke_color_at(frame, color, keying),
                None => {}
            }
            if let (Some(width), Some(stroke)) = (change.stroke_width, &mut shape.style.stroke) {
                stroke.width = width;
            }
            Ok(())
        })
    }

    /// Delete shapes of a vector layer. The shapes after them move down.
    /// Returns how many went.
    pub fn remove_shapes(&mut self, layer: u32, shapes: Vec<usize>) -> Result<usize, ApiError> {
        self.require_vector(layer)?;
        self.check_unlocked(layer)?;
        let chosen: std::collections::BTreeSet<usize> = shapes.into_iter().collect();
        let count = match self.editor.doc.find(LayerId(layer)).map(|l| &l.kind) {
            Some(LayerKind::Vector { shapes }) => shapes.len(),
            _ => 0,
        };
        if chosen.is_empty() || chosen.iter().any(|&i| i >= count) {
            return Err(invalid(format!(
                "layer {layer} has shapes 0 to {count}, not counting {count}"
            )));
        }
        let indices: Vec<usize> = chosen.into_iter().collect();
        self.edit("Delete shapes", |ed| {
            ed.delete_layer_shapes(LayerId(layer), &indices);
            Ok(indices.len())
        })
    }

    /// Delete a bone. Its children join its parent and artwork bound to it
    /// is let go.
    pub fn remove_bone(&mut self, layer: u32, bone: u32) -> Result<(), ApiError> {
        let index = self
            .skeleton(layer)?
            .index_of(bone)
            .ok_or_else(|| ApiError::no_bone(layer, bone))?;
        self.check_unlocked(layer)?;
        self.edit("Delete bone", |ed| {
            ed.delete_bone(BoneRef {
                layer: LayerId(layer),
                bone: index,
            });
            Ok(())
        })
    }

    /// Hang a bone from another, or make it a root without `parent`. It stays
    /// where it is. Returns whether it changed.
    pub fn set_bone_parent(&mut self, layer: u32, bone: u32, parent: Option<u32>) -> Result<bool, ApiError> {
        let skeleton = self.skeleton(layer)?;
        let find = |id: u32| skeleton.index_of(id).ok_or_else(|| ApiError::no_bone(layer, id));
        let index = find(bone)?;
        let parent = parent.map(find).transpose()?;
        if skeleton.bones[index].parent == parent {
            return Ok(false);
        }
        let b = BoneRef {
            layer: LayerId(layer),
            bone: index,
        };
        if parent.is_some_and(|p| !self.editor.parent_choices(b).contains(&p)) {
            return Err(invalid(
                "a bone cannot hang from itself or from a bone below it".into(),
            ));
        }
        self.check_unlocked(layer)?;
        self.edit("Reparent bone", |ed| Ok(ed.set_bone_parent(b, parent)))
    }

    /// Put the point a layer turns and scales about, in the layer's own
    /// space, leaving the artwork where it is. Returns whether it stays put
    /// on every frame (not when the rotation or scale is animated).
    pub fn set_layer_pivot(&mut self, id: u32, x: f32, y: f32) -> Result<bool, ApiError> {
        self.require(id)?;
        self.check_unlocked(id)?;
        if !(x.is_finite() && y.is_finite() && x.abs() < 1.0e6 && y.abs() < 1.0e6) {
            return Err(invalid("a pivot is a point".into()));
        }
        self.edit("Move pivot", |ed| {
            Ok(ed.set_layer_pivot(LayerId(id), fanimate_core::Vec2::new(x, y)))
        })
    }

    /// What a property does after its last key: `"off"` holds it, `"absolute"`
    /// repeats the keys, `"relative"` repeats them adding the change each time
    /// round. The camera's without `layer`. Returns whether it changed.
    pub fn set_loop(&mut self, layer: Option<u32>, channel: &str, mode: &str) -> Result<bool, ApiError> {
        use fanimate_core::{ChannelId, LoopMode};
        let mode = match mode {
            "off" => LoopMode::Off,
            "absolute" => LoopMode::Absolute,
            "relative" => LoopMode::Relative,
            other => {
                return Err(invalid(format!(
                    "a loop is off, absolute or relative, not \"{other}\""
                )));
            }
        };
        let id = match layer {
            Some(layer) => {
                self.require(layer)?;
                self.check_unlocked(layer)?;
                self.channel_of(layer, channel)?
            }
            None => match channel {
                "position" => ChannelId::CameraPosition,
                "zoom" => ChannelId::CameraZoom,
                "roll" => ChannelId::CameraRoll,
                other => {
                    return Err(invalid(format!(
                        "the camera has position, zoom and roll, not \"{other}\""
                    )));
                }
            },
        };
        // a property with no keys has nothing to repeat
        let keyed = match layer {
            Some(layer) => self
                .curves(layer)?
                .iter()
                .any(|c| c.channel == channel && !c.keys.is_empty()),
            None => {
                let camera = &self.editor.doc.camera;
                !match id {
                    ChannelId::CameraPosition => camera.position.keys.is_empty(),
                    ChannelId::CameraZoom => camera.zoom.keys.is_empty(),
                    _ => camera.roll.keys.is_empty(),
                }
            }
        };
        let layer = layer.map(LayerId);
        if !keyed || !self.editor.can_loop(layer, id) {
            return Err(invalid(format!("\"{channel}\" has no keys to repeat")));
        }
        self.edit("Loop", |ed| Ok(ed.set_channel_loop(layer, id, mode)))
    }

    /// Put a bone's tip at a canvas point (the camera aside) on `frame` (0
    /// when left out), turning it and the bones above it up to a pinned or
    /// branching bone. A shin's tip is the ankle, a forearm's the wrist.
    pub fn reach(
        &mut self,
        layer: u32,
        bone: u32,
        x: f32,
        y: f32,
        frame: Option<i32>,
    ) -> Result<ReachInfo, ApiError> {
        let index = self
            .skeleton(layer)?
            .index_of(bone)
            .ok_or_else(|| ApiError::no_bone(layer, bone))?;
        self.check_unlocked(layer)?;
        let frame = frame.map(check_frame).transpose()?.unwrap_or(0);
        if !(x.is_finite() && y.is_finite() && x.abs() < 1.0e6 && y.abs() < 1.0e6) {
            return Err(invalid("x and y are a point on the canvas".into()));
        }
        let world = fanimate_core::physics::layer_world(&self.editor.doc, LayerId(layer), frame as f32);
        if world.matrix2.determinant().abs() < 1e-8 {
            return Err(invalid("the rig is scaled to nothing on that frame".into()));
        }
        let wanted = fanimate_core::Vec2::new(x, y);
        let target = world.inverse().transform_point2(wanted);
        self.edit("Reach", |ed| {
            let b = BoneRef {
                layer: LayerId(layer),
                bone: index,
            };
            let (tip, turned) = ed
                .reach_bone(b, target, frame)
                .ok_or_else(|| ApiError::no_layer(layer))?;
            let tip = world.transform_point2(tip);
            let skeleton = ed
                .skeleton(LayerId(layer))
                .ok_or_else(|| ApiError::no_layer(layer))?;
            let tenth = |v: f32| (v * 10.0).round() / 10.0;
            Ok(ReachInfo {
                x: tenth(tip.x),
                y: tenth(tip.y),
                off: tenth(tip.distance(wanted)),
                bones: turned
                    .iter()
                    .map(|&(i, angle)| BoneTurn {
                        bone: skeleton.bones[i].id,
                        degrees: tenth(angle.to_degrees()),
                    })
                    .collect(),
            })
        })
    }

    // ------------------------------------------------------------------
    // Ready-made movements: ordinary keys, one undo step each

    /// Walk a rig, finding its bones by name. See `Editor::walk`.
    pub fn walk(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        end: Option<i32>,
        cycle: Option<u32>,
        stride: Option<f32>,
        in_place: bool,
    ) -> Result<MovementInfo, ApiError> {
        let settings = fanimate_editor::WalkSettings {
            start: start.map(check_frame).transpose()?,
            end: end.map(check_frame).transpose()?,
            cycle,
            stride,
            in_place,
        };
        self.movement(layer, "Walk", |ed, target| ed.walk(target, settings))
    }

    /// Run a rig, finding its bones by name. See `Editor::run_cycle`.
    pub fn run_cycle(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        end: Option<i32>,
        cycle: Option<u32>,
        stride: Option<f32>,
        in_place: bool,
    ) -> Result<MovementInfo, ApiError> {
        let settings = fanimate_editor::RunSettings {
            start: start.map(check_frame).transpose()?,
            end: end.map(check_frame).transpose()?,
            cycle,
            stride,
            in_place,
        };
        self.movement(layer, "Run", |ed, target| ed.run_cycle(target, settings))
    }

    /// Jump on the spot; `height` is a part of the leg's length.
    pub fn jump(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        height: Option<f32>,
    ) -> Result<MovementInfo, ApiError> {
        let start = start.map(check_frame).transpose()?;
        self.movement(layer, "Jump", |ed, target| ed.jump(target, start, height))
    }

    /// Breathing and shifting weight; `breath` is seconds for one breath.
    pub fn idle(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        end: Option<i32>,
        breath: Option<f32>,
    ) -> Result<MovementInfo, ApiError> {
        let start = start.map(check_frame).transpose()?;
        let end = end.map(check_frame).transpose()?;
        self.movement(layer, "Idle", |ed, target| ed.idle(target, start, end, breath))
    }

    /// A hand gesture for a speaking character: `side` is `"left"` or
    /// `"right"` of the screen.
    pub fn talk_gesture(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        beats: Option<u32>,
        side: Option<&str>,
    ) -> Result<MovementInfo, ApiError> {
        let right = right_side(side)?;
        let start = start.map(check_frame).transpose()?;
        self.movement(layer, "Talk gesture", |ed, target| {
            ed.talk_gesture(target, start, beats, right)
        })
    }

    /// Wave with one arm: `side` is `"left"` or `"right"` of the screen.
    pub fn wave(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        swings: Option<u32>,
        side: Option<&str>,
    ) -> Result<MovementInfo, ApiError> {
        let right = right_side(side)?;
        let start = start.map(check_frame).transpose()?;
        self.movement(layer, "Wave", |ed, target| ed.wave(target, start, swings, right))
    }

    /// Blink about every `every` seconds: eye layers, or a switch with a
    /// child named "closed".
    pub fn blink(
        &mut self,
        layer: Option<u32>,
        start: Option<i32>,
        end: Option<i32>,
        every: Option<f32>,
    ) -> Result<MovementInfo, ApiError> {
        let start = start.map(check_frame).transpose()?;
        let end = end.map(check_frame).transpose()?;
        self.movement(layer, "Blink", |ed, target| ed.blink(target, start, end, every))
    }

    /// Hop a layer where it is, with squash and stretch.
    pub fn bounce(
        &mut self,
        layer: u32,
        start: Option<i32>,
        height: Option<f32>,
        bounces: Option<u32>,
    ) -> Result<MovementInfo, ApiError> {
        let start = start.map(check_frame).transpose()?;
        self.movement(Some(layer), "Bounce", |ed, _| {
            ed.bounce(LayerId(layer), start, height, bounces)
        })
    }

    /// A camera move: `"push_in"`, `"pull_out"`, `"pan_left"`, `"pan_right"`
    /// or `"frame_layer"` (with `layer`).
    pub fn camera_move(
        &mut self,
        kind: &str,
        layer: Option<u32>,
        start: Option<i32>,
        end: Option<i32>,
    ) -> Result<MovementInfo, ApiError> {
        use fanimate_editor::CameraMove;
        let kind = match kind {
            "push_in" => CameraMove::PushIn,
            "pull_out" => CameraMove::PullOut,
            "pan_left" => CameraMove::PanLeft,
            "pan_right" => CameraMove::PanRight,
            "frame_layer" => CameraMove::FrameLayer,
            other => {
                return Err(invalid(format!(
                    "a move is push_in, pull_out, pan_left, pan_right or frame_layer, not \"{other}\""
                )));
            }
        };
        let start = start.map(check_frame).transpose()?;
        let end = end.map(check_frame).transpose()?;
        self.movement(layer, "Camera move", |ed, target| {
            ed.camera_move(kind, target, start, end)
        })
    }

    fn movement(
        &mut self,
        layer: Option<u32>,
        label: &str,
        run: impl FnOnce(&mut Editor, Option<LayerId>) -> Result<fanimate_editor::PresetReport, String>,
    ) -> Result<MovementInfo, ApiError> {
        if let Some(layer) = layer {
            self.require(layer)?;
        }
        self.edit(label, |ed| {
            run(ed, layer.map(LayerId))
                .map(|r| MovementInfo {
                    first: r.first,
                    last: r.last,
                    notes: r.notes,
                })
                .map_err(invalid)
        })
    }

    // ------------------------------------------------------------------

    fn skeleton(&self, layer: u32) -> Result<&Skeleton, ApiError> {
        match self.editor.doc.find(LayerId(layer)).map(|l| &l.kind) {
            Some(LayerKind::Bone { skeleton, .. }) => Ok(skeleton),
            Some(_) => Err(ApiError::new(
                ErrorCode::NotFound,
                format!("layer {layer} is not a bone layer"),
            )),
            None => Err(ApiError::no_layer(layer)),
        }
    }

    fn require(&self, id: u32) -> Result<(), ApiError> {
        match self.editor.doc.find(LayerId(id)) {
            Some(_) => Ok(()),
            None => Err(ApiError::no_layer(id)),
        }
    }

    fn not_text(&self, layer: u32) -> ApiError {
        match self.editor.doc.find(LayerId(layer)) {
            Some(_) => ApiError::new(ErrorCode::NotFound, format!("layer {layer} is not a text layer")),
            None => ApiError::no_layer(layer),
        }
    }

    fn require_text(&self, layer: u32) -> Result<(), ApiError> {
        match self.editor.text(LayerId(layer)) {
            Some(_) => Ok(()),
            None => Err(self.not_text(layer)),
        }
    }

    fn edit<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Editor) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let stamp = self.stamp.clone();
        self.editor
            .transaction(label, |ed| {
                let mut before = std::collections::HashSet::new();
                if stamp.is_some() {
                    ed.doc.walk(|l| {
                        before.insert(l.id);
                    });
                }
                let made = f(ed)?;
                if let Some(stamp) = &stamp {
                    ed.doc.walk_mut(|l| {
                        if l.provenance.is_none() && !before.contains(&l.id) {
                            l.provenance = Some(stamp.clone());
                        }
                    });
                }
                Ok(made)
            })
            .map_err(|e| match e {
                TxError::Playing => ApiError::new(ErrorCode::Playing, fanimate_editor::PAUSE_TO_EDIT),
                TxError::Failed(e) => e,
            })
    }
}

fn collect(layer: &Layer, parent: Option<u32>, out: &mut Vec<LayerInfo>) {
    let children = layer.kind.children().map_or(&[][..], Vec::as_slice);
    out.push(LayerInfo {
        id: layer.id.0,
        name: layer.name.clone(),
        kind: layer.kind.type_name(),
        parent,
        visible: layer.visible,
        locked: layer.locked,
        render: !layer.no_render,
        children: children.len(),
        provenance: layer.provenance.clone(),
        credit: layer.credit.clone(),
        composite: layer.composite,
    });
    for child in children {
        collect(child, Some(layer.id.0), out);
    }
}

/// An interpolation as the API writes it (`"smooth"`, `{"ease":"overshoot"}`,
/// `{"bezier":[x1, y1, x2, y2]}`), refused when it is not one or its curve is
/// out of range.
/// The most keys one call sets.
const MAX_KEYS: usize = 5000;

fn check_key_count(count: usize) -> Result<(), ApiError> {
    if (1..=MAX_KEYS).contains(&count) {
        return Ok(());
    }
    Err(ApiError::new(
        ErrorCode::InvalidArgument,
        format!("a call sets 1 to {MAX_KEYS} keys"),
    ))
}

fn check_transform(change: &TransformChange) -> Result<(), ApiError> {
    if !(0..=MAX_FRAME).contains(&change.frame.unwrap_or(0)) {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("a frame is from 0 (the rest pose) to {MAX_FRAME}"),
        ));
    }
    let numbers = [
        change.x,
        change.y,
        change.rotation,
        change.scale_x,
        change.scale_y,
        change.opacity,
    ];
    if numbers.iter().flatten().any(|n| !n.is_finite()) {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "a transform needs numbers",
        ));
    }
    Ok(())
}

/// Write a checked change by the keying rule.
fn write_transform(ed: &mut Editor, id: u32, change: &TransformChange) -> Result<(), ApiError> {
    let frame = change.frame.unwrap_or(0);
    let keying = ed.keying();
    let Some(layer) = ed.doc.find_mut(LayerId(id)) else {
        return Err(ApiError::no_layer(id));
    };
    let at = layer.transform.sample(frame as f32);
    if change.x.is_some() || change.y.is_some() {
        let to = fanimate_core::Vec2::new(
            change.x.unwrap_or(at.position.x),
            change.y.unwrap_or(at.position.y),
        );
        layer.transform.position.write(frame, to, keying);
    }
    if let Some(degrees) = change.rotation {
        layer
            .transform
            .rotation
            .write(frame, degrees.to_radians(), keying);
    }
    if change.scale_x.is_some() || change.scale_y.is_some() {
        let to = fanimate_core::Vec2::new(
            change.scale_x.unwrap_or(at.scale.x),
            change.scale_y.unwrap_or(at.scale.y),
        );
        layer.transform.scale.write(frame, to, keying);
    }
    if let Some(opacity) = change.opacity {
        layer.opacity.write(frame, opacity.clamp(0.0, 1.0), keying);
    }
    Ok(())
}

/// Set how the curve leaves a key that was just written. On the rest pose
/// there may be no key, only the value itself: then there is nothing to ease.
fn ease_key(
    ed: &mut Editor,
    layer: u32,
    channel: fanimate_core::ChannelId,
    frame: i32,
    interp: fanimate_core::Interpolation,
) {
    let _ = ed.change_key_curve(LayerId(layer), channel, frame, interp);
}

fn colour(hex: Option<&str>, what: &str) -> Result<Option<fanimate_core::Color>, ApiError> {
    hex.map(|h| {
        fanimate_core::Color::from_hex(h).map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidArgument,
                format!("the {what} \"{h}\" is not a colour like #RRGGBB or #RRGGBBAA"),
            )
        })
    })
    .transpose()
}

/// Fractions, as CSS writes a curve (`[0.25, 0.1, 0.25, 1]`), in thousandths,
/// as the file keeps it. No useful curve in thousandths has every number
/// within 3 of 0, so the two cannot be mistaken for each other.
fn bezier_in_thousandths(value: &mut serde_json::Value) {
    let Some(numbers) = value.get_mut("bezier").and_then(|b| b.as_array_mut()) else {
        return;
    };
    let read: Option<Vec<f64>> = numbers.iter().map(serde_json::Value::as_f64).collect();
    if let Some(read) = read
        && read.iter().all(|n| n.abs() <= 3.0)
    {
        *numbers = read
            .iter()
            .map(|n| serde_json::Value::from((n * 1000.0).round() as i64))
            .collect();
    }
}

fn parse_interpolation(mut value: serde_json::Value) -> Result<fanimate_core::Interpolation, ApiError> {
    bezier_in_thousandths(&mut value);
    let interp: fanimate_core::Interpolation = serde_json::from_value(value).map_err(|e| {
        ApiError::new(
            ErrorCode::InvalidArgument,
            format!("that is not an interpolation: {e}"),
        )
    })?;
    if let fanimate_core::Interpolation::Bezier(b) = interp
        && !b.is_sound()
    {
        return Err(ApiError::new(
            ErrorCode::InvalidArgument,
            "a curve's x values are 0 to 1 and its y values -2 to 3",
        ));
    }
    Ok(interp)
}
