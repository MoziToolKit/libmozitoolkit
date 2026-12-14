//! Top viewport toolbar, right-side selection/history/Apply panel, and Yefira-aligned HUD overlay.

use egui::{Color32, RichText, Ui};

use crate::chunk_stream::{MAX_DETAIL_RADIUS_CHUNKS, MAX_RENDER_RADIUS_CHUNKS};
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
                ui.label(if zh { "维度" } else { "Dim" });
                let current_dim = state.dimension.clone();
                let mut chosen_dim = current_dim.clone();
                egui::ComboBox::from_id_salt("dimension_combo")
                    .selected_text(&current_dim)
                    .width(106.0)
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
                if ui
                    .selectable_label(is_3d, if zh { "3D 透视" } else { "3D Persp" })
                    .clicked()
                    && !is_3d
                {
                    action = UiAction::SetViewMode(ViewMode::Perspective3D);
                }
                if ui
                    .selectable_label(
                        !is_3d,
                        if zh {
                            "顶面正交 (T)"
                        } else {
                            "Top Ortho (T)"
                        },
                    )
                    .clicked()
                    && is_3d
                {
                    action = UiAction::SetViewMode(ViewMode::TopDownOrtho);
                }

                ui.separator();

                // Y-Clip ceiling cut (essential for Nether bedrock & caves)
                ui.checkbox(
                    &mut state.y_clip_enabled,
                    if zh { "Y 剖切" } else { "Y-Clip" },
                );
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
                            .width(86.0)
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
                    .add_enabled(
                        state.selection.is_some(),
                        egui::Button::new(if zh { "聚焦选区 (V)" } else { "Focus (V)" }),
                    )
                    .clicked()
                {
                    action = UiAction::FocusBox;
                }

                // Right-aligned viewport horizon cap & near-detail radius controls
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::DragValue::new(&mut state.config.render_radius_chunks)
                            .range(16..=MAX_RENDER_RADIUS_CHUNKS)
                            .suffix(if zh { " 区块" } else { " ch" }),
                    )
                    .on_hover_text(if zh {
                        "窗口视野自动填充地平线上限（远景自动降级为平均色 6 面体，消除拉远黑边）"
                    } else {
                        "Max viewport horizon cap (automatically fills window with average-color LOD)"
                    });
                    ui.label(
                        RichText::new(if zh { "视野上限" } else { "Horizon" })
                            .color(rgba_to_color32(theme.text)),
                    );

                    ui.separator();

                    ui.add(
                        egui::DragValue::new(&mut state.config.detail_radius_chunks)
                            .range(2..=MAX_DETAIL_RADIUS_CHUNKS)
                            .suffix(if zh { " 区块" } else { " ch" }),
                    )
                    .on_hover_text(if zh {
                        "相机近景精细半径（距离相机镜头此范围内实例化完整方块模型与贴图图集）"
                    } else {
                        "Camera-eye near detail radius (full block models & atlas textures within this range)"
                    });
                    ui.label(
                        RichText::new(if zh { "精细" } else { "Detail" })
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
        .exact_width(256.0)
        .show(ctx, |ui| {
            ui.add_space(4.0);
            ui.heading(if zh { "三维选区" } else { "3D Selection" });
            ui.separator();

            // Quick Yefira-aligned selection actions: Clear (X) & Preset 16³ (C)
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        state.selection.is_some(),
                        egui::Button::new(if zh {
                            "× 清空选区 (X)"
                        } else {
                            "× Clear (X)"
                        }),
                    )
                    .on_hover_text(if zh {
                        "清空当前选区，随后可直接左键拖拽地形重新框选 (可 Ctrl+Z 撤回)"
                    } else {
                        "Clear active selection to freely LMB-drag a new box (undoable with Ctrl+Z)"
                    })
                    .clicked()
                {
                    action = UiAction::ClearSelection;
                }
                if ui
                    .button(if zh {
                        "+ 16³ 预设 (C)"
                    } else {
                        "+ 16³ Preset (C)"
                    })
                    .on_hover_text(if zh {
                        "在鼠标悬停方块或视角焦点处快速生成 16×16×16 选区"
                    } else {
                        "Create a 16x16x16 preset selection box at hovered block or camera focus"
                    })
                    .clicked()
                {
                    action = UiAction::CreatePresetBox;
                }
            });

            ui.add_space(4.0);

            if let Some(ref mut sel) = state.selection {
                let mut edited_done = false;
                ui.label(RichText::new(if zh { "最小坐标 (Min)" } else { "Min Block" }).strong());
                edited_done |= draw_xyz_row(ui, &mut sel.min, &theme);

                ui.add_space(4.0);
                ui.label(RichText::new(if zh { "最大坐标 (Max)" } else { "Max Block" }).strong());
                edited_done |= draw_xyz_row(ui, &mut sel.max, &theme);

                if edited_done {
                    state.commit_selection();
                }

                if let Some(ref sel) = state.selection {
                    ui.add_space(6.0);
                    let [dx, dy, dz] = sel.size();
                    let vol = sel.volume();
                    let oversized = sel.is_oversized();
                    let vol_color = if oversized {
                        Color32::from_rgb(255, 68, 68)
                    } else {
                        Color32::from_rgb(85, 255, 255)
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
                            .color(Color32::from_rgb(255, 68, 68)),
                        );
                    }
                }
            } else {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if zh {
                        "当前无活动选区"
                    } else {
                        "No active selection"
                    })
                    .strong()
                    .color(Color32::from_rgb(255, 255, 85)),
                );
                ui.small(if zh {
                    "• 在地形上按住左键拖拽直接框选\n• 或按 C 在焦点处生成 16×16×16 预设\n• 或按 Ctrl+Z 恢复上次选区"
                } else {
                    "• Hold LMB and drag on terrain to select\n• Press C for a 16x16x16 preset box\n• Press Ctrl+Z to restore previous box"
                });
                if let Some([bx, by, bz]) = state.hovered_block {
                    ui.add_space(2.0);
                    ui.small(
                        RichText::new(format!(
                            "{}: ({bx}, {by}, {bz})",
                            if zh { "目标方块" } else { "Hovered" }
                        ))
                        .color(Color32::from_rgb(0, 255, 238)),
                    );
                }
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

            // Optional animated textures toggle (disabled by default for maximum viewport throughput)
            ui.checkbox(
                &mut state.config.enable_animated_textures,
                if zh {
                    "启用动态纹理动画"
                } else {
                    "Animated Textures"
                },
            )
            .on_hover_text(if zh {
                "可选启用水流/岩浆/火焰等帧动画（默认关闭以保持高帧率）"
            } else {
                "Optionally animate water/lava/fire strip textures (off by default for performance)"
            });

            ui.separator();

            // Yefira-aligned controls cheat sheet
            ui.collapsing(if zh { "操作提示 (对齐 Yefira)" } else { "Controls (Yefira-Aligned)" }, |ui| {
                ui.small(if zh {
                    "• 中键拖拽: 围绕鼠标指向位置旋转 (Auto Depth)\n• Shift+中键: 平移视角\n• Ctrl+中键 / 滚轮: 指向位置缩放\n• 右键+WASD/QE: 飞行漫游\n• 无选区时左键拖拽: 直接框选\n• 左键拖红/绿/蓝箭头: 调角点或平移\n• 右键 / ESC: 取消当前拖拽\n• X: 清空选区 | C: 16³ 预设\n• V / F: 聚焦选区 | T / 小键盘7: 顶面正交\n• Ctrl+Z / Ctrl+Shift+Z: 撤回/重做"
                } else {
                    "• MMB Drag: Auto-Depth Orbit at Cursor\n• Shift+MMB: Pan\n• Ctrl+MMB / Scroll: Zoom to Cursor\n• RMB+WASD/QE: Fly\n• LMB Drag (when cleared): Create Box\n• LMB RGB Arrows: Resize / Move\n• RMB / ESC: Cancel Active Drag\n• X: Clear | C: 16³ Preset\n• V / F: Focus Box | T / Num7: Top Ortho\n• Ctrl+Z / Ctrl+Shift+Z: Undo / Redo"
                });
            });

            // Explicit Apply / Apply & Close / Cancel pinned near bottom
            let can_apply = state.selection.is_some() && !state.host_busy;
            ui.with_layout(
                egui::Layout::bottom_up(egui::Align::Center).with_cross_justify(true),
                |ui| {
                    ui.add_space(4.0);
                    if ui.button(if zh { "取消" } else { "Cancel" }).clicked() {
                        action = UiAction::Cancel;
                    }
                    ui.add_space(2.0);
                    let apply_close_btn = egui::Button::new(
                        RichText::new(if zh { "应用并关闭" } else { "Apply & Close" }).strong(),
                    );
                    if ui.add_enabled(can_apply, apply_close_btn).clicked() {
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
                        RichText::new(apply_label).strong().color(Color32::WHITE),
                    )
                    .fill(accent);
                    if ui.add_enabled(can_apply, apply_btn).clicked() {
                        action = UiAction::Apply;
                    }
                    if !state.status_message.is_empty() {
                        ui.small(&state.status_message);
                    }
                },
            );
        });

    // Yefira-style floating bottom-left selection / drag / hover pill over the 3D viewport
    draw_yefira_viewport_pill(ctx, state);

    action
}

