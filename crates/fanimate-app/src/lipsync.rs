//! Running Rhubarb Lip Sync on a sound and keying the selected switch
//! layer from its result.
//!
//! Rhubarb is a separate program shipped next to Fanimate (or found on
//! PATH). It runs in a background thread with no console window, so the
//! editor stays responsive while it listens; the result is applied as one
//! undo step when it arrives.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

use fanimate_core::{Frame, LayerId, LayerKind};
use fanimate_editor::{MOUTH_SHAPES, MouthCue, MouthMap, StatusKind, parse_rhubarb};

use crate::app::Shell;

/// A lip sync in progress.
pub struct Job {
    switch: LayerId,
    map: MouthMap,
    start: Frame,
    sound: String,
    result: mpsc::Receiver<Result<Vec<MouthCue>, String>>,
}

/// The question of which drawing stands for each sound, open before a lip
/// sync when the layers' names do not say.
#[derive(Clone)]
pub struct Ask {
    switch: LayerId,
    map: MouthMap,
}

/// Start lip syncing the selected switch layer to the project's sound:
/// the selected audio layer, or else the first one.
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
    // what was chosen last time, for the drawings that are still there
    if let Some(chosen) = shell.ui.mouth_choices.get(&switch) {
        let names = drawings(shell, switch);
        for (slot, old) in map.iter_mut().zip(chosen) {
            if old.as_ref().is_some_and(|o| names.contains(o)) {
                slot.clone_from(old);
            }
        }
    }
    let settled = |(shape, slot): (&fanimate_editor::MouthShape, &Option<String>)| {
        slot.is_some() || shape.stand_in.is_some()
    };
    if !MOUTH_SHAPES.iter().zip(&map).all(settled) {
        if drawings(shell, switch).is_empty() {
            shell.editor.set_status(
                StatusKind::Error,
                "This switch layer has no drawings. Add a mouth set from the Layer menu.",
            );
        } else {
            shell.ui.mouths = Some(Ask { switch, map });
        }
        return;
    }
    run_with(shell, switch, map);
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

/// The dialog that matches drawings to sounds.
pub fn ask(ctx: &eframe::egui::Context, shell: &mut Shell) {
    use eframe::egui::{self, Id, RichText};
    let Some(mut form) = shell.ui.mouths.clone() else {
        return;
    };
    let p = shell.palette;
    let names = drawings(shell, form.switch);
    let mut answer: Option<bool> = None;
    let modal = egui::Modal::new(Id::new("match-mouths")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(RichText::new("Match mouth shapes").size(16.0).strong());
        ui.label(RichText::new("Pick a drawing for each sound.").color(p.text_muted));
        ui.add_space(8.0);
        egui::Grid::new("mouth-grid")
            .num_columns(2)
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                for (i, (shape, slot)) in MOUTH_SHAPES.iter().zip(&mut form.map).enumerate() {
                    ui.vertical(|ui| {
                        ui.label(format!("{}  {}", shape.letter, shape.sounds));
                        ui.label(RichText::new(shape.looks).small().color(p.text_muted));
                    });
                    let empty = match shape.stand_in {
                        Some(other) => format!("Use the {other} drawing"),
                        None => "Skip this sound".to_owned(),
                    };
                    egui::ComboBox::from_id_salt(("mouth", i))
                        .width(170.0)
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
        ui.add_space(10.0);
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
            if go {
                shell.ui.mouth_choices.insert(form.switch, form.map.clone());
                run_with(shell, form.switch, form.map);
            }
        }
    }
}

/// Listen to the sound and key the switch with the chosen drawings.
fn run_with(shell: &mut Shell, switch: LayerId, map: MouthMap) {
    let Some((name, media, start)) = sound(shell) else {
        shell.editor.set_status(
            StatusKind::Error,
            "Import the dialogue as a WAV sound first (File > Import)",
        );
        return;
    };
    let Some(bytes) = shell.editor.doc.media.get(&media).map(|f| f.bytes.clone()) else {
        shell.editor.set_status(
            StatusKind::Error,
            format!("The sound file of \"{name}\" is missing"),
        );
        return;
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(run(&bytes));
    });
    shell
        .editor
        .set_status(StatusKind::Info, format!("Lip sync: listening to \"{name}\"…"));
    shell.lipsync = Some(Job {
        switch,
        map,
        start,
        sound: name,
        result: rx,
    });
}

/// Each frame: apply the result once Rhubarb is done.
pub fn poll(ctx: &eframe::egui::Context, shell: &mut Shell) {
    let Some(job) = &shell.lipsync else {
        return;
    };
    let outcome = match job.result.try_recv() {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        Err(mpsc::TryRecvError::Disconnected) => Err("Rhubarb stopped unexpectedly".into()),
    };
    let Some(job) = shell.lipsync.take() else {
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

/// The sound to listen to: its layer name, media name and start frame.
fn sound(shell: &Shell) -> Option<(String, String, Frame)> {
    let pick = |l: &fanimate_core::Layer| match &l.kind {
        LayerKind::Audio(a) => Some((l.name.clone(), a.media.clone(), a.start)),
        _ => None,
    };
    let selected = shell
        .editor
        .selection
        .iter()
        .filter_map(|id| shell.editor.doc.find(*id))
        .find_map(pick);
    selected.or_else(|| {
        let mut first = None;
        shell.editor.doc.walk(|l| {
            if first.is_none() {
                first = pick(l);
            }
        });
        first
    })
}

/// Run Rhubarb on a WAV file's bytes. Blocks; call from a thread.
fn run(wav: &[u8]) -> Result<Vec<MouthCue>, String> {
    static RUNS: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "fanimate-lipsync-{}-{}.wav",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, wav).map_err(|e| format!("could not write a temporary file: {e}"))?;
    let mut cmd = Command::new(rhubarb());
    cmd.args(["-q", "-f", "json", "--extendedShapes", "GHX"])
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut cmd);
    let output = cmd.output();
    let _ = std::fs::remove_file(&path);
    let output = output.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            "Rhubarb Lip Sync was not found; it ships with Fanimate, so reinstalling should bring it back"
                .to_owned()
        }
        _ => format!("Rhubarb could not start: {e}"),
    })?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let line = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("no reason given");
        return Err(format!("Rhubarb could not read the sound ({})", line.trim()));
    }
    parse_rhubarb(&String::from_utf8_lossy(&output.stdout))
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
