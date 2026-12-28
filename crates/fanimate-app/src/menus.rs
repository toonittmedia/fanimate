//! Menu contents, shared by the title-bar menus and right-click menus so
//! the same command always looks and behaves the same.

use eframe::egui;
use fanimate_editor::{Action, KeymapKind, Preset, Sample, Tool};

use crate::app::Shell;
use crate::panels::{Tab, timeline};
use crate::theme::{self, Theme};

/// Menus are at least this wide, so short ones don't look like tooltips.
pub const MENU_MIN_WIDTH: f32 = 200.0;

/// The right-click menu for `response`, styled like the menu bar's menus.
pub fn context_menu(response: &egui::Response, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::context_menu(response)
        .style(theme::menu_style)
        .show(|ui| {
            ui.set_min_width(MENU_MIN_WIDTH);
            contents(ui);
        });
}

/// A right-click menu for a whole area whose contents take the clicks
/// themselves, such as selectable text.
pub fn area_context_menu(response: &egui::Response, contents: impl FnOnce(&mut egui::Ui)) {
    let ctx = &response.ctx;
    let right = ctx.input(|i| i.pointer.secondary_clicked())
        && ctx.rect_contains_pointer(response.layer_id, response.interact_rect);
    egui::Popup::menu(response)
        .open_memory(right.then_some(egui::SetOpenCommand::Bool(true)))
        .at_pointer_fixed()
        .style(theme::menu_style)
        .show(|ui| {
            ui.set_min_width(MENU_MIN_WIDTH);
            contents(ui);
        });
}

/// A button that opens a menu, styled like the menu bar's menus.
pub fn menu_button(
    ui: &mut egui::Ui,
    button: egui::Button<'_>,
    contents: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let config = egui::containers::menu::MenuConfig::new().style(theme::menu_style);
    egui::containers::menu::MenuButton::from_button(button)
        .config(config)
        .ui(ui, |ui| {
            ui.set_min_width(MENU_MIN_WIDTH);
            contents(ui);
        })
        .0
}

/// A menu item that queues `action`, shows its shortcut from the active
/// keymap, and is greyed out when it cannot run.
pub fn item(ui: &mut egui::Ui, shell: &mut Shell, action: Action) {
    item_checked(ui, shell, action, false);
}

/// An [`item`] shown as chosen, for options such as the interpolation of
/// the current key.
pub fn item_checked(ui: &mut egui::Ui, shell: &mut Shell, action: Action, checked: bool) {
    let label = match action {
        Action::Undo => shell
            .editor
            .history
            .undo_label()
            .map_or("Undo".to_owned(), |l| format!("Undo {l}")),
        Action::Redo => shell
            .editor
            .history
            .redo_label()
            .map_or("Redo".to_owned(), |l| format!("Redo {l}")),
        // the submenu already says "Open Sample"
        Action::OpenSample(sample) => sample.name().to_owned(),
        // the submenu already says "New from Preset"
        Action::NewPreset(preset) => preset.name().to_owned(),
        // the submenu already says "Workspace"
        Action::Workspace(w) => w.name().to_owned(),
        // a switch menu lists the layers to show by name
        Action::SetSwitch(i) => switch_children(shell)
            .and_then(|c| c.into_iter().nth(i))
            .unwrap_or_else(|| action.label().to_owned()),
        // the submenus already say "Play Action" and "Stop Playing": list the actions by name
        Action::LinkController(_, i, axis) => {
            let name = rig_action_name(shell, i);
            match axis {
                fanimate_core::actions::ControllerAxis::X => name,
                fanimate_core::actions::ControllerAxis::Y => format!("{name} (down)"),
            }
        }
        Action::UnlinkController(_, i) => rig_action_name(shell, i),
        // the submenu already says "Copy to Rig": list the rigs by name
        Action::RetargetAction(_, to) => shell
            .editor
            .doc
            .find(fanimate_core::LayerId(to))
            .map_or_else(|| action.label().to_owned(), |l| l.name.clone()),
        a => a.label().to_owned(),
    };
    // the gap applies on both sides of the stretch before the shortcut, so
    // a long label keeps a clear 24 px from its keys
    let button = egui::Button::new(label)
        .shortcut_text(shell.keymap.shortcut_text(action))
        .selected(checked)
        .gap(12.0);
    // with Home in front only what needs no document can run
    let enabled =
        shell.editor.can_run(action) && (!shell.docs.home_front() || crate::docs::works_on_home(action));
    if ui.add_enabled(enabled, button).clicked() {
        shell.pending.push(action);
        ui.close();
    }
}

