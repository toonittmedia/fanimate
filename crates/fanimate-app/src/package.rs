//! File > Package Project: the small dialog that says what will go in, and the
//! background copy with its progress window. The package itself is made by
//! `fanimate_export::package`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use eframe::egui::{self, RichText, vec2};
use fanimate_core::Document;
use fanimate_editor::StatusKind;
use fanimate_export::package::{self, Done, Options, PackageError, Plan};

use crate::app::Shell;
use crate::kit::{self, Backdrop};

/// What was found in the project, with the copy of it that will be packaged.
struct Looked {
    doc: Document,
    plan: Plan,
}

/// The Package Project dialog, while open.
pub struct PackageForm {
    project: Option<PathBuf>,
    looking: Receiver<Looked>,
    looked: Option<Looked>,
    zip: bool,
    fonts: bool,
    without_missing: bool,
    /// Why the chosen place cannot be used.
    problem: Option<String>,
}

impl PackageForm {
    pub fn new(shell: &Shell) -> Self {
        let doc = shell.editor.doc.mainline().into_owned();
        let project = shell.editor.path.clone();
        let (tx, looking) = channel();
        let beside = project.clone();
        // finding the videos reads them, which a slow drive must not hold up
        std::thread::spawn(move || {
            let plan = Plan::new(&doc, beside.as_deref());
            let _ = tx.send(Looked { doc, plan });
        });
        Self {
            project,
            looking,
            looked: None,
            zip: true,
            fonts: false,
            without_missing: false,
            problem: None,
        }
    }
}

/// A package being written. Dropping it (quitting) stops the copy and waits
/// for the unfinished files to be cleared away.
pub struct Job {
    name: String,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    done: Receiver<Result<Done, PackageError>>,
    thread: Option<JoinHandle<()>>,
}

impl Job {
    /// How far the copy is, from 0 to 1.
    pub fn progress(&self) -> f32 {
        self.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn start(
    ctx: &egui::Context,
    looked: Looked,
    project: Option<PathBuf>,
    dest: PathBuf,
    options: Options,
) -> Job {
    let progress = Arc::new(AtomicU32::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, done) = channel();
    let name = file_name(&dest);
    let (shown, stop, ctx) = (progress.clone(), cancel.clone(), ctx.clone());
    let thread = std::thread::spawn(move || {
        let result = package::write(
            &looked.doc,
            project.as_deref(),
            &looked.plan,
            &dest,
            options,
            &mut |at, total| {
                let at = (at.saturating_mul(1000) / total.max(1)).min(1000) as u32;
                if shown.swap(at, Ordering::Relaxed) != at {
                    ctx.request_repaint();
                }
                !stop.load(Ordering::Relaxed)
            },
        );
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    Job {
        name,
        progress,
        cancel,
        done,
        thread: Some(thread),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb < 1.0 {
        "under 1 MB".into()
    } else if mb < 1024.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.1} GB", mb / 1024.0)
    }
}

/// Ask for the place to write: the name as typed and the path to use. `None`
/// when the user thinks better of it.
fn choose(shell: &Shell, zip: bool, name: &str, project: Option<&Path>) -> Option<(PathBuf, PathBuf)> {
    let mut dialog = rfd::FileDialog::new();
    dialog = if zip {
        dialog
            .set_title("Package the project as a zip file")
            .set_file_name(format!("{name}.zip"))
            .add_filter("Zip file", &["zip"])
    } else {
        dialog
            .set_title("Name the new folder for the package")
            .set_file_name(format!("{name} package"))
    };
    if let Some(dir) = project.and_then(Path::parent).or_else(|| shell.places.latest()) {
        dialog = dialog.set_directory(dir);
    }
    let typed = dialog.save_file()?;
    let path = if zip {
        zip_name(typed.clone())
    } else {
        typed.clone()
    };
    Some((typed, path))
}

/// The zip file for the name typed.
fn zip_name(mut path: PathBuf) -> PathBuf {
    if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("zip")) {
        // added, not swapped: "film.v2" is not "film"
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".zip");
        path.set_file_name(name);
    }
    path
}

/// Each frame: the dialog, the copy in hand and what became of it.
pub fn window(ctx: &egui::Context, shell: &mut Shell) {
    dialog(ctx, shell);
    finish(ctx, shell);
}

fn dialog(ctx: &egui::Context, shell: &mut Shell) {
    let Some(mut form) = shell.ui.package.take() else {
        return;
    };
    if form.looked.is_none() {
        form.looked = form.looking.try_recv().ok();
        if form.looked.is_none() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    let p = shell.palette;
    // the dialog is as tall as what there is to say
    let mut height = 170.0;
    if let Some(looked) = &form.looked {
        let missing = looked.plan.missing().count();
        if missing > 0 {
            height += 52.0 + 20.0 * missing.min(4) as f32;
        }
        if !looked.plan.fonts.is_empty() {
            height += 76.0;
        }
        if form.problem.is_some() {
            height += 24.0;
        }
    }
    let mut go = false;
    let mut cancel = false;
    let closed = kit::modal(
        ctx,
        &p,
        "package",
        "Package Project",
        vec2(440.0, height),
        Backdrop::Ignored,
        |ui| {
            let Some(looked) = &form.looked else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking at the project…");
                });
                kit::footer(ui, |ui| cancel = ui.button("Cancel").clicked());
                return;
            };
            let plan = &looked.plan;
            let found = plan.videos.iter().filter(|v| v.file.is_some()).count();
            let missing: Vec<&str> = plan.missing().map(|v| v.name.as_str()).collect();
            kit::section(ui, &p, "To send to another animator", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Save as");
                    ui.add_space(8.0);
                    ui.radio_value(&mut form.zip, true, "Zip file");
                    ui.radio_value(&mut form.zip, false, "Folder");
                });
                let videos = match found {
                    0 => "the project".to_owned(),
                    1 => format!("the project and 1 video ({})", size(plan.bytes())),
                    n => format!("the project and {n} videos ({})", size(plan.bytes())),
                };
                ui.label(RichText::new(format!("Includes {videos}.")).color(p.text_muted));

