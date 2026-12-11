//! Top viewport toolbar and right-side selection/history/Apply floating panel.

use egui::{Color32, RichText, Ui};

use crate::state::{SelectorState, ViewMode};
use crate::ui::theme::rgba_to_color32;
use crate::ui::UiAction;

pub fn draw_top_bar(ctx: &egui::Context, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let zh = state.config.is_zh();
    let theme = state.config.theme.clone();

    egui::TopBottomPanel::top("selector_top_bar")
        .exact_height(34.0)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                // World identity badge
                ui.label(
                    RichText::new(format!(
                        "{} ({})",
                        state.level_data.level_name, state.level_data.version_name
                    ))
                    .strong(),
                );
                ui.separator();

                // Dimension selector
                let dim_label = if zh { "维度" } else { "Dim" };
                ui.label(dim_label);
                let current_dim = state.selection.dimension.clone();
                let mut chosen_dim = current_dim.clone();
                egui::ComboBox::from_id_salt("dimension_combo")
                    .selected_text(&current_dim)
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for d in &state.dimensions {
                            ui.selectable_value(&mut chosen_dim, d.clone(), d);
                        }
                    });
                if chosen_dim != current_dim {
                    state.switch_dimension(chosen_dim);
                }

                ui.separator();

                // View Mode toggle: 3D Perspective <-> Top-Down Ortho Surface
                let is_3d = state.view_mode == ViewMode::Perspective3D;
                let btn_3d = if zh { "3D 透视" } else { "3D Persp" };
                let btn_top = if zh {
                    "顶面正交 (T)"
                } else {
                    "Top Surface (T)"
                };
                if ui.selectable_label(is_3d, btn_3d).clicked() && !is_3d {
                    action = UiAction::SetViewMode(ViewMode::Perspective3D);
                }
                if ui.selectable_label(!is_3d, btn_top).clicked() && is_3d {
                    action = UiAction::SetViewMode(ViewMode::TopDownOrtho);
                }

                ui.separator();

                // Y-Clip ceiling cut (essential for Nether bedrock & caves)
                let clip_label = if zh { "Y 剖切" } else { "Y-Clip" };
                ui.checkbox(&mut state.y_clip_enabled, clip_label);
                if state.y_clip_enabled {
                    ui.add(
                        egui::Slider::new(&mut state.y_clip_max, -64..=320)
                            .clamping(egui::SliderClamping::Always)
                            .prefix("Y≤"),
                    );
                }

                ui.separator();

                // Quick focus buttons
                if !state.players.is_empty() {
                    let pl_label = if zh { "玩家位置" } else { "Player" };
                    if state.players.len() == 1 {
                        if ui.button(pl_label).clicked() {
                            action = UiAction::FocusPlayer(0);
                        }
                    } else {
                        egui::ComboBox::from_id_salt("player_jump_combo")
                            .selected_text(pl_label)
                            .width(90.0)
                            .show_ui(ui, |ui| {
                                for (idx, p) in state.players.iter().enumerate() {
                                    let name = p.player_id.as_deref().unwrap_or(if zh {
                                        "单人玩家"
                                    } else {
                                        "Singleplayer"
                                    });
                                    if ui
                                        .selectable_label(
                                            false,
                                            format!("{name} ({})", p.dimension),
                                        )
                                        .clicked()
                                    {
                                        action = UiAction::FocusPlayer(idx);
                                    }
                                }
                            });
                    }
                }
                if ui.button(if zh { "出生点" } else { "Spawn" }).clicked() {
                    action = UiAction::FocusSpawn;
                }
                if ui
                    .button(if zh {
                        "聚焦选区 (F)"
                    } else {
                        "Focus Box (F)"
                    })
                    .clicked()
                {
                    action = UiAction::FocusBox;
                }

                // Right-aligned radius control
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::DragValue::new(&mut state.config.render_radius_chunks)
                            .range(4..=28)
                            .suffix(if zh { " 区块" } else { " ch" }),
                    );
                    ui.label(
                        RichText::new(if zh { "视距" } else { "Radius" })
                            .color(rgba_to_color32(theme.text)),
                    );
                });
            });
        });

    action
}

