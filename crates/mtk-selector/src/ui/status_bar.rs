//! Bottom status bar with red unknown-blocks alert badge and interactive details popover.

use egui::{Color32, RichText};

use crate::camera::SelectorCamera;
use crate::state::SelectorState;
use crate::ui::theme::rgba_to_opaque_color32;

pub fn draw_status_bar(ctx: &egui::Context, state: &mut SelectorState, camera: &SelectorCamera) {
    let zh = state.config.is_zh();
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
                    let count = state.unknown_blocks.unique_count();
                    let text = if zh {
                        format!("⚠ 存在 {count} 种未知方块 (棋盘格占位)")
                    } else {
                        format!("⚠ {count} unknown block types (checkerboard fallback)")
                    };
                    let pill = egui::Button::new(
                        RichText::new(text).small().strong().color(Color32::WHITE),
                    )
                    .fill(error_col);
                    if ui
                        .add(pill)
                        .on_hover_text(if zh {
                            "点击查看已加载区块中缺失模型的未知方块列表"
                        } else {
                            "Click to inspect unknown blockstates found in loaded chunks"
                        })
                        .clicked()
                    {
                        state.show_unknown_popover = !state.show_unknown_popover;
                    }
                    ui.separator();
                }

                // Loaded tile indicator (Near detailed + LOD total) & camera pivot coordinates
                ui.small(format!(
                    "{}: ({:.0}, {:.0}, {:.0})  |  {}: {} ({}: {})",
                    if zh { "焦点" } else { "Focus" },
                    camera.target.x,
                    camera.target.y,
                    camera.target.z,
                    if zh { "已载入区块组" } else { "Tiles" },
                    state.loaded_tile_count,
                    if zh { "精细" } else { "Near" },
                    state.near_tile_count,
                ));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small(if zh {
                        "中键旋转 | Shift+中键平移 | 滚轮缩放 | X 清空 | C 16³预设 | V 聚焦 | T 顶视"
                    } else {
                        "MMB Orbit | Shift+MMB Pan | Scroll Zoom | X Clear | C Preset | V Focus | T Top"
                    });
                });
            });
        });

    if state.show_unknown_popover && state.unknown_blocks.has_unknown() {
        let mut open = state.show_unknown_popover;
        egui::Window::new(if zh {
            "未知方块列表"
        } else {
            "Unknown Blockstates"
        })
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([360.0, 260.0])
        .anchor(egui::Align2::LEFT_BOTTOM, [10.0, -34.0])
        .show(ctx, |ui| {
            ui.label(
                RichText::new(if zh {
                    "以下方块在当前资产缓存中未找到模型，已在选区视口中以棋盘格占位显示："
                } else {
                    "These blockstates are missing from the active asset cache and are previewed with checkerboard cubes:"
                })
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

            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for (idx, block_id) in state.unknown_blocks.unique_states().iter().enumerate() {
                    if idx >= 128 {
                        let rem = state.unknown_blocks.unique_count().saturating_sub(128);
                        ui.small(format!("... +{rem} more"));
                        break;
                    }
                    ui.monospace(block_id);
                }
            });
        });
        state.show_unknown_popover = open;
    }
}
