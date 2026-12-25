# Video import

Status: **built, 2026-12-25, in 0.7.1.** The format is in [the spec](../spec/fnm.md#type-video). The sections after this one are the design note written before the work, kept for its reasoning.

## What was decided

- The project names the original file and stores no footage. Export draws from the original at full quality; a missing or changed file stops it and asks to relink.
- The working copy is a cache in the user folder (`video-cache`, at most 3 GB): pictures as indexed JPEG at up to 960 px and 60 frames a second, sound as WAV. It is never part of a project.
- The user's own FFmpeg decodes. Fanimate ships none.
- Format version 7 with the required feature `video@1`.
- Clips up to 10 minutes. Start, trim and volume are on the layer.

## Open

- No script or assistant call imports a video, because reading a file from disk needs a new permission. `video` and `set_video` read and retime one already placed.
- Lip sync from a video's own sound.
- A Moho video's timing offset, loop and reverse, and videos inside Animate drawings, are not brought in by the importer.
- The browser player and vector exports leave video out and say so.
- Chroma key and mattes.

## What users want

Drop a video onto the project as a reference to animate over (rotoscoping, timing a scene to live action) and, less often, as an element in the final render.

## Proposed shape

- **A new layer kind, `video`**, like `image` and `audio`: it names a media file, an offset (the project frame where the clip starts) and a transform and opacity like any layer. It plays at the project's frame rate; a clip at another rate shows its nearest frame.
- **A proxy, not the original.** Scrubbing needs random access to any frame, which long-GOP H.264 cannot give quickly. On import, the user's own FFmpeg (found by `fanimate_export::ffmpeg::find`, never shipped, see `docs/legal/video-export.md`) converts the clip to a proxy: a picture sequence or an intra-frame codec at a reduced size (longest side 960 px). The proxy lives in `Document::media`; the original is only referenced by path so a project does not balloon, with an option to embed it.
- **Without FFmpeg**, the layer cannot be made. The import says what is missing and how to get it, as video export already does for formats the computer cannot make.
- **Sound** from the clip is split off to an audio layer through the same path as audio import.
- **Export** draws the layer from the proxy by default (a preview-quality render) or from the original through FFmpeg for the final render. That choice, and whether the final render may ever use the proxy, needs deciding.

## Open questions

1. **File size.** A proxy at 960 px of a 60 s clip is tens of megabytes as a picture sequence. Is an intra-frame codec in the `.fnm` acceptable, and which one can the app decode without a GPL codec? Fanimate links no FFmpeg, so decoding the proxy must use a permissively licensed decoder (or the system's, as `fanimate-oscodec` does for encoding).
2. **Format version.** A new layer kind needs a version bump (6), a validator entry, a migration (none needed: older files have no video layers) and a decision on what an older reader does with the layer (it must refuse the file rather than drop the layer silently).
3. **Frame accuracy.** Variable frame rate clips drift against a fixed project rate. The proxy step should resample to a constant rate, at the cost of one more conversion.
4. **Time budget.** Gate 1 allows no UI action over 100 ms. The proxy has to be built off the UI thread with progress shown (status bar and, on Windows, the taskbar), like the render queue.
5. **Licensing of codecs in the user's files.** Some containers carry patent-encumbered codecs. Because FFmpeg is the user's own, decoding stays their responsibility, but the web build has no FFmpeg at all: video layers would not play there, and that should be stated.
6. **Cut-out and masking.** Is chroma key or a rotoscope matte in scope? Assumed not.

## Not decided

- Whether the first version is reference-only (never in the render).
- Whether a clip can be trimmed in the timeline or only offset.
