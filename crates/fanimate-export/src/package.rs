//! Package Project: a copy of a project that another animator can open, as a
//! new folder or a zip of one. It holds the `.fnm`, every video it shows
//! (named by file name alone, so no folder or user name travels with it) and,
//! when asked, the installed fonts its text uses.
//!
//! Nothing is moved or changed: the project and the originals are only read.
//! Everything is written beside the destination under another name and
//! renamed into place at the end, so a stopped or failed package leaves
//! nothing behind.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use fanimate_core::video::is_unread;
use fanimate_core::{Document, LayerId, LayerKind};

use crate::video::{fingerprint, locate};

/// The most the files of a zip can add up to, with room for its headers.
const ZIP_LIMIT: u64 = u32::MAX as u64 - 1024 * 1024;

/// One video file the project uses.
#[derive(Clone, Debug)]
pub struct Video {
    /// The layers that show it.
    pub layers: Vec<LayerId>,
    /// The first of those layers, to name it by.
    pub layer_name: String,
    /// The file to copy; `None` when it is missing or has changed.
    pub file: Option<PathBuf>,
    /// Its file name in the package.
    pub name: String,
    pub bytes: u64,
}

/// A font the text uses that Fanimate does not ship.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    pub family: String,
    /// Whether this computer has it, so its files can be copied.
    pub installed: bool,
}

/// What a package of a project would hold.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The project's name, fit to be a file name.
    pub name: String,
    pub videos: Vec<Video>,
    pub fonts: Vec<Font>,
}

impl Plan {
    /// Look at what `doc` uses. `project` is where it is saved, if it is.
    /// Reads the ends of each video file, so call it off the UI thread.
    pub fn new(doc: &Document, project: Option<&Path>) -> Self {
        let name = project
            .and_then(Path::file_stem)
            .map_or_else(|| doc.name.clone(), |s| s.to_string_lossy().into_owned());
        let name = safe_name(&name, "Untitled");

        let mut used = Vec::new();
        let mut families = BTreeSet::new();
        doc.walk(|l| match &l.kind {
            LayerKind::Video(v) => used.push((l.id, l.name.clone(), v.source.clone(), v.fingerprint.clone())),
            LayerKind::Text(t) => {
                families.insert(t.look().family.trim().to_owned());
            }
            _ => {}
        });

        let mut videos: Vec<Video> = Vec::new();
        let mut known: HashMap<String, usize> = HashMap::new();
        for (id, layer_name, source, print) in used {
            let file = locate(&source, &print, project);
            // the same content is copied once
            let key = match &file {
                Some(f) if is_unread(&print) => f.display().to_string(),
                Some(_) => print,
                None => format!("missing {source}"),
            };
            if let Some(&at) = known.get(&key) {
                videos[at].layers.push(id);
                continue;
            }
            let bytes = file
                .as_deref()
                .and_then(|f| f.metadata().ok())
                .map_or(0, |m| m.len());
            known.insert(key, videos.len());
            let base = source.rsplit(['/', '\\']).next().unwrap_or_default();
            videos.push(Video {
                layers: vec![id],
                layer_name,
                name: safe_name(base, "video"),
                file,
                bytes,
            });
        }

        // no two files in the package share a name; a missing one keeps its own
        // first, so it can be dropped in beside the project later
        let mut taken: BTreeSet<String> = [format!("{name}.fnm"), "fonts".into(), "fonts.txt".into()]
            .iter()
            .map(|n| n.to_lowercase())
            .collect();
        let mut order: Vec<usize> = (0..videos.len()).collect();
        order.sort_by_key(|&i| videos[i].file.is_some());
        for i in order {
            let wanted = videos[i].name.clone();
            let (stem, ext) = split_extension(&wanted);
            let mut free = wanted.clone();
            let mut n = 2;
            while !taken.insert(free.to_lowercase()) {
                free = format!("{stem} ({n}){ext}");
                n += 1;
            }
            videos[i].name = free;
        }

        let bundled: Vec<String> = fanimate_text::fonts::families().map(str::to_lowercase).collect();
        let fonts = families
            .into_iter()
            .filter(|f| !f.is_empty() && !bundled.contains(&f.to_lowercase()))
            .map(|family| Font {
                installed: fanimate_text::fonts::find(&family).is_some(),
                family,
            })
            .collect();
        Self { name, videos, fonts }
    }

