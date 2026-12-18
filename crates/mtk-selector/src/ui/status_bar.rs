//! Bottom status bar with red unknown-blocks alert badge and interactive details popover.

use egui::{Color32, RichText};

use crate::camera::SelectorCamera;
use crate::state::SelectorState;
use crate::ui::theme::rgba_to_opaque_color32;

pub fn draw_status_bar(ctx: &egui::Context, state: &mut SelectorState, camera: &SelectorCamera) {
    let error_col = rgba_to_opaque_color32(state.config.theme.error);
    let status_frame = egui::Frame::side_top_panel(&ctx.style())
        .fill(rgba_to_opaque_color32(state.config.theme.statusbar_bg()));

    egui::TopBottomPanel::bottom("selector_status_bar")
        .frame(status_frame)
        .exact_height(26.0)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                // Red unknown blocks warning badge (zero blocking gate, immediate visibility)
                if state.unknown_blocks.has_unknown() {
                    let count_s = state.unknown_blocks.unique_count().to_string();
                    let text = state.tr.format(
                        "status.unknown_badge",
                        "⚠ {count} unknown block types (checkerboard fallback)",
                        &[("count", count_s.as_str())],
                    );
                    let pill = egui::Button::new(
                        RichText::new(text).small().strong().color(Color32::WHITE),
                    )
                    .fill(error_col);
                    if ui
                        .add(pill)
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

                // Loaded tile indicator (Near detailed + LOD total) & camera pivot coordinates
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
                        "MMB Orbit | Shift+MMB Pan | Scroll Zoom | X Clear | C Preset | V Focus | T Top",
                    ));
                });
            });
        });

    if state.show_unknown_popover && state.unknown_blocks.has_unknown() {
        let mut open = state.show_unknown_popover;
        egui::Window::new(state.tr.get("unknown.window_title", "Unknown Blockstates"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([360.0, 260.0])
            .anchor(egui::Align2::LEFT_BOTTOM, [10.0, -34.0])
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

                // Namespace summary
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
}
