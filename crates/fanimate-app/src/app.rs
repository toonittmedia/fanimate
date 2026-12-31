//! The app: window chrome, docking layout, dialogs and command dispatch.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, CursorIcon, Key, Modifiers};
use fanimate_core::LayerId;
use fanimate_editor::{Action, Chord, DrawStyle, Editor, Keymap, KeymapKind, Outcome, StatusKind};
use serde::{Deserialize, Serialize};

use crate::canvas_gpu::CanvasGpu;
use crate::docs::Startup;
use crate::layout::Layout;
use crate::panels::{self, Tab};
use crate::recovery::{self, Recovery};
use crate::theme::{self, Palette, Theme};
use crate::{dialogs, titlebar};

const SETTINGS_KEY: &str = "fanimate.settings";
const BENCH_DURATION: Duration = Duration::from_secs(10);

/// Remembered between sessions.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    keymap: String,
    theme: Theme,
    welcome_done: bool,
    draw: DrawStyle,
    onion: OnionSkin,
    /// The format Export Video chose last.
    export_format: fanimate_export::Format,
    /// The FFmpeg chosen in Preferences; none looks for one.
    ffmpeg: Option<PathBuf>,
    /// After a crash, offer to report it.
    crash_reports: bool,
    updates: crate::update::UpdateSettings,
    /// Work offline: never use the network (the policy files can ask for the
    /// same, and win).
    offline: bool,
    /// What opens when Fanimate starts.
    startup: Startup,
    /// Files opened or saved lately, newest first.
    recent: Vec<PathBuf>,
    /// The version that last ran, so a new one opens What's New once.
    last_seen_version: String,
    /// Folders saved or exported into lately, for the folder drop-downs.
    places: crate::places::Places,
    /// The folder the last export went to.
    last_export: Option<PathBuf>,
    /// Pictures used as watermarks, for the Export Video drop-down.
    watermarks: crate::places::Places,
    /// Where the last watermark was put, and how big.
    watermark_place: fanimate_editor::branding::Place,
    /// The saved documents that were open, and the one in front, for
    /// "reopen last session".
    session: Vec<PathBuf>,
    session_front: usize,
    /// Grid and snap settings (per session).
    grid: fanimate_editor::GridSettings,
    snap: fanimate_editor::SnapSettings,
    /// Ruler unit (px, pt, mm, in).
    ruler_unit: crate::panels::rulers::RulerUnit,
    /// The timeline lists only layers that have keys (selected ones always show).
    hide_unanimated_layers: bool,
    /// Folders the user added to "Your files" on the Home tab.
    your_folders: Vec<PathBuf>,
    /// Saved brush and shape styles, the one new sessions start with, and
    /// the one the Style panel last showed.
    styles: Vec<fanimate_core::StylePreset>,
    default_style: String,
    current_style: String,
    /// The Assistant: provider, model, what it may send to (keys are kept apart).
    ai: crate::assistant::AiSettings,
}

/// Onion skin settings, remembered between sessions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnionSkin {
    pub on: bool,
    /// How many earlier and later frames or drawings show.
    pub before: usize,
    pub after: usize,
    /// Only frames with drawings or keys, rather than every frame.
    pub keys: bool,
    /// Every layer, rather than the selected ones.
    pub all_layers: bool,
}

impl Default for OnionSkin {
    fn default() -> Self {
        Self {
            on: false,
            before: 2,
            after: 1,
            keys: true,
            all_layers: false,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keymap: KeymapKind::Fanimate.id().into(),
            theme: Theme::default(),
            welcome_done: false,
            draw: DrawStyle::default(),
            onion: OnionSkin::default(),
            export_format: Default::default(),
            ffmpeg: None,
            crash_reports: true,
            updates: Default::default(),
            offline: false,
            startup: Startup::default(),
            recent: Vec::new(),
            last_seen_version: String::new(),
            places: Default::default(),
            last_export: None,
            watermarks: Default::default(),
            watermark_place: Default::default(),
            session: Vec::new(),
            session_front: 0,
            grid: Default::default(),
            snap: Default::default(),
            ruler_unit: Default::default(),
            hide_unanimated_layers: false,
            your_folders: Vec::new(),
            styles: Vec::new(),
            default_style: String::new(),
            current_style: String::new(),
            ai: Default::default(),
        }
    }
}

/// Canvas camera: which document point is centred, and how zoomed.
#[derive(Clone)]
pub struct CanvasView {
    pub center: fanimate_core::Vec2,
    /// Screen points per document unit.
    pub zoom: f32,
    /// Fit the canvas to the panel on the next frame.
    pub fit_pending: bool,
    /// How far the view is turned, in radians (positive is clockwise on screen). It turns
    /// the picture about `center`; the document and what is saved are not changed.
    pub rotation: f32,
}

impl CanvasView {
    pub fn fit(&mut self) {
        self.fit_pending = true;
    }

    /// Turn the view by `step` radians, keeping the angle within a turn and
    /// snapping to upright when it comes within a fraction of a degree of it.
    pub fn turn_by(&mut self, step: f32) {
        let turn = std::f32::consts::TAU;
        let mut r = (self.rotation + step).rem_euclid(turn);
        if r < 0.002 || turn - r < 0.002 {
            r = 0.0;
        }
        self.rotation = r;
    }

    /// The same angle as a number of degrees from -180 to 180.
    pub fn degrees(&self) -> f32 {
        let d = self.rotation.to_degrees();
        if d > 180.0 { d - 360.0 } else { d }
    }
}

pub struct Bench {
    started: Instant,
    frames: u32,
    cpu: Duration,
}

/// What a set of snap lines was worked out for: the document's revision, the
/// selected layers and the frame.
pub type SnapKey = (u64, Vec<LayerId>, fanimate_core::Frame);