    pub fn missing(&self) -> impl Iterator<Item = &Video> {
        self.videos.iter().filter(|v| v.file.is_none())
    }

    /// The size of the videos to copy.
    pub fn bytes(&self) -> u64 {
        self.videos.iter().map(|v| v.bytes).sum()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// A zip file rather than a folder.
    pub zip: bool,
    /// Replace a zip file that is already there. A folder is never replaced.
    pub replace: bool,
    /// Copy the files of installed fonts.
    pub fonts: bool,
    /// Go on when a video is missing.
    pub without_missing: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error("missing video: {}. Relink it, or package without it", .0.join(", "))]
    Missing(Vec<String>),
    #[error("{0} is already there. Choose another name")]
    Exists(String),
    #[error("{0} is part of the project being packaged. Choose another name")]
    OwnFile(String),
    #[error("the package is too large for a zip file (over 4 GB). Save a folder instead")]
    TooLargeForZip,
    #[error("cancelled")]
    Cancelled,
    #[error("could not copy {0}: {1}")]
    Copy(String, std::io::Error),
    #[error("could not write the package: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not write the project: {0}")]
    Project(#[from] fanimate_fnm::FnmError),
}

/// What was written.
#[derive(Clone, Debug)]
pub struct Done {
    pub path: PathBuf,
    pub videos: usize,
    /// Missing videos that are not in the package, by name.
    pub left_out: Vec<String>,
    /// Fonts the other computer needs.
    pub fonts: Vec<String>,
    /// Font files copied.
    pub font_files: usize,
}

/// Removes what was being written unless it is kept.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = fs::remove_dir_all(&self.0);
        } else {
            let _ = fs::remove_file(&self.0);
        }
    }
}

/// A name beside `dest` that nothing has.
fn beside(dest: &Path, tag: &str) -> PathBuf {
    let base = dest.file_name().unwrap_or_default().to_string_lossy();
    let pid = std::process::id();
    (0u32..)
        .map(|n| dest.with_file_name(format!("{base}.{tag}-{pid}-{n}")))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dest.with_file_name(format!("{base}.{tag}")))
}

