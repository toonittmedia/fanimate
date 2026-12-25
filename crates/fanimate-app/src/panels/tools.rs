//! The Tools panel, grouped as in Moho Pro.

use crate::app::Shell;
use crate::icons::{self, Icon};
use crate::menus::tool_shortcut;
use eframe::egui::{self, RichText};
use fanimate_editor::{Action, Tool, ToolGroup};

/// The tools in rows of `columns` buttons. The column is exactly that wide
/// (`Layout::tools_width`), so no room is left over.
pub fn show(ui: &mut egui::Ui, shell: &mut Shell, columns: usize, simple: bool) {
    let p = shell.palette;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            // the active layer decides which groups there are: drawing tools
            // for vector layers, bone tools for bone layers
            // Simple mode keeps the groups a first drawing needs
            let mut groups = shell.editor.tool_groups();
            // with the rig itself selected its bone tools lead: on a 768 px
            // screen the last groups are below the fold
            let rig = shell
                .editor
                .primary()
                .and_then(|id| shell.editor.doc.find(id))
                .is_some_and(|l| matches!(l.kind, fanimate_core::LayerKind::Bone { .. }));
            if rig {
                groups.sort_by_key(|g| *g != ToolGroup::Bone);
            }
            for group in groups
                .into_iter()
                .filter(|g| !simple || matches!(g, ToolGroup::Draw | ToolGroup::Fill | ToolGroup::Layer))
            {
                ui.label(RichText::new(group.label()).size(11.0).color(p.text_muted));
                let tools: Vec<Tool> = Tool::ALL.into_iter().filter(|t| t.group() == group).collect();
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                for row in tools.chunks(columns.max(1)) {
                    ui.horizontal(|ui| {
                        for &tool in row {
                            let selected = shell.editor.tool == tool;
                            let tip =
                                format!("{}{}\n{}", tool.label(), tool_shortcut(shell, tool), tool.hint());
                            if icons::button(ui, Icon::Tool(tool), 32.0, selected, !tool.is_available())
                                .on_hover_text(tip)
                                .clicked()
                            {
                                shell.pending.push(Action::Tool(tool));
                            }
                        }
                    });
                }
                ui.add_space(6.0);
                if group == ToolGroup::Draw && !simple {
                    combine_buttons(ui, shell);
                }
            }
        });
}

/// Union, Subtract and Intersect, for the shapes with selected points.
fn combine_buttons(ui: &mut egui::Ui, shell: &mut Shell) {
    let p = shell.palette;
    ui.label(RichText::new("Combine").size(11.0).color(p.text_muted));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
        for (icon, action) in [
            (Icon::Union, Action::Union),
            (Icon::Subtract, Action::Subtract),
            (Icon::Intersect, Action::Intersect),
        ] {
            let enabled = shell.editor.can_run(action);
            let tip = format!(
                "{}\nSelect points on two or more shapes with a point tool, then combine them.",
                action.label()
            );
            if icons::button(ui, icon, 32.0, false, !enabled)
                .on_hover_text(tip)
                .clicked()
                && enabled
            {
                shell.pending.push(action);
            }
        }
    });
    ui.add_space(6.0);
}