/// The name of action `i` of the selected bone layer, for a menu that lists them.
fn rig_action_name(shell: &Shell, i: usize) -> String {
    shell
        .editor
        .actions_layer()
        .and_then(|l| shell.editor.rig_actions(l).get(i))
        .map_or_else(|| format!("Action {}", i + 1), |a| a.name.clone())
}

fn items(ui: &mut egui::Ui, shell: &mut Shell, actions: &[Action]) {
    for a in actions {
        item(ui, shell, *a);
    }
}

pub fn file(ui: &mut egui::Ui, shell: &mut Shell) {
    item(ui, shell, Action::New);
    ui.menu_button("New from Preset", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for preset in Preset::ALL {
            item(ui, shell, Action::NewPreset(preset));
        }
    });
    items(ui, shell, &[Action::Open, Action::OpenFolder, Action::OpenOther]);
    ui.menu_button("Open Sample", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for sample in Sample::ALL {
            item(ui, shell, Action::OpenSample(sample));
        }
    });
    ui.separator();
    items(ui, shell, &[Action::Save, Action::SaveAs, Action::SaveAsFolder]);
    item(ui, shell, Action::PackageProject);
    items(ui, shell, &[Action::CloseDocument, Action::ShowHome]);
    ui.separator();
    item(ui, shell, Action::Import);
    item(ui, shell, Action::ImportSequence);
    item(ui, shell, Action::AddClip);
    item(ui, shell, Action::ImportCaptions);
    item(ui, shell, Action::ExportCaptions);
    ui.menu_button("Export This Frame as PNG", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        items(ui, shell, &[Action::ExportPng(false), Action::ExportPng(true)]);
    });
    ui.menu_button("Export for Web and Games", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        items(
            ui,
            shell,
            &[
                Action::ExportSvgFrame,
                Action::ExportLottie,
                Action::ExportSpriteSheet,
                Action::ExportAnimatedSvg,
                Action::ExportRuntime,
                Action::ExportOtio,
            ],
        );
    });
    item(ui, shell, Action::ExportOpenRaster);
    items(
        ui,
        shell,
        &[
            Action::ExportVideo,
            Action::RenderPreviewFrame,
            Action::RenderQueue,
        ],
    );
    ui.separator();
    item(ui, shell, Action::Quit);
}

pub fn edit(ui: &mut egui::Ui, shell: &mut Shell) {
    items(ui, shell, &[Action::Undo, Action::Redo, Action::UndoLayer]);
    ui.separator();
    // Cut, Copy and Paste follow the focus (points, keys); layers have their own
    items(ui, shell, &[Action::Cut, Action::Copy, Action::Paste]);
    ui.separator();
    items(
        ui,
        shell,
        &[Action::CutLayers, Action::CopyLayers, Action::PasteLayers],
    );
    ui.separator();
    items(
        ui,
        shell,
        &[Action::Duplicate, Action::Delete, Action::DeleteLayers],
    );
    ui.separator();
    items(ui, shell, &[Action::FlipHorizontal, Action::FlipVertical]);
    ui.separator();
    items(ui, shell, &[Action::SelectAll, Action::SelectNone]);
    ui.separator();
    ui.menu_button("Combine Shapes", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        shape_items(ui, shell);
    });
    // classical helpers: no model, no network, each one undo step
    assist_menu(ui, shell);
    ui.separator();
    keymap_menu(ui, shell);
    item(ui, shell, Action::Preferences);
}

/// Clean Up Lines, Suggest Inbetween and Auto-Rig: classical helpers, no model, no network.
pub fn assist_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.menu_button("Assist", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        items(
            ui,
            shell,
            &[Action::CleanUpLines, Action::SuggestInbetween, Action::AutoRig],
        );
    });
}

/// Commands on the shapes with selected points.
pub fn shape_items(ui: &mut egui::Ui, shell: &mut Shell) {
    items(
        ui,
        shell,
        &[
            Action::Union,
            Action::Subtract,
            Action::Intersect,
            Action::ExpandShape,
            Action::OffsetPath,
        ],
    );
}

pub fn keymap_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.menu_button("Keyboard Shortcuts", |ui| {
        for kind in KeymapKind::ALL {
            if ui
                .radio(shell.keymap.kind == kind, kind.label())
                .on_hover_text(kind.description())
                .clicked()
            {
                shell.set_keymap(kind);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Show All Shortcuts…").clicked() {
            shell.ui.show_shortcuts = true;
            ui.close();
        }
    });
}