/// Transient UI state, not part of the document.
#[derive(Default)]
pub struct UiState {
    /// Layer being renamed in place, and the text so far.
    pub renaming: Option<(LayerId, String)>,
    /// Give the rename field focus (and select its text) on the next frame.
    pub rename_focus: bool,
    /// A bone being renamed in place: (layer_id, bone_index, current_text).
    pub bone_rename: Option<(fanimate_core::LayerId, usize, String)>,
    /// Give the bone rename field focus on the next frame.
    pub bone_rename_focus: bool,
    /// Bones the Bones panel shows closed (their children are hidden).
    pub bones_collapsed: std::collections::HashSet<(fanimate_core::LayerId, usize)>,
    /// The bone the Bones panel last showed as picked, to open the tree to a
    /// bone picked somewhere else.
    pub bones_seen: Option<fanimate_editor::BoneRef>,
    pub layer_filter: String,
    pub show_preferences: bool,
    pub prefs_page: dialogs::PrefsPage,
    pub show_shortcuts: bool,
    pub shortcut_filter: String,
    pub show_about: bool,
    pub show_welcome: bool,
    pub palette: Option<dialogs::PaletteState>,
    /// An action waiting for "save changes?" to be answered.
    pub confirm_discard: Option<Discard>,
    /// Waiting for "stop the agent?" to be answered.
    pub confirm_stop: Option<StopsAgent>,
    /// The Home tab's section.
    pub home_section: crate::home::Section,
    /// A selection frame handle or a corner radius being dragged.
    pub handle_gesture: Option<crate::panels::handles::Gesture>,
    /// Show a rectangle's corner radius as a percentage of its largest.
    pub radius_relative: bool,
    /// Edit each corner's radius on its own, not all four together.
    pub radius_each: bool,
    /// A Stroke Exposure drag is going on.
    pub exposure_active: bool,
    /// The selection frame as drawn last frame, which clicks are tested against.
    pub frame: Option<fanimate_editor::SelectionFrame>,
    /// The outline under the pointer.
    pub hover: Option<crate::panels::handles::HoverCache>,
    /// The floating selection toolbar's size last frame, to place it.
    pub selbar_size: Option<egui::Vec2>,
    /// How far the toolbar was dragged from where it would sit, and the
    /// selection that was for (a new selection puts it back).
    pub selbar_offset: egui::Vec2,
    pub selbar_for: Vec<LayerId>,
    /// Scroll the tab strip to the front tab on the next frame.
    pub scroll_tab_into_view: bool,
    /// Bring the Properties tab forward on the next frame.
    pub focus_properties: bool,
    /// Layer transform when a canvas drag started.
    pub drag_origin: Option<(LayerId, fanimate_core::Transform)>,
    /// Where a Rectangle or Ellipse drag started, in document space.
    pub shape_drag: Option<fanimate_core::Vec2>,
    /// A point tool drag in progress.
    pub point_gesture: Option<crate::panels::canvas::PointGesture>,
    /// Where the point drag in progress began, in document space: the line a Shift-drag stays on.
    pub point_drag_from: fanimate_core::Vec2,
    /// Shift while dragging keeps the movement to a horizontal or vertical line.
    pub axis_lock: fanimate_editor::AxisLock,
    /// Whether the pointer went down with the Pen on the canvas.
    pub pen_down: bool,
    /// Whether the pointer went down with the Curvature tool on the canvas.
    pub curvature_down: bool,
    /// The drag-start for Phase E shape tools (Line, Polygon, Star, Triangle).
    pub shape_drag_e: Option<fanimate_core::Vec2>,
    /// Magnet: whether a drag is in progress (checkpoint taken once).
    pub magnet_active: bool,
    /// Line Width: the screen height the press was at, while dragging.
    pub line_width_press: Option<f32>,
    /// The status message on screen, and when it appeared.
    pub status_since: Option<(String, Instant)>,
    /// Timeline zoom (pixels per frame) and horizontal scroll (frames).
    pub timeline_frame_width: f32,
    pub timeline_scroll: f32,
    /// Width of the timeline's names column (0 until it is first drawn, then
    /// the default); the document's tab keeps its own.
    pub timeline_names_width: f32,
    /// Width of the timeline's frame area last frame, for "fit all".
    pub timeline_view_width: f32,
    /// The pointer is over the timeline, so zoom commands zoom it, not the canvas.
    pub timeline_hovered: bool,
    /// How each graph (by layer and property) is looked at once the user has
    /// scrolled or zoomed it; one that is not here fits its curves.
    pub graph_views: std::collections::HashMap<(LayerId, fanimate_core::ChannelId), panels::graph::GraphView>,
    /// The graph drawn this frame and the view it was drawn with, for the zoom buttons and shortcuts.
    pub graph_shown: Option<(LayerId, fanimate_core::ChannelId, panels::graph::GraphView)>,
    /// The pointer is over the graph, so the zoom shortcuts are for it.
    pub graph_hovered: bool,
    /// The canvas or the Layers panel, when the pointer is over it (they set
    /// this while they draw). With `timeline_hovered`, a press there decides
    /// what Cut, Copy and Paste act on.
    pub pointer_region: Option<fanimate_editor::Focus>,
    /// A paste from a menu asked the system for its clipboard; the text
    /// arrives as a paste event. `true` when it is for layers.
    pub paste_requested: Option<bool>,
    /// The playhead's frame when the timeline last drew, to scroll it into
    /// view when something else moves it (a step, a key jump, the Frame field).
    pub timeline_seen_frame: fanimate_core::Frame,
    /// The playhead is being dragged along the timeline, which scrolls at
    /// the edge instead.
    pub timeline_scrubbing: bool,
    /// Layers whose property rows are open in the timeline.
    pub timeline_expanded: std::collections::HashSet<LayerId>,
    /// The widget being edited in the Properties or Style panel, so one
    /// drag or one typed value makes one undo step.
    pub active_edit: Option<egui::Id>,
    /// The animator being edited in the Text panel (and picked on the timeline):
    /// its text layer and its place in that layer's list.
    pub text_animator: Option<(LayerId, usize)>,
    /// Text being typed on the canvas with the Text tool.
    pub text_edit: Option<crate::panels::text_tool::TextEdit>,
    /// Show (or reopen) a panel on the next frame.
    pub open_tab: Option<Tab>,
    pub reset_layout: bool,
    /// Show or hide the tools column on the next frame, and whether it shows
    /// (for the Window menu).
    pub toggle_tools: bool,
    pub tools_shown: bool,
    /// Show, hide or open the Assistant column on the next frame, and whether
    /// it shows (for the Window menu).
    pub toggle_assistant: bool,
    pub open_assistant: bool,
    pub assistant_shown: bool,
    /// Files let go over the window, and when, until it is known where.
    pub dropped: Option<(Vec<PathBuf>, f64)>,
    /// The docked panels on screen, for the Window menu.
    pub panels_shown: Vec<Tab>,
    pub window: titlebar::WindowState,
    /// The Export Video window, while open.
    pub export: Option<crate::export::ExportForm>,
    /// The Update Fanimate window.
    pub show_update: bool,
    /// The Save As dialog, while open.
    pub save_as: Option<crate::saveas::SaveForm>,
    pub package: Option<crate::package::PackageForm>,
    /// The Style panel's palette: the document revision it was worked out for, and the colours.
    pub palette_cache: Option<(u64, Vec<fanimate_core::palette::PaletteEntry>)>,
    /// The Render Preview dialog, while open.
    pub preview: Option<crate::preview::Preview>,
    /// The previews on the Home tab.
    pub thumbs: crate::thumbs::Thumbs,
    /// The "Your files" folders on the Home tab and what was found in them.
    pub your_files: crate::yourfiles::YourFiles,
    /// The What's New dialog, while open.
    pub whats_new: Option<crate::whatsnew::WhatsNew>,
    /// A layer type change waiting for the answer to "this removes ...".
    pub confirm_convert: Option<(fanimate_editor::ConvertTo, String)>,
    /// The Clear Keyframes dialog, while open.
    pub clear_keys: Option<dialogs::ClearKeys>,
    /// The mouth shapes being matched before a lip sync.
    pub mouths: Option<crate::lipsync::Ask>,
    /// What was matched for each switch layer, while the app is open.
    pub mouth_choices: std::collections::HashMap<fanimate_core::LayerId, fanimate_editor::MouthMap>,
    /// The sound last lip synced to each switch layer.
    pub mouth_sounds: std::collections::HashMap<fanimate_core::LayerId, fanimate_core::LayerId>,
    /// A shape being renamed in place in the Properties panel, and the text so far.
    pub shape_rename: Option<(LayerId, usize, String)>,
    /// Give the shape rename field focus on the next frame.
    pub shape_rename_focus: bool,
    /// A guide being dragged: its index.
    pub guide_drag: Option<usize>,
    /// Arrange the panels this way on the next frame.
    pub workspace: Option<fanimate_editor::Workspace>,
    /// The snap hint line to draw this frame (document space start, end).
    pub snap_hint: Vec<(fanimate_core::Vec2, fanimate_core::Vec2)>,
    /// The lines other shapes offer to snap to, and what they were worked out
    /// for (revision, selection, frame).
    pub snap_lines: Option<(SnapKey, fanimate_editor::snap::ShapeLines)>,
    /// The colour under the pointer for the pipette's loupe, and where it was read.
    pub pick_probe: Option<(egui::Pos2, egui::Color32)>,
}

/// What would end an agent's work, asked about first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopsAgent {
    /// Closing the tab with this id.
    Tab(u64),
    /// Quitting, or installing an update.
    Action(Action),
}

/// Unsaved changes are being asked about, before this happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discard {
    /// An action that closes every document: quitting, installing an update.
    Action(Action),
    /// The front tab closes.
    CloseTab,
}

