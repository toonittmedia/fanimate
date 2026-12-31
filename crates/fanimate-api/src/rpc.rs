//! The API as JSON calls: what the script hosts, the headless mode and
//! out-of-process plugins speak.
//!
//! A call names a method and gives its parameters as a JSON object; the
//! answer is a JSON value or an error with one of the API's stable codes.
//! Method and parameter names are part of the API (the same names as the
//! Rust calls), and [`METHODS`] lists them so a host can say what it offers
//! without a second source of truth. A call that is not valid for its method
//! is `invalid_argument`, never a panic.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Api, ApiError, ErrorCode, Permission, Permissions, TextStyle};

/// One method a host can call: its name, what it takes and what it does.
pub struct Method {
    pub name: &'static str,
    /// Parameter names with their JSON types, in order.
    pub params: &'static str,
    /// Whether it changes the document (and so is refused while playing).
    pub edits: bool,
    pub about: &'static str,
}

impl Method {
    /// What a client needs to call it: `edit` for a call that changes the
    /// document, `read` for the rest.
    pub fn permission(&self) -> Permission {
        match self.name {
            "list_assets" | "look_assets" | "place_asset" => return Permission::Files,
            "search_artwork" => return Permission::Network,
            _ => {}
        }
        if self.edits {
            Permission::Edit
        } else {
            Permission::Read
        }
    }
}

/// The permission a call needs, `None` when it needs none (`auth` and `quit`
/// only affect the caller's own session). Covers the host's own methods too:
/// `save` writes to disk, and `shutdown` stops the host for everyone, which
/// takes the trust of editing.
pub fn required(method: &str) -> Option<Permission> {
    match method {
        "auth" | "quit" => None,
        "save" => Some(Permission::Save),
        "shutdown" => Some(Permission::Edit),
        other => METHODS
            .iter()
            .chain(HOST_METHODS)
            .find(|m| m.name == other)
            .map(Method::permission),
    }
}

const fn query(name: &'static str, params: &'static str, about: &'static str) -> Method {
    Method {
        name,
        params,
        edits: false,
        about,
    }
}

const fn edit(name: &'static str, params: &'static str, about: &'static str) -> Method {
    Method {
        name,
        params,
        edits: true,
        about,
    }
}

/// Calls that belong to the table but that the host answers, because they
/// need something this crate must not have (a graphics device, the files of a
/// conversation, the disk or the network). A host that can run them does so
/// before [`call`]; one that cannot answers them with an error that says so.
pub const HOST_METHODS: &[Method] = &[
    edit(
        "place_picture",
        "attachment: number, name: string (optional)",
        "Put a picture the person attached to this conversation on the canvas as an image layer, at its full size and quality. A PSD or ORA comes in as a group with one image layer for each of its layers. Only do this when they ask for it",
    ),
    edit(
        "place_video",
        "attachment: number, name: string (optional)",
        "Put a video the person attached to this conversation on the canvas as a video layer, starting on the current frame. A project shorter than the clip is lengthened to reach its end. Preparing a long clip takes a while. Only do this when they ask for it",
    ),
    query(
        "inspect_attachment",
        "attachment: number, from: number (optional), to: number (optional), frames: [number] (optional), layer: number (optional)",
        "Look closer at an attached video or project, never changing it. For a video: a sheet of 12 numbered frames between from and to (seconds). For a project: frames draws those frames, layer gives that layer and its bones",
    ),
    query(
        "list_assets",
        "path: string (optional), query: string (optional)",
        "The files in the asset folders the person chose: the folders when path is left out, else what is in that folder. query finds names in it and below",
    ),
    query(
        "look_assets",
        "assets: [string]",
        "Pictures of up to 12 files from list_assets on one numbered sheet (a project is shown by one of its frames)",
    ),
    edit(
        "place_asset",
        "asset: string, name: string (optional)",
        "Put a PNG, JPEG or SVG file from list_assets on the canvas. Only do this when the person asks for it",
    ),
    query(
        "search_artwork",
        "query: string",
        "Search for public domain and CC0 pictures online. The person sees every result with its licence and source and adds the ones they want with a button: you cannot add them yourself",
    ),
    query(
        "board",
        "",
        "The other chats working on this project: what each one says it is doing and the layers it holds. A layer another chat holds cannot be changed until its task ends",
    ),
    query(
        "post_note",
        "note: string",
        "Leave a short note on the board for the other chats and the person: what you are doing, what you changed or what you need. It replaces your last note",
    ),
    query(
        "render_frame",
        "frame: number (optional), frames: [number] (optional), region: object (optional) {x, y, width, height}, size: number (optional), onion: boolean (optional), layers: [number] (optional), trails: [number] (optional), bones: [number] (optional)",
        "A picture of the project as an export would draw it, to check work by eye: one frame (the playhead when none is named), or up to 12 frames on one numbered sheet, or a region of the canvas enlarged. size is the longest side in pixels (1024, at most 2048). onion: true lays 3 to 7 frames in one picture, earlier ones blue and later ones orange round the current one (frame, or the middle of frames); layers names what to ghost (by default what is animated). trails: [layer ids] draws the path of each layer's pivot, or of a bone layer's hips, head, hands and feet (bones: [bone ids] picks others), with a dot per frame and numbers along it, over the frames given (the whole range when none are)",
    ),
];

