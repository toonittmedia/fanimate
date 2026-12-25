//! Importers for other animation apps' projects.
//!
//! - **Moho** (`.moho`, `.mohoproj`; Anime Studio's `.anime` and
//!   `.animeproj`): vector layers, groups, bone layers with their skeleton
//!   and bone animation, layer and point binding, switch layers, and
//!   images that sit next to the project.
//! - **Adobe Animate** (`.fla`, `.xfl`): vector drawings, layers and
//!   folders, keyframes as frame-by-frame drawings, classic tweens on
//!   symbols, and graphic symbols.
//!
//! Each importer turns a file into an ordinary [`Document`], plus a list
//! of what did not come through exactly, so the user always knows what to
//! check. Importers are written from inspecting files we may use; see the
//! clean-room rule in `CONTRIBUTING.md`. Bad input gives an error or a
//! note, never a panic.

pub mod animate;
pub mod moho;
mod notes;
pub mod ora;
pub mod zip;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use fanimate_core::video::unread_fingerprint;
use fanimate_core::{Document, LayerKind};

pub use notes::Notes;

/// A project brought in from another app.
#[derive(Debug)]
pub struct Imported {
    pub doc: Document,
    /// What was simplified or left out, one phrase each.
    pub notes: Vec<String>,
}

/// The file kinds Fanimate imports as whole projects, as file dialog
/// extensions.
pub const EXTENSIONS: [&str; 6] = ["moho", "mohoproj", "anime", "animeproj", "fla", "xfl"];

/// Whether `path` names a file kind [`import`] reads.
pub fn can_import(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Whether a project's file name is that of a movie.
fn is_movie(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, e)| {
        ["mov", "mp4", "m4v", "avi", "webm", "mkv", "flv"]
            .iter()
            .any(|m| e.eq_ignore_ascii_case(m))
    })
}

/// Find the files of the videos an import placed: beside the project, else
/// inside it, from where they are copied out into a folder next to it (a
/// Fanimate project refers to a video and never holds it). A video not found
/// is named. Nothing but the project's own folder is looked at.
fn find_footage(imported: &mut Imported, project: &Path, archive: Option<&zip::Archive>) {
    let Some(folder) = project.parent() else { return };
    let stem = project
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let out = folder.join(format!("{stem} videos"));
    // source as the project states it, to the file it is here
    let mut found: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut copied = 0;
    let mut notes = Vec::new();
    imported.doc.walk_mut(|l| {
        let LayerKind::Video(v) = &mut l.kind else { return };
        let stated = v.source.clone();
        let file = found.entry(stated.clone()).or_insert_with(|| {
            let plain = stated.replace('\\', "/");
            let name = plain.rsplit('/').next().unwrap_or_default().to_owned();
            let relative = Path::new(&plain);
            let inside = relative.components().all(|c| matches!(c, Component::Normal(_)));
            let beside = inside
                .then(|| folder.join(relative))
                .filter(|p| p.is_file())
                .or_else(|| Some(folder.join(&name)).filter(|p| !name.is_empty() && p.is_file()));
            if beside.is_some() {
                return beside;
            }
            let entry = archive.and_then(|a| {
                [plain.as_str(), name.as_str()]
                    .iter()
                    .find_map(|n| a.get(n).and_then(Result::ok))
            });
            let written = entry.and_then(|bytes| copy_out(&out, &name, &bytes));
            if written.is_some() {
                copied += 1;
            } else {
                notes.push(format!("video not found: {name} (relink it in Properties)"));
            }
            written
        });
        if let Some(file) = file {
            v.source = file.display().to_string();
        }
        v.fingerprint = unread_fingerprint(&v.source);
    });
    if copied > 0 {
        notes.push(format!(
            "{copied} video{} copied out of the project into {}",
            if copied == 1 { "" } else { "s" },
            out.display()
        ));
    }
    imported.notes.extend(notes);
}