/// Everything except the dock layout (kept apart so the dock and its tab
/// viewer can be borrowed separately).
pub struct Shell {
    /// The front document (or, with no document open, a blank one that
    /// the Home tab hides). The other open documents are parked in `docs`.
    pub editor: Editor,
    pub docs: fanimate_editor::Tabs<crate::docs::Parked>,
    /// Files opened or saved lately, newest first.
    pub recent: Vec<PathBuf>,
    /// Folders saved or exported into lately.
    pub places: crate::places::Places,
    /// The folder the last export went to.
    pub last_export: Option<PathBuf>,
    pub watermarks: crate::places::Places,
    pub watermark_place: fanimate_editor::branding::Place,
    /// What opens when Fanimate starts.
    pub startup: Startup,
    /// Grid display and spacing settings.
    pub grid: fanimate_editor::GridSettings,
    /// Snap settings.
    pub snap: fanimate_editor::SnapSettings,
    /// Show rulers along the canvas edges.
    pub show_rulers: bool,
    /// Show the canvas grid.
    pub show_grid: bool,
    /// Unit displayed in the rulers.
    pub ruler_unit: crate::panels::rulers::RulerUnit,
    /// The timeline lists only layers that have keys (selected layers always show).
    pub hide_unanimated_layers: bool,
    /// The saved brush and shape styles, and which is chosen and the default.
    pub styles: fanimate_editor::StyleBook,
    /// Hands this Fanimate the files other launches ask for.
    instance: Option<crate::instance::Claim>,
    pub keymap: Keymap,
    pub theme: Theme,
    pub palette: Palette,
    pub canvas: Option<CanvasGpu>,
    /// The UI's GPU device, shared with the canvas renderer.
    pub render_state: Option<eframe::egui_wgpu::RenderState>,
    pub view: CanvasView,
    pub ui: UiState,
    /// Actions queued by widgets this frame, run after drawing.
    pub pending: Vec<Action>,
    pub gpu_name: String,
    pub bench: Option<Bench>,
    /// The app icon, for the title bar.
    pub icon: egui::TextureHandle,
    /// The crash recovery journal, and work recovered from a crash.
    pub recovery: Recovery,
    pub onion: OnionSkin,
    /// Fade every layer but the selected ones.
    pub light_table: bool,
    /// The canvas shows what the camera sees (a view, not saved).
    pub look_through_camera: bool,
    /// Plays audio layers along with playback.
    pub audio: crate::audio::Audio,
    /// A lip sync waiting on Rhubarb.
    pub lipsync: Option<crate::lipsync::Job>,
    /// An export to SVG, Lottie or a sprite sheet in progress.
    pub web_export: Option<crate::web_export::Job>,
    pub packaging: Option<crate::package::Job>,
    pub export_format: fanimate_export::Format,
    /// What can make each export format here.
    pub video: crate::formats::VideoTools,
    /// Video layers: their proxies, sound and imports.
    pub videos: crate::videos::Videos,
    /// A picture sequence being read from disk.
    pub sequence: Option<crate::sequence::Reading>,
    /// Renders queued from here, for the status bar.
    pub renders: crate::export::Renders,
    /// A crash from an earlier session, waiting to be reported or not.
    pub crash: Option<crate::crash::Pending>,
    /// After a crash, offer to report it (Preferences).
    pub crash_reports: bool,
    /// This session's marker; a normal exit removes it.
    _crash_session: Option<crate::crash::Session>,
    pub updater: crate::update::Updater,
    /// How this copy was installed, which decides how it updates.
    pub install: crate::update::Install,
    pub updates: crate::update::UpdateSettings,
    /// The user chose to work offline (Preferences).
    pub offline: bool,
    /// The Assistant's settings, its API keys and its conversation.
    pub ai: crate::assistant::AiSettings,
    pub keys: crate::assistant::Keys,
    /// Conversations that are not on screen, still working or waiting.
    pub open_chats: Vec<crate::assistant::Assistant>,
    pub assistant: crate::assistant::Assistant,
    /// The pictures on the Actions panel's pose tiles.
    pub pose_thumbs: crate::pose_thumbs::PoseThumbs,
    /// Which chat holds which layers, and their notes.
    pub board: fanimate_agent::board::Board,
    pub plugins: crate::plugins::Plugins,
    pub models_ui: crate::models::ModelsUi,
    /// The user's poses and actions kept outside any project (see `panels/pose_library.rs`).
    pub pose_library: fanimate_core::poses::PoseLibrary,
    /// The library file exists but could not be read: it is never overwritten.
    pub pose_library_unreadable: bool,
    /// What the policy files allow (see `policy.rs`). The user's own choice to
    /// work offline is added by [`Shell::policy`].
    file_policy: fanimate_core::Policy,
    /// Commands recently run from the palette, most recent first.
    pub recent_actions: Vec<Action>,
    /// The user asked for this check, so its result is shown.
    pub update_manual: bool,
    /// When the automatic check is due.
    update_due: Option<Instant>,
    last_tick: Instant,
    allow_close: bool,
}

pub struct FanimateApp {
    layout: Layout,
    shell: Shell,
    taskbar: crate::taskbar::Taskbar,
}

pub struct Options {
    pub files: Vec<PathBuf>,
    pub bench_bones: Option<usize>,
    pub claim: Option<crate::instance::Claim>,
}

impl FanimateApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let settings: Settings = cc
            .storage
            .and_then(|s| eframe::get_value(s, SETTINGS_KEY))
            .unwrap_or_default();
        let layout = cc
            .storage
            .and_then(|s| eframe::get_value::<Layout>(s, Layout::KEY))
            .unwrap_or_default();
        let mut layout = layout;
        layout.add_text_tab();
        let palette = theme::apply(&cc.egui_ctx, settings.theme);

        // the blank document the Home tab hides until a document is opened
        let pose_library = crate::panels::pose_library::load();
        let mut editor = Editor::untitled();
        editor.draw = settings.draw;
        // a default style the user chose is how a session starts; without one
        // the brush stays as the last session left it
        let mut styles = fanimate_editor::StyleBook::new(settings.styles.clone(), &settings.default_style);
        if styles.default_name() != fanimate_editor::BUILT_IN_STYLE {
            styles.reset(&mut editor.draw);
        } else {
            styles.restore_current(&settings.current_style);
        }

        let videos = crate::videos::Videos::new(&cc.egui_ctx);
        let mut canvas = cc.wgpu_render_state.as_ref().map(CanvasGpu::new);
        if let Some(canvas) = &mut canvas {
            canvas.player = videos.player();
        }
        let gpu_name = cc
            .wgpu_render_state
            .as_ref()
            .map(|rs| {
                let info = rs.adapter.get_info();
                format!("{} ({:?})", info.name, info.backend)
            })
            .unwrap_or_else(|| "no GPU".into());

        crate::crash::set_gpu(&gpu_name);
        let (file_policy, policy_note) = crate::policy::load();
        if let Some(note) = policy_note {
            editor.set_status(StatusKind::Error, note);
        }
        let bench = opts.bench_bones.is_some();
        let (crash_session, mut crash) = match crate::crash::dir() {
            Some(dir) if !bench => crate::crash::begin(&dir),
            _ => (None, None),
        };
        if !settings.crash_reports
            && let Some(p) = crash.take()
        {
            crate::crash::dismiss(&p);
        }

        let icon = load_icon(&cc.egui_ctx);
        // the benchmark leaves no trace
        let recovery_root = if opts.bench_bones.is_some() {
            None
        } else {
            recovery::root()
        };
        let mut app = Self {
            layout,
            taskbar: Default::default(),
            shell: Shell {
                docs: Default::default(),
                recent: settings.recent.clone(),
                places: settings.places.clone(),
                last_export: settings.last_export.clone(),
                watermarks: settings.watermarks.clone(),
                watermark_place: settings.watermark_place,
                startup: settings.startup,
                grid: settings.grid.clone(),
                snap: settings.snap.clone(),
                show_rulers: true,
                show_grid: false,
                ruler_unit: settings.ruler_unit,
                hide_unanimated_layers: settings.hide_unanimated_layers,
                styles,
                instance: opts.claim,
                icon,
                recovery: Recovery::new(recovery_root),
                onion: settings.onion,
                light_table: false,
                look_through_camera: false,
                audio: Default::default(),
                lipsync: None,
                web_export: None,
                packaging: None,
                export_format: settings.export_format,
                videos,
                sequence: None,
                video: crate::formats::VideoTools::new(settings.ffmpeg.clone()),
                renders: Default::default(),
                crash,
                crash_reports: settings.crash_reports,
                _crash_session: crash_session,
                updater: Default::default(),
                install: crate::update::Install::detect(),
                updates: settings.updates.clone(),
                offline: settings.offline,
                ai: settings.ai.clone(),
                keys: Default::default(),
                open_chats: Vec::new(),
                board: Default::default(),
                assistant: Default::default(),
                plugins: Default::default(),
                models_ui: Default::default(),
                pose_library: pose_library.0,
                pose_library_unreadable: pose_library.1.is_some(),
                file_policy,
                recent_actions: Vec::new(),
                update_manual: false,
                update_due: (!bench).then(|| Instant::now() + Duration::from_secs(5)),
                editor,
                keymap: Keymap::new(KeymapKind::from_id(&settings.keymap).unwrap_or_default()),
                theme: settings.theme,
                palette,
                canvas,
                render_state: cc.wgpu_render_state.clone(),
                pose_thumbs: Default::default(),
                view: CanvasView {
                    center: Default::default(),
                    zoom: 1.0,
                    fit_pending: true,
                    rotation: 0.0,
                },
                ui: UiState {
                    your_files: crate::yourfiles::YourFiles::new(settings.your_folders.clone()),
                    show_welcome: !settings.welcome_done && opts.bench_bones.is_none(),
                    // after an update, once: what changed
                    whats_new: (opts.bench_bones.is_none()
                        && crate::whatsnew::show_after_update(&settings.last_seen_version))
                    .then(|| crate::whatsnew::WhatsNew::open(None))
                    .flatten(),
                    ..Default::default()
                },
                pending: Vec::new(),
                gpu_name,
                bench: opts.bench_bones.map(|_| Bench {
                    started: Instant::now(),
                    frames: 0,
                    cpu: Duration::ZERO,
                }),
                last_tick: Instant::now(),
                allow_close: false,
            },
        };
        match opts.bench_bones {
            Some(bones) => {
                let mut ed = Editor::new(fanimate_core::samples::benchmark(bones));
                ed.playing = true;
                app.shell.open_document(ed);
            }
            None => app.shell.open_startup(
                &opts.files,
                settings.startup,
                &settings.session,
                settings.session_front,
            ),
        }
        app
    }
}