/// "Do Not Render", ticked when the first selected layer is a reference.
fn render_item(ui: &mut egui::Ui, shell: &mut Shell) {
    let marked = shell
        .editor
        .selected_roots()
        .first()
        .and_then(|id| shell.editor.doc.find(*id))
        .is_some_and(|l| l.no_render);
    item_checked(ui, shell, Action::ToggleRender, marked);
}

pub fn layer(ui: &mut egui::Ui, shell: &mut Shell) {
    items(
        ui,
        shell,
        &[
            Action::NewVectorLayer,
            Action::NewRasterLayer,
            Action::NewFramesLayer,
            Action::NewGroupLayer,
            Action::NewSwitchLayer,
            Action::NewBoneLayer,
            Action::NewTextLayer,
        ],
    );
    ui.menu_button("Add Mouth Set", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for i in 0..6 {
            item(ui, shell, Action::AddMouthSet(i));
        }
        ui.separator();
        ui.menu_button("Three-Quarter View", |ui| {
            ui.set_min_width(MENU_MIN_WIDTH);
            for i in 6..fanimate_editor::MOUTH_SET_NAMES.len() as u8 {
                item(ui, shell, Action::AddMouthSet(i));
            }
        });
    });
    text_menu(ui, shell);
    ui.separator();
    items(
        ui,
        shell,
        &[Action::Rename, Action::ToggleVisibility, Action::ToggleLock],
    );
    render_item(ui, shell);
    items(
        ui,
        shell,
        &[
            Action::GroupLayers,
            Action::Ungroup,
            Action::MoveLayerUp,
            Action::MoveLayerDown,
        ],
    );
    label_menu(ui, shell);
    compositing_menu(ui, shell);
    ui.menu_button("Align", |ui| align_items(ui, shell));
    convert_menu(ui, shell);
    switch_items(ui, shell);
    ui.separator();
    items(
        ui,
        shell,
        &[Action::BindToBone, Action::BindSmoothly, Action::Unbind],
    );
    ui.separator();
    item(ui, shell, Action::LayerProperties);
}

pub fn animation(ui: &mut egui::Ui, shell: &mut Shell) {
    items(
        ui,
        shell,
        &[
            Action::PlayPause,
            Action::FirstFrame,
            Action::PrevFrame,
            Action::NextFrame,
            Action::LastFrame,
            Action::PrevKey,
            Action::NextKey,
        ],
    );
    ui.separator();
    items(
        ui,
        shell,
        &[
            Action::NewAction,
            Action::NewSmartBoneAction,
            Action::BakeSpring,
            Action::RemoveSpring,
            Action::FinishAction,
        ],
    );
    ui.separator();
    movement_menus(ui, shell);
    items(ui, shell, &[Action::PinToScreen]);
}

/// Everything that works on keys, apart from moving between them.
pub fn keys(ui: &mut egui::Ui, shell: &mut Shell) {
    items(
        ui,
        shell,
        &[Action::AddKey, Action::DeleteKey, Action::NewDrawing],
    );
    interpolation_items(ui, shell);
    ui.separator();
    items(
        ui,
        shell,
        &[
            Action::SelectLayerKeys,
            Action::ClearKeys,
            Action::PasteCameraKeys,
        ],
    );
}

/// Ready-made movements and camera moves, one undo step each.
fn movement_menus(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.menu_button("Add Movement", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        items(
            ui,
            shell,
            &[
                Action::Walk,
                Action::Run,
                Action::Jump,
                Action::Idle,
                Action::TalkGesture,
                Action::Wave,
            ],
        );
        ui.separator();
        items(ui, shell, &[Action::Blink, Action::Bounce]);
    });
    ui.menu_button("Camera Move", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        use fanimate_editor::CameraMove;
        items(
            ui,
            shell,
            &[
                CameraMove::PushIn,
                CameraMove::PullOut,
                CameraMove::PanLeft,
                CameraMove::PanRight,
                CameraMove::FrameLayer,
            ]
            .map(Action::CameraMove),
        );
    });
}

/// The interpolation of the keys on the current frame, one item each.
/// The names of the selected switch layer's children, bottom first.
fn switch_children(shell: &Shell) -> Option<Vec<String>> {
    let id = shell.editor.switch_layer()?;
    let children = shell.editor.doc.find(id)?.kind.children()?;
    Some(children.iter().map(|c| c.name.clone()).collect())
}

