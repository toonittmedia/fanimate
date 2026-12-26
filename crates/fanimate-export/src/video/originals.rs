//! Video in exports: every frame decoded from the file itself, at its own
//! size. Frames are asked for in order, so FFmpeg runs once per clip and is
//! read straight through; a jump starts it again from there.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};

use fanimate_core::video::Video;
use fanimate_core::{Document, Frame, Layer, LayerId, LayerKind};
use fanimate_render::{Gpu, Offscreen};

use super::{command, input, locate};
use crate::sound::Decoded;

/// The longest side an export decodes; no picture Fanimate writes is larger.
const MAX_SIDE: u32 = 4096;

/// The video layers that are on screen somewhere in frames `first..=last`,
/// with their names. Layers that are hidden, or inside hidden ones, are not.
pub fn shown(doc: &Document, first: Frame, last: Frame) -> Vec<(&Layer, &Video)> {
    fn walk<'a>(layers: &'a [Layer], out: &mut Vec<(&'a Layer, &'a Video)>) {
        for l in layers.iter().filter(|l| l.visible && !l.no_render) {
            match &l.kind {
                LayerKind::Video(v) => out.push((l, v)),
                kind => {
                    if let Some(children) = kind.children() {
                        walk(children, out);
                    }
                }
            }
        }
    }
    let mut all = Vec::new();
    walk(&doc.layers, &mut all);
    all.retain(|(_, v)| v.start <= last && v.last_frame(doc.fps) >= first);
    all
}

/// Point every video layer at its file where it is now (beside the project,
/// if it moved with it), for a copy of the document that will be exported
/// from somewhere else. A layer whose file is not found is left as it is.
pub fn locate_sources(doc: &mut Document, project: Option<&Path>) {
    let mut ids = Vec::new();
    doc.walk(|l| {
        if let LayerKind::Video(v) = &l.kind
            && let Some(file) = locate(&v.source, &v.fingerprint, project)
        {
            ids.push((l.id, file.display().to_string()));
        }
    });
    for (id, source) in ids {
        if let Some(LayerKind::Video(v)) = doc.find_mut(id).map(|l| &mut l.kind) {
            v.source = source;
        }
    }
}

struct Stream {
    child: Child,
    out: ChildStdout,
    /// The project frame the next picture read is for.
    next: Frame,
    width: u32,
    height: u32,
    picture: Vec<u8>,
    /// Numbers the picture, so the renderer uploads each one once.
    serial: usize,
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The clips of one document, being read for an export.
pub struct Originals {
    ffmpeg: PathBuf,
    files: HashMap<LayerId, PathBuf>,
    streams: HashMap<LayerId, Stream>,
    serial: usize,
}

impl Originals {
    /// Find FFmpeg and every file frames `first..=last` need. `None` when they
    /// show no video; an error, as a sentence, when something is not there.
    pub fn open(
        doc: &Document,
        first: Frame,
        last: Frame,
        ffmpeg: Option<&Path>,
        project: Option<&Path>,
    ) -> Result<Option<Self>, String> {
        let clips = shown(doc, first, last);
        if clips.is_empty() {
            return Ok(None);
        }
        let ffmpeg = crate::ffmpeg::find(ffmpeg).ok_or_else(|| super::VideoError::NoFfmpeg.to_string())?;
        let mut files = HashMap::new();
        for (layer, video) in clips {
            let file = locate(&video.source, &video.fingerprint, project).ok_or_else(|| {
                format!(
                    "the video for \"{}\" is missing or has changed ({}). Relink it in Properties, then export again",
                    layer.name, video.source
                )
            })?;
            files.insert(layer.id, file);
        }
        Ok(Some(Self {
            ffmpeg,
            files,
            streams: HashMap::new(),
            serial: 0,
        }))
    }

    fn start(&self, layer: LayerId, video: &Video, fps: f32, frame: Frame) -> Result<Stream, String> {
        let file = self
            .files
            .get(&layer)
            .ok_or("a video was added after the export began")?;
        let [w, h] = video.pixels;
        let shrink = (MAX_SIDE as f32 / w.max(h) as f32).min(1.0);
        let even = |v: u32| ((v as f32 * shrink).round() as u32 / 2 * 2).max(2);
        let (width, height) = (even(w), even(h));
        // a hair early, so rounding never skips the frame that starts there
        let from = (video.trim_in + (frame - video.start).max(0) as f32 / fps - 0.001).max(0.0);
        let mut cmd = command(&self.ffmpeg);
        cmd.args(["-loglevel", "error", "-ss", &format!("{from:.4}")]);
        input(&mut cmd, file);
        cmd.args(["-map", "0:V:0", "-an", "-sn"]);
        cmd.args([
            "-vf",
            &format!("fps={fps},scale={width}:{height}:in_range=auto:out_range=pc"),
        ]);
        cmd.args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("FFmpeg could not start ({e})"))?;
        let out = child.stdout.take().ok_or("FFmpeg gave no output")?;
        Ok(Stream {
            child,
            out,
            next: frame,
            width,
            height,
            picture: Vec::new(),
            serial: 0,
        })
    }

