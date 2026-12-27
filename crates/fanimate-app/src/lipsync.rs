//! Running Rhubarb Lip Sync on a sound and keying the selected switch
//! layer from its result.
//!
//! Rhubarb is a separate program shipped next to Fanimate (or found on
//! PATH). It runs in a background thread with no console window, so the
//! editor stays responsive while it listens; the result is applied as one
//! undo step when it arrives.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

use fanimate_core::{Frame, LayerId, LayerKind};
use fanimate_editor::{MOUTH_SHAPES, MouthCue, MouthMap, StatusKind, parse_rhubarb};

use crate::app::Shell;

/// A lip sync in progress.
pub struct Job {
    /// The tab it was started in, where its keys go.
    project: Option<u64>,
    switch: LayerId,
    map: MouthMap,
    start: Frame,
    sound: String,
    /// How far Rhubarb says it is, in percent.
    percent: Arc<AtomicU32>,
    result: mpsc::Receiver<Result<Vec<MouthCue>, String>>,
    /// The answer, waiting for its project to be in front.
    done: Option<Result<Vec<MouthCue>, String>>,
}

impl Job {
    pub fn fraction(&self) -> f32 {
        self.percent.load(Ordering::Relaxed) as f32 / 100.0
    }
}

/// The lip sync window: which sound, and which drawing stands for each one.
#[derive(Clone)]
pub struct Ask {
    switch: LayerId,
    map: MouthMap,
    sound: LayerId,
    show_drawings: bool,
}

/// A sound layer that can be listened to.
#[derive(Clone)]
struct Sound {
    id: LayerId,
    name: String,
    media: String,
    start: Frame,
    trim_in: f32,
    trim_out: Option<f32>,
}

/// Open the lip sync window for the selected switch layer.
pub fn start(shell: &mut Shell) {
    if shell.lipsync.is_some() {
        shell
            .editor
            .set_status(StatusKind::Info, "Lip sync is already running");
        return;
    }
    let Some(switch) = shell.editor.switch_layer() else {
        shell
            .editor
            .set_status(StatusKind::Error, "Select a switch layer of mouth shapes first");
        return;
    };
    let Ok(mut map) = shell.editor.mouth_map(switch) else {
        return;
    };
    let names = drawings(shell, switch);
    if names.is_empty() {
        shell.editor.set_status(
            StatusKind::Error,
            "This switch layer has no drawings. Add a mouth set from the Layer menu.",
        );
        return;
    }
    // what was chosen last time, for the drawings that are still there
    if let Some(chosen) = shell.ui.mouth_choices.get(&switch) {
        for (slot, old) in map.iter_mut().zip(chosen) {
            if old.as_ref().is_some_and(|o| names.contains(o)) {
                slot.clone_from(old);
            }
        }
    }
    let sounds = sounds(shell);
    let listed = |id: &LayerId| sounds.iter().any(|s| s.id == *id);
    let Some(sound) = shell
        .editor
        .selection
        .iter()
        .copied()
        .find(listed)
        .or_else(|| shell.ui.mouth_sounds.get(&switch).copied().filter(listed))
        .or_else(|| sounds.first().map(|s| s.id))
    else {
        shell
            .editor
            .set_status(StatusKind::Error, "Import a sound first (File > Import)");
        return;
    };
    let settled = MOUTH_SHAPES
        .iter()
        .zip(&map)
        .all(|(shape, slot)| slot.is_some() || shape.stand_in.is_some());
    shell.ui.mouths = Some(Ask {
        switch,
        map,
        sound,
        show_drawings: !settled,
    });
}

/// The names of the switch layer's drawings, top of the stack first.
fn drawings(shell: &Shell, switch: LayerId) -> Vec<String> {
    shell
        .editor
        .doc
        .find(switch)
        .and_then(|l| l.kind.children())
        .map(|c| c.iter().rev().map(|l| l.name.clone()).collect())
        .unwrap_or_default()
}

/// The project's sound layers, top of the stack first.
fn sounds(shell: &Shell) -> Vec<Sound> {
    let mut all = Vec::new();
    shell.editor.doc.walk(|l| {
        if let LayerKind::Audio(a) = &l.kind {
            all.push(Sound {
                id: l.id,
                name: l.name.clone(),
                media: a.media.clone(),
                start: a.start,
                trim_in: a.trim_in,
                trim_out: a.trim_out,
            });
        }
    });
    all.reverse();
    all
}

