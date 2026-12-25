//! Bottom status bar with Blender-icon unknown-blocks badge and viewport-anchored details popover.

use egui::RichText;
use mtk_gui_core::{danger_pill_button, rgba_to_opaque_color32, status_bar_frame, BlenderIcon};

use crate::camera::SelectorCamera;
use crate::state::SelectorState;

/// Draws the full-width bottom status bar and returns `None` (caller passes final viewport rect
/// to [`draw_unknown_popover`]).
pub fn draw_status_bar(
    ctx: &egui::Context,
    state: &mut SelectorState,
    camera: &SelectorCamera,
) -> Option<egui::Rect> {
    let status_frame = status_bar_frame(&state.config.theme);

    egui::TopBottomPanel::bottom("selector_status_bar")
        .frame(status_frame)
        .exact_height(24.0)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                if state.unknown_blocks.has_unknown() {
                    let count_s = state.unknown_blocks.unique_count().to_string();
                    let text = state.tr.format(
                        "status.unknown_badge",
                        "{count} unknown block types (checkerboard fallback)",
                        &[("count", count_s.as_str())],
                    );
                    if danger_pill_button(ui, Some(BlenderIcon::Error), &text, &state.config.theme)
                        .on_hover_text(state.tr.get(
                            "status.unknown_badge_tip",
                            "Click to inspect unknown blockstates found in loaded chunks",
                        ))
                        .clicked()
                    {
                        state.show_unknown_popover = !state.show_unknown_popover;
                    }
                    ui.separator();
                }

                ui.small(format!(
                    "{}: ({:.0}, {:.0}, {:.0})  |  {}: {} ({}: {})",
                    state.tr.get("status.focus", "Focus"),
                    camera.target.x,
                    camera.target.y,
                    camera.target.z,
                    state.tr.get("status.tiles", "Tiles"),
                    state.loaded_tile_count,
                    state.tr.get("status.near", "Near"),
                    state.near_tile_count,
                ));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small(state.tr.get(
                        "status.shortcuts",
                        "MMB Orbit | Shift+MMB Pan | Scroll Zoom | X Clear | C Preset | V Focus | T Top | N Sidebar",
                    ));
                });
            });
        });

    None
}

/// Renders the Unknown Blockstates inspector window anchored inside the 3D viewport bottom-left.
pub fn draw_unknown_popover(
    ctx: &egui::Context,
    state: &mut SelectorState,
    viewport_rect: egui::Rect,
) {
    if !state.show_unknown_popover || !state.unknown_blocks.has_unknown() {
        return;
    }
    let error_col = rgba_to_opaque_color32(state.config.theme.error);
    let mut open = state.show_unknown_popover;
    let anchor_pos = egui::pos2(viewport_rect.left() + 10.0, viewport_rect.bottom() - 40.0);
    egui::Window::new(state.tr.get("unknown.window_title", "Unknown Blockstates"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([360.0, 250.0])
        .default_pos(egui::pos2(anchor_pos.x, (anchor_pos.y - 250.0).max(38.0)))
        .show(ctx, |ui| {
            ui.label(
                RichText::new(state.tr.get(
                    "unknown.description",
                    "These blockstates are missing from the active asset cache and are previewed with checkerboard cubes:",
                ))
                .small()
                .color(error_col),
            );
            ui.separator();

            ui.horizontal_wrapped(|ui| {
                for (ns, cnt) in state.unknown_blocks.namespaces() {
                    ui.label(RichText::new(format!("{ns}: {cnt}")).small().strong());
                }
            });
            ui.separator();

            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    for (idx, block_id) in
                        state.unknown_blocks.unique_states().iter().enumerate()
                    {
                        if idx >= 128 {
                            let rem = state.unknown_blocks.unique_count().saturating_sub(128);
                            let rem_s = rem.to_string();
                            ui.small(state.tr.format(
                                "unknown.more",
                                "... +{rem} more",
                                &[("rem", rem_s.as_str())],
                            ));
                            break;
                        }
                        ui.monospace(block_id);
                    }
                });
        });
    state.show_unknown_popover = open;
}