/// Renders Yefira `GhostHudOverlay`-aligned live selection/drag/hover status banner at bottom-left.
fn draw_yefira_viewport_pill(ctx: &egui::Context, state: &SelectorState) {
    let zh = state.config.is_zh();

    let banner: Option<(String, Color32, Color32)> = if let Some(bc) = state.box_create {
        let preview = bc.preview_box(&state.dimension);
        let [sx, sy, sz] = preview.size();
        let vol = format_thousands(preview.volume());
        let oversized = preview.is_oversized();
        let text = if oversized {
            if zh {
                format!("⚠ [选区过大] 正在拖拽: {sx}×{sy}×{sz} ({vol} 方块) [右键/ESC 取消]")
            } else {
                format!(
                    "⚠ [OVERSIZED] Drag-Selecting: {sx}x{sy}x{sz} ({vol} blocks) [RMB/ESC cancel]"
                )
            }
        } else if zh {
            format!(
                "[框选] 正在拖拽选区: {sx}×{sy}×{sz} ({vol} 方块) [松开左键完成，右键/ESC 取消]"
            )
        } else {
            format!("[Select] Drag-Selecting: {sx}x{sy}x{sz} ({vol} blocks) [Release LMB to finish, RMB/ESC cancel]")
        };
        let bg = if oversized {
            Color32::from_rgba_unmultiplied(85, 0, 0, 220)
        } else {
            Color32::from_rgba_unmultiplied(0, 51, 0, 185)
        };
        let fg = if oversized {
            Color32::from_rgb(255, 68, 68)
        } else {
            Color32::from_rgb(85, 255, 85)
        };
        Some((text, bg, fg))
    } else if let Some(ref prev) = state.drag_preview {
        let [sx, sy, sz] = prev.size();
        let vol = format_thousands(prev.volume());
        let oversized = prev.is_oversized();
        let text = if zh {
            format!("↔ 调整选区: {sx}×{sy}×{sz} ({vol} 方块) [松开左键确认，右键/ESC 取消]")
        } else {
            format!("↔ Adjusting: {sx}x{sy}x{sz} ({vol} blocks) [Release LMB to commit, RMB/ESC cancel]")
        };
        let bg = if oversized {
            Color32::from_rgba_unmultiplied(85, 0, 0, 220)
        } else {
            Color32::from_rgba_unmultiplied(0, 51, 0, 185)
        };
        let fg = if oversized {
            Color32::from_rgb(255, 68, 68)
        } else {
            Color32::from_rgb(85, 255, 85)
        };
        Some((text, bg, fg))
    } else if let Some(ref sel) = state.selection {
        let [sx, sy, sz] = sel.size();
        let vol = format_thousands(sel.volume());
        let oversized = sel.is_oversized();
        let text = if oversized {
            if zh {
                format!("⚠ [选区过大] {sx}×{sy}×{sz} ({vol} 方块) [拖动手柄微调 | X 清空]")
            } else {
                format!("⚠ [OVERSIZED] {sx}x{sy}x{sz} ({vol} blocks) [Drag Gizmo | X Clear]")
            }
        } else if zh {
            format!("选区: {sx}×{sy}×{sz} ({vol} 方块) [拖动手柄微调 | X 清空 | C 16³预设]")
        } else {
            format!(
                "Selection: {sx}x{sy}x{sz} ({vol} blocks) [Drag Gizmo | X Clear | C 16³ Preset]"
            )
        };
        let bg = if oversized {
            Color32::from_rgba_unmultiplied(85, 0, 0, 220)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 150)
        };
        let fg = if oversized {
            Color32::from_rgb(255, 68, 68)
        } else {
            Color32::from_rgb(85, 255, 255)
        };
        Some((text, bg, fg))
    } else if let Some([bx, by, bz]) = state.hovered_block {
        let text = if zh {
            format!("目标方块: ({bx}, {by}, {bz}) [按住左键拖拽框选 | C 生成 16³ 预设]")
        } else {
            format!("Target Block: ({bx}, {by}, {bz}) [Hold LMB & Drag to select | C 16³ Preset]")
        };
        Some((
            text,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
            Color32::from_rgb(255, 255, 85),
        ))
    } else {
        None
    };

    if let Some((text, bg, fg)) = banner {
        egui::Area::new(egui::Id::new("yefira_viewport_pill"))
            .anchor(egui::Align2::LEFT_BOTTOM, [10.0, -34.0])
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(bg)
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(text).small().strong().color(fg))
                                .extend(),
                        );
                    });
            });
    }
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