fn load_icon(ctx: &egui::Context) -> egui::TextureHandle {
    let png = include_bytes!("../../../brand/app-icon/fanimate-64.png");
    let img = image::load_from_memory(png)
        .map(|i| i.into_rgba8())
        .unwrap_or_default();
    let (w, h) = img.dimensions();
    let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    ctx.load_texture("fanimate-icon", color, egui::TextureOptions::LINEAR)
}

impl eframe::App for FanimateApp {
    // here, not in `ui`: that is skipped while the window is minimised, which
    // is when the taskbar button matters most
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        use fanimate_oscodec::TaskbarProgress;
        // agents go on working while the window is minimised
        crate::videos::poll(ctx, &mut self.shell);
        crate::assistant::pump(ctx, &mut self.shell);
        let shell = &self.shell;
        let wanted = if let Some((_, fraction)) = shell.renders.active {
            TaskbarProgress::Fraction(fraction)
        } else if let Some(job) = &shell.packaging {
            TaskbarProgress::Fraction(job.progress())
        } else if let Some(fraction) = shell.videos.progress() {
            TaskbarProgress::Fraction(fraction)
        } else if let Some(fraction) = shell.lipsync.as_ref().map(crate::lipsync::Job::fraction) {
            TaskbarProgress::Fraction(fraction)
        } else if matches!(
            shell.updater.state(),
            crate::update::State::Downloading(_) | crate::update::State::Installing(_)
        ) {
            shell
                .updater
                .progress()
                .map_or(TaskbarProgress::Busy, TaskbarProgress::Fraction)
        } else {
            TaskbarProgress::Off
        };
        self.taskbar.show(frame, wanted);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let shell = &mut self.shell;

        // playback clock
        let now = Instant::now();
        let dt = (now - shell.last_tick).as_secs_f32().min(0.25);
        shell.last_tick = now;
        shell.editor.tick(dt);
        // the project carries the app's saved styles; this is not an edit, so
        // it is neither an undo step nor a reason to ask about saving
        if shell.editor.doc.styles != shell.styles.saved() {
            shell.editor.doc.styles = shell.styles.saved().to_vec();
        }
        shell.audio.follow(
            &shell.editor.doc,
            shell.editor.playing,
            shell.ui.timeline_scrubbing,
            shell.editor.frame,
        );
        crate::lipsync::poll(&ctx, shell);
        crate::sequence::poll(shell);
        crate::web_export::poll(&ctx, shell);
        crate::plugins::pump(&ctx, shell);

        handle_close_request(&ctx, shell);
        titlebar::track_window(&ctx, &mut shell.ui.window);
        handle_input(&ctx, shell);
        handle_dropped_files(&ctx, shell);

        titlebar::show(ui, shell);
        crate::doctabs::show(ui, shell);
        panels::status_bar(ui, shell);
        poll_instance(&ctx, shell);

        if std::mem::take(&mut shell.ui.focus_properties) {
            self.layout.open(Tab::Properties);
        }