                if !missing.is_empty() {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Missing video").color(p.error));
                    egui::ScrollArea::vertical()
                        .id_salt("package-missing")
                        .max_height(72.0)
                        .show(ui, |ui| {
                            for name in &missing {
                                ui.add(egui::Label::new(*name).truncate());
                            }
                        });
                    ui.checkbox(&mut form.without_missing, "Package without it");
                }
                if !plan.fonts.is_empty() {
                    ui.add_space(8.0);
                    let names: Vec<&str> = plan.fonts.iter().map(|f| f.family.as_str()).collect();
                    ui.add(egui::Label::new(format!("Fonts used: {}", names.join(", "))).truncate())
                        .on_hover_text(names.join("\n"));
                    let any = plan.fonts.iter().any(|f| f.installed);
                    ui.add_enabled(
                        any,
                        egui::Checkbox::new(&mut form.fonts, "Include the font files"),
                    );
                    kit::note(ui, &p, "A font's licence may not allow sharing it.");
                }
            });
            if let Some(problem) = &form.problem {
                ui.label(RichText::new(problem).size(11.5).color(p.error));
            }
            kit::footer(ui, |ui| {
                let ready = missing.is_empty() || form.without_missing;
                let busy = shell.packaging.is_some();
                let button = ui.add_enabled(ready && !busy, kit::primary(&p, "Package…"));
                go = button.clicked();
                cancel = ui.button("Cancel").clicked();
            });
        },
    );
    if go && let Some(looked) = &form.looked {
        let name = looked.plan.name.clone();
        if let Some((typed, dest)) = choose(shell, form.zip, &name, form.project.as_deref()) {
            // a folder is only ever made fresh. The system's dialog has asked
            // about replacing a zip only if it saw the whole name
            let asked = form.zip && typed == dest;
            if !asked && dest.exists() {
                form.problem = Some(format!(
                    "{} is already there. Choose another name.",
                    file_name(&dest)
                ));
            } else if let Some(looked) = form.looked.take() {
                let options = Options {
                    zip: form.zip,
                    replace: asked,
                    fonts: form.fonts,
                    without_missing: form.without_missing,
                };
                shell.places.remember(dest.parent().unwrap_or(&dest));
                shell.packaging = Some(start(ctx, looked, form.project.clone(), dest, options));
                return;
            }
        }
    }
    if !closed && !cancel {
        shell.ui.package = Some(form);
    }
}

/// The progress window, and the word when it is over.
fn finish(ctx: &egui::Context, shell: &mut Shell) {
    let Some(job) = &shell.packaging else {
        return;
    };
    let result = match job.done.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => {
            let p = shell.palette;
            let mut cancel = false;
            egui::Window::new("Packaging")
                .id(egui::Id::new("package-progress"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-12.0, -40.0))
                .show(ctx, |ui| {
                    ui.set_width(280.0);
                    ui.add(egui::Label::new(&job.name).truncate());
                    ui.add(egui::ProgressBar::new(job.progress()).show_percentage());
                    if job.cancel.load(Ordering::Relaxed) {
                        ui.label(RichText::new("Stopping…").color(p.text_muted));
                    } else {
                        cancel = ui.button("Cancel").clicked();
                    }
                });
            if cancel {
                job.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        Err(TryRecvError::Disconnected) => Err(PackageError::Io(std::io::Error::other(
            "the work stopped unexpectedly",
        ))),
    };
    shell.packaging = None;
    let (kind, message) = match result {
        Ok(done) if done.left_out.is_empty() => (
            StatusKind::Success,
            format!("Packaged to {}", file_name(&done.path)),
        ),
        Ok(done) => (
            StatusKind::Warning,
            format!(
                "Packaged to {} without {}",
                file_name(&done.path),
                done.left_out.join(", ")
            ),
        ),
        Err(PackageError::Cancelled) => (StatusKind::Info, "Packaging cancelled".to_owned()),
        Err(e) => (StatusKind::Error, format!("Could not package: {e}")),
    };
    shell.editor.set_status(kind, message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_is_added_to_the_name_as_typed() {
        for (typed, file) in [
            ("film", "film.zip"),
            ("film.v2", "film.v2.zip"),
            ("episode 1.2", "episode 1.2.zip"),
            ("film.ZIP", "film.ZIP"),
        ] {
            assert_eq!(zip_name(PathBuf::from(typed)), PathBuf::from(file));
        }
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(10), "under 1 MB");
        assert_eq!(size(30 * 1_048_576), "30 MB");
        assert_eq!(size(3 * 1_073_741_824), "3.0 GB");
    }
}