pub fn draw_side_panel(ctx: &egui::Context, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let zh = state.config.is_zh();
    let theme = state.config.theme.clone();

    egui::SidePanel::right("selector_side_panel")
        .resizable(false)
        .exact_width(248.0)
        .show(ctx, |ui| {
            ui.add_space(4.0);
            ui.heading(if zh { "三维选区" } else { "3D Selection" });
            ui.separator();

            // Min / Max block coordinates with commit-on-release for Undo/Redo history
            let mut edited_done = false;
            ui.label(RichText::new(if zh { "最小坐标 (Min)" } else { "Min Block" }).strong());
            edited_done |= draw_xyz_row(ui, &mut state.selection.min, &theme);

            ui.add_space(4.0);
            ui.label(RichText::new(if zh { "最大坐标 (Max)" } else { "Max Block" }).strong());
            edited_done |= draw_xyz_row(ui, &mut state.selection.max, &theme);

            if edited_done {
                state.commit_selection();
            }

            ui.add_space(6.0);
            let [dx, dy, dz] = state.selection.size();
            let vol = state.selection.volume();
            let oversized = state.selection.is_oversized();
            let vol_color = if oversized {
                rgba_to_color32(theme.warning)
            } else {
                rgba_to_color32(theme.text)
            };
            ui.label(
                RichText::new(format!(
                    "{}: {} × {} × {}",
                    if zh { "尺寸" } else { "Size" },
                    dx,
                    dy,
                    dz
                ))
                .color(vol_color),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {} {}",
                    if zh { "体积" } else { "Volume" },
                    format_thousands(vol),
                    if zh { "方块" } else { "blocks" }
                ))
                .color(vol_color),
            );
            if oversized {
                ui.label(
                    RichText::new(if zh {
                        "⚠ 选区较大，同步可能耗时较长"
                    } else {
                        "⚠ Large selection; sync may take longer"
                    })
                    .small()
                    .color(rgba_to_color32(theme.warning)),
                );
            }

            ui.separator();

            // Undo / Redo / Reset history controls
            ui.label(RichText::new(if zh { "选区历史" } else { "History" }).strong());
            ui.horizontal(|ui| {
                let can_undo = state.history.can_undo();
                let can_redo = state.history.can_redo();
                let can_reset = state.history.is_modified();
                if ui
                    .add_enabled(
                        can_undo,
                        egui::Button::new(if zh { "↩ 撤回" } else { "↩ Undo" }),
                    )
                    .on_hover_text("Ctrl+Z / Cmd+Z")
                    .clicked()
                {
                    state.undo();
                }
                if ui
                    .add_enabled(
                        can_redo,
                        egui::Button::new(if zh { "↪ 重做" } else { "↪ Redo" }),
                    )
                    .on_hover_text("Ctrl+Shift+Z")
                    .clicked()
                {
                    state.redo();
                }
                if ui
                    .add_enabled(
                        can_reset,
                        egui::Button::new(if zh { "重置" } else { "Reset" }),
                    )
                    .clicked()
                {
                    state.reset_selection();
                }
            });

            // Optional Yefira selection helper if file exists
            if state
                .config
                .world_dir
                .join(mtk_save::YEFIRA_SELECTION_FILENAME)
                .is_file()
            {
                ui.add_space(4.0);
                if ui
                    .button(if zh {
                        "读取 Yefira 选区"
                    } else {
                        "Load Yefira Selection"
                    })
                    .clicked()
                {
                    action = UiAction::LoadYefira;
                }
            }

            ui.separator();

            // Subtle interaction cheat sheet
            ui.collapsing(if zh { "操作提示" } else { "Controls" }, |ui| {
                ui.small(if zh {
                    "• 中键拖拽: 旋转视角\n• Shift+中键: 平移视角\n• Ctrl+中键 / 滚轮: 缩放\n• 右键+WASD/QE: 飞行漫游\n• 左键拖红/绿/蓝箭头: 调角点或平移\n• Shift+左键拖拽: 重绘选区\n• T / 小键盘7: 顶面正交视图\n• Ctrl+Z: 撤回选区"
                } else {
                    "• MMB Drag: Orbit\n• Shift+MMB: Pan\n• Ctrl+MMB / Scroll: Zoom\n• RMB+WASD/QE: Fly\n• LMB RGB Arrows: Resize/Move\n• Shift+LMB Drag: Draw New Box\n• T / Numpad 7: Top Surface View\n• Ctrl+Z: Undo Selection"
                });
            });

            // Explicit Apply / Apply & Close / Cancel pinned near bottom
            ui.with_layout(
                egui::Layout::bottom_up(egui::Align::Center).with_cross_justify(true),
                |ui| {
                ui.add_space(4.0);
                if ui
                    .button(if zh { "取消" } else { "Cancel" })
                    .clicked()
                {
                    action = UiAction::Cancel;
                }
                ui.add_space(2.0);
                let apply_close_btn = egui::Button::new(
                    RichText::new(if zh { "应用并关闭" } else { "Apply & Close" }).strong(),
                );
                if ui.add_enabled(!state.host_busy, apply_close_btn).clicked() {
                    action = UiAction::ApplyAndClose;
                }
                ui.add_space(2.0);
                let accent = rgba_to_color32(theme.accent);
                let apply_label = if state.host_busy {
                    if zh { "同步中..." } else { "Syncing..." }
                } else if zh {
                    "应用到 Blender (Apply)"
                } else {
                    "Apply to Blender"
                };
                let apply_btn = egui::Button::new(
                    RichText::new(apply_label)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(accent);
                if ui.add_enabled(!state.host_busy, apply_btn).clicked() {
                    action = UiAction::Apply;
                }
                if !state.status_message.is_empty() {
                    ui.small(&state.status_message);
                }
            });
        });

    action
}

fn draw_xyz_row(ui: &mut Ui, coords: &mut [i32; 3], theme: &crate::protocol::ThemePalette) -> bool {
    let mut committed = false;
    let labels = [
        ("X", rgba_to_color32(theme.axis_x), -30_000_000..=30_000_000),
        ("Y", rgba_to_color32(theme.axis_y), -64..=320),
        ("Z", rgba_to_color32(theme.axis_z), -30_000_000..=30_000_000),
    ];
    ui.horizontal(|ui| {
        for (i, (label, col, range)) in labels.into_iter().enumerate() {
            ui.label(RichText::new(label).strong().color(col));
            let resp = ui.add(egui::DragValue::new(&mut coords[i]).range(range).speed(0.5));
            if resp.drag_stopped() || resp.lost_focus() {
                committed = true;
            }
        }
    });
    committed
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