        // the timeline sets this while it draws, if the pointer is over it
        shell.ui.timeline_hovered = false;
        shell.ui.graph_hovered = false;
        let style = dock_style(ui.style(), &shell.palette);
        if shell.docs.home_front() {
            crate::home::show(ui, shell);
        } else {
            crate::layout::show(ui, shell, &mut self.layout, &style);
            // what the panels leave is the canvas: no tab, no border
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(shell.palette.bg))
                .show(ui, |ui| panels::canvas_panel(ui, shell));
        }

        dialogs::show(&ctx, shell);
        if shell.video.poll() {
            ctx.request_repaint();
        } else if shell.video.looking() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        crate::export::window(&ctx, shell);
        crate::saveas::window(&ctx, shell);
        crate::package::window(&ctx, shell);
        crate::plugins::window(&ctx, shell);
        crate::preview::window(&ctx, shell);
        crate::whatsnew::window(&ctx, shell);
        dialogs::confirm_convert(&ctx, shell);
        dialogs::clear_keys(&ctx, shell);
        crate::lipsync::ask(&ctx, shell);
        {
            let Shell { renders, editor, .. } = shell;
            renders.poll(&ctx, &mut |kind, message| editor.set_status(kind, message));
        }
        titlebar::resize_edges(&ctx, &shell.ui.window);
        native_cursors(&ctx);

        // a press in the canvas, the timeline or the Layers panel says what
        // Cut, Copy and Paste act on from now on
        let region = std::mem::take(&mut shell.ui.pointer_region).or(shell
            .ui
            .timeline_hovered
            .then_some(fanimate_editor::Focus::Timeline));
        if let Some(focus) = region
            && !shell.docs.home_front()
            && ctx.input(|i| i.pointer.any_pressed())
        {
            shell.editor.set_focus(focus);
        }

        // run queued actions now that no widget borrows the editor
        for action in std::mem::take(&mut shell.pending) {
            dispatch(&ctx, shell, action);
        }
        recovery::tick(&ctx, shell);
        shell.ui.thumbs.finish_saves(&ctx);
        update_tick(&ctx, shell);
        if let Some(tab) = shell.ui.open_tab.take() {
            self.layout.open(tab);
        }
        if std::mem::take(&mut shell.ui.toggle_tools) {
            self.layout.toggle_tools();
        }
        if std::mem::take(&mut shell.ui.toggle_assistant) {
            self.layout.show_assistant = !self.layout.show_assistant;
            shell.assistant.focus_input = self.layout.show_assistant;
        }
        if std::mem::take(&mut shell.ui.open_assistant) {
            self.layout.show_assistant = true;
            shell.assistant.show(crate::assistant::View::Chat);
        }
        shell.ui.assistant_shown = self.layout.show_assistant;
        if std::mem::take(&mut shell.ui.reset_layout) {
            self.layout.reset(fanimate_editor::Workspace::Animate);
        }
        if let Some(w) = shell.ui.workspace.take() {
            self.layout.reset(w);
        }
        shell.ui.tools_shown = self.layout.show_tools;
        shell.ui.panels_shown = Tab::ALL.into_iter().filter(|t| self.layout.is_open(*t)).collect();

        if let Some(b) = &mut shell.bench {
            b.frames += 1;
            if let Some(c) = &shell.canvas {
                b.cpu += c.cpu_time;
            }
            if b.started.elapsed() >= BENCH_DURATION {
                let secs = b.started.elapsed().as_secs_f64();
                crate::report(&format!(
                    "benchmark: {} ({} shapes) on {}\n  {:.1} fps average over {:.1} s (UI included)\n  {:.3} ms CPU per frame (evaluate + tessellate)",
                    shell.editor.doc.name,
                    shell.canvas.as_ref().map_or(0, |c| c.shapes),
                    shell.gpu_name,
                    b.frames as f64 / secs,
                    secs,
                    b.cpu.as_secs_f64() * 1000.0 / b.frames.max(1) as f64,
                ));
                shell.allow_close = true;
                shell.bench = None; // report once; a frame may still run before closing
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        if shell.editor.playing || shell.bench.is_some() {
            ctx.request_repaint();
        }
        let title = match shell.docs.home_front() {
            true => "Fanimate".to_owned(),
            false => format!("{} - Fanimate", window_title(shell)),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let s = &self.shell;
        let (session, session_front) = s.session();
        eframe::set_value(
            storage,
            SETTINGS_KEY,
            &Settings {
                keymap: s.keymap.kind.id().into(),
                theme: s.theme,
                welcome_done: !s.ui.show_welcome,
                draw: s.editor.draw,
                onion: s.onion,
                export_format: s.export_format,
                ffmpeg: s.video.chosen.clone(),
                crash_reports: s.crash_reports,
                updates: s.updates.clone(),
                offline: s.offline,
                startup: s.startup,
                recent: s.recent.clone(),
                last_seen_version: env!("CARGO_PKG_VERSION").to_owned(),
                places: s.places.clone(),
                last_export: s.last_export.clone(),
                watermarks: s.watermarks.clone(),
                watermark_place: s.watermark_place,
                session,
                session_front,
                grid: s.grid.clone(),
                snap: s.snap.clone(),
                ruler_unit: s.ruler_unit,
                hide_unanimated_layers: s.hide_unanimated_layers,
                your_folders: s.ui.your_files.folders().to_vec(),
                styles: s.styles.saved().to_vec(),
                default_style: s.styles.default_name().to_owned(),
                current_style: s.styles.current().to_owned(),
                ai: s.ai.clone(),
            },
        );
        eframe::set_value(storage, Layout::KEY, &self.layout);
    }

    fn on_exit(&mut self) {
        recovery::end(&mut self.shell);
    }
}

/// Dock colours from the theme tokens rather than egui_dock's defaults.
fn dock_style(egui_style: &egui::Style, p: &Palette) -> egui_dock::Style {
    let mut style = egui_dock::Style::from_egui(egui_style);
    style.main_surface_border_stroke = egui::Stroke::NONE;
    // a panel can be dragged as narrow as its region allows (the tools
    // column and the region sizes are the layout's to set)
    style.separator.extra = 60.0;
    style.tab_bar.bg_fill = p.bg;
    style.tab_bar.height = 26.0;
    style.tab_bar.hline_color = p.border;
    style.tab.tab_body.bg_fill = p.panel;
    style.tab.tab_body.stroke = egui::Stroke::new(1.0, p.border);
    for (state, bg, text) in [
        (&mut style.tab.active, p.panel, p.text),
        (&mut style.tab.focused, p.panel, p.text),
        (&mut style.tab.inactive, p.bg, p.text_muted),
        (&mut style.tab.inactive_with_kb_focus, p.bg, p.text),
        (&mut style.tab.hovered, p.raised, p.text),
    ] {
        state.bg_fill = bg;
        state.text_color = text;
        state.outline_color = p.border;
    }
    // panels meet at a hairline, not a gap; the wider grab area stays
    style.separator.color_idle = p.border;
    style.separator.color_hovered = p.accent;
    style.separator.width = 1.0;
    style.separator.extra_interact_width = 4.0;
    style
}

/// What the title bar and the window show: the front document's name, or
/// Home.
pub fn window_title(shell: &Shell) -> String {
    if shell.docs.home_front() {
        return "Home".into();
    }
    crate::docs::title_line(&shell.editor)
}

/// Whether any open document has unsaved changes.
pub fn any_unsaved(shell: &Shell) -> bool {
    shell.editor.dirty || shell.docs.any_dirty()
}

/// Intercept closing the window when there are unsaved changes.
fn handle_close_request(ctx: &egui::Context, shell: &mut Shell) {
    if !ctx.input(|i| i.viewport().close_requested()) || shell.allow_close {
        return;
    }
    if crate::assistant::busy(shell, None) {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        shell.ui.confirm_stop = Some(StopsAgent::Action(Action::Quit));
    } else if any_unsaved(shell) {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        shell.ui.confirm_discard = Some(Discard::Action(Action::Quit));
    }
}

/// Open what other launches of Fanimate asked this one to open (a .fnm
/// double-clicked in the file manager), and bring the window forward.
fn poll_instance(ctx: &egui::Context, shell: &mut Shell) {
    let Some(claim) = &shell.instance else { return };
    let requests = claim.requests();
    // look again soon: a launch is waiting for its answer
    ctx.request_repaint_after(Duration::from_millis(400));
    if requests.is_empty() {
        return;
    }
    for files in requests {
        for file in files {
            shell.open_path(&file);
        }
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
}

/// egui and egui_dock show a grab hand over anything draggable, such as
/// dock tabs and layer rows. Desktop apps keep the normal arrow there, and
/// Windows has no hand cursor at all: winit substitutes the four-way move
/// arrow, which reads as "this moves the window".
fn native_cursors(ctx: &egui::Context) {
    ctx.output_mut(|o| {
        let grabbing_shows_move = cfg!(windows) && o.cursor_icon == CursorIcon::Grabbing;
        if o.cursor_icon == CursorIcon::Grab || grabbing_shows_move {
            o.cursor_icon = CursorIcon::Default;
        }
    });
}

fn any_modal_open(shell: &Shell) -> bool {
    let u = &shell.ui;
    u.palette.is_some()
        || u.confirm_discard.is_some()
        || u.confirm_stop.is_some()
        || u.show_welcome
        || u.show_preferences
        || u.show_shortcuts
        || u.show_about
        || u.show_update
        || u.export.is_some()
        || u.save_as.is_some()
        || u.package.is_some()
        || u.preview.is_some()
        || u.whats_new.is_some()
        || u.confirm_convert.is_some()
        || u.clear_keys.is_some()
        || u.mouths.is_some()
        || shell.assistant.preview.is_some()
        || shell.crash.is_some()
        || !shell.recovery.offered.is_empty()
}

/// Keyboard shortcuts and clipboard events.
fn handle_input(ctx: &egui::Context, shell: &mut Shell) {
    // a text field has focus, or a dialog or menu is up: keys belong to it
    // (the pipette waiting for a click on the canvas takes Esc itself)
    if any_modal_open(shell) || egui::Popup::is_any_open(ctx) || crate::colour_pick::is_armed(ctx) {
        return;
    }
    if ctx.egui_wants_keyboard_input() {
        typing_shortcuts(ctx, shell);
        return;
    }
    let (events, layers_chord) = ctx.input(|i| (i.events.clone(), i.modifiers.command && i.modifiers.shift));
    let selected = text_is_selected(ctx);
    for event in events {
        match event {
            // text chosen in the Assistant's chat: the clipboard keys are
            // about it, never about layers or what is on the canvas
            egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) if selected => {}
            // egui turns Ctrl+C/X/V into these instead of key events
            // a paste needs a document in front, so not on Home
            egui::Event::Paste(_) if shell.docs.home_front() => {}
            // nothing is edited while the animation plays
            egui::Event::Paste(_) if shell.editor.editing_blocked() => {}
            // egui-winit makes these of Ctrl+Shift+C/X/V as well, without the
            // key press, so the layer commands are told apart by Shift; the
            // plain ones follow the focus (canvas points, timeline keys)
            egui::Event::Copy => shell.pending.push(match layers_chord {
                true => Action::CopyLayers,
                false => Action::Copy,
            }),
            egui::Event::Cut => shell.pending.push(match layers_chord {
                true => Action::CutLayers,
                false => Action::Cut,
            }),
            egui::Event::Paste(text) => {
                // a paste a menu asked for says what it is for; a key press
                // is told by Shift
                let for_layers = shell.ui.paste_requested.take().unwrap_or(layers_chord);
                let pasted = match for_layers {
                    true => shell.editor.paste(Some(&text)),
                    false => shell.editor.paste_focused(Some(&text)),
                };
                if !pasted {
                    shell.editor.set_status(StatusKind::Info, "Nothing to paste");
                }
            }
            egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } => {
                let chord = chord_of(key, modifiers);
                if let Some(action) = shell.keymap.lookup(chord) {
                    // only frame stepping repeats while a key is held
                    let repeats = matches!(action, Action::NextFrame | Action::PrevFrame);
                    if !repeat || repeats {
                        shell.pending.push(action);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The shortcuts that still work while a text field has focus: those with
/// Ctrl (Cmd) that mean nothing to text, such as Save. With the Assistant's
/// box empty there is nothing to take back in it, so Undo and Redo are the
/// project's.
fn typing_shortcuts(ctx: &egui::Context, shell: &mut Shell) {
    let empty_box = shell.assistant.draft.text.is_empty()
        && ctx.memory(|m| m.has_focus(egui::Id::new("assistant-input")));
    let events = ctx.input(|i| i.events.clone());
    for event in events {
        let egui::Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        if !modifiers.command {
            continue;
        }
        let Some(action) = shell.keymap.lookup(chord_of(key, modifiers)) else {
            continue;
        };
        if keeps_to_text(key) && !(empty_box && matches!(action, Action::Undo | Action::Redo)) {
            continue;
        }
        shell.pending.push(action);
    }
}

/// Keys that, with Ctrl, edit or move through text.
fn keeps_to_text(key: Key) -> bool {
    matches!(
        key,
        Key::A
            | Key::C
            | Key::X
            | Key::V
            | Key::Z
            | Key::Y
            | Key::Backspace
            | Key::Delete
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::Enter
    )
}

/// Whether the person has text selected in a label, which only the
/// Assistant's chat allows. egui copies it by itself.
pub(crate) fn text_is_selected(ctx: &egui::Context) -> bool {
    ctx.plugin::<egui::text_selection::LabelSelectionState>()
        .lock()
        .has_selection()
}

fn chord_of(key: Key, m: Modifiers) -> Chord {
    Chord::new(key.name(), m.command, m.shift, m.alt)
}

/// Run an action from any source: menu, shortcut, context menu, palette.
pub fn dispatch(ctx: &egui::Context, shell: &mut Shell, action: Action) {
    // with Home in front there is no document to act on
    if shell.docs.home_front() && !crate::docs::works_on_home(action) {
        return;
    }
    // Delete with a text animator picked (in the Text panel or on the timeline) deletes it,
    // unless there are keys, points or shapes for Delete to take
    if matches!(action, Action::Delete)
        && let Some(index) = shell.editor.animator_for_delete(shell.ui.text_animator)
    {
        dispatch(ctx, shell, Action::RemoveTextAnimator(index));
        return;
    }
    // actions that would end an agent's work ask first, then those that
    // would throw away unsaved work
    if action.closes_document() && crate::assistant::busy(shell, None) {
        shell.ui.confirm_stop = Some(StopsAgent::Action(action));
        return;
    }
    close_after_asking(ctx, shell, action);
}

/// The rest of an action once no agent is in its way.
pub fn close_after_asking(ctx: &egui::Context, shell: &mut Shell, action: Action) {
    if action.closes_document() && any_unsaved(shell) {
        shell.ui.confirm_discard = Some(Discard::Action(action));
        return;
    }
    run_unchecked(ctx, shell, action);
}

/// Run an action without the unsaved-changes check (already answered).
pub fn run_unchecked(ctx: &egui::Context, shell: &mut Shell, action: Action) {
    // the Text panel is where a text layer's words and look are edited
    if action == Action::Tool(fanimate_editor::Tool::Text) {
        shell.ui.open_tab = Some(Tab::Text);
    }
    // a paste from a menu reads the system clipboard like Ctrl+V does, by
    // asking for it: the text comes back as a paste event
    if matches!(action, Action::Paste | Action::PasteLayers) && shell.editor.can_run(action) {
        shell.ui.paste_requested = Some(action == Action::PasteLayers);
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        return;
    }
    match shell.editor.run(action) {
        Outcome::Done => {}
        Outcome::CopyText(text) => ctx.copy_text(text),
        Outcome::App(a) => match a {
            Action::New => shell.new_file(Editor::untitled()),
            Action::NewPreset(preset) => shell.new_file(Editor::untitled_preset(preset)),
            Action::Open => open_dialog(shell),
            Action::OpenFolder => open_folder_dialog(shell),
            Action::OpenOther => open_other_dialog(shell),
            Action::OpenSample(sample) => shell.open_document(Editor::new(sample.document())),
            Action::CloseDocument => {
                if let Some(tab) = shell.docs.active() {
                    shell.request_close_tab(tab);
                }
            }
            Action::CloseOtherDocuments => {
                if let Some(tab) = shell.docs.active() {
                    shell.close_other_tabs(tab);
                }
            }
            Action::NextDocument => shell.cycle_tab(true),
            Action::PreviousDocument => shell.cycle_tab(false),
            Action::ShowHome => shell.show_home(),
            Action::Save => {
                // a file that has never been saved needs a place first
                if shell.editor.path.is_some() {
                    save(shell, false);
                } else {
                    shell.ui.save_as = Some(crate::saveas::SaveForm::new(shell));
                }
            }
            Action::SaveAs => shell.ui.save_as = Some(crate::saveas::SaveForm::new(shell)),
            Action::SaveAsFolder => save_as_folder(shell),
            Action::PackageProject => {
                if shell.packaging.is_some() {
                    shell
                        .editor
                        .set_status(StatusKind::Info, "A package is already being made");
                } else {
                    shell.ui.package = Some(crate::package::PackageForm::new(shell));
                }
            }
            Action::Import => import_dialog(shell),
            Action::AddClip => add_clip_dialog(shell),
            Action::ImportSequence => crate::sequence::dialog(ctx, shell),
            Action::ImportCaptions => import_captions_dialog(shell),
            Action::RelinkVideo => {
                if let Some(id) = shell.editor.primary() {
                    crate::videos::relink_dialog(shell, id);
                }
            }
            Action::ExportCaptions => export_captions_dialog(shell),
            Action::ExportPng(transparent) => {
                crate::web_export::start(shell, crate::web_export::Kind::Png { transparent })
            }
            Action::ExportSvgFrame => crate::web_export::start(shell, crate::web_export::Kind::Svg),
            Action::ExportLottie => crate::web_export::start(shell, crate::web_export::Kind::Lottie),
            Action::ExportSpriteSheet => crate::web_export::start(shell, crate::web_export::Kind::Sheet),
            Action::ExportAnimatedSvg => {
                crate::web_export::start(shell, crate::web_export::Kind::AnimatedSvg)
            }
            Action::ExportRuntime => crate::web_export::start(shell, crate::web_export::Kind::Runtime),
            Action::ExportOtio => crate::web_export::start(shell, crate::web_export::Kind::Otio),
            Action::ExportOpenRaster => crate::web_export::start(shell, crate::web_export::Kind::OpenRaster),
            Action::LipSync => crate::lipsync::start(shell),
            Action::ExportVideo => {
                shell.ui.export = Some(crate::export::ExportForm::new(shell, shell.export_format));
            }
            Action::ClearKeys => shell.ui.clear_keys = Some(dialogs::ClearKeys::new(shell)),
            Action::RenderPreviewFrame => shell.ui.preview = Some(crate::preview::Preview::start(shell)),
            // the editor asks before throwing away a skeleton or a switch's choices
            Action::ConvertLayerType(to) => {
                if let Some(id) = shell.editor.primary()
                    && let Some(loss) = shell.editor.conversion_loss(id, to)
                {
                    shell.ui.confirm_convert = Some((to, loss.describe()));
                }
            }
            Action::RenderQueue => {
                if let Err(e) = crate::render_queue::open(shell.theme) {
                    shell.editor.set_status(StatusKind::Error, e);
                }
            }
            Action::ToggleOnionSkin => shell.onion.on = !shell.onion.on,
            Action::ToggleLightTable => shell.light_table = !shell.light_table,
            Action::LookThroughCamera => shell.look_through_camera = !shell.look_through_camera,
            Action::Quit => {
                shell.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::Preferences => shell.ui.show_preferences = true,
            Action::CheckForUpdates => {
                if !shell.policy().network_allowed() {
                    shell.editor.set_status(
                        StatusKind::Info,
                        "Fanimate is working offline, so it does not check for updates.",
                    );
                    return;
                }
                shell.update_manual = true;
                shell.ui.show_update = true;
                shell.updater.check(true, &shell.install);
            }
            Action::InstallUpdate => install_update(shell),
            Action::Workspace(w) => shell.ui.workspace = Some(w),
            Action::CommandPalette => shell.ui.palette = Some(Default::default()),
            Action::AskAssistant => match crate::assistant::unavailable(shell) {
                Some(why) => shell.editor.set_status(StatusKind::Info, why),
                None => shell.ui.open_assistant = true,
            },
            Action::LayerProperties => shell.ui.focus_properties = true,
            Action::ZoomIn if shell.ui.graph_hovered => panels::graph::zoom_by(shell, 1.25),
            Action::ZoomOut if shell.ui.graph_hovered => panels::graph::zoom_by(shell, 0.8),
            Action::FitView | Action::ActualSize if shell.ui.graph_hovered => panels::graph::fit(shell),
            Action::ZoomIn if shell.ui.timeline_hovered => panels::timeline::zoom_by(shell, 1.25),
            Action::ZoomOut if shell.ui.timeline_hovered => panels::timeline::zoom_by(shell, 0.8),
            Action::FitView if shell.ui.timeline_hovered => panels::timeline::fit_all(shell),
            Action::ActualSize if shell.ui.timeline_hovered => panels::timeline::reset_zoom(shell),
            Action::ZoomIn => zoom_by(shell, 1.25),
            Action::ZoomOut => zoom_by(shell, 0.8),
            Action::FitView => shell.view.fit(),
            Action::RotateViewLeft => shell.view.turn_by(-VIEW_TURN_STEP),
            Action::RotateViewRight => shell.view.turn_by(VIEW_TURN_STEP),
            Action::ResetViewRotation => shell.view.rotation = 0.0,
            Action::ActualSize => {
                shell.view.zoom = 1.0 / ctx.pixels_per_point();
                shell.view.center = shell.editor.doc.size() / 2.0;
            }
            other => log::warn!("unhandled app action {other:?}"),
        },
    }
}

/// Each frame: start the automatic update check when due, and report
/// what a check found.
fn update_tick(ctx: &egui::Context, shell: &mut Shell) {
    use crate::update::State;
    if let Some(due) = shell.update_due
        && Instant::now() >= due
    {
        shell.update_due = None;
        if shell.updates.check && shell.policy().network_allowed() {
            shell.updater.check(false, &shell.install);
        }
    }
    match shell.updater.state() {
        State::Checking { .. } | State::Downloading(_) | State::Installing(_) => {
            ctx.request_repaint_after(Duration::from_millis(300))
        }
        State::Installed(release) => {
            log::info!("installing Fanimate {}", release.version);
            shell.updater.reset();
            shell.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        State::UpToDate => {
            if std::mem::take(&mut shell.update_manual) {
                let v = crate::update::Version::current();
                shell
                    .editor
                    .set_status(StatusKind::Success, format!("Fanimate {v} is the newest version"));
                shell.ui.show_update = false;
            }
            shell.updater.reset();
        }
        State::Failed(e) => {
            // an automatic check fails quietly: offline is normal
            if std::mem::take(&mut shell.update_manual) || shell.ui.show_update {
                shell.editor.set_status(StatusKind::Error, e);
            }
            shell.ui.show_update = false;
            shell.updater.reset();
        }
        State::Available(_) => shell.update_manual = false,
        State::Idle | State::Ready(..) => {}
    }
}

/// Install a downloaded update: wait for renders, then hand over to the
/// installer and quit. Unsaved changes were already asked about.
fn install_update(shell: &mut Shell) {
    let crate::update::State::Ready(release, file) = shell.updater.state() else {
        shell.editor.set_status(
            StatusKind::Info,
            "No update is ready yet. Use Help > Check for Updates.",
        );
        return;
    };
    // jobs waiting with no queue window open resume in the new version
    let rendering = crate::render_queue::queue()
        .is_some_and(|q| q.has_runner() && q.jobs().iter().any(|e| !e.status.state.is_finished()));
    if rendering {
        shell.editor.set_status(
            StatusKind::Warning,
            "The render queue is still working. Install the update when it has finished.",
        );
        return;
    }
    // a failure is reported even though the update window has closed
    shell.update_manual = true;
    shell.updater.start_install(shell.install.clone(), release, file);
}

/// One step of Rotate Canvas Left and Right: 15 degrees.
const VIEW_TURN_STEP: f32 = std::f32::consts::PI / 12.0;

fn zoom_by(shell: &mut Shell, factor: f32) {
    shell.view.zoom = (shell.view.zoom * factor).clamp(0.02, 64.0);
}

/// Pick pictures, Photoshop or SVG files, or sounds, and import them as
/// layers.
/// The kinds of file File > Import (and dropping a file on the window) brings
/// in as layers: pictures, Photoshop, OpenRaster and SVG files, video and
/// sound.
fn importable_extensions() -> Vec<&'static str> {
    let mut all = vec!["png", "jpg", "jpeg", "psd", "ora", "svg", "srt", "vtt"];
    all.extend(fanimate_editor::SOUND_EXTENSIONS);
    all.extend(fanimate_export::video::VIDEO_EXTENSIONS);
    all
}

/// Whether `path` is something to import (rather than a project to open).
fn is_importable(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| importable_extensions().contains(&e.as_str()))
}

/// Import one file as layers of the front document. Errors say what went
/// wrong, in the status bar.
fn import_file(shell: &mut Shell, path: &Path) -> bool {
    if shell.editor.editing_blocked() {
        return false;
    }
    // a video is read by FFmpeg off this thread, not into memory here
    if fanimate_export::video::is_video_path(path) {
        return crate::videos::import(shell, path);
    }
    let name = path.display().to_string();
    let result = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "psd" => shell.editor.import_psd(&name, &bytes),
            "ora" => shell.editor.import_ora(&name, &bytes),
            "svg" => shell.editor.import_svg(&name, &bytes),
            "srt" | "vtt" => import_captions_bytes(shell, path, &bytes),
            e if fanimate_editor::SOUND_EXTENSIONS.contains(&e) => shell.editor.import_audio(&name, bytes),
            _ => shell.editor.import_picture(&name, bytes),
        }
    });
    match result {
        Ok(_) => true,
        Err(e) => {
            let file = path
                .file_name()
                .map_or(name.clone(), |f| f.to_string_lossy().into_owned());
            shell
                .editor
                .set_status(StatusKind::Error, format!("Could not import {file}: {e}"));
            false
        }
    }
}

fn import_dialog(shell: &mut Shell) {
    if shell.editor.editing_blocked() {
        return;
    }
    let Some(paths) = rfd::FileDialog::new()
        .set_title("Import pictures, video, sound, or a Photoshop, OpenRaster or SVG file")
        .add_filter("Files to import", &importable_extensions())
        .pick_files()
    else {
        return;
    };
    for path in paths {
        if !import_file(shell, &path) {
            return;
        }
    }
}

/// Read caption bytes (UTF-8, or Latin-1 as old files often are) into a
/// layer of captions named after the file, and say how many were read.
fn import_captions_bytes(
    shell: &mut Shell,
    path: &Path,
    bytes: &[u8],
) -> Result<fanimate_core::LayerId, String> {
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.to_owned(),
        Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
    };
    let name = path
        .file_stem()
        .map_or_else(|| "Captions".to_owned(), |s| s.to_string_lossy().into_owned());
    let made = shell.editor.import_captions(&text, &name)?;
    let mut message = format!("Imported {} captions", made.cues);
    if made.skipped + made.cut_off > 0 {
        message.push_str(&format!(" ({} could not be read)", made.skipped + made.cut_off));
    }
    shell.editor.set_status(StatusKind::Success, message);
    Ok(made.layer)
}

/// Pick another project and copy it into this one as a clip.
fn add_clip_dialog(shell: &mut Shell) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Add project as clip")
        .add_filter("Fanimate project", &["fnm"])
        .pick_file()
    else {
        return;
    };
    let name = path
        .file_stem()
        .map_or_else(|| "Clip".to_owned(), |s| s.to_string_lossy().into_owned());
    let added = fanimate_fnm::load_and_repair(&path)
        .map_err(|e| e.to_string())
        .and_then(|(doc, _)| shell.editor.add_clip(&doc, &name));
    if let Err(e) = added {
        shell.editor.set_status(
            fanimate_editor::StatusKind::Error,
            format!("Could not add {name}: {e}"),
        );
    }
}

fn import_captions_dialog(shell: &mut Shell) {
    if shell.editor.editing_blocked() {
        return;
    }
    let Some(path) = rfd::FileDialog::new()
        .set_title("Import captions")
        .add_filter("Captions (SRT or WebVTT)", &["srt", "vtt"])
        .pick_file()
    else {
        return;
    };
    import_file(shell, &path);
}

/// Write the selected caption layer as SubRip or WebVTT, by the extension
/// of the file chosen.
fn export_captions_dialog(shell: &mut Shell) {
    let Some(id) = shell.editor.primary() else {
        return;
    };
    let name = shell
        .editor
        .doc
        .find(id)
        .map_or_else(|| "Captions".to_owned(), |l| l.name.clone());
    let Some(path) = rfd::FileDialog::new()
        .set_title("Export captions")
        .set_file_name(format!("{name}.srt"))
        .add_filter("SubRip", &["srt"])
        .add_filter("WebVTT", &["vtt"])
        .save_file()
    else {
        return;
    };
    let webvtt = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vtt"));
    let Some(text) = shell.editor.export_captions(id, webvtt) else {
        shell
            .editor
            .set_status(StatusKind::Info, "Select a layer of captions first.");
        return;
    };
    match std::fs::write(&path, text) {
        Ok(()) => shell
            .editor
            .set_status(StatusKind::Success, "Exported the captions"),
        Err(e) => shell
            .editor
            .set_status(StatusKind::Error, format!("Could not write the captions: {e}")),
    }
}

/// How long a drop waits for the pointer to say where it was, in seconds.
const DROP_WAIT: f64 = 0.25;

/// Files dropped on the window: projects open as tabs, and pictures, Photoshop
/// and SVG files and sound are imported into the front document. Pictures
/// dropped on the Assistant go with the message being written.
fn handle_dropped_files(ctx: &egui::Context, shell: &mut Shell) {
    let dropped: Vec<PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    if let Some(waiting) = &mut shell.ui.dropped {
        waiting.0.extend(dropped);
    } else if !dropped.is_empty() {
        shell.ui.dropped = Some((dropped, ctx.input(|i| i.time)));
    }
    let Some((_, since)) = &shell.ui.dropped else {
        return;
    };
    // The pointer is not followed while a file is dragged over the window, so where it was let
    // go is only known once the pointer reports again.
    let since = *since;
    let (moved, at, now) = ctx.input(|i| {
        let moved = i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_)));
        (moved, i.pointer.latest_pos(), i.time)
    });
    if !moved && now - since < DROP_WAIT {
        ctx.request_repaint();
        return;
    }
    let Some((dropped, _)) = shell.ui.dropped.take() else {
        return;
    };
    let on_assistant = moved
        && shell.ui.assistant_shown
        && at.is_some_and(|at| shell.assistant.place.is_some_and(|p| p.contains(at)));
    if on_assistant && crate::assistant::dropped(ctx, shell, &dropped) {
        return;
    }
    for path in dropped {
        if is_importable(&path) {
            if shell.docs.home_front() {
                shell
                    .editor
                    .set_status(StatusKind::Info, "Open a project first, then drop the file on it");
            } else if !import_file(shell, &path) {
                break;
            }
        } else {
            shell.open_path(&path);
        }
    }
}