/// The lip sync window.
pub fn ask(ctx: &eframe::egui::Context, shell: &mut Shell) {
    use eframe::egui::{self, Id, RichText};
    let Some(mut form) = shell.ui.mouths.clone() else {
        return;
    };
    let p = shell.palette;
    let names = drawings(shell, form.switch);
    let sounds = sounds(shell);
    let mut answer: Option<bool> = None;
    let modal = egui::Modal::new(Id::new("match-mouths")).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(RichText::new("Lip sync").size(16.0).strong());
        ui.add_space(8.0);
        egui::Grid::new("lip-sync-sound")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .min_col_width(150.0)
            .show(ui, |ui| {
                ui.label("Sound");
                let chosen = sounds.iter().find(|s| s.id == form.sound);
                egui::ComboBox::from_id_salt("lip-sync-sound-pick")
                    .width(230.0)
                    .truncate()
                    .selected_text(chosen.map_or("", |s| s.name.as_str()))
                    .show_ui(ui, |ui| {
                        for s in &sounds {
                            ui.selectable_value(&mut form.sound, s.id, s.name.as_str());
                        }
                    });
                ui.end_row();
                if !form.show_drawings {
                    ui.label("Drawings");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Matched by name").color(p.text_muted));
                        if ui.button("Change").clicked() {
                            form.show_drawings = true;
                        }
                    });
                    ui.end_row();
                }
            });
        if form.show_drawings {
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                egui::Grid::new("mouth-grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .min_col_width(150.0)
                    .show(ui, |ui| {
                        for (i, (shape, slot)) in MOUTH_SHAPES.iter().zip(&mut form.map).enumerate() {
                            ui.label(format!("{}  {}", shape.letter, shape.sounds))
                                .on_hover_text(shape.looks);
                            let empty = match shape.stand_in {
                                Some(other) => format!("Use the {other} drawing"),
                                None => "Skip".to_owned(),
                            };
                            egui::ComboBox::from_id_salt(("mouth", i))
                                .width(170.0)
                                .truncate()
                                .selected_text(slot.clone().unwrap_or_else(|| empty.clone()))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(slot, None, empty.as_str());
                                    for name in &names {
                                        ui.selectable_value(slot, Some(name.clone()), name.as_str());
                                    }
                                });
                            ui.end_row();
                        }
                    });
            });
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let any = form.map.iter().any(Option::is_some);
            if ui.add_enabled(any, crate::kit::primary(&p, "Lip sync")).clicked() {
                answer = Some(true);
            }
            if ui.button("Cancel").clicked() {
                answer = Some(false);
            }
        });
    });
    if modal.should_close() {
        answer = Some(false);
    }
    match answer {
        None => shell.ui.mouths = Some(form),
        Some(go) => {
            shell.ui.mouths = None;
            if go && let Some(sound) = sounds.into_iter().find(|s| s.id == form.sound) {
                shell.ui.mouth_choices.insert(form.switch, form.map.clone());
                shell.ui.mouth_sounds.insert(form.switch, sound.id);
                run_with(shell, form.switch, form.map, sound);
            }
        }
    }
}

/// Listen to the sound and key the switch with the chosen drawings.
fn run_with(shell: &mut Shell, switch: LayerId, map: MouthMap, sound: Sound) {
    let Some(bytes) = shell.editor.doc.media.get(&sound.media).map(|f| f.bytes.clone()) else {
        shell.editor.set_status(
            StatusKind::Error,
            format!("The sound file of \"{}\" is missing", sound.name),
        );
        return;
    };
    let percent = Arc::new(AtomicU32::new(0));
    let shown = percent.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let heard = fanimate_editor::lip_sync_wav(&bytes, sound.trim_in, sound.trim_out)
            .and_then(|wav| run(&wav, &shown));
        let _ = tx.send(heard);
    });
    shell.lipsync = Some(Job {
        project: shell.docs.active_id(),
        switch,
        map,
        start: sound.start,
        sound: sound.name,
        percent,
        result: rx,
        done: None,
    });
}