    /// The sound of every clip that has some, decoded from the files, by
    /// fingerprint.
    pub fn sounds(&self, doc: &Document) -> Result<HashMap<String, Decoded>, String> {
        let mut out = HashMap::new();
        let mut clips = Vec::new();
        doc.walk(|l| {
            if let LayerKind::Video(v) = &l.kind
                && v.sound
                && let Some(file) = self.files.get(&l.id)
            {
                clips.push((v.fingerprint.clone(), file, l.name.clone()));
            }
        });
        for (fingerprint, file, name) in clips {
            if out.contains_key(&fingerprint) {
                continue;
            }
            let mut cmd = command(&self.ffmpeg);
            cmd.args(["-loglevel", "error"]);
            input(&mut cmd, file);
            cmd.args(["-map", "0:a:0", "-vn", "-ac", "2", "-ar", "48000"]);
            cmd.args(["-f", "s16le", "pipe:1"]);
            let done = cmd
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("FFmpeg could not start ({e})"))?;
            if !done.status.success() {
                return Err(format!("FFmpeg could not read the sound of \"{name}\""));
            }
            let samples = done
                .stdout
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
                .collect();
            out.insert(
                fingerprint,
                Decoded {
                    rate: 48_000,
                    channels: 2,
                    samples,
                },
            );
        }
        Ok(out)
    }

    /// Put the picture of every clip on screen at `frame` into `target`,
    /// ready for it to draw that frame.
    pub fn feed(
        &mut self,
        gpu: &Gpu,
        target: &mut Offscreen,
        doc: &Document,
        frame: Frame,
    ) -> Result<(), String> {
        let clips = shown(doc, frame, frame);
        // a clip that has gone by gives back its process and its picture
        self.streams
            .retain(|id, _| clips.iter().any(|(layer, _)| layer.id == *id));
        for (layer, video) in clips {
            // the stream holds the picture for `next - 1` once it has read one
            let usable = self
                .streams
                .get(&layer.id)
                .is_some_and(|s| frame >= s.next - i32::from(!s.picture.is_empty()) && frame - s.next < 48);
            if !usable {
                let stream = self.start(layer.id, video, doc.fps.max(1.0), frame)?;
                self.streams.insert(layer.id, stream);
            }
            // out of the map while it is read, so another can be started
            let Some(mut stream) = self.streams.remove(&layer.id) else {
                continue;
            };
            while stream.next <= frame {
                let mut next = vec![0u8; stream.width as usize * stream.height as usize * 4];
                match stream.out.read_exact(&mut next) {
                    Ok(()) => {
                        stream.picture = next;
                        self.serial += 1;
                        stream.serial = self.serial;
                    }
                    // the last picture stands when the clip runs a frame short
                    Err(_) if !stream.picture.is_empty() => {}
                    Err(_) => {
                        // the file can end a little before its stated length:
                        // read up to the end and keep the last picture
                        let back = (doc.fps.max(1.0) as i32 * 2).min(frame - video.start);
                        let mut again = self.start(layer.id, video, doc.fps.max(1.0), frame - back)?;
                        while again.out.read_exact(&mut next).is_ok() {
                            again.picture.clone_from(&next);
                        }
                        if again.picture.is_empty() {
                            return Err(format!("FFmpeg could not read the video for \"{}\"", layer.name));
                        }
                        stream.picture = std::mem::take(&mut again.picture);
                        self.serial += 1;
                        stream.serial = self.serial;
                    }
                }
                stream.next += 1;
            }
            target.set_video(
                gpu,
                layer.id,
                stream.serial,
                stream.width,
                stream.height,
                &stream.picture,
            );
            self.streams.insert(layer.id, stream);
        }
        Ok(())
    }
}

/// Render `doc` at `frame` with its video, as straight-alpha sRGB RGBA8
/// pixels: [`fanimate_render::render_to_rgba`] for documents that may hold
/// clips.
pub fn render_to_rgba(
    gpu: &Gpu,
    doc: &Document,
    frame: f32,
    width: u32,
    height: u32,
    project: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let mut target = Offscreen::new(gpu, width, height);
    let at = frame.floor() as Frame;
    if let Some(mut clips) = Originals::open(doc, at, at, None, project)? {
        clips.feed(gpu, &mut target, doc, at)?;
    }
    target.draw(gpu, doc, frame);
    target.read_rgba(gpu).map_err(|e| e.to_string())
}