/// Save the project as a folder of plain files: choose a name, and a folder
/// of that name is made.
fn save_as_folder(shell: &mut Shell) {
    let mut dialog = rfd::FileDialog::new()
        .set_title("Save the project as a folder")
        .set_file_name(format!("{}.fnm", crate::docs::project_name(&shell.editor)));
    if let Some(dir) = shell
        .editor
        .path
        .as_deref()
        .and_then(Path::parent)
        .or_else(|| shell.places.latest())
    {
        dialog = dialog.set_directory(dir);
    }
    let Some(mut path) = dialog.save_file() else {
        return;
    };
    if path.extension().is_none_or(|e| e != "fnm") {
        path.set_extension("fnm");
    }
    // a folder is only ever made fresh: an existing file or folder of that name is left alone
    if path.exists() {
        shell.editor.set_status(
            StatusKind::Error,
            format!(
                "{} already exists. Choose a new name for the folder.",
                path.display()
            ),
        );
        return;
    }
    match shell.editor.save_folder_to(&path) {
        Ok(()) => {
            shell.remember(&path);
            shell.ui.thumbs.after_save(&path, &shell.editor.doc);
            recovery::record(shell);
        }
        Err(e) => shell
            .editor
            .set_status(StatusKind::Error, format!("Could not save: {e}")),
    }
}