/// Write the package `plan` describes to `dest`: a folder to be made, or a zip
/// file. `progress` is told the video bytes done and in all, and cancels by
/// returning `false`.
pub fn write(
    doc: &Document,
    project: Option<&Path>,
    plan: &Plan,
    dest: &Path,
    options: Options,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Done, PackageError> {
    write_within(doc, project, plan, dest, options, progress, ZIP_LIMIT)
}

fn write_within(
    doc: &Document,
    project: Option<&Path>,
    plan: &Plan,
    dest: &Path,
    options: Options,
    progress: &mut dyn FnMut(u64, u64) -> bool,
    zip_limit: u64,
) -> Result<Done, PackageError> {
    let left_out: Vec<String> = plan.missing().map(|v| v.name.clone()).collect();
    if !left_out.is_empty() && !options.without_missing {
        return Err(PackageError::Missing(left_out));
    }
    let shown = dest.display().to_string();
    if dest.exists() {
        let same = |p: &Path| fs::canonicalize(p).is_ok_and(|p| fs::canonicalize(dest).is_ok_and(|d| p == d));
        if project.is_some_and(same) || plan.videos.iter().filter_map(|v| v.file.as_deref()).any(same) {
            return Err(PackageError::OwnFile(shown));
        }
        if !(options.zip && options.replace && dest.is_file()) {
            return Err(PackageError::Exists(shown));
        }
    }
    let total = plan.bytes();
    if options.zip && total > zip_limit {
        return Err(PackageError::TooLargeForZip);
    }
    if !progress(0, total) {
        return Err(PackageError::Cancelled);
    }

    // the folder the project is built in; for a zip it only holds the project
    let folder = Unfinished(beside(dest, "packaging"));
    fs::create_dir(&folder.0)?;
    let file_name = format!("{}.fnm", plan.name);
    let copy = packaged_document(doc, plan);
    let thumbnail = project.and_then(fanimate_fnm::read_thumbnail);
    fanimate_fnm::save_with_thumbnail(&copy, folder.0.join(&file_name), thumbnail.as_deref())?;
    // saving a large project takes a while, and Cancel may have been pressed
    if !progress(0, total) {
        return Err(PackageError::Cancelled);
    }

    let font_files = if options.fonts {
        font_files(plan)
    } else {
        Vec::new()
    };
    let needed: Vec<String> = plan.fonts.iter().map(|f| f.family.clone()).collect();
    let note = (!needed.is_empty()).then(|| {
        format!(
            "This project uses these fonts. Install them before opening it.\r\n\r\n{}\r\n",
            needed.join("\r\n")
        )
    });
    let videos = plan.videos.iter().filter_map(|v| Some((v, v.file.as_deref()?)));
    let mut copied = 0;
    let mut done = 0u64;

    if options.zip {
        // the project and the fonts count too; a picture sequence is large
        let project_bytes = fs::metadata(folder.0.join(&file_name))?.len();
        let font_bytes: u64 = font_files.iter().map(|(_, data)| data.len() as u64).sum();
        if total.saturating_add(project_bytes).saturating_add(font_bytes) > zip_limit {
            return Err(PackageError::TooLargeForZip);
        }
        let part = Unfinished(beside(dest, "part"));
        // the folder inside the zip must unpack on every system
        let stem = dest.file_stem().map(|s| s.to_string_lossy().into_owned());
        let top = safe_name(&stem.unwrap_or_default(), &plan.name);
        let mut zip = fanimate_fnm::zip::Stream::new(
            fs::File::create_new(&part.0)?,
            &fanimate_core::provenance::today(),
        );
        let project_file = fs::read(folder.0.join(&file_name))?;
        zip.add(
            &format!("{top}/{file_name}"),
            &mut project_file.as_slice(),
            &mut |_| progress(done, total),
        )
        .map_err(|e| stopped(e, &file_name))?;
        for (video, source) in videos {
            let from = fs::File::open(source).map_err(|e| PackageError::Copy(video.name.clone(), e))?;
            zip.add(&format!("{top}/{}", video.name), &mut { from }, &mut |n| {
                done += n;
                progress(done, total)
            })
            .map_err(|e| stopped(e, &video.name))?;
            copied += 1;
        }
        for (name, data) in &font_files {
            zip.add(&format!("{top}/fonts/{name}"), &mut data.as_slice(), &mut |_| {
                progress(done, total)
            })
            .map_err(|e| stopped(e, name))?;
        }
        if let Some(note) = &note {
            zip.add(&format!("{top}/fonts.txt"), &mut note.as_bytes(), &mut |_| true)?;
        }
        zip.finish()?.sync_all()?;
        // checked again: something may have appeared while the videos copied
        if !options.replace && dest.exists() {
            return Err(PackageError::Exists(shown));
        }
        fs::rename(&part.0, dest)?;
    } else {
        for (video, source) in videos {
            copy_file(source, &folder.0.join(&video.name), &mut |n| {
                done += n;
                progress(done, total)
            })
            .map_err(|e| stopped(e, &video.name))?;
            copied += 1;
        }
        if !font_files.is_empty() {
            let fonts = folder.0.join("fonts");
            fs::create_dir(&fonts)?;
            for (name, data) in &font_files {
                fs::write(fonts.join(name), data)?;
            }
        }
        if let Some(note) = &note {
            fs::write(folder.0.join("fonts.txt"), note)?;
        }
        // checked again: something may have appeared while the videos copied
        if dest.exists() {
            return Err(PackageError::Exists(shown));
        }
        fs::rename(&folder.0, dest)?;
    }
    Ok(Done {
        path: dest.to_path_buf(),
        videos: copied,
        left_out,
        fonts: needed,
        font_files: font_files.len(),
    })
}

fn stopped(e: std::io::Error, name: &str) -> PackageError {
    if e.kind() == std::io::ErrorKind::Interrupted {
        PackageError::Cancelled
    } else {
        PackageError::Copy(name.to_owned(), e)
    }
}

/// Copy `from` to the new file `to` in pieces, so it can be followed and
/// stopped, and check that what arrived is what was there.
fn copy_file(from: &Path, to: &Path, step: &mut dyn FnMut(u64) -> bool) -> std::io::Result<()> {
    use std::io::Error;
    let mut source = fs::File::open(from)?;
    let mut target = fs::File::create_new(to)?;
    pour(&mut source, &mut target, step)?;
    target.sync_all()?;
    if fingerprint(to)? != fingerprint(from)? {
        return Err(Error::other("the copy does not match the original"));
    }
    Ok(())
}

fn pour(
    source: &mut impl Read,
    target: &mut impl Write,
    step: &mut dyn FnMut(u64) -> bool,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let mut buf = vec![0u8; 1 << 18];
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            // a signal, not the user
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        target.write_all(&buf[..n])?;
        if !step(n as u64) {
            return Err(Error::new(ErrorKind::Interrupted, "cancelled"));
        }
    }
    Ok(())
}