/// "Show" items for each layer of the selected switch layer, top of the
/// stack first, the one shown on the current frame checked.
pub fn switch_items(ui: &mut egui::Ui, shell: &mut Shell) {
    let Some(id) = shell.editor.switch_layer() else {
        return;
    };
    let Some(fanimate_core::LayerKind::Switch { children, switch }) =
        shell.editor.doc.find(id).map(|l| &l.kind)
    else {
        return;
    };
    let count = children.len();
    let shown = fanimate_core::scene::switch_choice(children, switch, shell.editor.current_frame() as f32);
    ui.separator();
    ui.menu_button("Show Layer", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for i in (0..count).rev() {
            item_checked(ui, shell, Action::SetSwitch(i), shown == Some(i));
        }
    });
    item(ui, shell, Action::LipSync);
}

pub fn interpolation_items(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.separator();
    let current = shell.editor.key_interpolation().flatten();
    let p = shell.palette;
    // As wide as the menu is from what is above (never from the room it could
    // take: a menu grows to fit its rows, so asking for the room it has makes
    // each frame ask for more than the last and the menu runs to its widest).
    let width = ui.min_rect().width().max(timeline::INTERP_ROW_WIDTH);
    // the rows are packed like the dropdown's, whatever the rest of the menu does
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for interp in fanimate_core::Interpolation::ALL {
            let action = Action::SetInterpolation(interp);
            // with Home in front only what needs no document can run
            let enabled = shell.editor.can_run(action)
                && (!shell.docs.home_front() || crate::docs::works_on_home(action));
            let row = timeline::interp_row(ui, &p, interp, current == Some(interp), enabled, width);
            if row.clicked() {
                shell.pending.push(action);
                ui.close();
            }
        }
    });
}

/// The "Loop" submenu of a timeline row or key: what the selected keys'
/// properties do after their last key, with `current` marked.
pub fn loop_menu(ui: &mut egui::Ui, shell: &mut Shell, current: fanimate_core::LoopMode) {
    ui.menu_button("Loop", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for mode in fanimate_core::LoopMode::ALL {
            item_checked(ui, shell, Action::SetLoop(mode), current == mode);
        }
    });
}

pub fn view(ui: &mut egui::Ui, shell: &mut Shell) {
    items(
        ui,
        shell,
        &[
            Action::ZoomIn,
            Action::ZoomOut,
            Action::FitView,
            Action::ActualSize,
        ],
    );
    ui.menu_button("Rotate Canvas", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        items(
            ui,
            shell,
            &[
                Action::RotateViewLeft,
                Action::RotateViewRight,
                Action::ResetViewRotation,
            ],
        );
    });
    ui.separator();
    let onion = shell.onion.on;
    item_checked(ui, shell, Action::ToggleOnionSkin, onion);
    let light = shell.light_table;
    item_checked(ui, shell, Action::ToggleLightTable, light);
    let looking = shell.look_through_camera;
    item_checked(ui, shell, Action::LookThroughCamera, looking);
    ui.separator();
    // Phase F: rulers, grid and snapping
    let rulers = shell.show_rulers;
    if ui
        .checkbox(&mut shell.show_rulers.clone(), "Rulers")
        .on_hover_text("Show rulers along the canvas edges")
        .clicked()
    {
        shell.show_rulers = !rulers;
    }
    let grid = shell.show_grid;
    if ui
        .checkbox(&mut shell.show_grid.clone(), "Grid")
        .on_hover_text("Show the canvas grid")
        .clicked()
    {
        shell.show_grid = !grid;
    }
    ui.menu_button("Snapping", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        let s = &mut shell.snap;
        ui.checkbox(&mut s.pixels, "Snap to pixels");
        ui.checkbox(&mut s.grid, "Snap to grid");
        ui.checkbox(&mut s.guides, "Snap to guides");
        ui.checkbox(&mut s.bounds, "Snap to canvas bounds");
        ui.checkbox(&mut s.shapes, "Snap to other shapes");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Angle step (Shift)");
            ui.add(
                egui::DragValue::new(&mut s.angle_step)
                    .range(1.0..=90.0)
                    .suffix("°")
                    .speed(1.0),
            );
        });
        ui.add_space(4.0);
        ui.separator();
        let g = &mut shell.grid;
        ui.horizontal(|ui| {
            ui.label("Grid spacing");
            ui.add(
                egui::DragValue::new(&mut g.spacing)
                    .range(1.0..=1000.0)
                    .speed(1.0)
                    .suffix(" px"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Subdivisions");
            ui.add(egui::DragValue::new(&mut g.subdivisions).range(1..=20).speed(0.1));
        });
    });
    ui.separator();
    ui.menu_button("Theme", |ui| {
        for theme in Theme::ALL {
            if ui.radio(shell.theme == theme, theme.label()).clicked() {
                shell.set_theme(ui.ctx(), theme);
                ui.close();
            }
        }
    });
    ui.separator();
    item(ui, shell, Action::CommandPalette);
    if crate::assistant::unavailable(shell).is_none() {
        item(ui, shell, Action::AskAssistant);
    }
}