fn open_dialog(shell: &mut Shell) {
    let Some(paths) = rfd::FileDialog::new()
        .set_title("Open Fanimate projects")
        .add_filter("Fanimate project", &["fnm"])
        .pick_files()
    else {
        return;
    };
    for path in paths {
        shell.open_path(&path);
    }
}

/// Projects saved as folders (older Fanimate versions, or kept in Git) are
/// opened by their folder.
fn open_folder_dialog(shell: &mut Shell) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Open a Fanimate project folder")
        .pick_folder()
    else {
        return;
    };
    shell.open_path(&path);
}

/// Pick Moho or Animate projects and open each as a new Fanimate project.
fn open_other_dialog(shell: &mut Shell) {
    let Some(paths) = rfd::FileDialog::new()
        .set_title("Open Moho or Animate projects")
        .add_filter("Moho and Animate projects", &fanimate_import::EXTENSIONS)
        .pick_files()
    else {
        return;
    };
    for path in paths {
        shell.open_path(&path);
    }
}

/// Save, asking for a location if needed. Returns whether it saved.
pub fn save(shell: &mut Shell, ask: bool) -> bool {
    let path = match (&shell.editor.path, ask) {
        (Some(p), false) => p.clone(),
        _ => {
            let mut dialog = rfd::FileDialog::new()
                .set_title("Save Fanimate project")
                .set_file_name(format!("{}.fnm", crate::docs::project_name(&shell.editor)))
                .add_filter("Fanimate project", &["fnm"]);
            if let Some(dir) = shell
                .editor
                .path
                .as_deref()
                .and_then(Path::parent)
                .or_else(|| shell.places.latest())
            {
                dialog = dialog.set_directory(dir);
            }
            let Some(mut p) = dialog.save_file() else {
                return false;
            };
            if p.extension().is_none_or(|e| e != "fnm") {
                p.set_extension("fnm");
            }
            p
        }
    };
    match shell.editor.save_to(&path) {
        Ok(()) => {
            shell.remember(&path);
            shell.ui.thumbs.after_save(&path, &shell.editor.doc);
            // saved: a crash now would lose nothing
            recovery::record(shell);
            true
        }
        Err(e) => {
            shell
                .editor
                .set_status(StatusKind::Error, format!("Could not save: {e}"));
            false
        }
    }
}