/// Each frame: follow the progress, and apply the result once Rhubarb is done.
pub fn poll(ctx: &eframe::egui::Context, shell: &mut Shell) {
    let Some(job) = &mut shell.lipsync else {
        return;
    };
    if job.done.is_none() {
        job.done = match job.result.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Rhubarb stopped unexpectedly".into())),
        };
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    // a closed project takes its lip sync with it
    if job.project.is_some_and(|id| !shell.docs.contains_id(id)) {
        shell.lipsync = None;
        return;
    }
    // wait for its own project, and for playback to stop
    if job.done.is_none() || job.project != shell.docs.active_id() || shell.editor.playing {
        return;
    }
    let Some(job) = shell.lipsync.take() else {
        return;
    };
    let Some(outcome) = job.done else {
        return;
    };
    match outcome.and_then(|cues| {
        shell
            .editor
            .apply_lip_sync_with(job.switch, &job.map, &cues, job.start)
    }) {
        Ok(0) => shell
            .editor
            .set_status(StatusKind::Success, format!("Lip synced to \"{}\"", job.sound)),
        Ok(n) => shell.editor.set_status(
            StatusKind::Warning,
            format!(
                "Lip synced to \"{}\". {n} sounds had no drawing and were skipped",
                job.sound
            ),
        ),
        Err(e) => shell
            .editor
            .set_status(StatusKind::Error, format!("Lip sync failed: {e}")),
    }
}

/// Run Rhubarb on a WAV file's bytes, noting how far it is. Blocks; call
/// from a thread.
fn run(wav: &[u8], percent: &AtomicU32) -> Result<Vec<MouthCue>, String> {
    static RUNS: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "fanimate-lipsync-{}-{}.wav",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, wav).map_err(|e| format!("could not write a temporary file: {e}"))?;
    let output = listen(&path, percent);
    let _ = std::fs::remove_file(&path);
    parse_rhubarb(&output?)
}

/// Rhubarb's answer for the file at `path`.
fn listen(path: &std::path::Path, percent: &AtomicU32) -> Result<String, String> {
    let mut cmd = Command::new(rhubarb());
    cmd.args(["--machineReadable", "-f", "json", "--extendedShapes", "GHX"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            "Rhubarb Lip Sync was not found; it ships with Fanimate, so reinstalling should bring it back"
                .to_owned()
        }
        _ => format!("Rhubarb could not start: {e}"),
    })?;
    // read on its own thread, so neither pipe can fill up and stall Rhubarb
    let out = child.stdout.take();
    let answer = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut out) = out {
            let _ = out.read_to_string(&mut text);
        }
        text
    });
    let mut reason = None;
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            match progress_line(&line) {
                Some(Said::Progress(value)) => percent.store(value, Ordering::Relaxed),
                Some(Said::Failure(why)) => reason = Some(why),
                None => {}
            }
        }
    }
    let status = child.wait().map_err(|e| format!("Rhubarb stopped: {e}"))?;
    let text = answer.join().unwrap_or_default();
    if status.success() {
        Ok(text)
    } else {
        Err(format!(
            "Rhubarb could not read the sound ({})",
            reason.as_deref().unwrap_or("no reason given")
        ))
    }
}

#[derive(Debug, PartialEq)]
enum Said {
    /// Percent done.
    Progress(u32),
    Failure(String),
}

/// One line of Rhubarb's machine readable output.
fn progress_line(line: &str) -> Option<Said> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    match value.get("type")?.as_str()? {
        "progress" => {
            let done = value.get("value")?.as_f64()?;
            Some(Said::Progress((done.clamp(0.0, 1.0) * 100.0).round() as u32))
        }
        "failure" => Some(Said::Failure(value.get("reason")?.as_str()?.to_owned())),
        _ => None,
    }
}

/// Rhubarb's program: next to Fanimate's (or in a `rhubarb` folder there,
/// as its release unpacks), or else whatever PATH finds.
fn rhubarb() -> PathBuf {
    let exe = if cfg!(windows) { "rhubarb.exe" } else { "rhubarb" };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .into_iter()
        .flat_map(|dir| [dir.join(exe), dir.join("rhubarb").join(exe)])
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(exe))
}

/// Keep a console program's window from flashing up on Windows.
#[cfg(windows)]
fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_failures_are_read_from_rhubarbs_lines() {
        let line = r#"{ "type": "progress", "value": 0.47, "log": { "level": "Trace" } }"#;
        assert_eq!(progress_line(line), Some(Said::Progress(47)));
        let line = r#"{ "type": "failure", "reason": "no voice" }"#;
        assert_eq!(progress_line(line), Some(Said::Failure("no voice".into())));
        assert_eq!(progress_line(r#"{ "type": "start" }"#), None);
        assert_eq!(progress_line("Application startup."), None);
    }
}
