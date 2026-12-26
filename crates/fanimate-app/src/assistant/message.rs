//! What goes with a message besides its words: attachments (pictures, pasted,
//! dropped or chosen; projects and videos) and the layers, bones and styles
//! named with `@`.
//!
//! Attachments are read on a thread and made into a picture small enough to
//! send. An attachment is a reference for the model: it becomes part of the
//! project only when the person asks for a picture to be placed, and the file
//! it came from is never written. Names are looked up when the message is
//! sent, so what is typed by hand works as well as what is picked.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

use eframe::egui;
use fanimate_agent::cli::Attachment;
use fanimate_core::{Document, Layer, LayerKind};
use fanimate_export::snapshot::base64;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};

use super::{Picture, references};

/// The longest side of a picture that is sent. Models see no more than this.
const LONGEST: u32 = 1568;

/// A PNG larger than this is sent as a JPEG.
const LARGEST_PNG: usize = 1_500_000;

/// The longest side of the small copy in the panel.
const SMALL: u32 = 240;

/// Files made for agents that read a picture from the disk are kept this long.
const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// The most pictures one message takes.
pub const MOST: usize = 8;

/// A message, written and not yet sent.
#[derive(Clone, Default)]
pub struct Message {
    pub text: String,
    pub pictures: Vec<Attached>,
    /// What was picked from the list.
    pub picked: Vec<Named>,
}

impl Message {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.pictures.is_empty()
    }
}

/// What an attachment is.
pub enum Kind {
    /// The file as it was, turned the right way up: what is placed.
    Picture {
        original: Arc<[u8]>,
        width: u32,
        height: u32,
    },
    Project(Arc<Document>),
    Video(Box<references::Clip>),
    /// A Photoshop or OpenRaster file, placed as separate image layers.
    Layers(Arc<[u8]>),
}

/// Something that goes with a message.
#[derive(Clone)]
pub struct Attached {
    /// The number the model names it by.
    pub id: u32,
    /// The picture that is sent: the picture itself, or a sheet of frames.
    pub file: Attachment,
    pub picture: Picture,
    pub name: String,
    /// What the model is told besides the picture.
    pub note: String,
    pub kind: Arc<Kind>,
}

impl Attached {
    /// The line that tells the model about it.
    pub fn told(&self) -> String {
        let (id, name, note) = (self.id, &self.name, &self.note);
        match &*self.kind {
            Kind::Picture { width, height, .. } => format!(
                "Attachment {id}: picture \"{name}\", {width}x{height} pixels, to look at. Call place_picture with {id} only when the user asks for it on the canvas."
            ),
            Kind::Project(_) => format!(
                "Attachment {id}: the project \"{name}\", a reference you cannot change (inspect_attachment looks closer). It is not the open project.\n{note}"
            ),
            Kind::Layers(_) => format!(
                "Attachment {id}: the layered picture \"{name}\", to look at. {note} Call place_picture with {id} only when the user asks for it on the canvas: its layers come in as separate image layers."
            ),
            Kind::Video(_) => format!(
                "Attachment {id}: the video \"{name}\", a reference (inspect_attachment looks closer at a stretch). {note} Call place_video with {id} only when the user asks for it on the canvas."
            ),
        }
    }
}

/// Something picked from the `@` list: what it is, its id and its name.
pub type Named = (What, u32, String);

/// An attachment that has been read.
pub struct Loaded {
    pub name: String,
    pub note: String,
    pub kind: Kind,
    pub file: Attachment,
    pub small: egui::ColorImage,
    /// The bytes of the file, to preview it.
    pub full: Arc<[u8]>,
}

/// Where an attachment comes from.
pub enum From {
    Files(Vec<PathBuf>),
    Clipboard,
}

/// Whether a file is a picture that can be sent.
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// Whether a file can be attached: a picture, layered or not, a video or a
/// project.
pub fn is_reference(path: &Path) -> bool {
    is_picture(path)
        || references::is_layered(path)
        || references::is_project(path)
        || fanimate_export::video::is_video_path(path)
}

/// What reading one or more attachments came to.
pub type Read = Vec<Result<Loaded, String>>;

