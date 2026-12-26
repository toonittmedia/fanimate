//! File > Import Picture Sequence: choose the pictures, read them off the UI
//! thread, then add them as one layer.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;
use fanimate_editor::{
    MAX_SEQUENCE_BYTES, MAX_SEQUENCE_PICTURES, SequencePicture, StatusKind, Tabs, numbered,
};

use crate::app::Shell;

const EXTENSIONS: [&str; 3] = ["png", "jpg", "jpeg"];

/// A sequence being read, for the tab it was chosen in.
pub struct Reading {
    project: u64,
    done: Receiver<Result<Vec<SequencePicture>, String>>,
}

/// What to do with the pictures chosen in the tab `project`.
#[derive(Debug, PartialEq, Eq)]
enum Turn {
    Add,
    /// Another tab or Home is in front, or it plays.
    Wait,
    /// The tab was closed.
    LetGo,
}

fn turn<S>(project: u64, docs: &Tabs<S>, playing: bool) -> Turn {
    if !docs.contains_id(project) {
        Turn::LetGo
    } else if docs.home_front() || docs.active_id() != Some(project) || playing {
        Turn::Wait
    } else {
        Turn::Add
    }
}

fn is_picture(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The files of the numbered series `first` belongs to, in its folder: the
/// same words before the number and the same kind of file.
fn series(first: &Path) -> Result<Vec<PathBuf>, String> {
    let name = first.file_name().map(|n| n.to_string_lossy().into_owned());
    let Some((prefix, _, ext)) = name.as_deref().and_then(numbered) else {
        return Err(
            "that file name does not end in a number. Choose all the pictures of the sequence".to_owned(),
        );
    };
    let folder = first.parent().ok_or("that file has no folder")?;
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        if let Some((p, _, x)) = name.as_deref().and_then(numbered)
            && p.eq_ignore_ascii_case(prefix)
            && x.eq_ignore_ascii_case(ext)
        {
            found.push(path);
        }
    }
    Ok(found)
}

fn read(chosen: Vec<PathBuf>) -> Result<Vec<SequencePicture>, String> {
    let files = match chosen.as_slice() {
        [one] => series(one)?,
        _ => chosen.into_iter().filter(|p| is_picture(p)).collect(),
    };
    if files.len() > MAX_SEQUENCE_PICTURES {
        return Err(format!(
            "a sequence holds at most {MAX_SEQUENCE_PICTURES} pictures"
        ));
    }
    let mut total = 0u64;
    files
        .into_iter()
        .map(|path| {
            let called = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let failed = |e: String| format!("{called}: {e}");
            total += std::fs::metadata(&path).map_err(|e| failed(e.to_string()))?.len();
            if total > MAX_SEQUENCE_BYTES {
                return Err("these pictures are over 512 MB together. Make a video of them instead".into());
            }
            let bytes = std::fs::read(&path).map_err(|e| failed(e.to_string()))?;
            // the header only: decoding hundreds of pictures takes minutes
            let size = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .ok()
                .filter(|r| {
                    matches!(
                        r.format(),
                        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
                    )
                })
                .and_then(|r| r.into_dimensions().ok())
                .ok_or_else(|| failed("not a PNG or JPEG picture Fanimate can read".into()))?;
            Ok(SequencePicture {
                name: called,
                bytes,
                size: size.into(),
            })
        })
        .collect()
}

pub fn dialog(ctx: &egui::Context, shell: &mut Shell) {
    if shell.editor.editing_blocked() || shell.sequence.is_some() {
        return;
    }
    let Some(project) = shell.docs.active_id() else {
        return;
    };
    let Some(chosen) = rfd::FileDialog::new()
        .set_title("Choose the first picture of the sequence, or several pictures")
        .add_filter("PNG and JPEG pictures", &EXTENSIONS)
        .pick_files()
    else {
        return;
    };
    let (tx, done) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(read(chosen));
        ctx.request_repaint();
    });
    shell.sequence = Some(Reading { project, done });
    shell.editor.set_status(StatusKind::Info, "Reading the pictures…");
}

pub fn poll(shell: &mut Shell) {
    let Some(reading) = &shell.sequence else {
        return;
    };
    // the pictures belong to the tab they were chosen in, however it is saved
    match turn(reading.project, &shell.docs, shell.editor.playing) {
        Turn::Add => {}
        Turn::Wait => return,
        Turn::LetGo => {
            shell.sequence = None;
            return;
        }
    }
    let result = match reading.done.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("reading them stopped".to_owned()),
    };
    shell.sequence = None;
    if let Err(e) = result.and_then(|pictures| shell.editor.import_sequence(pictures)) {
        shell
            .editor
            .set_status(StatusKind::Error, format!("Could not import the sequence: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanimate_editor::TabInfo;

    #[test]
    fn pictures_go_to_their_own_tab_or_nowhere() {
        let info = TabInfo::default;
        let mut docs: Tabs<()> = Tabs::new();
        docs.open(None, info());
        let chosen_in = docs.active_id().unwrap();
        // saving it under a name changes nothing
        docs.set_active_info(TabInfo {
            path: Some("saved.fnm".into()),
            ..info()
        });
        assert_eq!(turn(chosen_in, &docs, false), Turn::Add);
        assert_eq!(turn(chosen_in, &docs, true), Turn::Wait);
        docs.show_home();
        assert_eq!(turn(chosen_in, &docs, false), Turn::Wait);
        docs.open(Some(()), info());
        assert_eq!(turn(chosen_in, &docs, false), Turn::Wait);
        docs.close_parked(0);
        assert_eq!(turn(chosen_in, &docs, false), Turn::LetGo);
    }

    #[test]
    fn one_chosen_file_brings_its_series_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("fanimate-seq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "walk_1.png",
            "walk_2.png",
            "walk_10.PNG",
            "run_1.png",
            "walk_3.jpg",
            "walk.png",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let found = series(&dir.join("walk_2.png")).unwrap().len();
        let plain = series(&dir.join("walk.png")).is_err();
        // a damaged picture is named, not a panic
        let damaged = read(vec![dir.join("walk_1.png")]).err().unwrap_or_default();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!((found, plain), (3, true));
        assert!(damaged.contains("walk_"), "{damaged}");
    }
}