/// Write a video taken from an archive into `folder`, under its own name.
/// A file already there is used if it holds the same, and never written over.
fn copy_out(folder: &Path, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    // the name is from the project: keep only one a folder can hold
    if !is_movie(name) || name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
        return None;
    }
    std::fs::create_dir_all(folder).ok()?;
    for n in 1..=50 {
        let path = if n == 1 {
            folder.join(name)
        } else {
            folder.join(format!("{n} {name}"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if file.write_all(bytes).is_err() {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return None;
                }
                return Some(path);
            }
            Err(_) if std::fs::read(&path).is_ok_and(|old| old == bytes) => return Some(path),
            Err(_) => {}
        }
    }
    None
}

/// Read a Moho or Animate project from disk. Pictures and videos the project
/// uses are looked for beside it.
pub fn import(path: &Path) -> Result<Imported, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Imported".into());
    let folder = path.parent().map(Path::to_path_buf);
    let read_beside = move |file: &str| -> Option<Vec<u8>> {
        let folder = folder.as_ref()?;
        // only plain relative names inside the project's folder
        let rel = Path::new(file);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        std::fs::read(folder.join(rel)).ok()
    };
    let mut bytes = Vec::new();
    let mut imported = match ext.as_str() {
        "moho" | "mohoproj" | "anime" | "animeproj" => {
            bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            moho::import(&name, &bytes, &read_beside)?
        }
        "fla" => {
            bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            animate::import_fla(&name, &bytes)?
        }
        "xfl" => animate::import_xfl(&name, &read_beside)?,
        _ => return Err("Fanimate imports Moho (.moho) and Animate (.fla, .xfl) projects".into()),
    };
    let archive = zip::is_zip(&bytes)
        .then(|| zip::Archive::read(&bytes))
        .transpose()?;
    find_footage(&mut imported, path, archive.as_ref());
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moho(video: &str) -> Vec<u8> {
        serde_json::json!({"project_data": {"width": 100, "height": 100},
            "layers": [{"type": "ImageLayer", "image_path": video, "width": 1, "height": 1}]})
        .to_string()
        .into_bytes()
    }

    fn source(im: &Imported) -> String {
        match &im.doc.layers[0].kind {
            LayerKind::Video(v) => v.source.clone(),
            _ => panic!("not a video"),
        }
    }

    #[test]
    fn a_video_is_found_beside_the_project_or_copied_out_of_it() {
        let dir = std::env::temp_dir().join(format!("fanimate-footage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // beside, though the project names a folder of its author's
        std::fs::write(dir.join("a.mp4"), b"beside").unwrap();
        std::fs::write(dir.join("p.mohoproj"), moho(r"Z:\shots\a.mp4")).unwrap();
        let im = import(&dir.join("p.mohoproj")).unwrap();
        assert_eq!(source(&im), dir.join("a.mp4").display().to_string());
        assert!(im.notes.is_empty(), "{:?}", im.notes);
        // inside the archive: copied out, and never over another file
        let zipped = zip::write(&[("Project.mohoproj", &moho("b.mp4")), ("b.mp4", b"inside")]).unwrap();
        std::fs::write(dir.join("q.moho"), zipped).unwrap();
        std::fs::create_dir_all(dir.join("q videos")).unwrap();
        std::fs::write(dir.join("q videos/b.mp4"), b"theirs").unwrap();
        for _ in 0..2 {
            let im = import(&dir.join("q.moho")).unwrap();
            assert_eq!(
                source(&im),
                dir.join("q videos").join("2 b.mp4").display().to_string()
            );
        }
        assert_eq!(std::fs::read(dir.join("q videos/b.mp4")).unwrap(), b"theirs");
        // nowhere: named, and kept as stated
        std::fs::write(dir.join("r.mohoproj"), moho("../gone.mp4")).unwrap();
        let im = import(&dir.join("r.mohoproj")).unwrap();
        assert_eq!(source(&im), "../gone.mp4");
        assert_eq!(im.notes, ["video not found: gone.mp4 (relink it in Properties)"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