/// Read attachments on a thread. One answer comes back for all of them.
pub fn load(ctx: &egui::Context, from: From, folder: PathBuf, ffmpeg: Option<PathBuf>) -> Receiver<Read> {
    let (done, read) = mpsc::channel();
    let ctx = ctx.clone();
    let work = move || {
        tidy(&folder);
        let read = match from {
            From::Files(files) => files
                .iter()
                .map(|f| {
                    if references::is_project(f) {
                        references::project(f, &folder)
                    } else if references::is_layered(f) {
                        references::layered(f, &folder)
                    } else if fanimate_export::video::is_video_path(f) {
                        references::clip(f, ffmpeg.as_deref(), &folder)
                    } else {
                        from_file(f, &folder)
                    }
                })
                .collect(),
            From::Clipboard => from_clipboard(&folder),
        };
        let _ = done.send(read);
        ctx.request_repaint();
    };
    // without a thread the sender goes with the closure, and the receiver says that nothing comes
    let _ = std::thread::Builder::new()
        .name("fanimate-read-picture".into())
        .spawn(work);
    read
}

fn from_file(path: &Path, folder: &Path) -> Result<Loaded, String> {
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    if !is_picture(path) {
        return Err(format!(
            "\"{name}\" cannot be sent. Use a picture, a video or a Fanimate project."
        ));
    }
    read(path)
        .and_then(|(picture, turned)| {
            // the file itself is kept to be placed, unless it lies on its side
            let original = if turned {
                png(&picture.to_rgba8())?
            } else {
                std::fs::read(path).map_err(|e| e.to_string())?
            };
            whole(picture, original, name.clone(), folder)
        })
        .map_err(|why| format!("\"{name}\" could not be read: {why}"))
}

/// An attached picture: the small copy to send and the whole one to place.
fn whole(picture: DynamicImage, original: Vec<u8>, name: String, folder: &Path) -> Result<Loaded, String> {
    let kind = Kind::Picture {
        original: original.into(),
        width: picture.width(),
        height: picture.height(),
    };
    prepare(picture, folder, name, String::new(), kind)
}

/// The picture the right way up, and whether it had to be turned.
fn read(path: &Path) -> Result<(DynamicImage, bool), String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    decoder.set_limits(limits).map_err(|e| e.to_string())?;
    // a phone writes a photo on its side and says so
    let turned = decoder.orientation().map_err(|e| e.to_string())?;
    let on_its_side = turned != image::metadata::Orientation::NoTransforms;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    picture.apply_orientation(turned);
    Ok((picture, on_its_side))
}

fn from_clipboard(folder: &Path) -> Vec<Result<Loaded, String>> {
    let mut clipboard = match arboard::Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(e) => return vec![Err(format!("The clipboard could not be read: {e}"))],
    };
    if let Ok(copied) = clipboard.get_image() {
        let picture = RgbaImage::from_raw(
            copied.width as u32,
            copied.height as u32,
            copied.bytes.into_owned(),
        );
        return vec![
            picture
                .ok_or_else(|| "The copied picture could not be read.".to_owned())
                .and_then(|p| {
                    let original = png(&p)?;
                    whole(p.into(), original, "Pasted picture".to_owned(), folder)
                }),
        ];
    }
    // files copied in the file manager
    let files = clipboard.get().file_list().unwrap_or_default();
    if files.is_empty() {
        return vec![Err("There is no picture on the clipboard.".to_owned())];
    }
    files.iter().take(MOST).map(|f| from_file(f, folder)).collect()
}

fn png(picture: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Make a picture small enough to send, and write it where an agent can read it.
pub(super) fn prepare(
    mut picture: DynamicImage,
    folder: &Path,
    name: String,
    note: String,
    kind: Kind,
) -> Result<Loaded, String> {
    if picture.width().max(picture.height()) > LONGEST {
        picture = picture.resize(LONGEST, LONGEST, image::imageops::FilterType::CatmullRom);
    }
    let picture = picture.into_rgba8();
    let small = DynamicImage::from(picture.clone())
        .thumbnail(SMALL.min(picture.width()), SMALL.min(picture.height()))
        .into_rgba8();
    let (bytes, format) = encode(&picture)?;
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let path = folder.join(format!(
        "picture-{}-{}.{format}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&path, &bytes))
        .map_err(|e| e.to_string())?;
    Ok(Loaded {
        name,
        note,
        kind,
        full: bytes.as_slice().into(),
        file: Attachment {
            path,
            mime: format!("image/{}", if format == "jpg" { "jpeg" } else { format }),
            data: base64(&bytes),
        },
        small: egui::ColorImage::from_rgba_unmultiplied(
            [small.width() as usize, small.height() as usize],
            small.as_raw(),
        ),
    })
}

/// PNG, which keeps line art sharp, or JPEG over white for a photo too large for it.
fn encode(picture: &RgbaImage) -> Result<(Vec<u8>, &'static str), String> {
    let write = |picture: DynamicImage, format| {
        let mut out = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut out, format)
            .map(|()| out.into_inner())
            .map_err(|e| e.to_string())
    };
    let png = write(picture.clone().into(), image::ImageFormat::Png)?;
    if png.len() <= LARGEST_PNG {
        return Ok((png, "png"));
    }
    let flat = image::RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0;
        let over = |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8;
        image::Rgb([over(r), over(g), over(b)])
    });
    Ok((write(flat.into(), image::ImageFormat::Jpeg)?, "jpg"))
}

