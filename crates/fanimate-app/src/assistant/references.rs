//! A project or a video attached to a message as a reference: a sheet of
//! frames the model sees, and a short account of what is in it. Both are read
//! on the thread that reads attachments, and nothing here writes to the file
//! or to the open project.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fanimate_api::Api;
use fanimate_core::{Document, LayerId, LayerKind, Vec2};
use fanimate_editor::Editor;
use fanimate_export::snapshot::{self, Request, Snapshot};
use fanimate_export::video::{self, Probe, sheet};
use fanimate_render::Gpu;

use super::message::{Kind, Loaded, prepare};

/// Frames on the sheet of an attached project.
const PROJECT_FRAMES: i32 = 8;

/// Layers and bones named in an account, at most: a model asks for the rest.
const MOST_LAYERS: usize = 80;
const MOST_BONES: usize = 120;

/// Whether a file is a project that can be attached.
pub fn is_project(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("fnm"))
}

/// The layered picture files that can be attached.
pub const LAYERED_EXTENSIONS: [&str; 2] = ["psd", "ora"];

/// The largest layered file that is read.
const MOST_LAYERED_BYTES: u64 = 256 * 1024 * 1024;
/// The largest page a layered file is laid out on. The picture drawn of it is
/// far smaller.
const MOST_LAYERED_SIDE: f32 = 100_000.0;