/// Every method [`call`] knows, queries first.
pub const METHODS: &[Method] = &[
    query("api.version", "", "The API version"),
    query("api.methods", "", "This list"),
    query(
        "guide",
        "topic: string (optional: rigging, walk, run, check or mouths)",
        "How to do a job in Fanimate, step by step. Read the one for the task before starting it",
    ),
    query("document", "", "The project size, rate, range and format version"),
    query("layers", "", "Every layer, depth first"),
    query("layer", "id: number", "One layer"),
    query(
        "springs",
        "layer: number",
        "The swings baked on a bone layer, and whether each is out of date",
    ),
    query(
        "bones",
        "layer: number, frame: number (optional)",
        "The bones of a bone layer: where each joint and tip is, its rest angle and its angle from its parent on the frame (the playhead when left out)",
    ),
    query(
        "measure_motion",
        "layer: number, start: number (optional), end: number (optional), step: number (optional), bones: [number] (optional), ground: number (optional)",
        "Check a rig's movement: faults in sentences with frame numbers (a planted foot slipping, a foot below the ground, a knee bending the wrong way, a loop not closing) and each bone's joint and tip as [x, y] in canvas pixels. start and end default to the project's range; step thins the positions, never the checks; ground is the canvas y the feet stand on (where they stand in the rest pose)",
    ),
    query("text", "layer: number", "A text layer with its words and look"),
    query(
        "audio",
        "id: number",
        "A sound layer's start frame, volume and length in seconds",
    ),
    edit(
        "set_audio",
        "id: number, start: number (optional), volume: number (optional)",
        "Move a sound layer to a start frame or set its volume (0 to 2). What is left out stays",
    ),
    query(
        "video",
        "id: number",
        "A video layer's file, size, timing, trim and volume",
    ),
    edit(
        "set_video",
        "id: number, start: number (optional), trim_in: number (optional), trim_out: number (optional), volume: number (optional)",
        "Move a video layer to a start frame, trim it (seconds of the clip) or set its volume (0 to 2). What is left out stays",
    ),
    query(
        "fonts",
        "",
        "The font families text can use: shipped and installed",
    ),
    edit("rename_layer", "id: number, name: string", "Rename a layer"),
    edit(
        "rename_bone",
        "layer: number, bone: number, name: string",
        "Rename a bone",
    ),
    edit(
        "set_layer_visible",
        "id: number, visible: boolean",
        "Show or hide a layer",
    ),
    edit(
        "set_layer_render",
        "id: number, render: boolean",
        "Leave a reference layer out of renders and exports, or put it back",
    ),
    edit(
        "set_layer_provenance",
        "id: number, provenance: object or null",
        "Record what made a layer's content",
    ),
    edit(
        "add_text_layer",
        "content: string, x: number, y: number",
        "Add a text layer, returns its id",
    ),
    edit(
        "set_text_content",
        "layer: number, content: string",
        "Replace the words",
    ),
    edit(
        "set_text_style",
        "layer: number, style: object",
        "Change a text layer's look: style may hold family, size, weight, tracking, line_height, width, wrap and color (#RRGGBB)",
    ),
    edit(
        "add_text_animator",
        "layer: number, preset: string",
        "Add a ready-made animator, returns its index",
    ),
    edit(
        "set_layer_composite",
        "layer: number, blend?: string, mask?: string, unmasked?: bool, clip?: bool, flatten?: bool",
        "Change how a layer is mixed with the others, returns whether it changed",
    ),
    edit(
        "remove_text_animator",
        "layer: number, index: number",
        "Remove a text animator",
    ),
    edit(
        "duplicate_text_animator",
        "layer: number, index: number",
        "Copy a text animator, returns the copy's index",
    ),
    edit(
        "set_text_animator_range",
        "layer: number, index: number, first: number, last: number",
        "Put a text animator's keys over frames first to last (moved, or stretched)",
    ),
    edit(
        "set_text_animator_interpolation",
        "layer: number, index: number, interp: value",
        "Change how every key of a text animator moves on, returns whether it changed",
    ),
    edit(
        "move_text_animator",
        "layer: number, index: number, by: number",
        "Move a text animator down the list (negative: up), returns its new index",
    ),
    query(
        "actions",
        "layer: number",
        "The actions and poses of a bone layer",
    ),
    edit(
        "save_pose",
        "layer: number, name: string (optional), frame: number (optional)",
        "Save the whole rig on a frame as a pose, returns its index",
    ),
    edit(
        "mirror_pose",
        "layer: number, index: number",
        "Make the left-for-right mirror of a pose, returns its index",
    ),
    edit(
        "insert_action",
        "layer: number, index: number, frame: number",
        "Put an action or pose into the timeline as keys, from a frame",
    ),
    query(
        "action_blocks",
        "layer: number",
        "The actions placed on the timeline as blocks",
    ),
    edit(
        "place_action_block",
        "layer: number, index: number, frame: number",
        "Put an action on the timeline as a block that can be moved and repeated, returns the block's index",
    ),
    edit(
        "set_action_block",
        "layer: number, block: number, start: number (optional), length: number (optional), lane: number (optional), speed: number (optional), ease_in: number (optional), ease_out: number (optional)",
        "Move, lengthen (which repeats the action), speed up or ease a block",
    ),
    edit(
        "remove_action_block",
        "layer: number, block: number",
        "Take a block off the timeline; its action stays",
    ),
    edit(
        "bake_action_block",
        "layer: number, block: number",
        "Turn a block into ordinary keys",
    ),
    edit(
        "set_action_length",
        "layer: number, index: number, length: number",
        "Set how many frames an action lasts, returns the length it has now",
    ),
    edit(
        "import_svg",
        "svg: string, name: string",
        "Import SVG text as layers; text elements become text layers",
    ),
    edit(
        "import_ora",
        "data: string (the .ora file, base64), name: string",
        "Import an OpenRaster file as a group of image layers; returns the group's id",
    ),
    query(
        "controllers",
        "layer: number, frame: number (optional)",
        "The master controllers of a bone layer with their values",
    ),
    edit(
        "add_controller",
        "layer: number, name: string, kind: \"slider\" or \"pad\"",
        "Add a master controller, returns its index",
    ),
    query(
        "curves",
        "layer: number",
        "The layer's keyed curves: channel (position, rotation, scale, opacity, order, bone:<id>, bonemove:<id>, bonestretch:<id>), component, and keys with frame, value (degrees for angles, percent for opacity) and interp",
    ),
    edit(
        "move_key",
        "layer: number, channel: string, component: number, frame: number, to_frame: number, value: number",
        "Move a key in time and set one curve's value there; returns the frame it landed on",
    ),
    edit(
        "set_key_interpolation",
        "layer: number, channel: string, frame: number, interp: \"smooth\" | \"linear\" | \"step\" | {\"ease\": \"ease_in\" | \"ease_out\" | \"ease_in_out\" | \"overshoot\" | \"bounce\" | \"elastic\"} | {\"bezier\": [x1, y1, x2, y2]} (fractions, as in CSS)",
        "Change how the curve leaves a key; returns whether it changed",
    ),
    edit(
        "bake_expression",
        "layer: number, channel: string, component: number, expression: string, first: number, last: number",
        "Work out an expression on every frame of a range and write the answers as keys of one curve; returns how many keys",
    ),
    edit(
        "retarget_action",
        "from: number (bone layer), action: number, to: number (bone layer)",
        "Copy an action to another rig by bone names, keeping each bone's turn from its rest angle; returns the new action's index",
    ),
    edit(
        "rename_controller",
        "layer: number, index: number, name: string",
        "Rename a master controller",
    ),
    edit(
        "remove_controller",
        "layer: number, index: number",
        "Remove a master controller",
    ),
    edit(
        "link_controller",
        "layer: number, controller: number, action: number, axis: \"x\" or \"y\", from: number, to: number",
        "Make a controller play an action as its value goes from one number to another",
    ),
    edit(
        "unlink_controller",
        "layer: number, controller: number, action: number",
        "Take away a controller's hold on an action, returns whether it had one",
    ),
    edit(
        "set_controller_value",
        "layer: number, controller: number, axis: \"x\" or \"y\", value: number (0 to 1), frame: number (optional)",
        "Set a controller value, keyed after frame 0",
    ),
    edit(
        "add_bone_layer",
        "name: string",
        "Add an empty bone layer, returns its id",
    ),
    edit(
        "add_bone",
        "layer: number, name: string, parent: number (optional), x, y, length: number",
        "Add a bone to a bone layer, returns its id",
    ),
    edit(
        "set_bone_angle",
        "layer: number, bone: number, degrees: number, frame: number (optional)",
        "Turn a bone relative to its parent, keyed after frame 0",
    ),
    edit(
        "set_bone_shape",
        "layer: number, bone: number, x, y, length, frame: number (each optional)",
        "Move a bone's joint or change its length: how it is built without a frame or on frame 0, keys on a later frame",
    ),
    edit(
        "bake_spring",
        "layer: number, bones: [number], preset: string (optional: hair, tail, cloth or ear), stiffness, damping, inertia, movement, gravity, wind: number (each optional), cycle: boolean (optional), floor: number (optional), colliders: [object] (optional, each: bone, radius), start, end: number (each optional)",
        "Make bones follow their keys on a spring, thrown by the body's motion, and bake the swing to keys. Call again to redo it after the motion changes",
    ),
    edit(
        "remove_spring",
        "layer: number, bones: [number]",
        "Take a baked swing off bones and bring their old keys back",
    ),
    edit(
        "set_bone_limits",
        "layer: number, bone: number, min, max: number (both optional, degrees)",
        "Limit how far a bone turns from its parent; leave both out to free it",
    ),
    edit(
        "set_bone_pinned",
        "layer: number, bone: number, pinned: boolean",
        "Pin a bone so that dragging the bones below it leaves it still",
    ),
    edit(
        "set_text_animator_value",
        "layer: number, index: number, property: string, value: number | [x, y] | \"#RRGGBB\", frame: number (optional)",
        "Set one value of a text animator (tracking, outline, position, ...), keyed after frame 0",
    ),
    edit(
        "set_text_path",
        "layer: number, shape_layer: number",
        "Run the text along another layer's first shape",
    ),
    edit("clear_text_path", "layer: number", "Set the text straight again"),
    edit(
        "set_text_path_offset",
        "layer: number, percent: number",
        "Where along its path the text starts",
    ),
    edit(
        "import_captions",
        "content: string, name: string (optional)",
        "Read SRT or WebVTT text into a layer of captions",
    ),
    query(
        "export_captions",
        "layer: number, format: \"srt\" or \"vtt\"",
        "A caption layer's captions as SRT or WebVTT text",
    ),
    edit(
        "restyle_captions",
        "layer: number",
        "Make the other captions in this caption's set look like it; returns how many changed",
    ),
    edit(
        "add_layer",
        "kind: \"vector\", \"group\" or \"switch\", name: string, parent: number (optional)",
        "Add an empty layer, returns its id",
    ),
    edit(
        "delete_layer",
        "id: number",
        "Delete a layer and what is inside it",
    ),
    edit(
        "set_document",
        "name: string (optional), width, height, fps, start, end: number (each optional)",
        "Change the project settings",
    ),
    edit(
        "set_layer_transform",
        "id: number, frame, x, y, rotation, scale_x, scale_y, opacity: number (each optional, rotation in degrees)",
        "Move, turn, scale or fade a layer, keyed after frame 0",
    ),
    query(
        "shapes",
        "layer: number",
        "The shapes of a vector layer back to front: index, name, box in the layer's space and colours",
    ),
    edit(
        "add_shape",
        "layer: number, shape: object (optional: kind, x, y, width, height, radius, fill, stroke, stroke_width), shapes: [object] (optional, several of them)",
        "Draw a rectangle or an ellipse (shape) and return its index, or several in one call (shapes) and return their indices",
    ),
    edit(
        "set_shape",
        "layer: number, index: number, change: object (any of name, fill, stroke (a colour or \"none\"), stroke_width, x, y, width, height, path as SVG path data), frame: number (optional)",
        "Change a drawn shape: its colours (keyed after frame 0), name, outline, or the box it fills",
    ),
    edit(
        "remove_shapes",
        "layer: number, shapes: [number]",
        "Delete shapes by index; later shapes move down. Returns how many went",
    ),
    edit(
        "remove_bone",
        "layer: number, bone: number",
        "Delete a bone; its children join its parent and artwork bound to it is let go",
    ),
    edit(
        "set_bone_parent",
        "layer: number, bone: number, parent: number (optional)",
        "Hang a bone from another, or make it a root without parent; it stays where it is. Returns whether it changed",
    ),
    edit(
        "set_layer_pivot",
        "id: number, x: number, y: number",
        "Set the point a layer turns and scales about, in the layer's own space, without moving the artwork. Returns whether it stays put on every frame",
    ),
    edit(
        "set_loop",
        "channel: string, mode: \"off\", \"absolute\" or \"relative\", layer: number (optional)",
        "What a property does after its last key: absolute repeats the keys, relative repeats them adding the change each round. channel is as in curves; the camera without layer (position, zoom, roll). Returns whether it changed",
    ),
    edit(
        "reach",
        "layer: number, bone: number, x: number, y: number, frame: number (optional)",
        "Put a bone's tip at a canvas point by turning it and the bones above, up to a pinned or branching bone (a shin's tip is the ankle, a forearm's the wrist). Keys every bone it turns; returns where the tip got to and how far off",
    ),
    edit(
        "set_gradient",
        "layer: number, index: number, gradient: object (kind linear or radial, stops as a list of {at: 0 to 1, color}, angle in degrees with 90 top to bottom, or start and end as [x, y] fractions of the shape's box)",
        "Fill a shape with a gradient in place of its colour",
    ),
    edit(
        "remove_gradient",
        "layer: number, index: number",
        "Take a shape's gradient off, leaving one colour; returns whether it had one",
    ),
    edit(
        "offset_shape",
        "layer: number, index: number, distance: number",
        "Add an offset outline beside a shape: outside it, or inside when distance is negative; returns the new shape's index",
    ),
    query(
        "palette",
        "",
        "The colours the artwork uses, most used first, as hex codes with how many paints show each",
    ),
    edit(
        "replace_colour",
        "from: string, to: string",
        "Replace one colour with another everywhere it is used; returns how many paints changed",
    ),
    edit(
        "add_raster_layer",
        "name: string",
        "Add an empty raster layer (to paint pixels on); returns its id",
    ),
    edit(
        "paint",
        "layer: number, points: [[x, y]], color: string (optional), size: number (optional), hardness: number (optional), flow: number (optional), erase: boolean (optional), spacing: number (optional), smudge: number (optional)",
        "Paint round dabs along the points on a raster layer, or rub them out with erase; returns how many tiles changed",
    ),
    edit(
        "fill",
        "layer: number, x: number, y: number, color: string, tolerance: number (optional, 0 to 1, default 0.1), gap: number (optional, 0 to 8 pixels, default 0)",
        "Paint Bucket on a raster layer: fill the area joined to the point up to the lines around it and the page edge; returns how many pixels changed",
    ),
    edit(
        "clean_up_lines",
        "layer: number, shapes: [number] (optional), tolerance: number (optional)",
        "Refit rough lines with the fewest smooth curves within the tolerance; returns the shapes refitted and skipped and the points before and after",
    ),
    edit(
        "suggest_inbetween",
        "layer: number",
        "Add a drawing between the shown one and the next on a frame-by-frame layer, blended along arcs; returns the frame and what was blended, held and left out",
    ),
    edit(
        "auto_rig",
        "layers: [number], view: \"front\" | \"side\" (optional)",
        "Build a skeleton from the names and places of layers and bind them to it in a new bone layer. A side view (limbs named near and far, or stacked) gets hips, spine, feet and knees that bend forward; view says which instead of guessing. Returns the layer, bones, layers bound, names left out, view, facing and notes",
    ),
    edit(
        "add_path",
        "layer: number, path: object (d: SVG path data, name, fill, stroke, stroke_width)",
        "Draw a path of lines and curves in the layer's space, returns its index",
    ),
    edit(
        "move_layer",
        "id: number, target: number, place: \"above\" | \"below\" | \"into\"",
        "Change the stacking order: put a layer directly in front of (above) or behind (below) another, or inside a group",
    ),
    edit(
        "set_layer_keys",
        "id: number, keys: [object] (each: frame, any of x, y, rotation, scale_x, scale_y, opacity, and interp as in set_key_interpolation)",
        "Set many keys of a layer's transform in one call, returns how many. Use it for any movement with more than one key",
    ),
    edit(
        "set_bone_keys",
        "layer: number, keys: [object] (each: bone, degrees, frame, and interp as in set_key_interpolation)",
        "Set many bone angles over many frames in one call, returns how many. Use it for a pose or a whole walk",
    ),
    edit(
        "bind_layer",
        "id: number, bone: number (optional)",
        "Attach artwork inside a bone layer to one bone, or without a bone to the bones around each point, so it bends smoothly",
    ),
    query(
        "camera",
        "frame: number (optional)",
        "The camera on a frame: x, y (offset from the middle of the canvas), zoom, roll in degrees, and the frames with keys",
    ),
    edit(
        "set_camera_keys",
        "keys: [object] (each: frame, any of x, y, zoom, roll in degrees, and interp as in set_key_interpolation)",
        "Key the camera. zoom 1 sees the whole canvas, 2 half of it; returns how many keys",
    ),
    edit(
        "set_switch_keys",
        "layer: number, keys: [object] (each: frame, show: the name of a child layer)",
        "Choose which child a switch layer shows from each frame on: mouths, hands, legs",
    ),
    edit(
        "add_mouth_set",
        "set: string",
        "Insert a switch of nine drawn mouth shapes named for lip sync; read the mouths guide for the set names. Returns its id",
    ),
    edit(
        "flip_layer",
        "id: number, axis: \"horizontal\" or \"vertical\", frame: number (optional)",
        "Mirror a layer, group, rig or switch about its own middle; on a later frame it turns there. Returns whether it flipped",
    ),
    edit(
        "clear_keys",
        "from: number, to: number, layer: number (optional)",
        "Delete the keys on those frames from one layer and what is inside it, or from the whole project and camera without layer. Returns how many",
    ),
    edit(
        "lip_sync",
        "layer: number, cues: [object] (optional, each: time in seconds, shape A to H or X as in the mouths guide), audio: number (optional), start: number (optional)",
        "Key a switch of mouth shapes from cues, or from how loud a sound layer is (rough); returns how many cues had no mouth",
    ),
    query("styles", "", "The styles saved with the project"),
    edit(
        "apply_style",
        "layer: number, style: string, index: number (optional)",
        "Give a vector layer's shapes, or one of them, a saved style; returns how many changed",
    ),
    edit(
        "delete_keys",
        "frames: [number], layer: number (optional), channel: string (optional)",
        "Delete the keys on those frames of a layer (the camera without layer), in one property (as in curves; position, zoom or roll for the camera) or all; returns how many went",
    ),
    edit(
        "walk",
        "layer: number (optional), start: number (optional), end: number (optional), cycle: number (optional), stride: number (optional), in_place: boolean (optional)",
        "Key a whole walk on a rig, finding bones by name: planted feet, arms, body, cloth, and the rig moving forward. cycle is frames for two steps, stride the ground covered in them as a part of the leg length (1.12). Use this instead of keying a walk by hand",
    ),
    edit(
        "run",
        "layer: number (optional), start: number (optional), end: number (optional), cycle: number (optional), stride: number (optional), in_place: boolean (optional)",
        "Key a whole run on a rig: wind-up, planted strides with both feet off the ground between them, and a stop (or a loop with in_place). cycle is frames for two steps, stride the ground covered in them as a part of the leg length (2.1)",
    ),
    edit(
        "jump",
        "layer: number (optional), start: number (optional), height: number (optional)",
        "Key a jump on the spot: crouch, stretched take off, tucked legs, squashed landing. height is a part of the leg length (0.3)",
    ),
    edit(
        "idle",
        "layer: number (optional), start: number (optional), end: number (optional), breath: number (optional, seconds)",
        "Key standing still but alive, as a loop: breathing and weight shifting over planted feet",
    ),
    edit(
        "talk_gesture",
        "layer: number (optional), start: number (optional), beats: number (optional), side: \"left\" or \"right\" (optional)",
        "Key a hand gesture for a speaking character that marks beats points (side is left or right of the screen)",
    ),
    edit(
        "wave",
        "layer: number (optional), start: number (optional), swings: number (optional), side: \"left\" or \"right\" (optional)",
        "Key a wave with one arm (side is left or right of the screen)",
    ),
    edit(
        "blink",
        "layer: number (optional), start: number (optional), end: number (optional), every: number (optional, seconds)",
        "Key blinks: a switch child named closed, or layers named eye",
    ),
    edit(
        "bounce",
        "layer: number, start: number (optional), height: number (optional), bounces: number (optional)",
        "Key a layer hopping where it is, with squash and stretch",
    ),
    edit(
        "camera_move",
        "kind: \"push_in\", \"pull_out\", \"pan_left\", \"pan_right\" or \"frame_layer\", layer: number (optional), start: number (optional), end: number (optional)",
        "Key a camera move from where the camera is",
    ),
    edit("undo", "", "Undo the last step; returns whether anything changed"),
    edit(
        "redo",
        "",
        "Redo the last undone step; returns whether anything changed",
    ),
];

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidArgument, message)
}