/// Remove the files of earlier days. Only files this module names are touched.
fn tidy(folder: &Path) {
    let now = SystemTime::now();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|m| now.duration_since(m).is_ok_and(|age| age > KEPT_FOR));
        if old && entry.file_name().to_string_lossy().starts_with("picture-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What an `@` name stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Layer,
    /// A bone, of the bone layer with this id.
    Bone(u32),
    Style,
}

/// Something that can be named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub what: What,
    /// A layer's id, a bone's id, or a style's place in the list.
    pub id: u32,
    pub name: String,
    /// The group a layer is in, or the layer a bone belongs to.
    pub group: String,
    /// A style's settings, so the model needs no other call to know them.
    pub about: String,
}

impl Choice {
    /// What the list says beside the name.
    pub fn detail(&self) -> String {
        match self.what {
            What::Layer => self.group.clone(),
            What::Bone(_) => format!("Bone in {}", self.group),
            What::Style => "Style".to_owned(),
        }
    }

    fn picked(&self, picked: &[Named]) -> bool {
        picked
            .iter()
            .any(|(what, id, _)| *what == self.what && *id == self.id)
    }
}

/// Everything with a name: layers (top of the stack first, as the Layers panel
/// lists them), then bones, then saved styles.
pub fn choices(doc: &Document) -> Vec<Choice> {
    fn go(layers: &[Layer], group: &str, out: &mut Vec<Choice>, bones: &mut Vec<Choice>) {
        for layer in layers.iter().rev() {
            if !layer.name.trim().is_empty() {
                out.push(Choice {
                    what: What::Layer,
                    id: layer.id.0,
                    name: layer.name.clone(),
                    group: group.to_owned(),
                    about: String::new(),
                });
            }
            if let LayerKind::Bone { skeleton, .. } = &layer.kind {
                bones.extend(
                    skeleton
                        .bones
                        .iter()
                        .filter(|b| !b.name.trim().is_empty())
                        .map(|b| Choice {
                            what: What::Bone(layer.id.0),
                            id: b.id,
                            name: b.name.clone(),
                            group: layer.name.clone(),
                            about: String::new(),
                        }),
                );
            }
            if let Some(children) = layer.kind.children() {
                go(children, &layer.name, out, bones);
            }
        }
    }
    let (mut out, mut bones) = (Vec::new(), Vec::new());
    go(&doc.layers, "", &mut out, &mut bones);
    out.append(&mut bones);
    out.extend(
        doc.styles
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.name.trim().is_empty())
            .map(|(i, s)| Choice {
                what: What::Style,
                id: i as u32,
                name: s.name.clone(),
                group: String::new(),
                about: format!(
                    "line {}, width {}, {}{}",
                    s.line.to_hex(),
                    s.width,
                    s.fill
                        .map_or_else(|| "no fill".to_owned(), |c| format!("fill {}", c.to_hex())),
                    if s.outline { "" } else { ", no outline" }
                ),
            }),
    );
    out
}