impl Shell {
    /// What may be used now: what the policy files allow, with the user's own
    /// choice to work offline added. Nothing that uses the network, runs an AI
    /// tool or reaches a cloud service may start unless this allows it.
    pub fn policy(&self) -> fanimate_core::Policy {
        self.file_policy.with_user_offline(self.offline)
    }

    pub fn set_theme(&mut self, ctx: &egui::Context, theme: Theme) {
        self.theme = theme;
        self.palette = theme::apply(ctx, theme);
    }

    pub fn set_keymap(&mut self, kind: KeymapKind) {
        self.keymap = Keymap::new(kind);
        self.editor
            .set_status(StatusKind::Info, format!("Keyboard shortcuts: {}", kind.label()));
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;

    fn view() -> CanvasView {
        CanvasView {
            center: Default::default(),
            zoom: 1.0,
            fit_pending: false,
            rotation: 0.0,
        }
    }

    #[test]
    fn turning_stays_within_a_turn_comes_back_to_upright_exactly_and_reads_in_degrees() {
        let mut v = view();
        let step = VIEW_TURN_STEP;
        for _ in 0..24 {
            v.turn_by(step);
        }
        // twenty-four 15-degree steps are one full turn: upright again, with no float drift left over
        assert_eq!(v.rotation, 0.0);
        v.turn_by(step);
        assert!((v.degrees() - 15.0).abs() < 1.0e-3);
        v.turn_by(-2.0 * step);
        assert!((v.degrees() + 15.0).abs() < 1.0e-3, "{}", v.degrees());
        assert!(v.rotation >= 0.0 && v.rotation < std::f32::consts::TAU);
        // a turn of a tenth of a degree snaps back to upright rather than leaving a tilt nobody chose
        let mut w = view();
        w.turn_by(0.001);
        assert_eq!(w.rotation, 0.0);
    }
}