/// The parameter names a method's list holds. A name is what starts a part of
/// the list: `"x, y: number (each optional)"` holds `x` and `y`.
fn param_names(params: &str) -> Vec<&str> {
    let (mut depth, mut quoted, mut escaped, mut start) = (0i32, false, false, 0);
    let mut parts = Vec::new();
    for (i, c) in params.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            '[' | '{' | '(' if !quoted => depth += 1,
            ']' | '}' | ')' if !quoted => depth -= 1,
            ',' if !quoted && depth == 0 => {
                parts.push(&params[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&params[start..]);
    let mut names = Vec::new();
    for part in parts {
        let part = part.trim();
        let end = part
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(part.len());
        let (name, after) = part.split_at(end);
        let after = after.trim_start_matches('?').trim_start();
        // `"pan_left" or "frame_layer"` carries no name of its own
        if !name.is_empty() && (after.is_empty() || after.starts_with([':', '('])) {
            names.push(name);
        }
    }
    names
}

/// Refuse a parameter the method does not take, so a misspelt one is never
/// silently left out. Hosts that answer their own methods (`render_frame`)
/// call this too.
pub fn check_params(method: &str, params: &Value) -> Result<(), ApiError> {
    let Some(table) = METHODS.iter().chain(HOST_METHODS).find(|m| m.name == method) else {
        return Ok(());
    };
    let takes = param_names(table.params);
    let Some(given) = params.as_object() else {
        return Ok(());
    };
    for key in given.keys() {
        if !takes.contains(&key.as_str()) {
            let takes = if takes.is_empty() {
                "nothing".to_owned()
            } else {
                takes.join(", ")
            };
            return Err(bad(format!(
                "\"{method}\" has no parameter \"{key}\": it takes {takes}"
            )));
        }
    }
    // a transform key is read loosely, so its names are checked here
    if method == "set_layer_keys"
        && let Some(keys) = given.get("keys").and_then(Value::as_array)
    {
        const KEY: [&str; 8] = [
            "frame", "x", "y", "rotation", "scale_x", "scale_y", "opacity", "interp",
        ];
        for key in keys.iter().filter_map(Value::as_object) {
            if let Some(name) = key.keys().find(|k| !KEY.contains(&k.as_str())) {
                return Err(bad(format!(
                    "a key has no \"{name}\": it takes {}",
                    KEY.join(", ")
                )));
            }
        }
    }
    Ok(())
}

/// Pull parameter `key` out of the params object as a `T`.
fn param<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Result<T, ApiError> {
    let value = params
        .get(key)
        .ok_or_else(|| bad(format!("missing parameter \"{key}\"")))?;
    serde_json::from_value(value.clone()).map_err(|e| bad(format!("parameter \"{key}\": {e}")))
}

/// A parameter that may be left out (or null).
fn optional<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Result<Option<T>, ApiError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => param(params, key).map(Some),
    }
}