/// Whether an `@` at this byte begins a name (it does not in an address).
fn begins_name(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

/// Whether `text` begins with `name` as a whole, whatever its capitals.
fn begins_with(text: &str, name: &str) -> bool {
    text.get(..name.len())
        .is_some_and(|t| t.eq_ignore_ascii_case(name))
        && text[name.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric())
}

/// The name being typed at the cursor (counted in characters): the byte its
/// `@` is at, and what follows it so far.
pub fn being_named(text: &str, cursor: usize, picked: &[Named]) -> Option<(usize, String)> {
    let end = text
        .char_indices()
        .nth(cursor)
        .map_or(text.len(), |(byte, _)| byte);
    let line = text[..end].rfind('\n').map_or(0, |i| i + 1);
    let at = line + text[line..end].rfind('@')?;
    let typed = &text[at + 1..end];
    let done = picked
        .iter()
        .any(|(_, _, name)| typed.len() > name.len() && begins_with(typed, name));
    (begins_name(text, at) && !done && typed.chars().count() <= 60).then(|| (at, typed.to_owned()))
}

/// The layers a typed name may mean: those that begin with it, then those
/// that have it anywhere.
pub fn matching(typed: &str, layers: &[Choice]) -> Vec<Choice> {
    let typed = typed.to_lowercase();
    let mut found: Vec<(bool, &Choice)> = layers
        .iter()
        .filter_map(|l| {
            let at = l.name.to_lowercase().find(&typed)?;
            Some((at != 0, l))
        })
        .collect();
    found.sort_by_key(|(later, _)| *later);
    found.into_iter().map(|(_, l)| l.clone()).collect()
}

/// The layers a message names with `@`. The longest name that fits is meant,
/// and of layers with the same name the picked ones, or all when none was.
pub fn named(text: &str, layers: &[Choice], picked: &[Named]) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for (at, _) in text.match_indices('@') {
        if !begins_name(text, at) {
            continue;
        }
        let rest = &text[at + 1..];
        let Some(longest) = layers
            .iter()
            .filter(|l| begins_with(rest, &l.name))
            .map(|l| l.name.len())
            .max()
        else {
            continue;
        };
        let same: Vec<&Choice> = layers
            .iter()
            .filter(|l| l.name.len() == longest && begins_with(rest, &l.name))
            .collect();
        let chosen: Vec<&Choice> = same.iter().copied().filter(|l| l.picked(picked)).collect();
        for layer in if chosen.is_empty() { same } else { chosen } {
            if !out.contains(layer) {
                out.push(layer.clone());
            }
        }
    }
    out
}