/// The document as the package holds it: the timeline (not an action being
/// edited), with every video named by its file name in the package.
fn packaged_document(doc: &Document, plan: &Plan) -> Document {
    let mut copy = doc.mainline().into_owned();
    for video in &plan.videos {
        for &id in &video.layers {
            if let Some(LayerKind::Video(v)) = copy.find_mut(id).map(|l| &mut l.kind) {
                v.source.clone_from(&video.name);
            }
        }
    }
    copy
}

/// The files of the installed fonts: the regular face and, where it is another
/// file, the bold one.
fn font_files(plan: &Plan) -> Vec<(String, Vec<u8>)> {
    font_files_from(plan, |family, weight| {
        fanimate_text::fonts::find_weighted(family, weight).map(|f| f.data)
    })
}

fn font_files_from<'a>(plan: &Plan, find: impl Fn(&str, f32) -> Option<&'a [u8]>) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for font in plan.fonts.iter().filter(|f| f.installed) {
        for (weight, tag) in [(400.0, ""), (700.0, " Bold")] {
            let Some(data) = find(&font.family, weight) else {
                continue;
            };
            if out.iter().any(|(_, other)| other == data) {
                continue;
            }
            let ext = match data.get(..4) {
                Some(b"ttcf") => "ttc",
                Some(b"OTTO") => "otf",
                _ => "ttf",
            };
            let wanted = safe_name(&format!("{}{tag}.{ext}", font.family), "font.ttf");
            // two families can come to the same file name
            let (stem, ext) = split_extension(&wanted);
            let mut name = wanted.clone();
            let mut n = 2;
            while out
                .iter()
                .any(|(taken, _)| taken.to_lowercase() == name.to_lowercase())
            {
                name = format!("{stem} ({n}){ext}");
                n += 1;
            }
            out.push((name, data.to_vec()));
        }
    }
    out
}

/// `name` and its extension with the dot.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    }
}