fn json_of<T: serde::Serialize>(value: T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|e| bad(format!("the answer could not be written: {e}")))
}

/// Run one call. `params` is a JSON object (or `null` for none).
pub fn call(api: &mut Api<'_>, method: &str, params: &Value) -> Result<Value, ApiError> {
    if !(params.is_object() || params.is_null()) {
        return Err(bad("params must be an object"));
    }
    check_params(method, params)?;
    match method {
        "api.version" => Ok(json!(crate::API_VERSION)),
        "api.methods" => Ok(Value::Array(
            METHODS
                .iter()
                .chain(HOST_METHODS)
                .map(|m| json!({"name": m.name, "params": m.params, "edits": m.edits, "permission": m.permission().as_str(), "about": m.about}))
                .collect(),
        )),
        "document" => json_of(api.document()),
        "layers" => json_of(api.layers()),
        "layer" => json_of(api.layer(param(params, "id")?)?),
        "audio" => json_of(api.audio(param(params, "id")?)?),
        "set_audio" => json_of(api.set_audio(
            param(params, "id")?,
            optional(params, "start")?,
            optional(params, "volume")?,
        )?),
        "video" => json_of(api.video(param(params, "id")?)?),
        "set_video" => json_of(api.set_video(
            param(params, "id")?,
            optional(params, "start")?,
            optional(params, "trim_in")?,
            optional(params, "trim_out")?,
            optional(params, "volume")?,
        )?),
        "bones" => json_of(api.bones_at(param(params, "layer")?, optional(params, "frame")?)?),
        "measure_motion" => json_of(api.measure_motion(
            param(params, "layer")?,
            optional(params, "start")?,
            optional(params, "end")?,
            optional(params, "step")?,
            optional(params, "bones")?,
            optional(params, "ground")?,
        )?),
        "camera" => json_of(api.camera(optional(params, "frame")?)?),
        "set_camera_keys" => json_of(api.set_camera_keys(param(params, "keys")?)?),
        "set_switch_keys" => {
            json_of(api.set_switch_keys(param(params, "layer")?, param(params, "keys")?)?)
        }
        "add_mouth_set" => json_of(api.add_mouth_set(&param::<String>(params, "set")?)?),
        "flip_layer" => json_of(api.flip_layer(
            param(params, "id")?,
            &param::<String>(params, "axis")?,
            optional(params, "frame")?,
        )?),
        "clear_keys" => json_of(api.clear_keys(
            optional(params, "layer")?,
            param(params, "from")?,
            param(params, "to")?,
        )?),
        "lip_sync" => json_of(api.lip_sync(
            param(params, "layer")?,
            optional(params, "audio")?,
            optional(params, "cues")?,
            optional(params, "start")?,
        )?),
        "styles" => json_of(api.styles()),
        "apply_style" => json_of(api.apply_style(
            param(params, "layer")?,
            &param::<String>(params, "style")?,
            optional(params, "index")?,
        )?),
        "delete_keys" => json_of(api.delete_keys(
            optional(params, "layer")?,
            optional::<String>(params, "channel")?.as_deref(),
            param(params, "frames")?,
        )?),
        "walk" => json_of(api.walk(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "end")?,
            optional(params, "cycle")?,
            optional(params, "stride")?,
            optional::<bool>(params, "in_place")?.unwrap_or(false),
        )?),
        "run" => json_of(api.run_cycle(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "end")?,
            optional(params, "cycle")?,
            optional(params, "stride")?,
            optional::<bool>(params, "in_place")?.unwrap_or(false),
        )?),
        "jump" => json_of(api.jump(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "height")?,
        )?),
        "idle" => json_of(api.idle(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "end")?,
            optional(params, "breath")?,
        )?),
        "talk_gesture" => json_of(api.talk_gesture(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "beats")?,
            optional::<String>(params, "side")?.as_deref(),
        )?),
        "wave" => json_of(api.wave(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "swings")?,
            optional::<String>(params, "side")?.as_deref(),
        )?),
        "blink" => json_of(api.blink(
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "end")?,
            optional(params, "every")?,
        )?),
        "bounce" => json_of(api.bounce(
            param(params, "layer")?,
            optional(params, "start")?,
            optional(params, "height")?,
            optional(params, "bounces")?,
        )?),
        "camera_move" => json_of(api.camera_move(
            &param::<String>(params, "kind")?,
            optional(params, "layer")?,
            optional(params, "start")?,
            optional(params, "end")?,
        )?),
        "text" => json_of(api.text(param(params, "layer")?)?),
        "fonts" => json_of(api.fonts()),
        "rename_layer" => {
            api.rename_layer(param(params, "id")?, &param::<String>(params, "name")?)?;
            Ok(Value::Null)
        }
        "rename_bone" => {
            api.rename_bone(
                param(params, "layer")?,
                param(params, "bone")?,
                &param::<String>(params, "name")?,
            )?;
            Ok(Value::Null)
        }
        "set_layer_visible" => {
            api.set_layer_visible(param(params, "id")?, param(params, "visible")?)?;
            Ok(Value::Null)
        }
        "set_layer_render" => {
            api.set_layer_render(param(params, "id")?, param(params, "render")?)?;
            Ok(Value::Null)
        }
        "set_layer_provenance" => {
            api.set_layer_provenance(param(params, "id")?, param(params, "provenance")?)?;
            Ok(Value::Null)
        }
        "add_text_layer" => json_of(api.add_text_layer(
            &param::<String>(params, "content")?,
            param(params, "x")?,
            param(params, "y")?,
        )?),
        "set_text_content" => {
            api.set_text_content(param(params, "layer")?, &param::<String>(params, "content")?)?;
            Ok(Value::Null)
        }
        "set_text_style" => {
            api.set_text_style(param(params, "layer")?, param::<TextStyle>(params, "style")?)?;
            Ok(Value::Null)
        }
        "add_text_animator" => {
            json_of(api.add_text_animator(param(params, "layer")?, &param::<String>(params, "preset")?)?)
        }
        "set_layer_composite" => {
            let change = crate::CompositeChange {
                blend: optional(params, "blend")?,
                mask: optional(params, "mask")?,
                unmasked: optional(params, "unmasked")?,
                clip: optional(params, "clip")?,
                flatten: optional(params, "flatten")?,
            };
            json_of(api.set_layer_composite(param(params, "layer")?, change)?)
        }
        "remove_text_animator" => {
            api.remove_text_animator(param(params, "layer")?, param(params, "index")?)?;
            Ok(Value::Null)
        }
        "duplicate_text_animator" => {
            json_of(api.duplicate_text_animator(param(params, "layer")?, param(params, "index")?)?)
        }
        "set_text_animator_range" => {
            api.set_text_animator_range(
                param(params, "layer")?,
                param(params, "index")?,
                param(params, "first")?,
                param(params, "last")?,
            )?;
            Ok(Value::Null)
        }
        "set_text_animator_interpolation" => json_of(api.set_text_animator_interpolation(
            param(params, "layer")?,
            param(params, "index")?,
            param(params, "interp")?,
        )?),
        "move_text_animator" => json_of(api.move_text_animator(
            param(params, "layer")?,
            param(params, "index")?,
            param(params, "by")?,
        )?),
        "actions" => json_of(api.actions(param(params, "layer")?)?),
        "save_pose" => {
            let name: Option<String> = params
                .get("name")
                .filter(|n| !n.is_null())
                .map(|_| param(params, "name"))
                .transpose()?;
            let frame = params
                .get("frame")
                .filter(|f| !f.is_null())
                .map(|_| param(params, "frame"))
                .transpose()?;
            json_of(api.save_pose(param(params, "layer")?, name.as_deref(), frame)?)
        }
        "mirror_pose" => json_of(api.mirror_pose(param(params, "layer")?, param(params, "index")?)?),
        "insert_action" => {
            api.insert_action(
                param(params, "layer")?,
                param(params, "index")?,
                param(params, "frame")?,
            )?;
            Ok(Value::Null)
        }
        "action_blocks" => json_of(api.action_blocks(param(params, "layer")?)?),
        "place_action_block" => json_of(api.place_action_block(
            param(params, "layer")?,
            param(params, "index")?,
            param(params, "frame")?,
        )?),
        "set_action_block" => {
            let change = crate::ActionBlockChange {
                start: optional(params, "start")?,
                length: optional(params, "length")?,
                lane: optional(params, "lane")?,
                speed: optional(params, "speed")?,
                ease_in: optional(params, "ease_in")?,
                ease_out: optional(params, "ease_out")?,
            };
            api.set_action_block(param(params, "layer")?, param(params, "block")?, change)?;
            Ok(Value::Null)
        }
        "remove_action_block" => {
            api.remove_action_block(param(params, "layer")?, param(params, "block")?)?;
            Ok(Value::Null)
        }
        "bake_action_block" => {
            api.bake_action_block(param(params, "layer")?, param(params, "block")?)?;
            Ok(Value::Null)
        }
        "set_action_length" => json_of(api.set_action_length(
            param(params, "layer")?,
            param(params, "index")?,
            param(params, "length")?,
        )?),
        "import_svg" => json_of(api.import_svg(
            &param::<String>(params, "svg")?,
            &param::<String>(params, "name")?,
        )?),
        "import_ora" => json_of(api.import_ora(
            &param::<String>(params, "name")?,
            &base64_decode(&param::<String>(params, "data")?)?,
        )?),
        "controllers" => {
            let frame = params
                .get("frame")
                .filter(|f| !f.is_null())
                .map(|_| param(params, "frame"))
                .transpose()?;
            json_of(api.controllers(param(params, "layer")?, frame)?)
        }
        "add_controller" => json_of(api.add_controller(
            param(params, "layer")?,
            &param::<String>(params, "name")?,
            &param::<String>(params, "kind")?,
        )?),
        "curves" => json_of(api.curves(param(params, "layer")?)?),
        "move_key" => json_of(api.move_key(
            param(params, "layer")?,
            &param::<String>(params, "channel")?,
            param(params, "component")?,
            param(params, "frame")?,
            param(params, "to_frame")?,
            param(params, "value")?,
        )?),
        "set_key_interpolation" => json_of(api.set_key_interpolation(
            param(params, "layer")?,
            &param::<String>(params, "channel")?,
            param(params, "frame")?,
            param(params, "interp")?,
        )?),
        "bake_expression" => json_of(api.bake_expression(
            param(params, "layer")?,
            &param::<String>(params, "channel")?,
            param(params, "component")?,
            &param::<String>(params, "expression")?,
            param(params, "first")?,
            param(params, "last")?,
        )?),
        "retarget_action" => json_of(api.retarget_action(
            param(params, "from")?,
            param(params, "action")?,
            param(params, "to")?,
        )?),
        "rename_controller" => {
            api.rename_controller(
                param(params, "layer")?,
                param(params, "index")?,
                &param::<String>(params, "name")?,
            )?;
            Ok(Value::Null)
        }
        "remove_controller" => {
            api.remove_controller(param(params, "layer")?, param(params, "index")?)?;
            Ok(Value::Null)
        }
        "link_controller" => {
            api.link_controller(
                param(params, "layer")?,
                param(params, "controller")?,
                param(params, "action")?,
                &param::<String>(params, "axis")?,
                param(params, "from")?,
                param(params, "to")?,
            )?;
            Ok(Value::Null)
        }
        "unlink_controller" => json_of(api.unlink_controller(
            param(params, "layer")?,
            param(params, "controller")?,
            param(params, "action")?,
        )?),
        "set_controller_value" => {
            let frame = params
                .get("frame")
                .filter(|f| !f.is_null())
                .map(|_| param(params, "frame"))
                .transpose()?;
            api.set_controller_value(
                param(params, "layer")?,
                param(params, "controller")?,
                &param::<String>(params, "axis")?,
                param(params, "value")?,
                frame,
            )?;
            Ok(Value::Null)
        }
        "add_bone_layer" => json_of(api.add_bone_layer(&param::<String>(params, "name")?)?),
        "add_bone" => {
            let parent = params
                .get("parent")
                .filter(|p| !p.is_null())
                .map(|_| param(params, "parent"))
                .transpose()?;
            json_of(api.add_bone(
                param(params, "layer")?,
                &param::<String>(params, "name")?,
                parent,
                param(params, "x")?,
                param(params, "y")?,
                param(params, "length")?,
            )?)
        }
        "set_bone_angle" => {
            let frame = params
                .get("frame")
                .filter(|f| !f.is_null())
                .map(|_| param(params, "frame"))
                .transpose()?;
            api.set_bone_angle(
                param(params, "layer")?,
                param(params, "bone")?,
                param(params, "degrees")?,
                frame,
            )?;
            Ok(Value::Null)
        }
        "set_bone_shape" => {
            let value = |key: &str| -> Result<Option<f32>, ApiError> {
                params
                    .get(key)
                    .filter(|v| !v.is_null())
                    .map(|_| param(params, key))
                    .transpose()
            };
            api.set_bone_shape(
                param(params, "layer")?,
                param(params, "bone")?,
                value("x")?,
                value("y")?,
                value("length")?,
                optional(params, "frame")?,
            )?;
            Ok(Value::Null)
        }
        "remove_spring" => {
            let bones: Vec<u32> = param(params, "bones")?;
            json_of(api.remove_spring(param(params, "layer")?, &bones)?)
        }
        "springs" => json_of(api.springs(param(params, "layer")?)?),
        "set_bone_limits" => {
            api.set_bone_limits(
                param(params, "layer")?,
                param(params, "bone")?,
                optional(params, "min")?,
                optional(params, "max")?,
            )?;
            Ok(Value::Null)
        }
        "set_bone_pinned" => {
            api.set_bone_pinned(
                param(params, "layer")?,
                param(params, "bone")?,
                param(params, "pinned")?,
            )?;
            Ok(Value::Null)
        }
        "bake_spring" => {
            let optional = |key: &str| -> Result<Option<i32>, ApiError> {
                params
                    .get(key)
                    .filter(|v| !v.is_null())
                    .map(|_| param(params, key))
                    .transpose()
            };
            let bones: Vec<u32> = param(params, "bones")?;
            let settings: crate::SpringSettings =
                serde_json::from_value(params.clone()).map_err(|e| bad(format!("params: {e}")))?;
            json_of(api.bake_spring(
                param(params, "layer")?,
                &bones,
                settings,
                optional("start")?,
                optional("end")?,
            )?)
        }
        "set_text_animator_value" => {
            let frame = params
                .get("frame")
                .filter(|f| !f.is_null())
                .map(|_| param(params, "frame"))
                .transpose()?;
            api.set_text_animator_value(
                param(params, "layer")?,
                param(params, "index")?,
                &param::<String>(params, "property")?,
                param(params, "value")?,
                frame,
            )?;
            Ok(Value::Null)
        }
        "set_text_path" => {
            api.set_text_path(param(params, "layer")?, param(params, "shape_layer")?)?;
            Ok(Value::Null)
        }
        "clear_text_path" => {
            api.clear_text_path(param(params, "layer")?)?;
            Ok(Value::Null)
        }
        "set_text_path_offset" => {
            api.set_text_path_offset(param(params, "layer")?, param(params, "percent")?)?;
            Ok(Value::Null)
        }
        "import_captions" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            json_of(api.import_captions(&param::<String>(params, "content")?, name)?)
        }
        "export_captions" => {
            json_of(api.export_captions(param(params, "layer")?, &param::<String>(params, "format")?)?)
        }
        "restyle_captions" => json_of(api.restyle_captions(param(params, "layer")?)?),
        "add_layer" => json_of(
            api.add_layer(
                &param::<String>(params, "kind")?,
                &param::<String>(params, "name")?,
                params
                    .get("parent")
                    .filter(|p| !p.is_null())
                    .map(|_| param(params, "parent"))
                    .transpose()?,
            )?,
        ),
        "delete_layer" => {
            api.delete_layer(param(params, "id")?)?;
            Ok(Value::Null)
        }
        "set_document" => {
            api.set_document(
                serde_json::from_value(params.clone()).map_err(|e| bad(format!("params: {e}")))?,
            )?;
            Ok(Value::Null)
        }
        "set_layer_transform" => {
            let id = param(params, "id")?;
            let change = serde_json::from_value(params.clone()).map_err(|e| bad(format!("params: {e}")))?;
            api.set_layer_transform(id, change)?;
            Ok(Value::Null)
        }
        "add_shape" => {
            let layer = param(params, "layer")?;
            match (optional(params, "shape")?, optional(params, "shapes")?) {
                (Some(shape), None) => json_of(api.add_shape(layer, shape)?),
                (None, Some(shapes)) => json_of(api.add_shapes(layer, shapes)?),
                _ => Err(bad("give shape or shapes, one of them")),
            }
        }
        "shapes" => json_of(api.shapes(param(params, "layer")?)?),
        "guide" => json_of(api.guide(optional::<String>(params, "topic")?.as_deref())?),
        "set_shape" => {
            api.set_shape(
                param(params, "layer")?,
                param(params, "index")?,
                param(params, "change")?,
                optional(params, "frame")?,
            )?;
            Ok(Value::Null)
        }
        "remove_shapes" => json_of(api.remove_shapes(param(params, "layer")?, param(params, "shapes")?)?),
        "remove_bone" => {
            api.remove_bone(param(params, "layer")?, param(params, "bone")?)?;
            Ok(Value::Null)
        }
        "set_bone_parent" => json_of(api.set_bone_parent(
            param(params, "layer")?,
            param(params, "bone")?,
            optional(params, "parent")?,
        )?),
        "set_layer_pivot" => json_of(api.set_layer_pivot(
            param(params, "id")?,
            param(params, "x")?,
            param(params, "y")?,
        )?),
        "set_loop" => json_of(api.set_loop(
            optional(params, "layer")?,
            &param::<String>(params, "channel")?,
            &param::<String>(params, "mode")?,
        )?),
        "reach" => json_of(api.reach(
            param(params, "layer")?,
            param(params, "bone")?,
            param(params, "x")?,
            param(params, "y")?,
            optional(params, "frame")?,
        )?),
        "set_gradient" => {
            api.set_gradient(
                param(params, "layer")?,
                param(params, "index")?,
                param(params, "gradient")?,
            )?;
            Ok(Value::Null)
        }
        "remove_gradient" => json_of(api.remove_gradient(param(params, "layer")?, param(params, "index")?)?),
        "offset_shape" => json_of(api.offset_shape(
            param(params, "layer")?,
            param(params, "index")?,
            param(params, "distance")?,
        )?),
        "palette" => json_of(api.palette()),
        "replace_colour" => json_of(api.replace_colour(
            &param::<String>(params, "from")?,
            &param::<String>(params, "to")?,
        )?),
        "add_raster_layer" => json_of(api.add_raster_layer(&param::<String>(params, "name")?)?),
        "paint" => json_of(api.paint(
            param(params, "layer")?,
            param(params, "points")?,
            optional(params, "color")?,
            optional(params, "size")?,
            optional(params, "hardness")?,
            optional(params, "flow")?,
            optional::<bool>(params, "erase")?.unwrap_or(false),
            optional(params, "spacing")?,
            optional(params, "smudge")?,
        )?),
        "fill" => json_of(api.fill(
            param(params, "layer")?,
            param(params, "x")?,
            param(params, "y")?,
            param(params, "color")?,
            optional(params, "tolerance")?,
            optional(params, "gap")?,
        )?),
        "clean_up_lines" => json_of(api.clean_up_lines(
            param(params, "layer")?,
            optional(params, "shapes")?,
            optional(params, "tolerance")?,
        )?),
        "suggest_inbetween" => json_of(api.suggest_inbetween(param(params, "layer")?)?),
        "auto_rig" => {
            let view: Option<String> = optional(params, "view")?;
            json_of(api.auto_rig(param(params, "layers")?, view.as_deref())?)
        }
        "add_path" => json_of(api.add_path(param(params, "layer")?, param(params, "path")?)?),
        "move_layer" => {
            let place: String = param(params, "place")?;
            api.move_layer(param(params, "id")?, param(params, "target")?, &place)?;
            Ok(Value::Null)
        }
        "set_layer_keys" => json_of(api.set_layer_keys(param(params, "id")?, param(params, "keys")?)?),
        "set_bone_keys" => json_of(api.set_bone_keys(param(params, "layer")?, param(params, "keys")?)?),
        "bind_layer" => json_of(api.bind_layer(param(params, "id")?, optional(params, "bone")?)?),
        "undo" => json_of(api.undo()?),
        "redo" => json_of(api.redo()?),
        host if HOST_METHODS.iter().any(|m| m.name == host) => Err(ApiError::new(
            ErrorCode::InvalidArgument,
            format!("this host cannot run \"{host}\": only the Fanimate window can"),
        )),
        other => Err(ApiError::new(
            ErrorCode::NotFound,
            format!("there is no method \"{other}\""),
        )),
    }
}

