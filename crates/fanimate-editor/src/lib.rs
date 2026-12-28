//! The Fanimate editing model.
//!
//! Everything the app does to a document lives here, independent of the UI
//! toolkit: selection, editing commands, undo and redo, the layer clipboard,
//! tools, and keyboard shortcut maps. The app crate only draws widgets and
//! turns clicks and key presses into calls on [`Editor`]. Keeping this
//! separate means every command is unit-tested without opening a window.

mod action;
mod axis_lock;
pub mod branding;
mod editor;
mod history;
mod keymap;
pub mod learn;
pub mod snap;
mod styles;
pub mod system_fonts;
mod tabs;
mod templates;

pub use action::{Action, Preset, Sample, Tool, ToolGroup, Workspace, search, tool_groups_for};
pub use axis_lock::{Axis, AxisLock};
pub use editor::VideoFile;
pub use editor::{
    AlignTo, AnimatorProp, BonePart, BoneRef, CaptionImport, ConvertTo, DrawStyle, Editor, Focus, Handle,
    HandleMods, Loss, MOUTH_SET_NAMES, MOUTH_SHAPES, MouthCue, MouthMap, MouthShape, Outcome, PAUSE_TO_EDIT,
    Placement, PointRef, PropValue, RadiusTarget, SOUND_EXTENSIONS, SelectMode, SelectionFrame,
    ShapeBuilderState, SoundInfo, StatusKind, TxError, lip_sync_wav, match_mouths, parse_rhubarb,
    path_from_svg, sound_info, sound_to_wav, svg_size,
};
pub use editor::{CameraKey, CameraMove, PresetReport, RunSettings, WalkSettings};
pub use editor::{Clipboards, KeyRef, KeySelect, KeyTarget};
pub use editor::{MAX_SEQUENCE_BYTES, MAX_SEQUENCE_PICTURES, SequencePicture, numbered};
pub use history::History;
pub mod pose_library;
pub use keymap::{Chord, Keymap, KeymapKind};
pub use snap::{GridSettings, Guide, SnapSettings};
pub use styles::{BUILT_IN as BUILT_IN_STYLE, StyleBook, StyleError};
pub use tabs::{TabInfo, Tabs};
