# The `.fnm` project format

**Current version: 7. Status: draft.** The format may still change before Fanimate 1.0, but every change that older readers would misread bumps the version, and Fanimate always opens files written by earlier versions. See [Version history](#version-history).

The reference implementation is the [`fanimate-fnm`](../../crates/fanimate-fnm/) crate.

## Design goals

- **Open and documented.** Anyone can read and write `.fnm` without Fanimate's code.
- **Version-control friendly.** Plain JSON, split into one file per top-level layer, so Git diffs are readable and two artists rarely edit the same file.
- **Never lose work.** Saves are atomic; loads are validated and damage is repaired or reported, never silently kept.
- **Lossless.** Saving and loading a project gives back exactly the same project.

## Layout

A project is one file whose name ends in `.fnm`. The file is a ZIP archive, and the archive holds this folder layout:

```text
manifest.json
document.json
thumbnail.png        (optional)
layers/
├── 0002.json
└── 0005.json
media/
└── 9f3a…-20481.png
```

A **project folder** with the same layout (a folder whose name ends in `.fnm`) is the other form, and is equal to the file: both open, and the content of every file is the same. Fanimate saves a project that is a folder as a folder, so projects kept in Git keep their per-layer diffs; everything else is saved as a single file.

All files are UTF-8 JSON, apart from the media files. Whitespace is not significant; Fanimate writes them indented, with a final newline.

### The single file

- **Any ZIP reader opens it.** Entries are stored or deflated (methods 0 and 8), names are UTF-8 with `/` separators, and every entry has a CRC-32. ZIP64 is not used, so a project over 4 GiB cannot be saved as a single file (Fanimate says so rather than writing a damaged file).
- **The folder layout may sit at the root or one folder down**, so a project folder zipped by hand also opens.
- **Fanimate checks every entry's checksum** when it opens a single file. An entry that does not match is reported as damaged; a project with a damaged layer does not open silently with that layer missing.
- **Saving is atomic.** The new file is written beside the old one as `.<name>.saving`, read back and checked (it must open and have the same layers), flushed to disk, and only then renamed over the old file. A crash or a full disk leaves the old file as it was; a failed save leaves no stray files.
- **Saving the same project twice writes the same bytes** (entries in a fixed order, a fixed timestamp), so the file works with tools that compare or deduplicate files.
- **The file starts with `PK`** (a ZIP signature). The type is told by the `.fnm` extension and by the `manifest.json` inside. On Linux the shared MIME type is `application/x-fanimate-project` with the glob `*.fnm`; on macOS the type is `app.fanimate.project`.

## The preview picture

`thumbnail.png`, at the root of the project (version 6, optional), is a small picture of the project for file browsers and Fanimate's Home tab. It is a PNG of at most 262 144 bytes (256 KiB); Fanimate writes one of about 320 × 180 pixels. It is not part of the animation: nothing depends on it, a project without one is complete, and a reader that does not know it ignores the entry. A reader must ignore one that is not a PNG (it does not start with the PNG signature) or is larger than the limit, rather than load it. Like every other entry it is covered by the single file's checksums and written by the same atomic save. A save that makes no new preview keeps the one in the project, so it may show an earlier state of the animation.

## Media files

Pictures used by image layers live in the `media` folder, as PNG or JPEG files, and sounds used by audio layers as WAV files. Fanimate names each file after its content (a hash and the size in bytes), so the same picture is stored once and a file never changes once written. A file no layer uses is not saved. A missing file does not stop the project opening: a picture shows as a grey placeholder and a sound is silent.

## `manifest.json`

Identifies the project. A folder or archive without it is not a project.

```json
{
  "format": "fnm",
  "version": 7,
  "generator": "fanimate 0.3.2",
  "requires": ["provenance@1"]
}
```

| Field | Type | Meaning |
|---|---|---|
| `format` | string | Always `"fnm"`. Anything without it is not a project. |
| `version` | integer | Format version. Readers must refuse versions newer than they support. |
| `generator` | string | Program that wrote the file. Informational only. |
| `requires` | array of strings | Optional (version 7), left out when empty. The [features](#required-features) a reader needs to open the project faithfully. A reader that does not know one of them must refuse the project and say which. |

### Required features

The version number says how new a file's format is. `requires` says which parts of it a reader cannot do without, so a reader that is new enough in general but lacks one part (the browser player without a layer kind it cannot draw, say) refuses the project with a clear message instead of opening it with that part missing or silently dropped. A feature is a name and a version, `name@1`. A writer lists exactly the features the project uses, and nothing else, so a project that uses none of them has no `requires` and opens in every reader of its version.

| Feature | Needed when | Since |
|---|---|---|
| `provenance@1` | Any layer has a [`provenance`](#provenance) record | 7 |
| `text@1` | Any layer is a [text layer](#type-text) | 7 |
| `controllers@1` | Any bone layer has [master controllers](#master-controllers) | 7 |
| `compositing@1` | Any layer has a [`composite`](#compositing) record | 7 |
| `gradient@1` | Any shape is filled with a [gradient](#gradients) that counts | 7 |
| `video@1` | Any layer is a [video layer](#type-video) | 7 |
| `bone-motion@1` | Any bone, in the rig or in one of its actions, has keys of [`shift` or `stretch`](#bones) | 7 |
| `no-render@1` | Any layer has `no_render` set | 7 |
| `action-blocks@1` | Any bone layer has [action blocks](#action-blocks) | 7 |
| `clip@1` | Any layer has a [`clip`](#clips) record | 7 |
| `sound-trim@1` | Any sound layer has `trim_in` above 0 or a `trim_out` | 7 |

A reader refuses a project that lists a name it does not know, even if it knows how to read the `version`. The message names the feature (cut to 80 characters) and says a newer Fanimate is needed. A reader never guesses: dropping a provenance record would hide that a tool made the content.

## `document.json`

Canvas, timing, and the order of top-level layers.

```json
{
  "name": "Hello Fanimate",
  "width": 1280.0,
  "height": 720.0,
  "fps": 24.0,
  "start": 1,
  "end": 48,
  "background": "#1C0B3D",
  "next_layer_id": 3,
  "guides": [{ "vertical": true, "position": 640.0 }],
  "camera": { "position": { "base": [0, 0] }, "zoom": { "base": 1.0, "keys": [{ "frame": 1, "value": 1.0 }, { "frame": 25, "value": 2.0 }] }, "roll": { "base": 0.0 } },
  "layers": ["layers/0002.json"]
}
```

| Field | Type | Meaning |
|---|---|---|
| `name` | string | Project name |
| `width`, `height` | number | Canvas size in document units (pixels at 100% zoom). Positive. |
| `fps` | number | Frames per second. Positive. |
| `start`, `end` | integer | Inclusive frame range that plays and renders. `0 <= start <= end`. Fanimate starts new projects at 1, so the rest pose on frame 0 is outside the range. Before version 6 the first frame was 0; see [Frames](#frames). |
| `background` | [colour](#colours) | Canvas colour |
| `next_layer_id` | integer | Next unused layer id. Greater than every id in the project. |
| `guides` | array | Optional (version 5). Guides placed from the rulers: `vertical` (true for a vertical line at `position` on the x axis, false for a horizontal one on the y axis), `position` (document units) and optionally `locked` (true when it cannot be dragged). At most 1000. |
| `styles` | array | Optional (version 6), left out when empty. The brush and shape styles saved with the project, so another computer has them. Each is `name` (1 to 60 characters, unique), `line` (a [colour](#colours)), `width` (above 0), `fill` (a colour or `null`: no fill), `outline` (boolean), `smoothing` (0 to 1), `taper` (0 or more), `pressure` (boolean: a pen's pressure sets a brush stroke's width) and optionally `hardness` (0 to 1: how hard the edge of a stroke on a raster layer is; left out by styles saved before it existed, which then leave the setting as it is), and optionally `flow` (0 to 1), `spacing` (0.05 to 1) and `flow_pressure` (0 to 1): the raster brush's flow, dab spacing as a fraction of its size, and how much pen pressure lowers the flow, left out the same way. At most 64. |
| `camera` | object | Optional (version 5). The [camera](#the-camera). Left out when it looks at the whole canvas and has no keys. |
| `layers` | array of strings | Top-level layer files relative to the project folder, **bottom to top** (the last is drawn on top). |

## Layer files

Each file in `layers/` holds one top-level layer. Child layers of groups and bone layers are stored inline inside their parent, not in separate files. Fanimate names the file after the layer id (`layers/0002.json` for id 2), so renaming a layer does not rename its file.

### Common layer fields

| Field | Type | Meaning |
|---|---|---|
| `id` | integer | Unique within the project; stable for the layer's life |
| `name` | string | Display name |
| `label` | string | Optional (version 3). Label colour: `"red"`, `"orange"`, `"yellow"`, `"lime"`, `"green"`, `"teal"`, `"cyan"`, `"blue"`, `"violet"` or `"pink"`. Without it, Fanimate shows the colour at position `id` mod 10 in that list. Readers ignore names they do not know. |
| `visible` | boolean | Optional, default `true` |
| `opacity` | [channel](#channels) of number | 0 to 1. Multiplies with ancestors' opacity. |
| `locked` | boolean | Optional (version 5), default `false`. A locked layer cannot be selected on the canvas, moved, drawn on or edited by the tools. It still draws and plays. |
| `no_render` | boolean | Optional, default `false`. A reference layer: the editor shows and plays it, and renders, exports and the player leave it out, with everything inside it. A hidden mask or clip base rule applies to it in renders as to an invisible layer. Requires the feature `no-render@1`, so an older reader does not put it into the film. |
| `clip` | object | Optional, on a group layer only. Its contents play on their own timing: see [Clips](#clips). Requires the feature `clip@1`. |
| `provenance` | object | Optional (version 7). What made the layer's content, when a tool rather than the artist did. See [Provenance](#provenance). |
| `credit` | object | Optional. Where a picture found online came from: `title`, `creator`, `license` and `source` (strings, all optional). See [Credit](#credit). |
| `order` | [channel](#channels) of number | Optional (version 6), left out when it has no keys. See [Layer order](#layer-order). |
| `composite` | object | Optional (version 7), left out when nothing is set. Blend mode, mask role, clip and flatten. See [Compositing](#compositing). |
| `transform` | object | `position` (channel of [vector](#vectors)), `rotation` (channel of number, radians), `scale` (channel of vector), and optionally (version 4) `pivot` |
| `type` | string | `"vector"`, `"group"`, `"bone"`, `"image"`, `"frames"`, `"switch"`, `"audio"` or `"text"` (the four after `"bone"` version 3, `"text"` version 7); decides the remaining fields |

A layer's transform applies scale, then rotation, then position, relative to its parent, about the layer's **pivot**.

`transform.pivot` (optional, version 4) is a [vector](#vectors): a point in the layer's own space that rotation and scale turn and stretch the layer about. It is not animated. A point `p` of the layer lands at `position + pivot + rotate(scale(p - pivot))` in its parent. The pivot stays put as the layer turns, and `position` moves the pivot with the layer. Without a pivot it is the layer's origin, `(0, 0)`, which is how every layer saved before version 4 turns; the field is left out when it is `(0, 0)`. A pivot that is not a finite point of at most 10 000 000 units from the origin is an error, repaired by removing it.

### Provenance

`provenance` (optional, version 7) records that something other than the artist's own hand made a layer's content: a clean-up tool, an auto-rig, a model. Fanimate's AI tools put it on every layer they make, so a studio can tell what was generated. A layer the artist drew has none. It does not change how the layer looks or plays.

```json
"provenance": { "tool": "line-clean-up", "model": "clean-lines", "version": "1.2", "date": "2026-10-30" }
```

| Field | Type | Meaning |
|---|---|---|
| `tool` | string | The tool, such as `"line-clean-up"`. Required, not empty. |
| `model` | string | Optional. The model, when one made the content. |
| `version` | string | Optional. The tool's or model's version. |
| `date` | string | Optional. The day it was made, `YYYY-MM-DD`. |

Each text is at most 200 characters. A project with any layer that has a record requires the feature `provenance@1`, in the manifest. A record is kept when a layer is copied, duplicated, moved into a group or exported with the project; it is removed only by the artist, with a command that says so.

### Credit

`credit` (optional) records where a public domain or CC0 picture came from. It does not change how the layer looks or plays, and it is not a claim that a tool made anything (that is `provenance`).

```json
"credit": { "title": "Old oak", "creator": "A. Person", "license": "CC0 1.0", "source": "https://example.org/oak" }
```

`title`, `creator` and `license` hold at most 200 characters, `source` at most 2000. Longer text is a warning, repaired by cutting it. It needs no `requires` entry and no version change: an older reader shows the same picture and drops the note when it saves.

### Compositing

`composite` (optional, version 7) says how a layer is mixed with the others. A layer with none of it set is drawn straight over what is under it, and has no `composite`. Every field is optional and left out when it has its default; a project with any layer that has a `composite` requires the feature `compositing@1`.

```json
"composite": { "blend": "multiply", "mask": "add", "unmasked": true, "clip": true, "flatten": true }
```

| Field | Type | Meaning |
|---|---|---|
| `blend` | string | How the layer's picture mixes with what is under it: `"normal"` (default), `"multiply"`, `"screen"` or `"add"`. A layer with a blend other than normal is drawn as a picture of its own and laid over its siblings, its opacity applying to the picture. |
| `mask` | string | `"none"` (default), `"add"` or `"subtract"`. A layer with a mask role is not drawn. The mask layers of one list of siblings (the top level or a group), taken in list order, together make that list's mask: a layer that adds lets through what it covers, one that subtracts takes what it covers out of what the layers before it let through. When no visible layer of the list adds, the mask starts by letting everything through, so the subtracting layers only cut holes. Hidden mask layers count as absent, and a list whose mask layers are all hidden has no mask. Every other layer of the list is shown only where the mask lets it through. |
| `unmasked` | boolean | Default `false`. The layer is not held back by its list's mask. |
| `clip` | boolean | Default `false`. The layer shows only where the layer before it in the list (the one under it) is drawn, and is laid down with its own colours there. The layers clipped in a row to one base and the base are one picture, mixed as the base is; hiding the base hides them. A clipped layer's own `blend` and `flatten` are ignored, as are those of a mask layer. A first layer with `clip` has nothing to clip to and is drawn as usual. |
| `flatten` | boolean | Default `false`. For a group, switch or bone layer: draw what is inside it as one picture, then apply its opacity and blend to that picture, so shapes that overlap inside do not show through each other when it is faded. Without it a group's opacity multiplies into each shape, as in older files. |

Readers that cannot composite must refuse the project (the required feature), because a mask or a clip left out would show hidden artwork.

Fanimate 0.7.0 and earlier drew nothing of a list whose visible mask layers all subtract. Such a project now shows everything but the holes. The file is written the same way, so the format version did not change; an older Fanimate still opens it and shows the list's layers as hidden.

### Layer order

Layers in a list (the `children` of a group, bone or switch layer) are drawn in the order they are stored, first to last. `order` lets a layer change its place in that list over time, such as a hand that passes behind the body and then in front of it. Its keys are **slots**: whole numbers from 0 (drawn first, at the back) to the number of layers in the list minus 1 (drawn last, on top). Between keys the slot is held, as for a `"step"` key; a layer is never between two slots.

At each frame the layers in a list are sorted by their slot, lowest first. Layers with the same slot keep their order in the list (the sort is stable), and a layer with no `order` keys has its place in the list as its slot. A slot outside the list is held within it. The channel is not used for the layers in `document.json`; Fanimate writes it only for layers inside a group, bone or switch layer, and the list in the file is not reordered by it.

### `"type": "vector"`

| Field | Type | Meaning |
|---|---|---|
| `shapes` | array of [shapes](#shapes) | Drawn first to last |

### `"type": "group"`

| Field | Type | Meaning |
|---|---|---|
| `children` | array of layers | Drawn first to last |

#### Raster layers (version 7)

A group layer may carry `"raster": {"tile": 256}`. It is then a **raster layer**: a layer to paint pixels on, kept as tiles. Its children are image layers (`"type": "image"`), one for each tile that has paint on it, and nothing else:

- a tile is a 256 by 256 pixel PNG (RGBA, straight alpha, sRGB values) in the `media` folder, named for its content like every picture;
- the child is called `x,y` (the tile's column and row, whole numbers, written `-2,3`), has `width` and `height` 256, and sits at `transform.position` `[x * 256, y * 256]` with no other transform;
- a tile with no visible pixel is not kept; a tile whose picture is missing is a validator issue (as for any image).

A reader that does not know `raster` ignores it and shows a group of pictures laid edge to edge, which is the painting. It may show it correctly but cannot paint on it, so the field is not listed under `requires`. At most 4096 tiles, none farther than 4096 tiles from the origin; a group with more has the extra tiles removed, and a `tile` size other than 256 makes the validator warn and drop the mark, so the layer is a plain group of pictures.

### `"type": "frames"`

Frame-by-frame animation: a list of drawings, each shown from its frame until the next drawing's frame (its exposure). Version 3.

```json
{"type": "frames", "cels": [
  {"frame": 0, "line": [], "colour": []},
  {"frame": 4, "rough": [], "line": []}
]}
```

| Field | Type | Meaning |
|---|---|---|
| `cels` | array | Drawings, sorted by `frame`, at most one per frame, no negative frames. |
| `cels[].frame` | integer | The first frame the drawing is shown on |
| `cels[].rough`, `.colour`, `.line`, `.overlay` | arrays of [shapes](#shapes) | Optional. The drawing's sub-layers, drawn in that order (rough at the bottom). Renders leave `rough` out. |

Nothing is shown before the first drawing. Shapes in drawings may be bound to bones like any shape.

### `"type": "switch"`

Shows one child at a time, such as mouth shapes for lip sync, hands or eyes. Version 3.

```json
{"type": "switch", "children": [], "switch": [
  {"frame": 0, "value": "rest", "interp": "step"},
  {"frame": 6, "value": "AI", "interp": "step"}
]}
```

| Field | Type | Meaning |
|---|---|---|
| `children` | array of layers | The layers to choose from |
| `switch` | array of [channel keys](#channels) whose values are strings | Optional. From each key's frame on, the child whose `name` matches the key's value (ignoring case) is shown. Sorted, one per frame, no negative frames. `interp` is written as `"step"` and has no other meaning here. |

Before the first key, or when a key names no child, the last child (the top of the stack) is shown.

### `"type": "text"`

Words, drawn as shapes and animated a character, a word or a line at a time (version 7; the project requires `text@1`). The text is laid out once, glyph by glyph, with the font's own shaping (ligatures, kerning, joining forms, bidirectional order); each glyph with ink is then a filled outline, drawn like any shape, so nothing downstream needs text code. The layer's `transform` places the box: its origin is the top left of the text.

| Field | Type | Meaning |
|---|---|---|
| `content` | string | The words. At most 100 000 characters; `\n` starts a new line |
| `family` | string | `"Inter"`, `"JetBrains Mono"`, `"Noto Sans Arabic"`, `"Noto Sans Hebrew"`, `"Noto Sans Devanagari"` or `"Noto Sans Thai"` (bundled, the same on every computer), or the name of a font installed on the computer that reads the file (a bundled name wins a clash); a name the computer does not have is set in Inter, and the validator says so. Default `"Inter"`. A character the family does not have is set in the bundled font that has it for its script, so one text can mix scripts; the Noto fonts have one weight, so `weight` only changes Inter |
| `size` | number | The em size in document units, 1 to 4096. Default 72 |
| `weight` | number | 1 to 1000 (100 to 900 in practice), for fonts with a weight axis (Inter). Default 400 |
| `tracking` | number | Optional, default 0. Extra space after every character, in thousandths of an em, -1000 to 1000 |
| `line_height` | number | Distance between baselines as a multiple of `size`, 0.2 to 5. Default 1.2 |
| `align` | string | Optional. `"start"` (default), `"center"` or `"end"`; start and end follow the text's direction |
| `direction` | string | Optional. `"auto"` (default: from the first strong character), `"ltr"` or `"rtl"` |
| `language` | string | Optional. A language tag such as `"en"`; at most 35 characters |
| `features` | array | Optional. OpenType features: `{"tag": "liga", "on": false}`, four ASCII letters or digits each, at most 32 |
| `width` | number | Optional. Wrap lines at this width (area text); without it only `\n` ends a line |
| `fill` | [colour](#colours) | The glyphs' fill. Default black |
| `stroke` | object | Optional. `{"color": …, "width": …}` around the glyphs |
| `path` | [path](#paths) | Optional. The text runs along the first subpath of this path, in the layer's own space (origin at the layer's top left). Glyphs stand on it and turn with it; an open path cuts off the text that does not fit, a closed one carries it round. At most 10 000 commands, all finite. A path that cannot be followed (shorter than a point) leaves the text straight |
| `reverse_path` | boolean | Optional, default false. Read the path from its end |
| `path_offset` | [channel](#channels) of numbers | Optional, default 0. Where along the path the text starts, as a percentage of its length; keys and loops move text along the path |
| `animators` | array | Optional. See [Text animators](#text-animators). At most 64 |

#### Text animators

An animator acts on the text one **unit** at a time (`"character"` for a user-perceived character, `"word"`, or `"line"`). Its **selector** says how much each unit is affected, 0 to 1; its properties say what an affected unit does at full effect. All of them are [channels](#channels), so they have keys, easing and loops.

| Field | Type | Meaning |
|---|---|---|
| `name` | string | Display name |
| `unit` | string | `"character"` (default), `"word"` or `"line"` |
| `selector.start`, `selector.end` | channel of number | The range, in percent of the text. Default 0 and 100 |
| `selector.offset` | channel of number | Slides the whole range, in percent. Default 0 |
| `selector.shape` | string | How the amount changes through the range: `"square"` (default: fully, everywhere in it), `"ramp_up"`, `"ramp_down"`, `"triangle"`, `"round"`, `"smooth"` |
| `selector.random` | boolean | Optional. Take the units in a shuffled order instead of reading order |
| `selector.seed` | integer | Optional. Which shuffle; the same seed gives the same order on every machine |
| `position` | channel of vector | Move by this much at full effect. Default (0, 0) |
| `rotation` | channel of number | Turn by this much (radians) about the middle of the unit. Default 0 |
| `scale` | channel of vector | Multiply the size by this about the middle of the unit. Default (1, 1) |
| `opacity` | channel of number | Multiply the opacity by this. Default 1 |
| `fill` | channel of colour | Optional. Change the fill towards this colour. Without it the colour is left alone |
| `anchor` | channel of vector | Optional, default (0, 0). Moves the point that `rotation` and `scale` turn about, from the middle of the unit |
| `tracking` | channel of number | Optional, default 0. Extra space after each character the animator reaches, in thousandths of the text's `size`. The characters after it move along their line, so a line grows or tightens from its start; a right-to-left line grows from its right end. For a word or line animator every character of a reached unit counts |
| `stroke_width` | channel of number | Optional, default 0. Added to the outline's width at full effect (a glyph with no outline gets one; a width that falls to 0 or less removes it; at most 1000) |
| `stroke_color` | channel of colour | Optional. Change the outline's colour towards this one; starts from the outline's colour, or the fill when there is none. Without it the colour is left alone |

A unit sits at the percent where its middle is: five characters are at 10, 30, 50, 70 and 90. A unit whose percent is inside the range (`start + offset` to `end + offset`, in either order) is affected by the amount the shape gives at that point of the range, and by none outside it. At amount *a*, a property goes *a* of the way from "no change" to its value: a position is moved by *a* × position, a scale is 1 + (scale − 1) × *a*, and so on. Several animators combine in list order. A unit that ends up fully transparent, or at a place that is not a number, is not drawn.

The shuffled order is a Fisher and Yates shuffle with the xorshift64* generator, seeded with `seed` in the high half and its complement in the low half of a 64-bit state XORed with `0x9e3779b97f4a7c15`: written down so another reader draws the same text.

### `"type": "audio"`

Sound on the timeline. Version 3. It draws nothing.

| Field | Type | Meaning |
|---|---|---|
| `media` | string | The WAV file, under the same rules as an image's `media` |
| `start` | integer | Optional, default 0. The frame the sound starts on; negative starts it part-way through. |
| `volume` | number | Optional, default 1 (as recorded). 0 is silent. Not negative. |

| `trim_in` | number | Optional, default 0. Seconds cut from the beginning of the recording. The first second that plays still starts on `start`. Requires `sound-trim@1`. |
| `trim_out` | number | Optional. Where in the recording it stops, in seconds; the end when left out. Above `trim_in`. Requires `sound-trim@1`. |

A hidden audio layer is silent.

### Clips

A group with a `clip` record is another piece of animation placed on the timeline. The keys, sounds and switches of everything inside it are numbered in the clip's own frames.

| Field | Type | Meaning |
|---|---|---|
| `start` | integer | The project frame the clip begins on |
| `length` | integer | How many project frames it is shown for, at least 1. Longer than one pass repeats. |
| `first` | integer | The first clip frame of one pass |
| `cycle` | integer | Clip frames in one pass, at least 1 |
| `offset` | integer | Optional, default 0. Clip frames skipped before the first one shown. |
| `rate` | number | Optional, default 1. Clip frames per project frame, 0.01 to 100. |

On project frame `f` of 1 or more, the contents draw nothing unless `start <= f < start + length`. Otherwise they are evaluated at frame `first + (offset + (f - start) * rate) mod cycle`. On frame 0 they show their own frame 0. The group's own transform and opacity are on the project's timeline. A sound inside plays once per pass, cut to the part that is shown.

### `"type": "video"`

Footage placed on the canvas (version 7; the project requires `video@1`). **The footage is not stored in the project.** The layer names the file on disk, which a reader decodes itself. A reader that cannot find it keeps the layer, draws a placeholder or nothing, and offers to find it again. A writer of finished video must not leave a missing clip out silently: Fanimate stops the export. Any picture or sound Fanimate keeps to play a clip quickly is a cache outside the project and no part of this format.

| Field | Type | Meaning |
|---|---|---|
| `source` | string | Path of the video file, as chosen when it was placed, or a file name alone for a file beside the project (as in a packaged copy). Fanimate also looks for a file of the same name beside the project; on loading, a file there is taken only if its length is the one the fingerprint ends in. A file name alone is never looked for anywhere else; on loading from disk Fanimate turns it into the full path of the file it finds there. A reader never opens a network path without being asked. |
| `fingerprint` | string | A hash of parts of the file and its size, used to tell that a file found again is the same one and to name the cache. 1 to 64 of `0` to `9`, `a` to `f` and `-` (Fanimate writes 16 hex digits, `-`, then the size in hex). Readers must check the form before using it in a file name. A value that begins `0-` marks a clip an importer placed without reading its file: the size, rate and length are what the other app stated, and Fanimate replaces them, and the fingerprint, when it finds the file. |
| `width`, `height` | number | Size in document units. The picture spans (0, 0) to (width, height) in the layer's space. Positive. |
| `pixels` | `[width, height]` | The clip's own size in pixels, after any rotation it asks for. |
| `source_fps` | number | The clip's frames a second. |
| `duration` | number | Length of the clip in seconds. At most 600. |
| `start` | integer | The project frame on which the trimmed clip begins. |
| `trim_in`, `trim_out` | number | The part of the clip that plays, in seconds: 0 ≤ `trim_in` < `trim_out` ≤ `duration`. |
| `sound` | boolean | The clip has sound. |
| `volume` | number | 0 is silent, 1 as recorded, at most 2. |

At frame `f` the layer shows the clip's picture at `trim_in + (f - start) / fps` seconds, where `fps` is the project's. Before `start`, and from `trim_out` on, it draws nothing and is silent. `transform`, `pivot`, `opacity`, visibility and locking apply as to any layer, and a hidden video layer is silent too.

### `"type": "image"`

A picture, such as one layer of an imported Photoshop file. Version 3.

| Field | Type | Meaning |
|---|---|---|
| `media` | string | The picture file, relative to the project folder: `media/` and a file name of letters, digits, `-`, `_` and `.` only. Readers must not read any other path. |
| `width`, `height` | number | Size in document units. The picture spans (0, 0) to (width, height) in the layer's space. Positive. |
| `grid` | `[columns, rows]` | Optional, default `[1, 1]`. The mesh the picture bends on: this many cells each way, 1 to 64. |
| `bone` | integer | Optional. Bone it follows rigidly, as for shapes. |
| `skin` | array | Optional. [Smooth binding](#smooth-binding) weights, one entry per mesh vertex (`(columns + 1) × (rows + 1)`), row by row from the top left. Takes the place of `bone`. |

The picture is drawn on the mesh: its vertices, evenly spaced over the picture, move with their bones and the picture stretches between them.

### `"type": "bone"`

A skeleton. Shapes on vector layers anywhere inside `children` can bind to its bones.

| Field | Type | Meaning |
|---|---|---|
| `skeleton.bones` | array of [bones](#bones) | Parents always come before their children |
| `skeleton.actions` | array of [actions](#actions) | Optional (version 3) |
| `skeleton.next_bone_id` | integer | Optional (version 7), left out when 0. The next bone id to hand out, above every bone's id. Ids are not reused. |
| `skeleton.controllers` | array of [master controllers](#master-controllers) | Optional (version 7). At most 256. A project with any requires `controllers@1` |
| `skeleton.blocks` | array of [action blocks](#action-blocks) | Optional (version 7), left out when empty. At most 1024. A project with any requires `action-blocks@1` |
| `skeleton.springs` | array of [spring bakes](#spring-bakes) | Optional (version 7), left out when empty. Requires no feature |
| `skeleton.gestures` | array of [gesture records](#gesture-records) | Optional (version 7, written from 0.7.2), left out when empty. Requires no feature |
| `children` | array of layers | Drawn first to last |

#### Master controllers

A slider or a pad whose values play the rig's regular actions, so one control can pose a whole face or body. Its values are [channels](#channels), so they have keys, easing and loops, and they are held between 0 and 1 when read (a value that is not a number reads as 0).

| Field | Type | Meaning |
|---|---|---|
| `name` | string | Display name, 1 to 200 characters |
| `kind` | string | `"slider"` (default: one value, `x`) or `"pad"` (two, `x` and `y`) |
| `x`, `y` | channel of number | The values, 0 to 1. Default 0; left out when plain 0 |
| `links` | array | Optional. At most 64. Each is `{"action": n, "axis": "x" or "y", "from": a, "to": b}`: `action` is an index into `skeleton.actions` (a regular action; a Smart Bone action is not driven this way and is skipped), `axis` defaults to `"x"`, `from` to 0 and `to` to 1 and both are left out at their defaults |

The action plays at the frame its length times `(value - from) / (to - from)` (held between 0 and 1) reaches, so `from` is the value at which the action is on its first frame and `to` the value at which it is on its last; a range written backwards plays the action backwards. The action's bone angles are added to the rig the way a Smart Bone action's are, and its point keys morph shapes the same way. While an action is being edited its rig shows no controllers. Several controllers may play one action; the last link in the list wins.

## Shapes

```json
{
  "name": "middle arm",
  "path": [{"M": [542.0, 322.0]}, {"L": [684.0, 322.0]}, "Z"],
  "style": {"fill": "#FFFFFF", "stroke": {"color": "#5EEAD4", "width": 6.0}},
  "bone": 0
}
```

| Field | Type | Meaning |
|---|---|---|
| `name` | string | Display name |
| `path` | array of [path commands](#paths) | Outline, in the layer's space |
| `style.fill` | colour | Optional. Non-zero fill rule. |
| `style.stroke` | object | Optional. `color` and `width` (document units). |
| `bone` | integer | Optional. Index of the bone this shape follows, in the nearest enclosing bone layer. |
| `widths` | array of numbers | Optional (version 1). The stroke's [width profile](#width-profiles). |
| `path_keys` | array of keys | Optional (version 2). [Point keyframes](#point-keyframes): the path at chosen frames. |
| `skin` | array | Optional (version 3). [Smooth binding](#smooth-binding): per on-curve point, the bones it follows. Takes the place of `bone`. |
| `visible` | boolean | Optional (version 5), default `true`. A hidden shape is not drawn, hit or edited, and keeps its place in the layer. |
| `trim` | `[start, end]` | Optional (version 5), default `[0, 1]`. [Stroke exposure](#stroke-exposure): the part of the stroke that is drawn. |
| `trim_keys` | array of keys | Optional (version 5). Keys for `trim`, with `value` as `[start, end]`, like a channel's. |
| `hidden_edge_flags` | array of booleans | Optional (version 6), left out when no edge is hidden. One flag for every command of `path`: `true` leaves that segment's stroke undrawn. See [Hidden edges](#hidden-edges). |
| `fill_keys` | array of keys | Optional (version 5). [Colour keys](#colour-keys) for `style.fill`. |
| `stroke_keys` | array of keys | Optional (version 5). Colour keys for `style.stroke.color`. |
| `gradient` | object | Optional (version 7). A [gradient fill](#gradients). |
| `rect` | object | Optional (version 4). Says the shape is a rectangle: `x`, `y`, `width`, `height` and `radius` (the corner radius, 0 to half the shorter side), in the layer's space, and optionally (version 5) `radii`, four radii for the corners. See [Rectangles](#rectangles). |

A bound shape's points are stored in the **rest pose**. At each frame the shape moves rigidly with its bone: from the bone's rest transform to its current transform. A shape with a `skin` follows several bones instead: see [Smooth binding](#smooth-binding).

### Rectangles

`rect` records how a rectangle was made, so that its corner radius can still be changed after it is drawn. **The `path` is the shape**: a reader that ignores `rect` draws and edits the path as it always did. A reader that uses `rect` must use it only while the path is still the one the rectangle makes: four straight sides (`M`, `L`, `L`, `L`, `Z`, starting at `(x, y)`) when `radius` is 0, and with a radius above 0 four straight sides and four cubic corners (`M`, `L`, `C`, `L`, `C`, `L`, `C`, `L`, `C`, `Z`, starting at `(x + radius, y)`), both going clockwise on screen, within 0.01 of each point. If the path differs (a point was edited), or the shape has a width profile, point keys or a smooth binding, the shape is an ordinary path and `rect` means nothing. Fanimate does not need the field removed when it stops applying; the check is made when it is used.

With `radii` (version 5, `[top left, top right, bottom right, bottom left]`, each 0 to half the shorter side) the corners have their own radii and `radius` only remembers the last one set for all four. The path goes clockwise from the top left: it starts at `(x + radii[0], y)`, then for the top right, bottom right, bottom left and top left corners in turn draws a line to where that corner's arc begins and, when the radius is above 0, the cubic arc. A corner with no radius contributes only the line, and the line that would return to the start is left out when the first corner is square. This is what a reader needs to check that the path still is the rectangle; it gives the same path as before for a rectangle whose corners are alike.

Values that are not finite, a width or height of 0 or less, or a radius outside 0 to half the shorter side, are a warning, repaired by removing `rect`.

### Gradients

`gradient` (optional, version 7) fills a shape with colours that change across it. A project with any shape whose gradient counts requires the feature `gradient@1`.

```json
"style": { "fill": "#808080" },
"gradient": {
  "kind": "linear",
  "start": [0.0, 0.0], "end": [1.0, 0.0], "side": [0.0, 1.0],
  "stops": [{ "at": 0.0, "color": "#000000" }, { "at": 1.0, "color": "#FFFFFF" }],
  "flat": "#808080"
}
```

| Field | Type | Meaning |
|---|---|---|
| `kind` | string | `"linear"` or `"radial"` |
| `start` | `[x, y]` | Where a linear gradient starts (0), or the centre of a radial one |
| `end` | `[x, y]` | Where a linear gradient ends (1), or a point on the edge of a radial one |
| `side` | `[x, y]` | Linear: the colour is the same along the line from `start` to here, and along every line parallel to it. Radial: the end of the second radius, so the edge is the ellipse with the radii `end - start` and `side - start` |
| `focus` | `[x, y]` | Optional, radial only. Where the first colour is when it is not the centre. A focus on or past the edge is moved to 0.99 of the way there |
| `spread` | string | Optional. Before the first stop and after the last: `"pad"` (default) goes on in the end colours, `"repeat"` starts again, `"reflect"` goes there and back |
| `stops` | array | 2 to 32 stops in order, each `at` (0 to 1) and `color`. Two at the same place make a hard edge |
| `flat` | colour | The one colour that stands for the gradient |

**The points are fractions of the shape's box**, `[0, 0]` its top left and `[1, 1]` its bottom right, and may lie outside it. The box is the smallest upright one around the path as it is on that frame, with curves measured where they go and not by their handles, in the layer's space; a side shorter than 0.001 counts as 0.001. So a gradient moves and stretches with the shape, through point keys too, and turns with its layer or bone. Under a [smooth binding](#smooth-binding) it is carried by the average of the points' movements.

**The gradient counts only while `style.fill` is exactly `flat` and there are no `fill_keys`.** Otherwise the shape is filled with its colour and the field means nothing. Fanimate does not need the field removed when it stops applying; the check is made when it is used. A tool that recolours a shape therefore ends its gradient without knowing about it, and a gradient cannot be animated in this version.

Colours are mixed between stops in sRGB, alpha included and not premultiplied, as in SVG, and the result is blended like any fill. The stroke is not affected. A gradient with no length, or no width, fills the shape with its last colour.

### Stroke exposure

`trim` limits the stroke to the part from `trim[0]` to `trim[1]`, each a fraction (0 to 1) of the length of every subpath, measured along the path (curves by their arc length). The fill is not trimmed. A `[0, 1]` trim, the default, draws the whole stroke, and a trimmed stroke is drawn as an open path with its width profile cut to match. Equal ends draw nothing. `trim_keys` animate it like a channel (sorted, one per frame, no negative frames, `interp` as for channels); `trim` is the value when there are none.

### Hidden edges

`hidden_edge_flags` has one boolean for every command of `path`, in order. A `true` on a `LineTo` or `CubicTo` leaves the stroke of that segment undrawn, and on a `Close` leaves the closing edge undrawn. The points, the fill and the other segments are unchanged; the shape is still hit, selected and edited as before. A `MoveTo` draws nothing, so its flag must be `false`. A shape's point keys have the same commands as its path, so the flags apply on every frame.

The stroke is drawn from the segments that are not hidden, as open pieces (a closed shape with every edge drawn keeps its corners joined); with a width profile the profile is cut to match. Stroke exposure applies to what is left. A list with the wrong length for the path is ignored and every edge is drawn, so a tool that changes the commands without updating the flags shows the edges again rather than hiding the wrong ones.

### Width profiles

Brush strokes vary in width along their length, from pen pressure and tapered ends. A shape records this as `widths`: one number per **on-curve point** of its path, each a multiple of `style.stroke.width`.

```json
{
  "name": "Stroke",
  "path": [{"M": [10.0, 40.0]}, {"C": [[20.0, 30.0], [40.0, 30.0], [50.0, 40.0]]}, {"L": [90.0, 40.0]}],
  "style": {"stroke": {"color": "#1C0B3D", "width": 8.0}},
  "widths": [0.05, 1.0, 0.3]
}
```

- On-curve points are the points of `M`, `L` and the end point of `C`, in order; `Z` has none. The example has three, so `widths` has three values, and the stroke is 0.4, 8 and 2.4 units wide at them.
- Between two points the width changes smoothly along the segment.
- Values are finite and not negative. A profile whose length does not match the path is ignored: the stroke is drawn at `style.stroke.width` everywhere.
- A stroke with a profile has round caps and round joins. Without one, caps are flat (butt) and joins are mitred.
- `widths` has no effect on fills, or on a shape without a stroke.

### Smooth binding

A shape can follow several bones, each point blending their movements, so limbs bend smoothly at joints:

```json
"skin": [[[0, 1.0]], [[0, 0.6], [1, 0.4]], [[1, 1.0]]]
```

- One entry per **on-curve point**, in order, as for `widths`. Each entry is a list of `[bone, weight]` pairs; `bone` indexes the nearest enclosing bone layer's skeleton.
- Weights are finite and not negative. They are normalised when drawn, so they need not add up to 1; a point whose weights add up to 0 does not move.
- At each frame a point moves by the weighted average of its bones' movements from their rest transforms to their current ones. A curve handle moves with the on-curve point it leaves from (the first control point of a `C`) or arrives at (the second).
- Points (and point keys) are stored in the rest pose. A `skin` whose length does not match the path's on-curve points is ignored.

### Point keyframes

A drawing can change shape over time. `path_keys` holds the shape's path at chosen frames, as [channel](#channels) keys whose `value` is a [path](#paths):

```json
{
  "name": "Blob",
  "path": [{"M": [0.0, 0.0]}, {"L": [10.0, 0.0]}, {"L": [5.0, 8.0]}, "Z"],
  "style": {"fill": "#5EEAD4"},
  "path_keys": [
    {"frame": 0, "value": [{"M": [0.0, 0.0]}, {"L": [10.0, 0.0]}, {"L": [5.0, 8.0]}, "Z"]},
    {"frame": 12, "value": [{"M": [0.0, 0.0]}, {"L": [10.0, 0.0]}, {"L": [5.0, 14.0]}, "Z"], "interp": "linear"}
  ]
}
```

- Keys follow the channel rules: sorted by `frame`, at most one per frame, no negative frames, `interp` saying how the path moves on to the next key.
- **Every key has the same commands as `path`**, in the same order; only the points differ. The path is then interpolated point by point, control points included. A key whose commands differ is invalid.
- `path` is the shape's path when it has no keys, and the one point edits change while it has none. With keys, `path` is kept but the keys decide what is drawn, as a channel's `base` does.
- `widths` applies to every key alike. A shape bound to a bone stores its keys in the rest pose, like its path.

## Paths

A path is a list of commands, named after SVG's path letters. Points are `[x, y]`.

| Command | JSON | Meaning |
|---|---|---|
| Move | `{"M": [x, y]}` | Start a new subpath |
| Line | `{"L": [x, y]}` | Straight line to the point |
| Cubic | `{"C": [[x1, y1], [x2, y2], [x, y]]}` | Cubic Bézier: two control points, then the end point |
| Close | `"Z"` | Close the subpath |

Every subpath starts with `M`. Drawing commands with no open subpath (before the first `M`, or after a `Z` and before the next `M`) are ignored.

## Bones

```json
{
  "name": "arm",
  "parent": 0,
  "origin": [570.0, 350.0],
  "length": 110.0,
  "angle": {"base": 0.0, "keys": [{"frame": 12, "value": -0.35}]}
}
```

| Field | Type | Meaning |
|---|---|---|
| `id` | integer | Optional (version 7), left out when 0. Names the bone for good within its skeleton: 1 to 1 073 741 824, different for every bone. Unlike the index, it does not change when a bone is reparented or another is removed, so a script or a driver can hold on to a bone. A bone without one (every file before version 7) is given the next free id, in list order, when the file is read. |
| `name` | string | Display name |
| `parent` | integer | Optional. Index of the parent bone; must be lower than this bone's index. |
| `origin` | vector | Joint position in the parent bone's space (x along the parent bone), or in the bone layer's space for a root bone |
| `length` | number | Bone length |
| `angle` | channel of number | Rotation relative to the parent, radians. `base` is the **rest pose**. |
| `shift` | channel of vector | Optional (version 7), left out when it has no keys. How far the joint is moved from `origin`, in the same space. `base` is always `[0, 0]`. |
| `stretch` | channel of number | Optional (version 7), left out when it has no keys. What `length` is multiplied by. `base` is always `1`; values are held within 0.01 to 100. |
| `limits` | `[min, max]` | Optional (version 3). Lowest and highest angle, radians; the angle is kept within them when drawn and posed. |
| `pinned` | boolean | Optional (version 3), default `false`. Inverse kinematics does not move this bone or past it. |
| `strength` | number | Optional (version 3). How far the bone reaches when weights are made automatically; default half its length. |

A moved or stretched bone keeps a rigid pose: the joint of a bone is at `origin + shift` in its parent's space, with x multiplied by the parent's stretch, so the children of a stretched bone ride along it without being scaled. Artwork bound to a bone follows `pose * scale(stretch, 1) * rest⁻¹`, which stretches it along the bone only. The rest pose is always `origin`, `length` and `angle.base`.

An action's entry for a bone (`{"bone": 0, "angle": {...}}`) may hold `shift` and `stretch` in the same way. A regular action copies their keys into the timeline. A Smart Bone or controller action adds what they changed since its frame 0 to what the timeline has.

Each bone's local space has its origin at the joint and +x pointing along the bone. Its transform at a frame is `parent_world × translate(origin) × rotate(angle)`.

## Spring bakes

A baked swing is ordinary angle keys on its bones. `skeleton.springs` only records how it was made, so that it can be baked again or taken off. A reader that ignores it plays the project the same (and drops it when it saves).

| Field | Type | Meaning |
|---|---|---|
| `bones` | array of `{"bone": id, "source": [keys]}` | The bones that carry the swing, by id, and the angle keys each had in the range before it was baked (`source` left out when there were none) |
| `settings` | object | `stiffness`, `damping`, `inertia`, `movement`, `gravity`, `wind` |
| `start`, `end` | integer | The frames that were baked |
| `whole` | boolean | The range was the whole animation |
| `cycle` | boolean | Baked to loop |
| `floor` | number | Optional. Canvas y the bones stop at |
| `colliders` | array of `{"bone": id, "radius": number}` | Optional. Body parts the bones stay out of |
| `stamp` | integer | Fingerprint of the motion it was made from, below 2^52. A different one means the swing is out of date |

## Gesture records

A talking gesture laid over a movement changes one arm's angle keys. `skeleton.gestures` records what was there, so that a later gesture on those frames starts from the movement again. The keys themselves are ordinary keys, so a reader that ignores the records plays the project the same (and drops them when it saves).

| Field | Type | Meaning |
|---|---|---|
| `bone` | integer | The bone's id |
| `start`, `end` | integer | The frames of the gesture |
| `before` | array of angle keys | The keys the bone had in the range before. Left out when there were none |
| `after` | array of angle keys | The keys the gesture left. The record is used only while they are unchanged |

At most 64 records, oldest first. A record that names no bone, or ends before it starts, is dropped on load.

## Actions

An action is a short animation kept on a bone layer, outside the main timeline.

```json
{
  "name": "head",
  "driver": 0,
  "length": 25,
  "bones": [{"bone": 0, "angle": {"base": 0.0, "keys": [{"frame": 1, "value": 0.0}, {"frame": 25, "value": 1.57}]}}],
  "shapes": [{"layer": 4, "shape": 0, "path_keys": [{"frame": 1, "value": []}, {"frame": 25, "value": []}]}]
}
```

(Paths shortened.)

| Field | Type | Meaning |
|---|---|---|
| `name` | string | Display name |
| `driver` | integer | Optional. Makes this a **Smart Bone action**: the index of the bone whose angle plays it. |
| `length` | integer | Last frame of the action, which starts at frame 1 (frame 0 before version 6, see [Frames](#frames)). Positive. |
| `bones` | array | Optional. Bone angle [channels](#channels) the action animates: `bone` (index) and `angle`. |
| `shapes` | array | Optional. [Point keys](#point-keyframes) of shapes in vector layers inside the bone layer (not inside nested bone layers): `layer` (id), `shape` (index in it) and `path_keys`. |

**Regular actions** (no `driver`) are clips the user copies into the timeline; they do not affect drawing by themselves.

**Smart Bone actions** play by themselves:

1. The driver's angle, as the timeline poses it, is looked up on the action's own keys for the driver, giving a frame of the action. Between two keys the frame is found by solving the channel for the angle; before the first or after the last key, the nearest end is used. An action whose driver has fewer than two keys does nothing.
2. Every other bone in `bones` turns by its channel's value at that frame minus its value at the action's first frame.
3. Every shape in `shapes` moves point by point by its keys' path at that frame minus their path at the action's first frame. Keys whose commands differ from the shape's path are ignored.
4. Several Smart Bone actions add up. Smart Bone actions do not move their own drivers or drive each other.

## Action blocks

A block plays a regular action on the timeline without copying its keys there, so changing the action changes every block of it.

| Field | Type | Meaning |
|---|---|---|
| `action` | integer | The index of the action in `skeleton.actions`. Never a Smart Bone action. |
| `lane` | integer | Optional, 0 to 7, left out when 0. The row it sits in. |
| `start` | integer | The timeline frame the action's first frame plays on, 1 or later. |
| `length` | integer | The block covers `start` to `start + length`, both included. Positive. |
| `speed` | number | Optional, 0.05 to 20, left out when 1. Action frames per timeline frame. |
| `ease_in`, `ease_out` | integer | Optional, left out when 0, at most `length`. Frames over which the block takes over from the keys and hands back to them. |

On a frame `f` inside the block the action is read at `(f - start) * speed`. Up to the action's `length` that is the action frame; past it the action repeats, read at the remainder after dividing by `length`. The block's weight is `min(ramp in, ramp out)`, where ramp in is `(f - start) / ease_in` and ramp out is `(start + length - f) / ease_out`, each held within 0 and 1 (1 when the ease is 0), then smoothed by `w * w * (3 - 2w)`.

Every bone and every shape the action has keys for takes the value of the keys blended towards the value of the action by that weight. Bones and shapes it has no keys for are left alone. Where blocks move the same thing, they apply from the highest lane to the lowest, so the lowest lane wins. Blocks apply after the timeline's keys and before Smart Bone actions and controllers. They do nothing on frame 0, and a bone layer whose action is open for editing plays none.

## Channels

Any animatable value is a channel:

```json
{"base": 0.0, "keys": [{"frame": 0, "value": 0.0}, {"frame": 12, "value": 1.0, "interp": "linear"}]}
```

| Field | Type | Meaning |
|---|---|---|
| `base` | value | The value when there are no keys. For bone angles, also the rest pose. |
| `keys` | array | Optional, default empty. Sorted by `frame`, at most one key per frame, no negative frames. |
| `keys[].frame` | integer | Frame number. Frame 0, the rest pose, is allowed. |
| `keys[].value` | value | Value at that frame |
| `keys[].interp` | string or object | How the value moves **from this key to the next**: `"smooth"` (default, ease in and out), `"linear"` or `"step"` (hold), `{"ease": name}` (version 7) or `{"bezier": [x1, y1, x2, y2]}` (version 7). Optional. See [Easing](#easing). |
| `loop_mode` | string | Optional (version 6), default `"off"`, left out when off. `"absolute"` or `"relative"`: what the value does after the last key. See [Looping](#looping). |

Sampling: before the first key, the first key's value; after the last key, the last key's value (unless the channel loops); between keys, interpolated as set by the earlier key. Frames can be sampled fractionally.

### Easing

A key's `interp` can name an easing, or give a curve, for motion that is neither a straight line nor the default smooth ease. Both turn the **progress** between two keys, a number from 0 (at this key) to 1 (at the next), into the progress the value is mixed by, so the value at progress `p` is `from + (to - from) * p`. The eased progress may leave 0 to 1, which is what overshoot is.

| `interp` | Meaning |
|---|---|
| `{"ease": "ease_in"}` | Starts slowly, ends at speed. The curve `[0.42, 0, 1, 1]` below |
| `{"ease": "ease_out"}` | Starts at speed, settles gently. `[0, 0, 0.58, 1]` |
| `{"ease": "ease_in_out"}` | Slow at both ends. `[0.42, 0, 0.58, 1]` |
| `{"ease": "overshoot"}` | Goes a little past the end, then settles. `[0.34, 1.56, 0.64, 1]` |
| `{"ease": "bounce"}` | Falls to the end and bounces back up three times, each smaller: the standard bouncing-ball parabolas |
| `{"ease": "elastic"}` | Swings past the end and back like a spring: `2^(-10 p) * sin((10 p - 0.75) * 2 pi / 3) + 1` |
| `{"bezier": [x1, y1, x2, y2]}` | A cubic Bézier from (0, 0) to (1, 1) with control points (x1, y1) and (x2, y2), each number in **thousandths** (an integer), so `[250, 100, 750, 1000]` is (0.25, 0.1) and (0.75, 1). The x values are 0 to 1000, which keeps time running forward; the y values are -2000 to 3000, so a curve can overshoot. The eased progress at `p` is the curve's y where its x is `p` |

Progress outside 0 to 1, or not a number, counts as the nearest end, and every easing starts at exactly 0 and ends at exactly 1. A colour that an overshoot would push outside 0 to 1 is held within it. A control point out of range is repaired by holding it within the range; the curve is evaluated that way even before it is repaired.

### Looping

With `loop_mode` set, a channel with at least two keys does not hold its last value. After the last key, time wraps back into the span from the first key to the last, and the value repeats the keys' motion for as long as the animation runs:

- `"absolute"`: each repeat takes the same values as the first, so the value jumps from the last key's value back to the first key's value at the start of every cycle.
- `"relative"`: each repeat starts where the last one ended. The net change of one cycle (last key's value minus the first key's) is added once for every cycle that has completed, so a walking character keeps moving forward and a wheel keeps turning. For a colour, the change is added to each of red, green, blue and alpha.

`loop_mode` on a channel with fewer than two keys means nothing; see [Validation](#validation). Channels with keys of their own kind, such as `path_keys`, `fill_keys`, `trim_keys` and switch keys, do not loop.

### Frames

Frames are integers. **From version 6 the first frame of an animation is 1**, and `start` is 1 for a new project (it was 0 before). **Frame 0 is the rest pose**: the project as it is built, before any animation. It is outside the playing range of a new project, but is a frame like any other for keys: a key on frame 0 is valid, and a channel with keys sampled on frame 0 follows the sampling rule above. When Fanimate keys a value on a later frame it also keys the value on frame 0 first, so that nothing jumps when the playhead goes back to the rest pose. Bone `angle` channels keep their rest pose in `base`, as before.

Files written before version 6 count from 0. Reading one shifts it: **every frame number in the project goes up by 1** (`start` and `end`, the `frame` of every key of every channel, point, colour, exposure and switch key, the `frame` of every drawing, the keys and `length` of every action, and an audio layer's `start`), so the project plays exactly as it did and frame 0 is left for the rest pose. No key is made on frame 0 for an old file. Guide `position`s are places on the canvas, not frames, and do not change.

### Colour keys

A shape's fill and stroke colour are animated with `fill_keys` and `stroke_keys`: keys like a channel's (`frame`, `value` as a [colour](#colours), optional `interp`), sorted, one per frame, none on negative frames. The colour in `style` is the value when there are no keys. Between keys the colour is interpolated in sRGB, each of red, green, blue and alpha as set by the earlier key. Keys without a fill (or stroke) to colour are removed on load.

### The camera

`camera` in `document.json` is the project's camera, not a layer. It has three channels: `position` (a vector, where the camera looks, in document units from the middle of the canvas, 0, 0 sees the canvas as it is), `zoom` (a number, 1 sees all of the canvas, 2 half of it twice as big; held within 0.05 to 50) and `roll` (radians, positive is clockwise). Renders and exports see the canvas through the camera; the editor's canvas shows everything unless it is set to look through the camera. A project with no `camera` has a camera that sees all of the canvas.

## Values

### Vectors

`[x, y]` as two numbers.

### Colours

sRGB, straight (not premultiplied) alpha. Written as a hex string, `"#RRGGBB"` or `"#RRGGBBAA"`, when 8 bits per channel hold the colour exactly. Otherwise written as `[r, g, b, a]` with each channel from 0 to 1, so saving never changes a colour. Readers must accept both, and `"#RGB"`.

### Coordinates and units

- Document space has **y pointing down**, origin at the top-left corner of the canvas.
- Angles are in **radians**; positive turns clockwise on screen.
- Lengths are in document units.
- All numbers must be finite.

## Saving

To make saving safe against crashes and full disks, a writer should:

1. Write the complete project to a temporary sibling folder (Fanimate uses `.scene.fnm.saving`).
2. Rename the existing project out of the way (`.scene.fnm.old`).
3. Rename the temporary folder into place.
4. Delete the old copy.

If step 3 fails, put the old copy back. At no point is the only copy of the project half-written.

## Crash recovery copies

While a project is open, Fanimate keeps a copy of it in its data folder, updated after every action, so a crash loses at most the action being written. The copy is an ordinary `.fnm` project folder (`project.fnm`) next to a `session.json` saying where the project is saved and whether it had unsaved changes, and a `history` folder with the undo history: an `index.json` listing each state's layers, and one file per distinct top-level layer state in `history/layers/`, so a layer unchanged between steps is stored once. Each file in the copy is replaced atomically. The copy is deleted when Fanimate closes normally. The history format is internal to Fanimate and may change between versions; a history that cannot be read is left out and the project recovered without it. So is the history of a copy written before version 6: its project is converted like any older project (see [Frames](#frames)), and a history holding the old frame numbers would no longer agree with it. Nothing else in this specification depends on it.

## Validation

Readers should validate on load. Fanimate's validator reports, and on request repairs, the following:

| Problem | Severity | Repair |
|---|---|---|
| Keyframe on a negative frame (frame 0 is valid) | Error | Remove the key |
| Keys out of order | Error | Sort by frame |
| Two keys on the same frame | Error | Keep the later one in the file |
| Non-finite value or key | Error | Reset the value; remove the key |
| Duplicate layer id | Error | Renumber the later layer |
| `next_layer_id` not above every id | Error | Set to highest id + 1 |
| Bone parent not before the bone | Error | Make the bone a root |
| Bone `shift` or `stretch` with a `base` of its own | Warning | Reset to no movement, or a stretch of 1 |
| Bone `stretch` key outside 0.01 to 100 | Warning | Hold it within |
| Non-positive `fps`, `width` or `height`; bad frame range | Error | Reset to defaults |
| `start` below 0 | Error | Set to 1 |
| `end` before `start` | Error | Set to `start` |
| `loop_mode` other than `"off"` on a channel with fewer than two keys | Warning | Turn the loop off |
| `order` with keys that are not finite, or on negative frames, out of order or duplicated | Error | As for channel keys |
| `order` slot outside 0 to the number of layers in the list minus 1 | Warning | None; held within the list when drawn |
| Width profile whose length does not match the path's on-curve points | Error | Remove the profile |
| Point keyframe whose commands differ from the shape's path | Error | Remove the key |
| Point keyframes on negative frames, out of order, duplicated or not finite | Error | As for channel keys |
| Negative or non-finite value in a width profile | Error | Non-finite becomes 1, negative becomes 0 |
| Path with points that are not numbers | Error | Each such point moves to the origin, so the project can be saved |
| `hidden_edge_flags` whose length is not the number of path commands | Warning | Remove it: every edge is drawn |
| `hidden_edge_flags` that hides a `MoveTo` | Warning | Show it |
| `styles` entry that is unusable (a number that is not finite, a width of 0 or less, smoothing, hardness, flow or flow_pressure outside 0 to 1, spacing outside 0.05 to 1), has no name or repeats a name, or more than 64 styles | Warning | Remove it, and the extra ones; names are trimmed |
| Shape bound to a bone that does not exist, or outside any bone layer | Warning | Unbind the shape |
| `skin` whose length does not match the path's on-curve points | Error | Remove the skin |
| `skin` weight naming a missing bone, or not a finite non-negative number | Error | Remove that weight |
| `skin` outside any bone layer | Warning | Remove the skin |
| `transform.pivot` not finite, or over 10 000 000 units from the origin | Error | Remove the pivot |
| `guides` entry whose position is not finite, or more than 1000 guides | Warning | Remove it, and the extra ones |
| `camera` channel with bad keys (negative, out of order, duplicated or not finite) | Error | As for channel keys |
| `camera.zoom` outside 0.05 to 50 | Warning | Held within the range when evaluated |
| `fill_keys` or `stroke_keys` with bad keys or a colour that is not finite | Error | As for channel keys |
| `trim_keys` with bad keys or values that are not finite | Error | As for channel keys |
| `trim` or a trim key outside 0 to 1 | Warning | Held within 0 to 1 |
| `fill_keys` on a shape with no fill, `stroke_keys` on one with no stroke | Warning | Remove the keys |
| `gradient` with fewer than 2 stops or more than 32, stops out of order or outside 0 to 1, or a value that is not a usable number | Warning | Stops are sorted, held within 0 to 1 and thinned to 32; if 2 stops or the points are not left, remove `gradient` |
| `rect` that is not finite, or has no size, or a radius outside its range | Warning | Remove `rect` |
| Bone `limits` not a finite range with min ≤ max | Error | Remove the limits |
| Bone `strength` not a positive number | Warning | Use the default |
| A spring bake that names a missing bone or has a value out of range | Warning | Drop the bad entry and hold settings in range |
| Bones that share an `id`, have none or have one out of range, or `next_bone_id` not above every id | Error | Give those bones the next free ids; bones with a good id keep it |
| Master controllers: more than 256, a blank or over-long name, values that are not numbers or keys out of range (like any channel), more than 64 links, a link to an action that does not exist or with a `from` or `to` that is not a number | Warning or error | Cut to 256; give a blank name "Controller N"; repair channels; cut links to 64; remove bad links. When a Smart Bone action is dropped for a missing driver, the links to the actions after it are renumbered |
| Drawings on negative frames | Error | Remove them |
| Drawings out of order or two on one frame | Error | Sort; of two on one frame, keep the later in the file |
| Image or audio `media` name outside the `media` folder | Error | None; the file is not read |
| Image picture file missing | Warning | None; drawn as a grey placeholder |
| Image size not positive | Error | Set to 100 × 100 |
| Image `grid` outside 1 to 64 | Error | Clamp it and remove the `skin` |
| Image `skin` not matching the mesh, or naming missing bones | Error | Remove the `skin` |
| Switch keys out of order, duplicated or negative | Error | As for channel keys |
| Audio `volume` negative or not finite | Error | Set to 1 |
| Sound file missing | Warning | None; the layer is silent |
| Action whose `driver` does not exist | Error | Remove the action |
| Action block naming no action, or a Smart Bone action | Warning | Remove the block |
| Action blocks: more than 1024, or a number out of range | Warning | Cut to 1024; hold each number within its range |
| Action `length` not positive | Error | Set to 1 |
| Action keys for a bone that does not exist | Error | Remove those keys |
| Action keys out of order, duplicated, negative or not finite | Error | As for channel keys |
| Keyframe after the `end` frame | Warning | None; the key is kept |
| Opacity outside 0 to 1 | Warning | None; clamped when drawn |
| A `bezier` key whose control points are outside the ranges above | Warning | Hold each within its range |
| Text `size`, `weight`, `tracking`, `line_height`, `width`, `language`, `features`, `fill` or `stroke` outside the ranges above, or `content` over 100 000 characters | Warning | Hold each within its range; cut the content |
| Text `family` that is neither bundled nor installed on this computer | Warning | None; the text is set in Inter, and the name is kept for a computer that has the font |
| More than 64 text animators | Warning | Keep the first 64 |
| Text animator channels with bad values or keys | Error | As for channel keys |
| `provenance` with no `tool`, text over 200 characters, or a `date` that is not `YYYY-MM-DD` | Warning | Cut the text, forget the date, name a missing tool `"unknown"`; the record is kept |
| Video layer with a number that is not finite, a size, rate or length not positive, a length over 600 s, `pixels` outside 1 to 32 768, a trim outside the clip, a volume outside 0 to 2 or a malformed `fingerprint` | Error | Hold each within its range; a malformed fingerprint becomes `0`, which matches no file, so the clip must be relinked |
| Video file missing or changed | Not checked on load | None; the layer asks to be relinked, and an export stops |
| `requires` naming a feature the reader does not know | Refused | None; the project is not opened (see [Required features](#required-features)) |

## Versioning

- A change that older readers would misread bumps `version`.
- Readers refuse files with a newer version than they support, rather than guessing.
- Fanimate opens every older version, converting on load.
- Format changes are proposed in an issue and documented here before they ship (see [GOVERNANCE.md](../../GOVERNANCE.md)).

## Version history

| Version | First written by | Changes | Converting older files |
|---|---|---|---|
| 0 | Fanimate 0.0.1 | First version: layers, shapes, bones, channels | |
| 1 | Development builds after Fanimate 0.0.5 (never released) | Shapes may have a stroke width profile (`widths`), written by the brush | Version 0 files need no conversion. A version 0 reader would ignore `widths` and draw brush strokes at one width, so the version was bumped. |
| 2 | Fanimate 0.0.6 | Shapes may have point keyframes (`path_keys`) | Older files need no conversion. An older reader would ignore `path_keys` and draw animated drawings without their animation, so the version was bumped. |
| 3 | Fanimate 0.0.7 | Layers may have a label colour (`label`); bones may have `limits`, `pinned` and `strength`; shapes may have a smooth binding (`skin`); bone layers may have actions and Smart Bone actions; image layers and the `media` folder; frame-by-frame, switch and audio layers | Older files need no conversion. An older reader would drop labels and draw smoothly bound artwork unbound, so the version was bumped. |
| 4 | Development builds after Fanimate 0.2.1 | Layers may have a pivot (`transform.pivot`); shapes may say they are rectangles (`rect`) | Older files need no conversion: without a pivot a layer turns about its origin, as it always did, and without `rect` a shape is a path. An older reader would turn a layer with a pivot about its origin and show it in the wrong place, so the version was bumped. |
| 5 | Fanimate 0.2.3 | The project may have guides (`guides` in `document.json`); layers may be locked (`locked`); shapes may be hidden (`visible: false`); the project may have a camera (`camera`); shapes may have colour keys (`fill_keys`, `stroke_keys`), stroke exposure (`trim`, `trim_keys`) and rectangles may have a radius for each corner (`rect.radii`) | Older files need no conversion: they have no guides, camera or colour keys and nothing locked or hidden. An older reader would show a hidden shape, ignore a lock, draw the colour keys' shapes in one colour, draw whole strokes that are trimmed, round all four corners alike and lose the guides and camera when it saved, so the version was bumped. |
| 6 | Development builds after Fanimate 0.2.3 | Frames count from 1 and frame 0 is the rest pose; channels may loop (`loop_mode`); layers may change their place among their siblings over time (`order`); the project may hold a preview picture (`thumbnail.png`); shapes may hide edges (`hidden_edge_flags`); the project may hold saved brush styles (`styles`) | Files before version 6 are converted on load: every frame number goes up by 1 (`start`, `end`, every key, drawing and action frame, audio `start`), so the project plays as it did; no key is made on frame 0. Nothing else needs converting: older files have no loops, no order and no preview. An older reader would read the new frame numbers one frame late, play loops as a held last value, ignore the layer order, draw hidden edges and lose the loops, orders, hidden edges, styles and preview when it saved, so the version was bumped. |
| 7 | Fanimate 0.4.0 | The manifest may list the features a reader needs (`requires`); layers may record what made their content (`provenance`); bones have ids (`id`, `skeleton.next_bone_id`); keys may ease with named easings and Bézier curves (`interp`); text layers and their animators (`text`); master controllers on a bone layer (`skeleton.controllers`); layers mixed with the others by blend mode, mask, clip or flatten (`composite`); raster layers (`raster` on a group layer); gradient fills (`gradient` on a shape) | Older files need no conversion beyond giving bones their ids when read: they require nothing and record no provenance. An older reader would drop `provenance` when it saved a project, hiding that a tool made the content, and has no way to refuse a project that needs a part it lacks, so the version was bumped. |

### The single-file container

Development builds after Fanimate 0.2.1 save a project as one ZIP file instead of a folder (see [Layout](#layout)). This did not bump the version by itself: the files inside are the ones version 3 defines. A reader that only knows folders refuses a single file as "not a Fanimate project" rather than misreading it, and folders written by earlier versions open unchanged. The first change to what the files hold (the pivot and the rectangle, version 4) bumped the version.