/// JSON-RPC 2.0 error codes the protocol uses (the spec's own).
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// An error of the API's own that has no JSON-RPC code of its own (`not_found`, `playing`).
const SERVER_ERROR: i64 = -32000;

/// One line of the protocol, which is JSON-RPC 2.0 with one request or one
/// notification per line: `{"jsonrpc": "2.0", "id": 1, "method": "layers",
/// "params": {}}` in, `{"jsonrpc": "2.0", "id": 1, "result": ...}` or
/// `{"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": ...,
/// "data": {"code": "invalid_argument"}}}` out. The API's own stable code is
/// always in `error.data.code`. A request without an `id` is a notification:
/// it is run and nothing is answered (`None`). A line that is not a request
/// is answered with an error and a `null` id, and the host carries on.
/// (`"jsonrpc"` may be left out of a request; every answer has it.)
pub fn handle_line(api: &mut Api<'_>, line: &str) -> Option<String> {
    handle_line_as(api, line, Permissions::all())
}

/// [`handle_line`] for a client that has only the `permissions` given: a call
/// that needs another is answered `permission_denied` and does nothing.
pub fn handle_line_as(api: &mut Api<'_>, line: &str, permissions: Permissions) -> Option<String> {
    let request: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error(
                Value::Null,
                PARSE_ERROR,
                ErrorCode::InvalidArgument,
                &format!("not JSON: {e}"),
            ));
        }
    };
    let notification = request.is_object() && request.get("id").is_none();
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Some(error(
            id,
            INVALID_REQUEST,
            ErrorCode::InvalidArgument,
            "a request is an object with a \"method\" string",
        ));
    };
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let denied = required(method).filter(|p| !permissions.contains(*p));
    let answer = if let Some(needed) = denied {
        let e = ApiError::new(
            ErrorCode::PermissionDenied,
            format!(
                "\"{method}\" needs the \"{}\" permission ({})",
                needed.as_str(),
                needed.about()
            ),
        );
        failure(id, e)
    } else if METHODS.iter().chain(HOST_METHODS).any(|m| m.name == method) {
        match call(api, method, &params) {
            Ok(result) => reply(id, result),
            Err(e) => failure(id, e),
        }
    } else {
        error(
            id,
            METHOD_NOT_FOUND,
            ErrorCode::NotFound,
            &format!("there is no method \"{method}\""),
        )
    };
    (!notification).then_some(answer)
}

/// Decode standard base64 (padding optional, white space ignored), as a
/// binary file travels in a JSON request.
fn base64_decode(text: &str) -> Result<Vec<u8>, ApiError> {
    let bad = || ApiError::new(ErrorCode::InvalidArgument, "\"data\" is not base64");
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    let mut padding = 0;
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            _ => return Err(bad()),
        };
        // nothing may follow padding
        if padding > 0 {
            return Err(bad());
        }
        bits = bits << 6 | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    // a lone leftover character cannot be a byte, and padding is at most two
    if have >= 6 || padding > 2 {
        return Err(bad());
    }
    Ok(out)
}

/// A successful answer.
pub fn reply(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

/// A failed answer with JSON-RPC code `rpc_code` and the API's own code.
pub fn error(id: Value, rpc_code: i64, code: ErrorCode, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {
        "code": rpc_code, "message": message, "data": {"code": code.as_str()}}})
    .to_string()
}

/// A failed answer for an [`ApiError`].
pub fn failure(id: Value, e: ApiError) -> String {
    let rpc_code = match e.code {
        ErrorCode::InvalidArgument => INVALID_PARAMS,
        _ => SERVER_ERROR,
    };
    error(id, rpc_code, e.code, &e.message)
}