/// A file name every system takes: no separators or reserved characters or
/// device names, and not too long.
fn safe_name(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if "<>:\"/\\|?*".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        return fallback.to_owned();
    }
    let (stem, ext) = split_extension(cleaned);
    let ext: String = ext.chars().take(16).collect();
    let mut stem: String = stem.chars().take(100).collect();
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let numbered = device.len() == 4
        && (device.starts_with("COM") || device.starts_with("LPT"))
        && device.ends_with(|c: char| c.is_ascii_digit());
    if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str()) {
        stem.insert(0, '_');
    }
    format!("{stem}{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanimate_core::Video as Clip;

    /// A scratch folder that goes when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("fanimate-package-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, path: &str, contents: &[u8]) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            path
        }

        fn names(&self, dir: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.0.join(dir))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn add_video(doc: &mut Document, name: &str, source: &Path, print: String) {
        let clip = Clip {
            source: source.display().to_string(),
            fingerprint: print,
            width: 320.0,
            height: 180.0,
            pixels: [320, 180],
            source_fps: 24.0,
            duration: 1.0,
            start: 1,
            trim_in: 0.0,
            trim_out: 1.0,
            sound: false,
            volume: 1.0,
        };
        let layer = doc.new_layer(name, LayerKind::Video(clip));
        doc.layers.push(layer);
    }

    /// A project with two different videos both called `take.mp4`, one of them
    /// used twice, and one that is gone.
    fn project(s: &Scratch) -> Document {
        let a = s.file("mine/a/take.mp4", &vec![1u8; 600_000]);
        let b = s.file("mine/b/take.mp4", b"other footage");
        let mut doc = Document::new("film", 320.0, 180.0, 24.0);
        add_video(&mut doc, "First", &a, fingerprint(&a).unwrap());
        add_video(&mut doc, "Second", &b, fingerprint(&b).unwrap());
        add_video(&mut doc, "Again", &a, fingerprint(&a).unwrap());
        add_video(
            &mut doc,
            "Lost",
            &s.0.join("mine/gone.mov"),
            "0000000000000000-1".into(),
        );
        doc
    }

    const GO: Options = Options {
        zip: false,
        replace: false,
        fonts: false,
        without_missing: true,
    };

    fn sources(doc: &Document) -> Vec<String> {
        let mut out = Vec::new();
        doc.walk(|l| {
            if let LayerKind::Video(v) = &l.kind {
                out.push(v.source.clone());
            }
        });
        out
    }

    #[test]
    fn a_folder_holds_the_project_and_its_videos_with_no_path_inside() {
        let s = Scratch::new("folder");
        let doc = project(&s);
        let before = sources(&doc);
        let plan = Plan::new(&doc, None);
        assert_eq!(plan.videos.len(), 3);

        let dest = s.0.join("out");
        let refused = write(&doc, None, &plan, &dest, Options::default(), &mut |_, _| true);
        assert!(matches!(refused, Err(PackageError::Missing(m)) if m == ["gone.mov"]));
        assert!(!dest.exists());

        let done = write(&doc, None, &plan, &dest, GO, &mut |_, _| true).unwrap();
        assert_eq!((done.videos, done.left_out.len()), (2, 1));
        assert_eq!(s.names("out"), ["film.fnm", "take (2).mp4", "take.mp4"]);
        // the open project and the originals are as they were
        assert_eq!(sources(&doc), before);
        assert_eq!(s.names("mine/a"), ["take.mp4"]);

        let bytes = fs::read(dest.join("film.fnm")).unwrap();
        let (read, _) = fanimate_fnm::load_archive("film.fnm", &bytes).unwrap();
        assert_eq!(
            sources(&read),
            ["take.mp4", "take (2).mp4", "take.mp4", "gone.mov"]
        );

        // moved elsewhere with the originals gone, every video is found
        fs::rename(&dest, s.0.join("theirs")).unwrap();
        fs::remove_dir_all(s.0.join("mine")).unwrap();
        let opened = s.0.join("theirs/film.fnm");
        let (read, _) = fanimate_fnm::load(&opened).unwrap();
        let mut found = 0;
        read.walk(|l| {
            if let LayerKind::Video(v) = &l.kind {
                found += usize::from(
                    Path::new(&v.source).is_absolute()
                        && locate(&v.source, &v.fingerprint, Some(&opened)).is_some(),
                );
            }
        });
        assert_eq!(found, 3);
    }

    #[test]
    fn a_zip_holds_one_folder_and_replaces_only_when_told() {
        let s = Scratch::new("zip");
        let doc = project(&s);
        let plan = Plan::new(&doc, None);
        let dest = s.file("film.zip", b"mine");
        let zip = Options { zip: true, ..GO };
        let kept = write(&doc, None, &plan, &dest, zip, &mut |_, _| true);
        assert!(matches!(kept, Err(PackageError::Exists(_))));
        assert_eq!(fs::read(&dest).unwrap(), b"mine");

        let replace = Options { replace: true, ..zip };
        write(&doc, None, &plan, &dest, replace, &mut |_, _| true).unwrap();
        let bytes = fs::read(&dest).unwrap();
        let archive = fanimate_fnm::zip::Archive::read(&bytes).unwrap();
        let mut names: Vec<&str> = archive.names().collect();
        names.sort_unstable();
        assert_eq!(names, ["film/film.fnm", "film/take (2).mp4", "film/take.mp4"]);
        assert_eq!(
            archive.get_checked("film/take.mp4").unwrap().unwrap().len(),
            600_000
        );
        assert_eq!(s.names("."), ["film.zip", "mine"]);
    }

    #[test]
    fn a_cancelled_or_failed_package_leaves_nothing() {
        let s = Scratch::new("cancel");
        let doc = project(&s);
        let plan = Plan::new(&doc, None);
        for zip in [false, true] {
            let dest = s.0.join(if zip { "out.zip" } else { "out" });
            let options = Options { zip, ..GO };
            let stopped = write(&doc, None, &plan, &dest, options, &mut |done, _| done == 0);
            assert!(matches!(stopped, Err(PackageError::Cancelled)), "{stopped:?}");
            assert_eq!(s.names("."), ["mine"]);
        }
        // a video that went away between looking and copying
        fs::remove_file(s.0.join("mine/b/take.mp4")).unwrap();
        for zip in [false, true] {
            let options = Options { zip, ..GO };
            let failed = write(&doc, None, &plan, &s.0.join("out"), options, &mut |_, _| true);
            assert!(matches!(failed, Err(PackageError::Copy(..))), "{failed:?}");
            assert_eq!(s.names("."), ["mine"]);
        }
    }

    #[test]
    fn a_folder_or_the_project_itself_is_never_written_over() {
        let s = Scratch::new("over");
        let doc = project(&s);
        fanimate_fnm::save(&doc, s.0.join("film.fnm")).unwrap();
        let project = s.0.join("film.fnm");
        let plan = Plan::new(&doc, Some(&project));
        let replace = Options {
            zip: true,
            replace: true,
            ..GO
        };
        let own = write(&doc, Some(&project), &plan, &project, replace, &mut |_, _| true);
        assert!(matches!(own, Err(PackageError::OwnFile(_))));
        let folder = write(&doc, Some(&project), &plan, &s.0.join("mine"), GO, &mut |_, _| {
            true
        });
        assert!(matches!(folder, Err(PackageError::Exists(_))));
    }

    #[test]
    fn the_folder_in_a_zip_has_a_name_every_system_takes() {
        let s = Scratch::new("top");
        let doc = project(&s);
        let plan = Plan::new(&doc, None);
        let dest = s.0.join("Scene 1 .zip");
        write(
            &doc,
            None,
            &plan,
            &dest,
            Options { zip: true, ..GO },
            &mut |_, _| true,
        )
        .unwrap();
        let bytes = fs::read(&dest).unwrap();
        let archive = fanimate_fnm::zip::Archive::read(&bytes).unwrap();
        assert!(
            archive.names().all(|n| n.starts_with("Scene 1/")),
            "{:?}",
            archive.names().collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_zip_that_appears_while_packaging_is_not_replaced() {
        let s = Scratch::new("appears");
        let doc = project(&s);
        let plan = Plan::new(&doc, None);
        let dest = s.0.join("film.zip");
        let zip = Options { zip: true, ..GO };
        let kept = write(&doc, None, &plan, &dest, zip, &mut |done, _| {
            if done > 0 {
                fs::write(&dest, b"theirs").unwrap();
            }
            true
        });
        assert!(matches!(kept, Err(PackageError::Exists(_))), "{kept:?}");
        assert_eq!(fs::read(&dest).unwrap(), b"theirs");
        assert_eq!(s.names("."), ["film.zip", "mine"]);
    }

    #[test]
    fn cancel_is_heard_when_there_is_no_video_to_copy() {
        let s = Scratch::new("cancel-project");
        let doc = Document::new("film", 320.0, 180.0, 24.0);
        let plan = Plan::new(&doc, None);
        for zip in [false, true] {
            let mut calls = 0;
            let options = Options { zip, ..GO };
            let stopped = write(&doc, None, &plan, &s.0.join("out"), options, &mut |_, _| {
                calls += 1;
                calls == 1
            });
            assert!(matches!(stopped, Err(PackageError::Cancelled)), "{stopped:?}");
            assert!(s.names(".").is_empty());
        }
    }

    #[test]
    fn the_project_counts_towards_the_size_of_a_zip() {
        let s = Scratch::new("limit");
        let doc = project(&s);
        let plan = Plan::new(&doc, None);
        let zip = Options { zip: true, ..GO };
        let dest = s.0.join("out.zip");
        let big = write_within(&doc, None, &plan, &dest, zip, &mut |_, _| true, plan.bytes() + 10);
        assert!(matches!(big, Err(PackageError::TooLargeForZip)), "{big:?}");
        assert_eq!(s.names("."), ["mine"]);
    }

    #[test]
    fn an_interrupted_read_is_tried_again() {
        struct Once(bool, &'static [u8]);
        impl Read for Once {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if std::mem::take(&mut self.0) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.1.read(buf)
            }
        }
        let mut out = Vec::new();
        pour(&mut Once(true, b"footage"), &mut out, &mut |_| true).unwrap();
        assert_eq!(out, b"footage");
    }

    #[test]
    fn two_font_files_never_share_a_name() {
        let long = "F".repeat(120);
        let plan = Plan {
            name: "film".into(),
            videos: Vec::new(),
            fonts: ["Foo", "Foo Bold", long.as_str()]
                .map(|family| Font {
                    family: family.to_owned(),
                    installed: true,
                })
                .to_vec(),
        };
        let files = font_files_from(&plan, |family, weight| match (family, weight > 500.0) {
            ("Foo", false) => Some(b"one".as_slice()),
            ("Foo", true) => Some(b"two".as_slice()),
            ("Foo Bold", _) => Some(b"three".as_slice()),
            (_, false) => Some(b"four".as_slice()),
            (_, true) => Some(b"five".as_slice()),
        });
        let names: BTreeSet<String> = files.iter().map(|(n, _)| n.to_lowercase()).collect();
        assert_eq!((files.len(), names.len()), (5, 5), "{names:?}");
    }

    #[test]
    fn names_are_fit_for_any_system() {
        assert_eq!(safe_name("a:b?.mp4", "v"), "a_b_.mp4");
        assert_eq!(safe_name("CON.mp4", "v"), "_CON.mp4");
        assert_eq!(safe_name(" . ", "video"), "video");
        assert_eq!(split_extension(".hidden"), (".hidden", ""));
    }
}