/// Whether a file is a Photoshop or OpenRaster file.
pub fn is_layered(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| LAYERED_EXTENSIONS.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// Add the layers of a Photoshop or OpenRaster file to `editor`, as a group.
pub fn import_layered(editor: &mut Editor, name: &str, bytes: &[u8]) -> Result<LayerId, String> {
    if name.to_ascii_lowercase().ends_with(".ora") {
        editor.import_ora(name, bytes)
    } else {
        editor.import_psd(name, bytes)
    }
}

/// The corners around the image layers, and their names, top first.
fn bounds_and_names(
    layers: &[fanimate_core::Layer],
    at: Vec2,
    bounds: &mut (Vec2, Vec2),
    names: &mut Vec<String>,
) {
    for layer in layers.iter().rev() {
        let at = at + layer.transform.position.base;
        match &layer.kind {
            LayerKind::Image(image) => {
                bounds.0 = bounds.0.min(at);
                bounds.1 = bounds.1.max(at + Vec2::new(image.width, image.height));
                let hidden = if layer.visible { "" } else { " (hidden)" };
                names.push(format!("\"{}\"{hidden}", layer.name));
            }
            kind => bounds_and_names(kind.children().map_or(&[][..], Vec::as_slice), at, bounds, names),
        }
    }
}

/// Read a Photoshop or OpenRaster file to attach: a flat picture of it for the
/// model to look at, and the file itself to place.
pub fn layered(path: &Path, folder: &Path) -> Result<Loaded, String> {
    let name = name_of(path);
    let failed = |e: String| format!("\"{name}\" could not be read: {e}");
    let size = std::fs::metadata(path).map_err(|e| failed(e.to_string()))?.len();
    if size > MOST_LAYERED_BYTES {
        return Err(failed("it is over 256 MB".to_owned()));
    }
    let bytes: Arc<[u8]> = std::fs::read(path).map_err(|e| failed(e.to_string()))?.into();
    let mut editor = Editor::new(Document::new("Attachment", 1.0, 1.0, 24.0));
    import_layered(&mut editor, &name, &bytes).map_err(failed)?;
    let mut bounds = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    let mut names = Vec::new();
    bounds_and_names(&editor.doc.layers, Vec2::ZERO, &mut bounds, &mut names);
    let page = (bounds.1 - bounds.0).clamp(Vec2::ONE, Vec2::splat(MOST_LAYERED_SIDE));
    let count = names.len();
    names.truncate(MOST_LAYERS);
    let note = format!("{count} layers, top first: {}.", names.join(", "));
    let mut doc = editor.doc;
    // the page is what the layers cover
    for layer in &mut doc.layers {
        layer.transform.position.base -= bounds.0;
    }
    (doc.width, doc.height) = (page.x, page.y);
    // drawn on nothing, so see-through parts of the artwork stay so
    doc.background.a = 0.0;
    let gpu = Gpu::headless().map_err(|e| format!("there is no graphics adapter to draw with: {e}"))?;
    let request = Request {
        size: Some(1568.0),
        ..Request::default()
    };
    let picture = snapshot::take(&gpu, &doc, &request, doc.start)?;
    loaded(&picture, folder, name, note, Kind::Layers(bytes))
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Frames spread from the first to the last, both included.
fn spread(start: i32, end: i32, count: i32) -> Vec<f64> {
    let end = end.max(start);
    let count = count.min(end - start + 1).max(1);
    let mut frames: Vec<f64> = (0..count)
        .map(|i| {
            let along = if count == 1 {
                0.0
            } else {
                f64::from(i) / f64::from(count - 1)
            };
            (f64::from(start) + f64::from(end - start) * along).round()
        })
        .collect();
    frames.dedup();
    frames
}

/// A copy of a reference project that can be drawn: its video layers, whose
/// files this computer may not have, are left out.
pub fn drawable(doc: &Document) -> Document {
    fn hide(layers: &mut [fanimate_core::Layer]) {
        for layer in layers {
            if matches!(layer.kind, LayerKind::Video(_)) {
                layer.visible = false;
            }
            if let Some(children) = layer.kind.children_mut() {
                hide(children);
            }
        }
    }
    let mut doc = doc.clone();
    hide(&mut doc.layers);
    doc
}

/// Read a project to attach.
pub fn project(path: &Path, folder: &Path) -> Result<Loaded, String> {
    let name = name_of(path);
    let (doc, _) =
        fanimate_fnm::load_and_repair(path).map_err(|e| format!("\"{name}\" could not be opened: {e}"))?;
    let gpu = Gpu::headless().map_err(|e| format!("there is no graphics adapter to draw with: {e}"))?;
    let frames = spread(doc.start, doc.end, PROJECT_FRAMES);
    let request = Request {
        frames: Some(frames),
        size: Some(1568.0),
        ..Request::default()
    };
    let picture = snapshot::take(&gpu, &drawable(&doc), &request, doc.start)?;
    let note = account(&doc, &picture.frames);
    loaded(&picture, folder, name, note, Kind::Project(Arc::new(doc)))
}

/// What is in a reference project, in few words a model can act on.
pub fn account(doc: &Document, sheet_frames: &[i32]) -> String {
    let mut editor = Editor::new(doc.clone());
    let api = Api::new(&mut editor);
    let length = f64::from((doc.end - doc.start + 1).max(0)) / f64::from(doc.fps.max(1.0));
    let mut text = format!(
        "{}x{} pixels, {} frames a second, frames {} to {} ({length:.1} seconds).",
        doc.width as u32, doc.height as u32, doc.fps, doc.start, doc.end
    );
    let layers = api.layers();
    let lines: Vec<String> = layers
        .iter()
        .take(MOST_LAYERS)
        .map(|l| {
            let inside = l.parent.map_or_else(String::new, |p| format!(" in {p}"));
            format!("{} \"{}\" ({}{inside})", l.id, l.name, l.kind)
        })
        .collect();
    let _ = write!(text, "\nLayers, by id: {}.", lines.join(", "));
    if layers.len() > MOST_LAYERS {
        let _ = write!(text, " And {} more.", layers.len() - MOST_LAYERS);
    }
    let mut left = MOST_BONES;
    for layer in layers.iter().filter(|l| l.kind == "bone") {
        let Ok(bones) = api.bones_at(layer.id, Some(doc.start)) else {
            continue;
        };
        let Ok(serde_json::Value::Array(bones)) = serde_json::to_value(&bones) else {
            continue;
        };
        let named: Vec<String> = bones
            .iter()
            .take(left)
            .map(|b| {
                let parent = b["parent"]
                    .as_u64()
                    .map_or_else(String::new, |p| format!(" from {p}"));
                format!("{} \"{}\"{parent}", b["id"], b["name"].as_str().unwrap_or(""))
            })
            .collect();
        left -= named.len();
        let _ = write!(
            text,
            "\nBones of layer {} ({}), by id: {}.",
            layer.id,
            bones.len(),
            named.join(", ")
        );
    }
    let styles: Vec<String> = doc.styles.iter().map(|s| format!("\"{}\"", s.name)).collect();
    if !styles.is_empty() {
        let _ = write!(text, "\nSaved styles: {}.", styles.join(", "));
    }
    let frames: Vec<String> = sheet_frames.iter().map(i32::to_string).collect();
    let _ = write!(text, "\nIts sheet shows frames {}.", frames.join(", "));
    text
}

/// Read a video to attach.
pub fn clip(path: &Path, ffmpeg: Option<&Path>, folder: &Path) -> Result<Loaded, String> {
    let name = name_of(path);
    let failed = |e: video::VideoError| format!("\"{name}\": {e}");
    let ffmpeg = fanimate_export::ffmpeg::find(ffmpeg).ok_or_else(|| failed(video::VideoError::NoFfmpeg))?;
    let probe = video::probe(&ffmpeg, path).map_err(failed)?;
    let times = sheet::times(&probe, None, None, sheet::FRAMES)?;
    let drawn = sheet::sheet(&ffmpeg, path, &probe, &times).map_err(failed)?;
    let note = format!(
        "{:.2} seconds, {:.0} frames a second, {}x{} pixels{}. Its sheet shows {} frames, each numbered with its time.",
        probe.duration,
        probe.fps,
        probe.width,
        probe.height,
        if probe.sound { ", with sound" } else { "" },
        times.len()
    );
    let kind = Kind::Video(Box::new(Clip {
        path: path.to_path_buf(),
        ffmpeg,
        probe,
    }));
    loaded(&drawn.picture, folder, name, note, kind)
}

/// An attached video, to look at again.
pub struct Clip {
    pub path: PathBuf,
    pub ffmpeg: PathBuf,
    pub probe: Probe,
}

impl Clip {
    /// The sheet of a stretch of it, as a call's answer.
    pub fn look(&self, from: Option<f32>, to: Option<f32>) -> Result<serde_json::Value, String> {
        let times = sheet::times(&self.probe, from, to, sheet::FRAMES)?;
        let drawn = sheet::sheet(&self.ffmpeg, &self.path, &self.probe, &times).map_err(|e| e.to_string())?;
        let mut answer = drawn.picture.to_json()?;
        answer["times"] = serde_json::json!(
            drawn
                .times
                .iter()
                .map(|t| (f64::from(*t) * 100.0).round() / 100.0)
                .collect::<Vec<_>>()
        );
        Ok(answer)
    }
}

/// The attachment a sheet makes.
fn loaded(
    picture: &Snapshot,
    folder: &Path,
    name: String,
    note: String,
    kind: Kind,
) -> Result<Loaded, String> {
    let image = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())
        .ok_or("the sheet came out the wrong size")?;
    prepare(image.into(), folder, name, note, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layered_file_is_listed_top_first_on_a_page_that_holds_it() {
        let png = |w, h| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(w, h, image::Rgba([9, 9, 9, 255]))
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            out.into_inner()
        };
        let xml = br#"<image w="40" h="30"><stack><layer name="Arm" src="data/a.png" x="30" y="20"/><layer name="Body" src="data/b.png"/></stack></image>"#;
        let (a, b) = (png(10, 10), png(20, 30));
        let ora = fanimate_fnm::zip::write(&[
            ("mimetype", b"image/openraster".as_slice()),
            ("stack.xml", xml),
            ("data/a.png", &a),
            ("data/b.png", &b),
        ])
        .unwrap();
        let mut editor = Editor::new(Document::new("t", 1.0, 1.0, 24.0));
        import_layered(&mut editor, "rig.ora", &ora).unwrap();
        let mut bounds = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        let mut names = Vec::new();
        bounds_and_names(&editor.doc.layers, Vec2::ZERO, &mut bounds, &mut names);
        assert_eq!(names, ["\"Arm\"", "\"Body\""]);
        assert_eq!(bounds.1 - bounds.0, Vec2::new(40.0, 30.0));
        assert!(import_layered(&mut editor, "bad.psd", b"8BPSnot really").is_err());
    }

    #[test]
    fn a_layered_file_past_4096_pixels_is_shown_whole() {
        if Gpu::headless().is_err() {
            return;
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(200, 200, image::Rgba([9, 9, 9, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let xml = br#"<image w="6000" h="400"><stack><layer name="Far" src="data/a.png" x="5800" y="0"/><layer name="Near" src="data/a.png" x="0" y="200"/></stack></image>"#;
        let ora = fanimate_fnm::zip::write(&[
            ("mimetype", b"image/openraster".as_slice()),
            ("stack.xml", xml),
            ("data/a.png", png.get_ref()),
        ])
        .unwrap();
        let dir = std::env::temp_dir().join(format!("fanimate-wide-ora-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("wide.ora"), ora).unwrap();
        let loaded = layered(&dir.join("wide.ora"), &dir).unwrap();
        let shot = image::open(&loaded.file.path).unwrap().into_rgba8();
        std::fs::remove_dir_all(dir).ok();
        let far = shot.get_pixel(shot.width() - 20, 20).0;
        assert!(
            far[3] > 0 && far[0] < 40,
            "{far:?} of {}x{}",
            shot.width(),
            shot.height()
        );
    }

    #[test]
    fn frames_run_from_the_first_to_the_last() {
        assert_eq!(spread(1, 120, 8).first(), Some(&1.0));
        assert_eq!(spread(1, 120, 8).last(), Some(&120.0));
        assert_eq!(spread(1, 3, 8), [1.0, 2.0, 3.0]);
        assert_eq!(spread(5, 5, 8), [5.0]);
    }

    #[test]
    fn the_account_names_layers_bones_and_length() {
        let doc = fanimate_core::samples::hello();
        let before = doc.clone();
        let text = account(&doc, &[1, 60]);
        assert!(text.contains("frames 1 to") && text.contains("seconds"), "{text}");
        assert!(text.contains("Layers, by id:"), "{text}");
        assert!(text.ends_with("Its sheet shows frames 1, 60."), "{text}");
        assert_eq!(doc.layers.len(), before.layers.len());
    }
}
