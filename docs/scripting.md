# Scripting Fanimate

*Added in 0.4.0. The API is `0.1.0-unstable` until Fanimate 1.0.*

Fanimate can be driven by a program with no window: `fanimate-cli script` opens a project (or an empty one) and answers [JSON-RPC 2.0](https://www.jsonrpc.org/specification) requests, one per line, on standard input and output. A script in any language starts it as a child process, so nothing of the engine has to be linked into the script, and plugins and the Assistant use the same calls. Every call is one undo step, all or nothing, and is refused while the animation plays.

```
fanimate-cli script scene.fnm            # open a project; "save" writes it back
fanimate-cli script scene.fnm --save out.fnm
fanimate-cli script                      # an empty 1920 by 1080 project
```

## Over a local socket

`fanimate-cli serve [project.fnm] [--save out.fnm] [--port N]` offers the same calls on a socket, for a tool or plugin that connects to a Fanimate that is already running. It listens on `127.0.0.1` only (this computer) and prints one line of JSON: `{"host": "127.0.0.1", "port": 50123, "token": "...", "api_version": "..."}`. The token is 128 random bits made for this run. **The first request on a connection must be `auth`**: `{"jsonrpc": "2.0", "id": 0, "method": "auth", "params": {"token": "..."}}`; anything else, or a wrong token, is answered with the error code `unauthorized` and the connection is closed. After that the calls are the ones below. One connection is served at a time and all of them work on the one project, so what a client did is there for the next one; `quit` ends your connection and `shutdown` stops the host (save first). A line longer than 8 MB ends the connection with an error.

From Python: `host = fanimate.Host.connect(port, token)`.

## As MCP tools, for agents

`fanimate-cli mcp` serves the same calls as [Model Context Protocol](https://modelcontextprotocol.io) tools over standard input and output, so an agent such as Claude Code, Codex or Antigravity can drive Fanimate. Each method of the table below is a tool (its parameter list becomes the tool's JSON Schema, and the full text stays in its description); `save`, `quit`, `shutdown` and `auth` are not tools, and the calls only the window answers (`place_picture`, `inspect_attachment`, `list_assets`, `look_assets`, `place_asset`, `search_artwork`, `board`, `post_note`) are offered only to the agents the Assistant runs. `fanimate-cli mcp --app` works on the project open in the running window (the user switches on "Let other programs control Fanimate" first), and `fanimate-cli mcp project.fnm [--save out.fnm] [--permissions read,edit]` works on a file. A failed call comes back as a tool result with `isError` and the API's code (`not_found: ...`), so the model can correct itself. See [assistant.md](assistant.md).

## The protocol

A request is a JSON object on one line: `{"jsonrpc": "2.0", "id": 1, "method": "add_text_layer", "params": {"content": "Hello", "x": 100, "y": 80}}`. The answer is one line with the same `id`:

- success: `{"jsonrpc": "2.0", "id": 1, "result": 3}`
- failure: `{"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": "...", "data": {"code": "invalid_argument"}}}`

A request without an `id` is a notification: it runs and nothing is answered. A line that is not a valid request is answered with an error (`-32700` not JSON, `-32600` not a request, `-32601` no such method, `-32602` bad parameters) and the session goes on. `"jsonrpc"` may be left out of a request.

**Match on `error.data.code`**, not on the number or the message. These strings are part of the API: `not_found` (nothing has that id, or no such method), `invalid_argument`, `playing` (the animation is playing), `io_error` (a file could not be read or written), `unauthorized` (a socket connection that has not shown the token).

## Methods

`api.methods` returns the list below (name, parameters, whether it edits, a sentence), so a client can discover what a build offers.

| Method | Parameters | Result |
|---|---|---|
| `api.version` | | The API version, such as `"0.1.0-unstable"` |
| `api.methods` | | The method list |
| `document` | | Name, size, rate, frame range, layer count, `.fnm` format version |
| `layers` | | Every layer, depth first: `id`, `name`, `kind`, `parent`, `visible`, `locked`, `render`, `children`, `provenance` |
| `layer` | `id` | One layer |
| `bones` | `layer`, optional `frame` | The bones of a bone layer, by id: `name`, `parent`, `length`, the joint (`x`, `y`) and far end (`tip_x`, `tip_y`) in the bone layer's space, `rest_degrees` and `degrees` (from the parent, on the frame, or the playhead), `limits` (degrees, or `null`) and `pinned` |
| `measure_motion` | `layer` (a bone layer), optional `start`, `end`, `step`, `bones` (ids), `ground` (canvas y) | What is wrong with a movement and where its bones are. See [Looking at a movement](#looking-at-a-movement). Needs `read` |
| `text` | `layer` | A text layer's words, look, counts, animators and whether it is on a path |
| `fonts` | | `bundled` (shipped, the same everywhere) and `installed` (on this computer) font families a text can name; a project that names an installed font is set in the default font on a computer without it |
| `rename_layer` | `id`, `name` | |
| `rename_bone` | `layer`, `bone`, `name` | |
| `audio` | `id` | A sound layer's `start` frame, `volume` and `seconds` |
| `set_audio` | `id`, optional `start`, `volume` (0 to 2) | Moves or turns up a sound layer. What is left out stays |
| `set_layer_visible` | `id`, `visible` | |
| `set_layer_render` | `id`, `render` | `render` false keeps a reference layer on the canvas and leaves it out of renders and exports. |
| `set_layer_provenance` | `id`, `provenance` (object or `null`) | |
| `add_text_layer` | `content`, `x`, `y` | The new layer's id |
| `set_text_content` | `layer`, `content` | |
| `set_text_style` | `layer`, `style` (`family`, `size`, `weight`, `tracking`, `line_height`, `width`, `wrap`) | |
| `add_text_animator` | `layer`, `preset` (`fade_in`, `typewriter`, `rise_in`, `pop_in`, `wave`) | The animator's index |
| `set_layer_composite` | `layer`, optional `blend` (`normal`, `multiply`, `screen`, `add`), `mask` (`none`, `add`, `subtract`), `unmasked`, `clip`, `flatten` | How the layer is mixed with the others (see the file format's `composite`): a mask layer is not drawn and lets its group's other layers show only inside it (adding) or not (subtracting); `clip` shows the layer only where the layer below is drawn; `flatten` draws a group as one picture before it is faded. Fields left out stay as they are; returns whether anything changed. `layers` and `layer` report each layer's `composite` |
| `remove_text_animator` | `layer`, `index` | |
| `duplicate_text_animator` | `layer`, `index` | The copy's index (it sits just after the original, named "<name> copy") |
| `set_text_animator_range` | `layer`, `index`, `first`, `last` | Puts the animator's keys over frames `first` to `last` (its range stick on the timeline): moved when the span is unchanged, stretched when not. The rest pose keeps its keys. `text` reports each animator's `key_range` |
| `set_text_animator_interpolation` | `layer`, `index`, `interp` | As `set_key_interpolation`, for every key of the animator; returns whether it changed |
| `move_text_animator` | `layer`, `index`, `by` | Moves the animator down the list (negative: up); animators apply in list order. The new index |
| `set_text_animator_value` | `layer`, `index`, `property`, `value`, optional `frame` | Sets one value of an animator by the keying rule. Properties: `range_start`, `range_end`, `range_offset`, `position`, `anchor`, `rotation` (degrees), `scale`, `opacity`, `tracking`, `stroke_width` (numbers, or `[x, y]` for `position`, `anchor` and `scale`), `fill` and `stroke_color` (`"#RRGGBB"`) |
| `set_text_path` | `layer`, `shape_layer` | |
| `clear_text_path` | `layer` | |
| `set_text_path_offset` | `layer`, `percent` | |
| `add_layer` | `kind` (`vector`, `group`, `switch`), `name`, optional `parent` | The new layer's id |
| `delete_layer` | `id` | |
| `set_document` | any of `name`, `width`, `height`, `fps`, `start`, `end` | |
| `set_layer_transform` | `id`, optional `frame` (0, the rest pose, by default), `x`, `y`, `rotation` (degrees), `scale_x`, `scale_y`, `opacity` | On frame 0 the value changes; on a later frame a key is set and one is seeded on frame 0 |
| `add_shape` | `layer`, and `shape` (`kind` `rectangle` or `ellipse`, `x`, `y`, `width`, `height`, `radius`, `fill`, `stroke`, `stroke_width`; colours like `#e63946`) or `shapes` (a list of them) | The shape's index, or a list of indices. A list is one undo step, and none is drawn when one is wrong |
| `shapes` | `layer` (a vector layer) | Back to front: `index`, `name`, the box (`x`, `y`, `width`, `height`) in the layer's space, `fill`, `stroke`, `stroke_width` |
| `set_shape` | `layer`, `index`, `change` (any of `name`, `fill`, `stroke` (a colour or `"none"`), `stroke_width`, `x`, `y`, `width`, `height`, `path` as SVG path data), optional `frame` | Colours follow the keying rule; the rest is the same on every frame. A new `path` is refused on a shape with point keys or point by point binding |
| `remove_shapes` | `layer`, `shapes` (indices) | How many went; later shapes move down |
| `set_layer_pivot` | `id`, `x`, `y` (the layer's space) | Moves the pivot without moving the artwork; returns whether the layer stays put on every frame |
| `set_loop` | `channel` (as `curves` names it), `mode` (`off`, `absolute`, `relative`), optional `layer` (without it the camera's `position`, `zoom` or `roll`) | What the property does after its last key; returns whether it changed. A property with no keys is refused |
| `reach` | `layer` (a bone layer), `bone`, `x`, `y` (canvas pixels, the camera aside), optional `frame` (0) | Puts the bone's tip there by inverse kinematics, stopping at a pinned or branching bone and keeping limits. Keys every bone it turns. Returns where the tip got to (`x`, `y`), `off` and the `bones` turned |
| `remove_bone` | `layer`, `bone` | Its children join its parent; bound artwork is let go |
| `set_bone_parent` | `layer`, `bone`, optional `parent` (a root without it) | The bone stays where it is; returns whether it changed |
| `guide` | optional `topic` (`rigging`, `walk`, `run`, `check`) | A short guide to the job, or the list of guides. Needs `read` |
| `add_path` | `layer`, `path` (`d`: SVG path data in the layer's space, optional `name`, `fill`, `stroke`, `stroke_width`) | The shape's index |
| `move_layer` | `id`, `target`, `place` (`above`, `below` or `into`) | Puts a layer directly in front of or behind another, or on top inside a group, switch or bone layer, for the whole animation |
| `set_layer_keys` | `id`, `keys` (a list of up to 5000: each takes what `set_layer_transform` takes, and an optional `interp`) | Sets them all in one undo step, or none when one is wrong; returns how many |
| `bind_layer` | `id`, optional `bone` | Attaches the artwork in a layer (or in all of a group) to a bone of the bone layer around it, or without `bone` smoothly to the bones near each point; returns how many layers |
| `set_gradient` | `layer`, `index`, `gradient` (`kind` `linear` or `radial`; `stops`, a list of 2 to 32 `{at, color}` with `at` from 0 to 1; for a linear one `angle` in degrees, 0 left to right and 90 (the default) top to bottom; or `start` and `end`, `[x, y]` fractions of the shape's box, which are the centre and a point on the edge of a radial one) | Fills a shape with a gradient in place of its colour. It is the same on every frame; giving the shape a plain colour ends it |
| `remove_gradient` | `layer`, `index` | Leaves the shape in one colour; returns whether it had a gradient |
| `offset_shape` | `layer`, `index`, `distance` | Add an offset outline beside a shape: outside it, or inside when `distance` is negative; returns the new shape's index |
| `palette` | | The colours the artwork uses (fills, strokes, colour keys and the page), most used first: a list of `color` (`#RRGGBB`, or `#RRGGBBAA` when see-through) and `count` |
| `replace_colour` | `from`, `to` (`#RRGGBB` or `#RRGGBBAA`) | Replaces a colour with another everywhere it is used, in one undo step; returns how many paints changed (0 when the colour is not used or both are the same) |
| `add_raster_layer` | `name` | Adds an empty raster layer (a layer to paint pixels on, kept as 256 by 256 tiles); returns its id |
| `paint` | `layer`, `points` (`[[x, y], ...]` in document units), optional `color` (`#RRGGBB`, black), `size` (pixels, 12), `hardness` (0 to 1, 0.8), `flow` (0 to 1, 1), `erase`, `spacing` (0.05 to 1, 0.25: the distance between dabs as a fraction of the size), `smudge` (0 to 1, 0: drag the paint under the stroke along it instead of laying `color`) | Paints round dabs along the points on a raster layer, or rubs paint out; one undo step; returns how many tiles changed |
| `fill` | `layer`, `x`, `y` (document units), `color` (`#RRGGBB`), optional `tolerance` (0 to 1, 0.1), `gap` (0 to 8 pixels, 0) | Paint Bucket on a raster layer: fills the area joined to the point whose pixels look like the one there, stopping at the lines around it (a `gap` keeps it in across breaks up to twice that wide) and at the page edge, and covers a line's soft edge behind it; one undo step; returns how many pixels changed (0 when the point is off the page or already that colour) |
| `clean_up_lines` | `layer`, optional `shapes` (indices), optional `tolerance` (0.01 to 100, default 1.5) | Refits rough lines with the fewest smooth curves within the tolerance, keeping corners and a brush stroke's widths. Skips shapes with point keys, hidden edges or a skin, and shapes that would not get smaller. Returns `shapes`, `skipped`, `points_before`, `points_after`; marks the layer `line-clean-up` |
| `suggest_inbetween` | `layer` | Adds a drawing to a frame-by-frame layer between the one shown at the playhead and the next, blended along arcs (halfway at a drawing's own frame, else on the playhead's frame). Returns `frame`, `blended`, `held`, `left_out`; marks the layer `inbetween-assist` |
| `auto_rig` | `layers`, `view` (optional: `front` or `side`) | Builds a skeleton from the names (torso, head, arm, forearm, leg, shin, tail, with L, R, A, B, left or right) and places of layers, binds each layer to its bone and puts them in a new bone layer. Returns `layer`, `bones`, `bound`, `left_out` (layers whose names say no body part, which stay where they were), `view`, `facing` (`left` or `right` for a side view) and `notes`; marks the rig `auto-rig`. Without `view`, a character is read as side on when limbs are named near and far, or left and right limbs are stacked. A side view gets `hips`, `spine` and a foot bone on each leg, so a walk, run or jump bends the knees the right way |
| `actions` | `layer` | The bone layer's actions: `index`, `name`, `kind` (`action`, `pose`, `smart_bone`), `length` |
| `save_pose` | `layer`, optional `name`, `frame` | The pose's index: the whole rig on that frame (0 is the rest pose), kept as a one-frame action |
| `mirror_pose` | `layer`, `index` | The index of a new pose, the left-for-right mirror of the pose by the bones' names (`arm L` swaps with `arm R`) |
| `insert_action` | `layer`, `index`, `frame` | Puts an action or pose into the timeline from that frame as ordinary keys, keeping the rest pose. A pose's keys take the new-key interpolation |
| `action_blocks` | `layer` | The actions placed as blocks: `index`, `action`, `name`, `lane`, `start`, `length`, `speed`, `ease_in`, `ease_out` |
| `place_action_block` | `layer`, `index`, `frame` | The block's index. A block moves the rig without writing keys, so editing the action changes it. While it runs it wins over keys for the bones and points it moves. Poses and Smart Bone actions cannot be blocks |
| `set_action_block` | `layer`, `block`, optional `start`, `length`, `lane`, `speed`, `ease_in`, `ease_out` | A block longer than its action repeats it; where two move the same thing, the lower `lane` wins. Numbers out of range are held within it |
| `remove_action_block` | `layer`, `block` | Takes the block off the timeline; the action stays |
| `bake_action_block` | `layer`, `block` | Turns the block into ordinary keys that move as it did |
| `set_action_length` | `layer`, `index`, `length` | How many frames the action lasts, never shorter than its last key; returns the length it has now |
| `import_svg` | `svg` (the file's text), `name` | The new layer's id: each top-level group becomes a vector layer, shapes outside a group make layers where the file draws them, and each `<text>` becomes a text layer. Linear and radial gradient fills are kept; a gradient on an outline becomes one colour |
| `controllers` | `layer`, optional `frame` | The bone layer's master controllers: `index`, `name`, `kind` (`slider`, `pad`), `x`, `y` (0 to 1 on that frame), `links` |
| `add_controller` | `layer`, `name`, `kind` (`slider` or `pad`) | The controller's index |
| `rename_controller` | `layer`, `index`, `name` | |
| `retarget_action` | `from`, `action`, `to` | Copies an action of bone layer `from` onto bone layer `to` by bone names (case, spaces, dots and underscores do not matter), keeping each bone's turn from its own rest angle; bones with no match and shapes' point keys are left out; returns the new action's index in `to` |
| `curves` | `layer` | The layer's keyed curves, what the graph editor draws: `channel` (`position`, `rotation`, `scale`, `opacity`, `order`, `bone:<id>`, `bonemove:<id>` (how far a joint has moved, x and y) or `bonestretch:<id>` (percent of the built length)), `component` (0, or 0 and 1 for x and y), and `keys` of `frame`, `value` (degrees for angles, percent for opacity) and `interp` (as the file writes it) |
| `move_key` | `layer`, `channel`, `component`, `frame`, `to_frame`, `value` | Moves the key on `frame` to `to_frame` and sets that curve's value there; the key stays between its neighbours; returns the frame it landed on |
| `set_key_interpolation` | `layer`, `channel`, `frame`, `interp` | `"smooth"`, `"linear"`, `"step"`, `{"ease": "bounce"}` or `{"bezier": [x1, y1, x2, y2]}`, in fractions as CSS writes a curve (or in thousandths, as the file does); returns whether it changed |
| `remove_controller` | `layer`, `index` | |
| `link_controller` | `layer`, `controller`, `action`, `axis` (`x` or `y`), `from`, `to` | The controller plays the action as its value goes from `from` (action on its first frame) to `to` (its last); linking the same action and axis again replaces the link; Smart Bone actions cannot be linked |
| `unlink_controller` | `layer`, `controller`, `action` | Whether it had a link to take away |
| `set_controller_value` | `layer`, `controller`, `axis`, `value` (0 to 1), optional `frame` | By the keying rule: frame 0 is the rest pose |
| `add_bone_layer` | `name` | The new bone layer's id |
| `add_bone` | `layer`, `name`, optional `parent` (a bone id), `x`, `y`, `length` | The bone's id (ids never change when bones are moved or removed) |
| `set_bone_shape` | `layer`, `bone`, optional `x`, `y`, `length`, `frame` | The joint and length. Without a `frame`, or on frame 0, how the bone is built; on a later frame, keys that move and stretch it |
| `set_bone_angle` | `layer`, `bone`, `degrees`, optional `frame` | Keyed by the keying rule: frame 0 is the rest pose |
| `set_bone_keys` | `layer`, `keys` (a list of up to 5000: `bone`, `degrees`, optional `frame` and `interp`) | Sets them all in one undo step, or none when one is wrong; returns how many |
| `bake_spring` | `layer`, `bones` (ids), optional `preset` (`hair`, `tail`, `cloth`, `ear`), `stiffness`, `damping`, `inertia`, `movement`, `gravity`, `wind`, `cycle`, `floor` (canvas y), `colliders` (`[{"bone": id, "radius": n}]`), `start`, `end` | How many keys were written: the bones follow their keys on a spring, thrown by the turning and travel of what carries them, and the swing replaces their keys on every frame of the range. Calling it again starts from the keys they had before the first bake |
| `springs` | `layer` | The baked swings: bones, range, settings and `out_of_date` |
| `remove_spring` | `layer`, `bones` (ids) | How many bones got their old keys back |
| `set_bone_limits` | `layer`, `bone`, optional `min`, `max` (degrees; both or neither) | |
| `set_bone_pinned` | `layer`, `bone`, `pinned` | |
| `import_captions` | `content` (SRT or WebVTT text), optional `name` | `{layer, captions, skipped, cut_off}`: a switch layer with one text layer per caption, shown at its time |
| `export_captions` | `layer`, `format` (`"srt"` or `"vtt"`) | The captions as text |
| `bake_expression` | `layer`, `channel`, `component`, `expression`, `first`, `last` | Works the [expression](#expressions) out on every frame from `first` to `last` and writes the answers as one key a frame on that curve (`channel` as `curves` names it: `position`, `rotation`, `scale`, `opacity`, `order`, `bone:<id>`, `bonemove:<id>`, `bonestretch:<id>`; `component` 0 is the number or x, 1 is y). `value` in the expression is what the curve had, in the units `curves` reports. Returns how many keys. Nothing changes if any frame has no answer |
| `import_ora` | `data` (the `.ora` file, base64), `name` | Imports an OpenRaster file (Krita, MyPaint, GIMP) as a group of image layers, each with its place, opacity and visibility; blend modes other than normal are shown as normal. Returns the group's id |
| `restyle_captions` | `layer` (one caption's text layer) | How many other captions in its set changed to look like it (look, animators and place, not the words) |
| `undo`, `redo` | | Whether there was a step to undo or redo |
| `video` | `id` | A video layer: `source`, `width`, `height`, `pixels`, `fps`, `duration`, `trim_in`, `trim_out` (seconds), `start`, `last` (frames), `sound`, `volume` |
| `set_video` | `id`, optional `start`, `trim_in`, `trim_out`, `volume` (0 to 2) | Moves, trims or turns up a video layer and returns it. What is left out stays. Importing a file is done in the app (File > Import): no script call reads a video from disk (the Assistant can place one the person attached, with `place_video`) |
| `render_frame` | optional `frame`, `frames` (up to 12), `region` (`x`, `y`, `width`, `height` in canvas pixels), `size` (longest side, 1024, at most 2048), `onion`, `layers` (ids), `trails` (layer ids), `bones` (bone ids) | A picture of the project as an export would draw it: the playhead's frame, the frame named, several frames on one numbered sheet, or a part of the canvas enlarged. `frames`, `columns`, `width`, `height` and `image` (`mime`, and `data` as base64 PNG); an MCP client gets the picture as an image. Answered by the host, which needs a graphics adapter; needs `read`. See [Looking at a movement](#looking-at-a-movement) for `onion` and `trails` |
| `place_picture` | `attachment`, optional `name` | Puts a picture attached to the Assistant's conversation on the canvas as an image layer, at its full size. Returns `layer`. No `provenance`. Needs `edit` |
| `place_video` | `attachment`, optional `name` | Puts a video attached to the Assistant's conversation on the canvas as a video layer, starting on the current frame, once its working copy is made. Returns `layer`, or `preparing` when that takes over 90 seconds (the layer then appears by itself). No `provenance`. Needs `edit` |
| `inspect_attachment` | `attachment`, optional `from`, `to` (seconds), `frames`, `layer` | An attached video: a sheet of 12 numbered frames of that stretch, with `times`. An attached project: the frames drawn, or one layer and its bones. Needs `read` |
| `list_assets` | optional `path`, `query` | The chosen asset folders, what is in one, or names that match below it. Needs `files` |
| `look_assets` | `assets` (up to 12) | One numbered sheet of those files, with `order`. Needs `files` |
| `place_asset` | `asset`, optional `name` | Puts a PNG, JPEG or SVG from the asset folders on the canvas. Needs `files` |
| `search_artwork` | `query` | Public domain and CC0 pictures from Openverse, shown to the person to add; the model cannot add them. Needs `network` |
| `board` | none | The other chats on this project: state, note and the layers each holds |
| `post_note` | `note` | Leaves a short note for the other chats and the person, replacing the last one |
| `save` | optional `path` | Writes the project (this host only; needs the `save` permission) |
| `quit` | | Ends the session (this host only) |

The last six calls above `save` are answered only by the Fanimate window, for the Assistant and the agent it runs: they are about its conversation and the folders its user chose. Other hosts answer them with `invalid_argument`, and another program connected to the window gets `permission_denied`.

### Looking at a movement

A script or a model cannot watch the animation play, so two calls show it.

`measure_motion` answers `first`, `last`, `ground`, `faults`, `notes`, `frames` and `bones` (each with `id`, `name`, `joint` and `tip`, one `[x, y]` for each of `frames`). Positions are canvas pixels with every layer transform and Smart Bone in them, and without the camera. `faults` are sentences with frame numbers:

- a planted foot slipping (on a walk on the spot, planted feet may slide back together at one speed),
- a foot below the ground, or neither foot ever reaching it,
- a knee bending the wrong way, or snapping straight in one frame,
- a loop that does not close: going from `end` back to `start` is a bigger jump than any frame makes. It is not checked when the rig ends somewhere else than it starts.

The range is the project's unless `start` and `end` say otherwise (at most 600 frames). Every frame is checked. `step` only thins the positions, and by default at most about 24 frames come back. The ground is where the feet stand in the rest pose unless `ground` is given. Legs are found by name, as for the ready-made movements; feet and knees of a rig without them are not checked, and `notes` says so.

`render_frame` with `onion: true` lays 3 to 7 frames in one picture: earlier ones blue, later ones orange, the current one (`frame`, or the middle of `frames`) in its own colours. Without `frames` it takes two before and two after, three frames apart. `layers` names what is ghosted; without it, the animated layers are. What stays still is faded behind them.

`render_frame` with `trails: [layer ids]` draws the path of each layer's pivot, or of a bone layer's hips, head, hands and feet (`bones` picks others, by their tips), with a dot for every frame and numbers along it. It covers the frames given, or the whole project range when only one is. The answer's `trails` says which colour is which.

### Camera, switches, mouths, styles and keys

| Method | Parameters | Result |
|---|---|---|
| `camera` | optional `frame` | `x`, `y` (how far the middle of the picture is from the middle of the canvas), `zoom`, `roll` in degrees, and `keys` (frames) |
| `set_camera_keys` | `keys` (each: `frame`, any of `x`, `y`, `zoom`, `roll`, optional `interp`) | How many keys. Zoom 1 sees the whole canvas, 2 half of it |
| `set_switch_keys` | `layer`, `keys` (each: `frame`, `show` = a child layer's name) | How many keys. The switch shows that child from the frame on |
| `add_mouth_set` | `set` (a name from the `mouths` guide) | The new switch layer's id. Nine drawings named A to H and X |
| `flip_layer` | `id`, `axis` (`horizontal` or `vertical`), optional `frame` | Whether it flipped. On the first frame the whole animation is mirrored; later the layer turns on that frame |
| `clear_keys` | `from`, `to`, optional `layer` | How many keys went, from the layer and what is inside it, or from the whole project and camera. Frame 0 stays |
| `lip_sync` | `layer` (a switch of mouths named A to H and X, or MBP, etc, E, AI, O, U, FV, L, rest), `cues` (each: `time` in seconds, `shape`) or `audio` (a sound layer), optional `start` | How many cues had no mouth. With only `audio`, the mouth follows how loud the sound is, which is rough; the app's Lip Sync command reads the sounds with Rhubarb and is better |
| `styles` | | The project's saved styles: `name`, `line`, `width`, `fill`, `outline` |
| `apply_style` | `layer` (vector), `style` (a name), optional `index` | How many shapes took the style |
| `delete_keys` | `frames`, optional `layer` (the camera when left out), optional `channel` | How many keys went |
| `set_text_style` | `layer`, `style` | `style` may also hold `color` (`#RRGGBB` or `#RRGGBBAA`) |

### Ready-made movements

Each is one undo step and writes ordinary keys you can change. They answer with `first`, `last` and `notes` (what could not be done). The same commands are in the Animation menu under Add Movement and Camera Move.

| Method | Parameters | What it keys |
|---|---|---|
| `walk` | optional `layer`, `start`, `end`, `cycle` (frames for two steps, one second), `stride` (ground covered in them as a part of the leg length, 1.12), `in_place` | A walk from the playhead to the end of the project. Legs keep their planted feet still on the ground, knees bend forward, arms swing, loose cloth bones move, and the rig travels. A switch child named `walking` or `side` is shown while it walks. A walk that travels slows to a stop, settles with a small dip and ends in the rest pose; `in_place` makes a loop. A walk, run, jump or idle that follows another movement first brings the feet into place (about half a second): a foot on the ground stays where it is and the other steps |
| `run` | optional `layer`, `start`, `end`, `cycle` (frames for two steps, two thirds of a second), `stride` (ground covered in them as a part of the leg length, 2.1), `in_place` | A run from the playhead to the end of the project: a wind-up, strides with both feet off the ground between them, and a stop with the body carrying on for a moment. It needs `hips` and legs; the `walking` switch child is shown as for `walk`. `in_place` makes a loop of whole cycles |
| `jump` | optional `layer`, `start`, `height` (how high the feet go as a part of the leg length, 0.3) | A jump on the spot: crouch, stretched take off, tucked legs, squashed landing and settle. The hips move and bones stretch (`bone-motion@1`); the rig layer stays where it is |
| `idle` | optional `layer`, `start`, `end`, `breath` (seconds for one breath, 3) | Breathing and weight shifting from the playhead to the end of the project, as a loop. The ankles stay where they are. It needs `spine`; the weight shift also needs `hips` and legs |
| `talk_gesture` | optional `layer`, `start`, `beats` (3), `side` (`left` or `right` of the screen) | The arm comes up, marks each beat and goes back down. It needs `arm` and `forearm` bones |
| `wave` | optional `layer`, `start`, `swings`, `side` (`left` or `right` of the screen) | One arm lifts, the forearm swings, and the arm goes back. On a side view `right` (the default) is the near arm and `left` the far one |
| `blink` | optional `layer`, `start`, `end`, `every` (seconds, 3) | A switch of the eyes (its name, a layer it is in or a drawing names an eye) with a child named `closed` is switched, as is such a switch given as `layer`; otherwise layers named `eye` hide and one lid line shows, in a `closed eye` layer you can redraw |
| `bounce` | `layer`, optional `start`, `height`, `bounces` | Hops with squash and stretch about the bottom of the drawing |
| `camera_move` | `kind` (`push_in`, `pull_out`, `pan_left`, `pan_right`, `frame_layer`), optional `layer`, `start`, `end` | A smooth camera move from where the camera is |

A movement finds bones by their names, as `auto_rig` writes them: `thigh`, `shin`, `foot`, `toe`, `arm`, `forearm`, `hand`, with `L` or `R`, plus `hips`, `spine` and `head`. A rig without what a movement needs is refused with what is missing.

A call with a parameter the method does not take is refused (`invalid_argument`), naming the ones it does.

Layers, bones and other things are named by their ids, which never change when something is moved or reordered. Frames count from 1 and frame 0 is the rest pose, as everywhere else.

Packaging a project for someone else (the project with its videos, as a folder or zip) is not a script or assistant call. It writes files anywhere the user names, so it is only in the window (**File › Package Project…**) and in `fanimate-cli package`.

## Permissions and plugins

A host can limit what its client may do. There are five permissions:

| Permission | Lets the client |
|---|---|
| `read` | call every query (`layers`, `text`, `curves`, `fonts`, ...) |
| `edit` | call everything that changes the project, and `undo` and `redo` (also `shutdown`, which stops a shared host for everyone) |
| `save` | have the host write the project to disk (`save`) |
| `files` | read the asset folders the person chose (the window's calls) |
| `network` | search for artwork online (the window's calls) |

`files` and `network` only label calls the window answers for its own Assistant, which other clients are refused whatever they are granted.

`quit` (ending your own session) needs none. `api.methods` lists the permission each method needs. A call the client may not make is answered with the error code `permission_denied` and does nothing; asking for a method that does not exist is still `not_found`.

`fanimate-cli script` and `serve` give their client everything unless told otherwise, because whoever starts the host is the author of the script. `--permissions read,edit` gives it only those, and `--plugin plugin.json` gives it what a plugin's manifest asks for (use one or the other). From Python: `fanimate.Host(permissions=["read"])` or `fanimate.Host(plugin="plugin.json")`.

A plugin describes itself in `plugin.json` (at most 64 KB; fields this Fanimate does not know are ignored):

```json
{
  "name": "Title Maker",
  "version": "1.2.0",
  "api": "0.1",
  "description": "Makes lower thirds from a list of names",
  "entry": "main.py",
  "permissions": ["read", "edit"]
}
```

`name` (1 to 64 letters, digits, spaces, `-`, `_`, `.`), `version`, `api` (the API's major and minor version the plugin was written for: while the API is unstable a different minor version is refused) and `permissions` (a list, possibly empty) are required. `entry` is the file or command that starts the plugin, relative to its folder: it may not be absolute, hold a drive, or contain `..`. `fanimate-cli plugin check plugin.json` reads a manifest and says what it asks for, or what is wrong with it.

The manifest, the permission check and the plugin host that starts `entry` as a separate program are built: see [plugins.md](plugins.md) (`fanimate-cli plugin new | test | run | pack | install`). The app runs installed plugins from **Window > Plugins**, and asks you to grant a plugin its permissions first. A Node client is in `clients/node`.

## Expressions

`bake_expression` works a small expression out on every frame. There are no loops, no variables to set and no recursion, so it always finishes; every function is a pure function of its arguments, so the same frame gives the same number on every machine and in any order. A result that is not a finite number (a division by zero, a square root of a negative) is an error that names the frame, and nothing is written.

```
value + 12 * sin(frame / 4)         a wobble on top of what is keyed
100 - blink(frame, 7, 96, 4) * 100  opacity drops to 0 for 4 frames, once somewhere in each 96
clamp(noise(time * 2, 3), 0, 1)     a drifting number between 0 and 1
if(frame < 24, 0, 100)              a step
```

Everything is a number (a comparison gives 1 or 0, and anything but 0 is true). Operators, tightest first: `^` (to the right), unary `-` and `!`, `* / %` (a remainder is never negative), `+ -`, `< > <= >= == !=`, `&&`, `||`. An expression is at most 1,000 characters and 200 parts, and nests at most 24 deep. A bake covers at most 20,000 frames.

| Names | Meaning |
|---|---|
| `frame`, `time`, `fps` | the frame being worked out, its time in seconds from the first frame, and the frame rate |
| `start`, `end` | the animation's first and last frame |
| `first`, `last`, `progress` | the range being baked, and how far through it the frame is (0 to 1) |
| `value` | what the property has on that frame now, as the graph shows it (degrees, percent) |
| `pi`, `e` | constants |
| `sin cos tan abs sqrt floor ceil round sign fract` | one number in |
| `min max pow mod` | two numbers in |
| `clamp(x, lo, hi)`, `lerp(a, b, t)`, `smoothstep(a, b, x)`, `if(c, a, b)` | three in (`if` only works out the branch it takes) |
| `noise(x, seed)` | smooth random between -1 and 1 that drifts as `x` changes |
| `random(seed, n)` | a random number from 0 up to (not including) 1 for each whole `n` |
| `blink(t, seed, period, length)` | 1 for `length` frames at a random place in every `period` frames, else 0 |

The keys it writes are ordinary keys (straight lines between frames), so nothing here is needed to play the file. In the app, use **Bake expression** in the Graph panel.

## An example

From Python there is a small client in [`clients/python`](../clients/python/README.md) (standard library only): `with fanimate.Host() as host: host.add_text_layer(content="Hi", x=10, y=10)`. Without it, the protocol is plain JSON lines, so a script can speak it directly. A Python script (the `python` on your path, nothing to install):

```python
import json, subprocess

host = subprocess.Popen(["fanimate-cli", "script", "--save", "title.fnm"],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
n = 0
def call(method, **params):
    global n
    n += 1
    host.stdin.write(json.dumps({"jsonrpc": "2.0", "id": n, "method": method, "params": params}) + "\n")
    host.stdin.flush()
    answer = json.loads(host.stdout.readline())
    if "error" in answer:
        raise RuntimeError(answer["error"]["data"]["code"] + ": " + answer["error"]["message"])
    return answer["result"]

title = call("add_text_layer", content="Made by a script", x=120, y=90)
call("set_text_style", layer=title, style={"size": 96, "weight": 700})
call("add_text_animator", layer=title, preset="typewriter")
call("save")
call("quit")
```

Then `fanimate-cli render title.fnm -o frame.png --frame 30` or `fanimate-cli export title.fnm -o title.mp4`.

## Stability

Until Fanimate 1.0 the API is **unstable**: the version ends in `-unstable`, and `crates/fanimate-api/api-surface.txt` lists the Rust surface so that a change is a visible diff. Method and parameter names follow the Rust calls. After the 1.0 freeze, changes follow semantic versioning and a deprecated call keeps working for two major releases. This is a plan, and the freeze is a Gate 1 criterion, not a promise made today.

Not built yet: TypeScript and WASM hosts, and calls that make Smart Bones or record new actions (the API grows with each milestone; `fanimate-cli render` and `export` render a saved file). The Python client is in the repository and not on PyPI.
