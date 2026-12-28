//! The Learn window: guided lessons for first-time animators.
//!
//! The lessons and their checks are `fanimate_editor::learn`; this is only
//! the window that shows them. A lesson opens its own new document tab and
//! follows that tab, so work in another project never ticks a step off. The
//! window floats over the canvas, out of the way of the tools on the left and
//! the timeline below, and stays open while the learner works.

use eframe::egui::{self, RichText, vec2};
use fanimate_editor::Editor;
use fanimate_editor::learn::{Check, LessonId, Progress};

use crate::app::Shell;
use crate::kit;

/// The Learn window's state, while it is open.
#[derive(Default)]
pub struct Learn {
    /// The lesson under way, if any, and the document tab it follows.
    lesson: Option<(Progress, Option<u64>)>,
}

impl Learn {
    /// The window with the list of lessons.
    pub fn open() -> Self {
        Self::default()
    }
}

/// Open the Learn window on a lesson, in a new document of its own.
pub fn start(shell: &mut Shell, id: LessonId) {
    shell.new_file(Editor::untitled());
    // the tab reads its name from the document, so the lesson names it
    shell.editor.doc.name = id.lesson().title.to_owned();
    let tab = shell.docs.active_id();
    shell.ui.learn = Some(Learn {
        lesson: Some((Progress::start(id), tab)),
    });
}

/// What a click in the window asks for, carried out once the window is drawn.
enum Ask {
    Start(LessonId),
    Done,
    Back,
    Leave,
    GoToTab(usize),
}

/// The window, while open.
pub fn window(ctx: &egui::Context, shell: &mut Shell) {
    let Some(mut learn) = shell.ui.learn.take() else {
        return;
    };
    let p = shell.palette;
    let mut open = true;
    let mut ask = None;

    // which tab the lesson follows, and whether it is the one in front
    let lesson_tab = learn.lesson.as_ref().and_then(|(_, tab)| *tab);
    let tab_index = lesson_tab.and_then(|id| shell.docs.tab_of(id));
    let in_front = lesson_tab.is_some() && lesson_tab == shell.docs.active_id() && !shell.docs.home_front();
    if let Some((progress, _)) = learn.lesson.as_mut()
        && in_front
    {
        progress.update(&shell.editor.doc);
    }

    egui::Window::new("Learn")
        .id(egui::Id::new("learn"))
        .open(&mut open)
        .collapsible(true)
        .resizable(false)
        .default_width(320.0)
        .anchor(egui::Align2::RIGHT_TOP, vec2(-300.0, 64.0))
        .show(ctx, |ui| {
            ui.set_width(320.0);
            match &learn.lesson {
                None => {
                    ui.label(
                        RichText::new("Short lessons that take you from a blank page to moving drawings.")
                            .color(p.text_muted),
                    );
                    ui.add_space(8.0);
                    for id in LessonId::ALL {
                        let lesson = id.lesson();
                        ui.group(|ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(lesson.title).strong());
                            kit::note(ui, &p, format!("{} min · {}", lesson.minutes, lesson.summary));
                            if ui.add(kit::primary(&p, "Start")).clicked() {
                                ask = Some(Ask::Start(id));
                            }
                        });
                        ui.add_space(4.0);
                    }
                }
                Some((progress, _)) => {
                    let lesson = progress.lesson.lesson();
                    let total = progress.steps().len();
                    ui.label(RichText::new(lesson.title).strong().size(15.0));
                    ui.add(egui::ProgressBar::new(progress.step as f32 / total as f32).desired_height(6.0));
                    ui.add_space(6.0);
                    match progress.current() {
                        Some(step) => {
                            kit::note(ui, &p, format!("Step {} of {}", progress.step + 1, total));
                            ui.label(RichText::new(step.title).strong());
                            ui.label(step.how);
                            ui.add_space(6.0);
                            if tab_index.is_none() {
                                kit::note(
                                    ui,
                                    &p,
                                    "The lesson's document was closed. Leave the lesson to start again.",
                                );
                            } else if !in_front {
                                ui.horizontal(|ui| {
                                    kit::note(ui, &p, "This lesson is in another tab.");
                                    if ui.button("Go to it").clicked()
                                        && let Some(tab) = tab_index
                                    {
                                        ask = Some(Ask::GoToTab(tab));
                                    }
                                });
                            } else if matches!(step.check, Check::Document(_)) {
                                kit::note(ui, &p, "This step ticks itself off when Fanimate sees it done.");
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let label = match step.check {
                                    Check::Learner => "Done",
                                    Check::Document(_) => "Skip",
                                };
                                let button = match step.check {
                                    Check::Learner => kit::primary(&p, label),
                                    Check::Document(_) => egui::Button::new(label),
                                };
                                if ui.add(button).clicked() {
                                    ask = Some(Ask::Done);
                                }
                                if progress.step > 0 && ui.button("Back").clicked() {
                                    ask = Some(Ask::Back);
                                }
                                if ui.button("Leave lesson").clicked() {
                                    ask = Some(Ask::Leave);
                                }
                            });
                        }
                        None => {
                            ui.label(RichText::new("Lesson done").strong().color(p.success));
                            ui.label("Keep the project, or save it to come back to it.");
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if let Some(next) = progress.lesson.next()
                                    && ui
                                        .add(kit::primary(&p, &format!("Next: {}", next.lesson().title)))
                                        .clicked()
                                {
                                    ask = Some(Ask::Start(next));
                                }
                                if ui.button("All lessons").clicked() {
                                    ask = Some(Ask::Leave);
                                }
                            });
                        }
                    }
                }
            }
        });

    match ask {
        Some(Ask::Start(id)) => {
            start(shell, id);
            return;
        }
        Some(Ask::Done) => {
            if let Some((progress, _)) = learn.lesson.as_mut() {
                progress.advance();
            }
        }
        Some(Ask::Back) => {
            if let Some((progress, _)) = learn.lesson.as_mut() {
                progress.back();
            }
        }
        Some(Ask::Leave) => learn.lesson = None,
        Some(Ask::GoToTab(tab)) => shell.switch_tab(tab),
        None => {}
    }
    if open {
        shell.ui.learn = Some(learn);
    }
}