pub fn window(ui: &mut egui::Ui, shell: &mut Shell) {
    if ui.selectable_label(shell.ui.tools_shown, "Tools").clicked() {
        shell.ui.toggle_tools = true;
        ui.close();
    }
    if crate::assistant::unavailable(shell).is_none()
        && ui
            .selectable_label(shell.ui.assistant_shown, "Assistant")
            .clicked()
    {
        shell.ui.toggle_assistant = true;
        ui.close();
    }
    for tab in Tab::ALL {
        let shown = shell.ui.panels_shown.contains(&tab);
        if ui.selectable_label(shown, tab.title()).clicked() {
            shell.ui.open_tab = Some(tab);
            ui.close();
        }
    }
    ui.menu_button("Plugins", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        crate::plugins::menu(ui, shell);
    });
    ui.separator();
    ui.menu_button("Workspace", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for w in fanimate_editor::Workspace::ALL {
            item(ui, shell, Action::Workspace(w));
        }
    });
    if ui.button("Reset Layout").clicked() {
        shell.ui.reset_layout = true;
        ui.close();
    }
}

pub fn help(ui: &mut egui::Ui, shell: &mut Shell) {
    if ui.button("Learn to Animate").clicked() {
        shell.ui.learn = Some(crate::learn::Learn::open());
        ui.close();
    }
    if ui.button("Keyboard Shortcuts…").clicked() {
        shell.ui.show_shortcuts = true;
        ui.close();
    }
    if ui.button("Product Vision").clicked() {
        crate::links::open("https://github.com/toonittmedia/fanimate/blob/main/docs/product-vision.md");
        ui.close();
    }
    if ui.button("What's New…").clicked() {
        shell.ui.whats_new = crate::whatsnew::WhatsNew::open(None);
        ui.close();
    }
    item(ui, shell, Action::CheckForUpdates);
    if ui.button("Report a Bug").clicked() {
        crate::links::open("https://github.com/toonittmedia/fanimate/issues/new/choose");
        ui.close();
    }
    ui.separator();
    if ui.button("About Fanimate").clicked() {
        shell.ui.show_about = true;
        ui.close();
    }
}

/// Label colours for the selected layers, each with its swatch.
/// How the selected layers are mixed with the others: blend mode, mask role,
/// unmasked, clip to the layer below and flatten, each ticked as it is on the
/// layer picked first.
pub fn compositing_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let enabled = shell.editor.can_run(Action::ToggleClip);
    ui.add_enabled_ui(enabled, |ui| {
        ui.menu_button("Compositing", |ui| {
            ui.set_min_width(MENU_MIN_WIDTH);
            let current = shell
                .editor
                .primary()
                .and_then(|id| shell.editor.doc.find(id))
                .map(|l| l.composite)
                .unwrap_or_default();
            for blend in fanimate_core::Blend::ALL {
                item_checked(ui, shell, Action::SetBlend(blend), current.blend == blend);
            }
            ui.separator();
            for role in [
                fanimate_core::MaskRole::None,
                fanimate_core::MaskRole::Add,
                fanimate_core::MaskRole::Subtract,
            ] {
                item_checked(ui, shell, Action::SetMaskRole(role), current.mask == role);
            }
            ui.separator();
            item_checked(ui, shell, Action::ToggleUnmasked, current.unmasked);
            item_checked(ui, shell, Action::ToggleClip, current.clip);
            item_checked(ui, shell, Action::ToggleFlatten, current.flatten);
        });
    });
}