/// What a message names, for the model.
pub fn named_text(named: &[Choice]) -> Option<String> {
    let of = |wanted: fn(What) -> bool, line: fn(&Choice) -> String| {
        let list: Vec<String> = named.iter().filter(|c| wanted(c.what)).map(line).collect();
        (!list.is_empty()).then(|| list.join(", "))
    };
    let layers = of(
        |w| w == What::Layer,
        |l| match l.group.as_str() {
            "" => format!("{} \"{}\"", l.id, l.name),
            group => format!("{} \"{}\" (in \"{group}\")", l.id, l.name),
        },
    )
    .map(|list| format!("Layers the message names with @, by id: {list}."));
    let bones = of(
        |w| matches!(w, What::Bone(_)),
        |b| {
            let layer = match b.what {
                What::Bone(layer) => layer,
                _ => 0,
            };
            format!("bone {} \"{}\" of layer {layer} \"{}\"", b.id, b.name, b.group)
        },
    )
    .map(|list| format!("Bones the message names with @, by id: {list}."));
    let styles = of(|w| w == What::Style, |s| format!("\"{}\" ({})", s.name, s.about))
        .map(|list| format!("Saved styles the message names with @ (apply_style takes the name): {list}."));
    let all: Vec<String> = [layers, bones, styles].into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> Vec<Choice> {
        [
            (1, "Boy", ""),
            (2, "Boy left arm", "Boy"),
            (3, "Hand", "Boy left arm"),
            (4, "Hand", "Boy right arm"),
            (5, "Sun", ""),
        ]
        .map(|(id, name, group)| Choice {
            what: What::Layer,
            id,
            name: name.into(),
            group: group.into(),
            about: String::new(),
        })
        .to_vec()
    }

    fn ids(found: &[Choice]) -> Vec<u32> {
        found.iter().map(|l| l.id).collect()
    }

    #[test]
    fn a_name_is_offered_while_it_is_typed() {
        assert_eq!(being_named("Move @le", 8, &[]), Some((5, "le".into())));
        assert_eq!(being_named("@", 1, &[]), Some((0, String::new())));
        assert_eq!(being_named("₦ @Bo then", 5, &[]), Some((4, "Bo".into())));
        assert_eq!(being_named("write to me@home", 16, &[]), None, "an address");
        assert_eq!(being_named("@Boy\nnext", 9, &[]), None, "another line");
        let picked = [(What::Layer, 1, "Boy".to_owned())];
        assert_eq!(being_named("@Boy walks", 10, &picked), None, "already picked");
        assert_eq!(being_named("@Boyish", 7, &picked), Some((0, "Boyish".into())));
    }

    #[test]
    fn layers_that_begin_with_it_come_first() {
        assert_eq!(ids(&matching("ha", &choices())), [3, 4]);
        assert_eq!(ids(&matching("ARM", &choices())), [2]);
        let mut list = choices();
        list.insert(
            0,
            Choice {
                what: What::Layer,
                id: 9,
                name: "The sun".into(),
                group: String::new(),
                about: String::new(),
            },
        );
        assert_eq!(ids(&matching("sun", &list)), [5, 9]);
        assert!(matching("moon", &list).is_empty());
    }

    #[test]
    fn a_message_names_the_longest_layer_that_fits() {
        let list = choices();
        assert_eq!(ids(&named("Bend @Boy left arm at 12", &list, &[])), [2]);
        assert_eq!(ids(&named("@boy, look at @Sun.", &list, &[])), [1, 5]);
        assert_eq!(ids(&named("@Boyish @Moon a@Sun", &list, &[])), Vec::<u32>::new());
        assert_eq!(ids(&named("Turn @Hand", &list, &[])), [3, 4]);
        assert_eq!(
            ids(&named("Turn @Hand", &list, &[(What::Layer, 4, "Hand".into())])),
            [4]
        );
        let text = named_text(&named("@Hand", &list, &[(What::Layer, 4, "Hand".into())])).unwrap();
        assert!(text.contains("4 \"Hand\" (in \"Boy right arm\")"));
        assert_eq!(named_text(&[]), None);
    }

    #[test]
    fn bones_and_styles_are_named_as_layers_are() {
        let mut doc = fanimate_core::Document::new("Scene", 640.0, 480.0, 24.0);
        let mut skeleton = fanimate_core::Skeleton::default();
        skeleton.add("Forearm", None, fanimate_core::Vec2::ZERO, 50.0, 0.0);
        let layer = doc.new_layer(
            "Rig",
            LayerKind::Bone {
                skeleton,
                children: Vec::new(),
            },
        );
        let rig = layer.id.0;
        doc.layers.push(layer);
        let mut ed = fanimate_editor::Editor::new(doc);
        let mut style = fanimate_editor::StyleBook::new(Vec::new(), "").saved().to_vec();
        style.clear();
        ed.doc.styles = vec![
            serde_json::from_value(serde_json::json!({
                "name": "Ink", "line": "#102030", "width": 3.0, "outline": true,
                "smoothing": 0.0, "taper": 0.0, "pressure": false
            }))
            .unwrap(),
        ];
        let all = super::choices(&ed.doc);
        let text = named_text(&named("Bend @Forearm with @Ink", &all, &[])).unwrap();
        assert!(
            text.contains(&format!("\"Forearm\" of layer {rig} \"Rig\"")),
            "{text}"
        );
        assert!(
            text.contains("\"Ink\" (line #102030, width 3, no fill)"),
            "{text}"
        );
    }

    #[test]
    fn a_large_picture_is_made_small_enough_to_send() {
        let folder = std::env::temp_dir().join(format!("fanimate-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("wide.PNG");
        RgbaImage::from_pixel(3000, 30, image::Rgba([200, 10, 10, 255]))
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let loaded = from_file(&path, &folder).unwrap();
        assert_eq!(loaded.file.mime, "image/png");
        let Kind::Picture { original, width, .. } = &loaded.kind else {
            panic!("a picture")
        };
        assert_eq!(
            (*width, &original[..]),
            (3000, &std::fs::read(&path).unwrap()[..])
        );
        let sent = image::open(&loaded.file.path).unwrap();
        assert_eq!((sent.width(), sent.height()), (LONGEST, 16));
        assert!(loaded.small.size[0] <= SMALL as usize);
        std::fs::write(folder.join("bad.png"), b"not a picture").unwrap();
        let why = |name: &str| from_file(&folder.join(name), &folder).err().unwrap();
        assert!(why("bad.png").contains("\"bad.png\" could not be read"));
        assert!(why("film.mov").contains("cannot be sent"));
        assert!(why("gone.png").contains("could not be read"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_photo_too_large_for_png_is_sent_as_jpeg_over_white() {
        // noise does not compress
        let mut seed = 7u32;
        let noise = RgbaImage::from_fn(900, 900, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [r, g, b, _] = seed.to_be_bytes();
            image::Rgba([r, g, b, 255])
        });
        let (bytes, kind) = encode(&noise).unwrap();
        assert_eq!(kind, "jpg");
        assert!(image::load_from_memory(&bytes).is_ok());
    }
}