pub fn label_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let enabled = shell.editor.can_run(Action::SetLabel(fanimate_core::Label::Red));
    ui.add_enabled_ui(enabled, |ui| {
        ui.menu_button("Label Colour", |ui| {
            ui.set_min_width(MENU_MIN_WIDTH);
            let current = shell
                .editor
                .primary()
                .and_then(|id| shell.editor.doc.find(id))
                .map(|l| l.shown_label());
            for label in fanimate_core::Label::ALL {
                let button = egui::Button::new(label.name()).selected(current == Some(label));
                let response = ui.add(button);
                let r = response.rect;
                let square = egui::Rect::from_center_size(
                    egui::pos2(r.right() - 14.0, r.center().y),
                    egui::vec2(10.0, 10.0),
                );
                ui.painter()
                    .rect_filled(square, 2.0, crate::theme::label_color(label));
                if response.clicked() {
                    shell.pending.push(Action::SetLabel(label));
                    ui.close();
                }
            }
        });
    });
}

/// Right-click menu contents for layers (Layers panel rows and the canvas).
pub fn layer_context(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.menu_button("New", |ui| {
        items(
            ui,
            shell,
            &[
                Action::NewVectorLayer,
                Action::NewRasterLayer,
                Action::NewGroupLayer,
                Action::NewBoneLayer,
                Action::NewFramesLayer,
                Action::NewSwitchLayer,
                Action::NewTextLayer,
            ],
        );
    });
    text_menu(ui, shell);
    assist_menu(ui, shell);
    ui.separator();
    items(
        ui,
        shell,
        &[
            Action::CutLayers,
            Action::CopyLayers,
            Action::PasteLayers,
            Action::Duplicate,
            Action::DeleteLayers,
        ],
    );
    ui.separator();
    items(ui, shell, &[Action::FlipHorizontal, Action::FlipVertical]);
    ui.separator();
    items(
        ui,
        shell,
        &[Action::Rename, Action::ToggleVisibility, Action::ToggleLock],
    );
    render_item(ui, shell);
    items(
        ui,
        shell,
        &[
            Action::GroupLayers,
            Action::Ungroup,
            Action::MoveLayerUp,
            Action::MoveLayerDown,
        ],
    );
    label_menu(ui, shell);
    ui.menu_button("Align", |ui| align_items(ui, shell));
    convert_menu(ui, shell);
    switch_items(ui, shell);
    ui.menu_button("Bones", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        items(
            ui,
            shell,
            &[Action::BindToBone, Action::BindSmoothly, Action::Unbind],
        );
    });
    ui.separator();
    items(ui, shell, &[Action::AddKey, Action::DeleteKey]);
    movement_menus(ui, shell);
    ui.separator();
    item(ui, shell, Action::LayerProperties);
}

/// The six Align commands.
pub fn align_items(ui: &mut egui::Ui, shell: &mut Shell) {
    ui.set_min_width(MENU_MIN_WIDTH);
    for to in fanimate_editor::AlignTo::ALL {
        item(ui, shell, Action::Align(to));
    }
}

/// "Change to": the other kinds a group, bone or switch layer can become.
/// What that throws away is asked about before it happens.
/// The text layer commands: the animators to put on it, and turning it into
/// shapes. Only shown with a text layer selected.
fn text_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    if shell.editor.selected_text().is_none() {
        return;
    }
    ui.menu_button("Text animator", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for preset in fanimate_core::TextPreset::ALL {
            item(ui, shell, Action::AddTextAnimator(preset));
        }
    });
    item(ui, shell, Action::SetTextPath);
    item(ui, shell, Action::ClearTextPath);
    item(ui, shell, Action::RestyleCaptions);
    item(ui, shell, Action::ConvertTextToShapes);
}

fn convert_menu(ui: &mut egui::Ui, shell: &mut Shell) {
    let Some(id) = shell.editor.primary() else {
        return;
    };
    let kinds: Vec<fanimate_editor::ConvertTo> = fanimate_editor::ConvertTo::ALL
        .into_iter()
        .filter(|to| shell.editor.conversion_loss(id, *to).is_some())
        .collect();
    if kinds.is_empty() {
        return;
    }
    ui.menu_button("Change to", |ui| {
        ui.set_min_width(MENU_MIN_WIDTH);
        for to in kinds {
            item(ui, shell, Action::ConvertLayerType(to));
        }
    });
}

/// Tool shortcut for tooltips, e.g. " (V)".
pub fn tool_shortcut(shell: &Shell, tool: Tool) -> String {
    let s = shell.keymap.shortcut_text(Action::Tool(tool));
    if s.is_empty() { s } else { format!(" ({s})") }
}
