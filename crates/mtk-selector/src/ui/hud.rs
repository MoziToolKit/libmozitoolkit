//! Top viewport toolbar, right-side selection/history/Apply panel, and Yefira-aligned HUD overlay.

use egui::{Color32, RichText, Ui};

use crate::state::{SelectorState, ViewMode};
use crate::ui::theme::{rgba_to_color32, rgba_to_opaque_color32};
use crate::ui::UiAction;

pub fn draw_top_bar(ctx: &egui::Context, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let topbar_frame = egui::Frame::side_top_panel(&ctx.style())
        .fill(rgba_to_opaque_color32(state.config.theme.topbar_bg()));

    egui::TopBottomPanel::top("selector_top_bar")
        .frame(topbar_frame)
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
                ui.label(state.tr.get("top.dimension", "Dim"));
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
                    .selectable_label(is_3d, state.tr.get("top.view_3d", "3D Persp"))
                    .clicked()
                    && !is_3d
                {
                    action = UiAction::SetViewMode(ViewMode::Perspective3D);
                }
                if ui
                    .selectable_label(!is_3d, state.tr.get("top.view_top_ortho", "Top Ortho (T)"))
                    .clicked()
                    && is_3d
                {
                    action = UiAction::SetViewMode(ViewMode::TopDownOrtho);
                }

                ui.separator();

                // Y-Clip ceiling cut (essential for Nether bedrock & caves)
                ui.checkbox(
                    &mut state.y_clip_enabled,
                    state.tr.get("top.y_clip", "Y-Clip"),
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
                    let pl_label = state.tr.get("top.player", "Player");
                    if state.players.len() == 1 {
                        if ui.button(pl_label).clicked() {
                            action = UiAction::FocusPlayer(0);
                        }
                    } else {
                        let singleplayer_label = state.tr.get("top.singleplayer", "Singleplayer");
                        egui::ComboBox::from_id_salt("player_jump_combo")
                            .selected_text(pl_label)
                            .width(86.0)
                            .show_ui(ui, |ui| {
                                for (idx, p) in state.players.iter().enumerate() {
                                    let name = p.player_id.as_deref().unwrap_or(singleplayer_label);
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
                if ui.button(state.tr.get("top.spawn", "Spawn")).clicked() {
                    action = UiAction::FocusSpawn;
                }
                if ui
                    .add_enabled(
                        state.selection.is_some(),
                        egui::Button::new(state.tr.get("top.focus", "Focus (V)")),
                    )
                    .clicked()
                {
                    action = UiAction::FocusBox;
                }
            });
        });

    action
}

pub fn draw_side_panel(ctx: &egui::Context, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let panel_frame =
        egui::Frame::side_top_panel(&ctx.style()).fill(rgba_to_opaque_color32(theme.panel_bg));

    egui::SidePanel::right("selector_side_panel")
        .frame(panel_frame)
        .resizable(false)
        .exact_width(268.0)
        .show(ctx, |ui| {
            let can_apply = state.selection.is_some() && !state.host_busy;
            let is_bound = state.bound_target().is_some();
            let bottom_reserve = if is_bound { 194.0 } else { 166.0 }
                + if !state.status_message.is_empty() {
                    18.0
                } else {
                    0.0
                };
            let scroll_max_h = (ui.available_height() - bottom_reserve).max(120.0);

            egui::ScrollArea::vertical()
                .id_salt("selector_side_scroll")
                .max_height(scroll_max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.heading(state.tr.get("panel.title", "3D Selection"));
                    ui.separator();

                    // Quick selection actions: Clear (X) & Default Preset (C)
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                state.selection.is_some(),
                                egui::Button::new(state.tr.get("panel.clear", "× Clear (X)")),
                            )
                            .on_hover_text(state.tr.get(
                                "panel.clear_tip",
                                "Clear active selection to freely LMB-drag a new box (undoable with Ctrl+Z)",
                            ))
                            .clicked()
                        {
                            action = UiAction::ClearSelection;
                        }
                        if ui
                            .button(state.tr.get("panel.preset", "+ Default Preset (C)"))
                            .on_hover_text(state.tr.get(
                                "panel.preset_tip",
                                "Create a 49×49×49 default selection box grounded at cursor or viewport center",
                            ))
                            .clicked()
                        {
                            action = UiAction::CreatePresetBox;
                        }
                    });

                    ui.add_space(4.0);

                    if let Some(ref mut sel) = state.selection {
                        let mut edited_done = false;
                        ui.label(
                            RichText::new(state.tr.get("panel.min_block", "Min Block")).strong(),
                        );
                        edited_done |= draw_xyz_row(ui, &mut sel.min, &theme);

                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(state.tr.get("panel.max_block", "Max Block")).strong(),
                        );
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
                                    state.tr.get("panel.size", "Size"),
                                    dx,
                                    dy,
                                    dz
                                ))
                                .color(vol_color),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{}: {} {}",
                                    state.tr.get("panel.volume", "Volume"),
                                    format_thousands(vol),
                                    state.tr.get("panel.blocks_unit", "blocks")
                                ))
                                .color(vol_color),
                            );
                            if oversized {
                                ui.label(
                                    RichText::new(state.tr.get(
                                        "panel.oversized_warn",
                                        "⚠ Large selection; sync may take longer",
                                    ))
                                    .small()
                                    .color(Color32::from_rgb(255, 68, 68)),
                                );
                            }
                        }
                    } else {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                state.tr.get("panel.no_selection", "No active selection"),
                            )
                            .strong()
                            .color(Color32::from_rgb(255, 255, 85)),
                        );
                        ui.small(state.tr.get(
                            "panel.no_selection_hint",
                            "• Hold LMB and drag on terrain to select\n• Press C for a default 49×49×49 preset box\n• Press Ctrl+Z to restore previous box",
                        ));
                        if let Some([bx, by, bz]) = state.hovered_block {
                            ui.add_space(2.0);
                            ui.small(
                                RichText::new(format!(
                                    "{}: ({bx}, {by}, {bz})",
                                    state.tr.get("panel.hovered_block", "Hovered")
                                ))
                                .color(Color32::from_rgb(0, 255, 238)),
                            );
                        }
                    }

                    ui.separator();

                    // Undo / Redo / Reset history controls
                    ui.label(RichText::new(state.tr.get("panel.history", "History")).strong());
                    ui.horizontal(|ui| {
                        let can_undo = state.history.can_undo();
                        let can_redo = state.history.can_redo();
                        let can_reset = state.history.is_modified();
                        if ui
                            .add_enabled(
                                can_undo,
                                egui::Button::new(state.tr.get("panel.undo", "↩ Undo")),
                            )
                            .on_hover_text("Ctrl+Z / Cmd+Z")
                            .clicked()
                        {
                            state.undo();
                        }
                        if ui
                            .add_enabled(
                                can_redo,
                                egui::Button::new(state.tr.get("panel.redo", "↪ Redo")),
                            )
                            .on_hover_text("Ctrl+Shift+Z")
                            .clicked()
                        {
                            state.redo();
                        }
                        if ui
                            .add_enabled(
                                can_reset,
                                egui::Button::new(state.tr.get("panel.reset", "Reset")),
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
                            .button(state.tr.get("panel.load_yefira", "Load Yefira Selection"))
                            .clicked()
                        {
                            action = UiAction::LoadYefira;
                        }
                    }

                    ui.separator();

                    // Per-container Meshing & Shading options (with live viewport preview where visual)
                    draw_meshing_options_section(ui, state);

                    ui.separator();

                    // Interactive 3D World Anchor section (synced bidirectionally with Blender Helper Empty)
                    let anchor_action = draw_world_anchor_section(ui, state);
                    if anchor_action != UiAction::None && action == UiAction::None {
                        action = anchor_action;
                    }

                    ui.separator();

                    // Yefira-aligned controls cheat sheet
                    ui.collapsing(
                        state
                            .tr
                            .get("panel.controls_header", "Controls (Yefira-Aligned)"),
                        |ui| {
                            ui.small(state.tr.get(
                                "panel.controls_body",
                                "• MMB Drag: Auto-Depth Orbit at Cursor\n• Shift+MMB: Pan\n• Ctrl+MMB / Scroll: Zoom to Cursor\n• RMB+WASD/QE: Fly\n• LMB Drag (when cleared): Create Box\n• LMB RGB Arrows: Resize / Move\n• RMB / ESC: Cancel Active Drag\n• X: Clear | C: Default Preset\n• V / F: Focus Box | T / Num7: Top Ortho\n• Ctrl+Z / Ctrl+Shift+Z: Undo / Redo",
                            ));
                        },
                    );
                    ui.add_space(4.0);
                });

            // Explicit target container selector + Import/Update / & Close / Cancel pinned near bottom
            ui.with_layout(
                egui::Layout::bottom_up(egui::Align::Center).with_cross_justify(true),
                |ui| {
                    ui.add_space(4.0);
                    if ui.button(state.tr.get("panel.cancel", "Cancel")).clicked() {
                        action = UiAction::Cancel;
                    }
                    ui.add_space(2.0);
                    let apply_close_label = if is_bound {
                        state
                            .tr
                            .get("panel.update_and_close", "Update & Close")
                    } else {
                        state
                            .tr
                            .get("panel.import_and_close", "Import & Close")
                    };
                    let apply_close_btn =
                        egui::Button::new(RichText::new(apply_close_label).strong());
                    if ui.add_enabled(can_apply, apply_close_btn).clicked() {
                        action = UiAction::ApplyAndClose;
                    }
                    ui.add_space(2.0);
                    let accent = rgba_to_opaque_color32(theme.accent);
                    let apply_fg = rgba_to_opaque_color32(theme.text_active);
                    let apply_label = if state.host_busy {
                        state.tr.get("panel.syncing", "Syncing...")
                    } else if is_bound {
                        state.tr.get("panel.update", "Update Container")
                    } else {
                        state.tr.get("panel.import", "Import to Blender")
                    };
                    let apply_btn =
                        egui::Button::new(RichText::new(apply_label).strong().color(apply_fg))
                            .fill(accent);
                    if ui.add_enabled(can_apply, apply_btn).clicked() {
                        action = UiAction::Apply;
                    }
                    if !state.status_message.is_empty() {
                        ui.small(&state.status_message);
                    }

                    // Bound container actions placed cleanly below the target dropdown.
                    // Note: never use `ui.columns(...)` inside `Layout::bottom_up` because it
                    // consumes the full remaining vertical rect and pushes upper widgets off-screen.
                    if is_bound {
                        ui.add_space(3.0);
                        let row_w = ui.available_width();
                        let gap = ui.spacing().item_spacing.x;
                        let half_w = ((row_w - gap) * 0.5).max(60.0);
                        let btn_h = ui.spacing().interact_size.y;
                        ui.horizontal(|ui| {
                            if ui
                                .add_sized(
                                    [half_w, btn_h],
                                    egui::Button::new(
                                        state.tr.get("panel.target_load_bounds", "Focus Bounds"),
                                    ),
                                )
                                .on_hover_text(state.tr.get(
                                    "panel.target_load_bounds_tip",
                                    "Load and focus this container's current selection bounds (undoable with Ctrl+Z)",
                                ))
                                .clicked()
                            {
                                action = UiAction::LoadTargetBounds;
                            }
                            if ui
                                .add_sized(
                                    [half_w, btn_h],
                                    egui::Button::new(state.tr.get("panel.target_unbind", "× Unbind")),
                                )
                                .on_hover_text(state.tr.get(
                                    "panel.target_unbind_tip",
                                    "Unbind container and switch back to creating a new container",
                                ))
                                .clicked()
                            {
                                action = UiAction::SelectTarget(None);
                            }
                        });
                    }

                    // Full-width target container dropdown opening UPWARD (ample vertical room above)
                    ui.add_space(2.0);
                    let new_label = state.tr.get("panel.target_new", "+ New Container");
                    let selected_name = state
                        .bound_target()
                        .map(|t| t.name.as_str())
                        .unwrap_or(new_label);
                    let mut chosen_target = state.bound_target_id.clone();
                    let popup_id = ui.make_persistent_id("target_container_popup");
                    let is_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
                    let btn_w = ui.available_width();
                    let btn_h = ui.spacing().interact_size.y;
                    let btn_resp = ui.add_sized(
                        [btn_w, btn_h],
                        egui::Button::new(selected_name)
                            .right_text("   ")
                            .truncate(),
                    );
                    // Paint crisp vector chevron (immune to missing-glyph tofu boxes across OS/fonts)
                    let arrow_center =
                        egui::pos2(btn_resp.rect.right() - 10.0, btn_resp.rect.center().y);
                    let arrow_rect =
                        egui::Rect::from_center_size(arrow_center, egui::vec2(8.0, 5.0));
                    let arrow_color = ui.style().interact(&btn_resp).fg_stroke.color;
                    let arrow_pts = if is_open {
                        vec![
                            arrow_rect.left_top(),
                            arrow_rect.right_top(),
                            arrow_rect.center_bottom(),
                        ]
                    } else {
                        vec![
                            arrow_rect.left_bottom(),
                            arrow_rect.right_bottom(),
                            arrow_rect.center_top(),
                        ]
                    };
                    ui.painter().add(egui::Shape::convex_polygon(
                        arrow_pts,
                        arrow_color,
                        egui::Stroke::NONE,
                    ));
                    egui::Popup::menu(&btn_resp)
                        .id(popup_id)
                        .align(egui::RectAlign::TOP_START)
                        .align_alternatives(&[
                            egui::RectAlign::TOP_END,
                            egui::RectAlign::BOTTOM_START,
                        ])
                        .width(btn_resp.rect.width())
                        .show(|ui| {
                            ui.set_min_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    ui.selectable_value(&mut chosen_target, None, new_label);
                                    if !state.targets.is_empty() {
                                        ui.separator();
                                        for t in &state.targets {
                                            let tip = format!(
                                                "{}: ({}, {}, {}) -> ({}, {}, {})",
                                                t.dimension,
                                                t.min[0],
                                                t.min[1],
                                                t.min[2],
                                                t.max[0],
                                                t.max[1],
                                                t.max[2]
                                            );
                                            ui.selectable_value(
                                                &mut chosen_target,
                                                Some(t.id.clone()),
                                                &t.name,
                                            )
                                            .on_hover_text(tip);
                                        }
                                    }
                                });
                        });
                    if chosen_target != state.bound_target_id && action == UiAction::None {
                        action = UiAction::SelectTarget(chosen_target);
                    }
                    ui.small(
                        RichText::new(state.tr.get("panel.target_label", "Target Container"))
                            .strong(),
                    );
                    ui.separator();
                },
            );
        });

    // Yefira-style floating bottom-left selection / drag / hover pill over the 3D viewport
    draw_yefira_viewport_pill(ctx, state);

    action
}

/// Renders Yefira `GhostHudOverlay`-aligned live selection/drag/hover status banner at bottom-left.
fn draw_yefira_viewport_pill(ctx: &egui::Context, state: &SelectorState) {
    let banner: Option<(String, Color32, Color32)> = if state.active_anchor_drag.is_some() {
        let pos = state.effective_anchor_mc().unwrap_or([0.0, 0.0, 0.0]);
        let ax_s = format!("{:.2}", pos[0]);
        let ay_s = format!("{:.2}", pos[1]);
        let az_s = format!("{:.2}", pos[2]);
        let text = state.tr.format(
            "pill.anchor_dragging",
            "⚓ World Anchor: ({ax}, {ay}, {az}) [Release LMB to set, RMB/ESC cancel]",
            &[
                ("ax", ax_s.as_str()),
                ("ay", ay_s.as_str()),
                ("az", az_s.as_str()),
            ],
        );
        Some((
            text,
            Color32::from_rgba_unmultiplied(64, 42, 0, 205),
            Color32::from_rgb(255, 204, 51),
        ))
    } else if let Some(bc) = state.box_create {
        let preview = bc.preview_box(&state.dimension);
        let [sx, sy, sz] = preview.size();
        let sx_s = sx.to_string();
        let sy_s = sy.to_string();
        let sz_s = sz.to_string();
        let vol = format_thousands(preview.volume());
        let args = [
            ("sx", sx_s.as_str()),
            ("sy", sy_s.as_str()),
            ("sz", sz_s.as_str()),
            ("vol", vol.as_str()),
        ];
        let oversized = preview.is_oversized();
        let text = if oversized {
            state.tr.format(
                "pill.drag_oversized",
                "⚠ [OVERSIZED] Drag-Selecting: {sx}×{sy}×{sz} ({vol} blocks) [RMB/ESC cancel]",
                &args,
            )
        } else {
            state.tr.format(
                "pill.drag_selecting",
                "[Select] Drag-Selecting: {sx}×{sy}×{sz} ({vol} blocks) [Release LMB to finish, RMB/ESC cancel]",
                &args,
            )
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
        let sx_s = sx.to_string();
        let sy_s = sy.to_string();
        let sz_s = sz.to_string();
        let vol = format_thousands(prev.volume());
        let oversized = prev.is_oversized();
        let text = state.tr.format(
            "pill.adjusting",
            "↔ Adjusting: {sx}×{sy}×{sz} ({vol} blocks) [Release LMB to commit, RMB/ESC cancel]",
            &[
                ("sx", sx_s.as_str()),
                ("sy", sy_s.as_str()),
                ("sz", sz_s.as_str()),
                ("vol", vol.as_str()),
            ],
        );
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
        let sx_s = sx.to_string();
        let sy_s = sy.to_string();
        let sz_s = sz.to_string();
        let vol = format_thousands(sel.volume());
        let args = [
            ("sx", sx_s.as_str()),
            ("sy", sy_s.as_str()),
            ("sz", sz_s.as_str()),
            ("vol", vol.as_str()),
        ];
        let oversized = sel.is_oversized();
        let text = if oversized {
            state.tr.format(
                "pill.selection_oversized",
                "⚠ [OVERSIZED] {sx}×{sy}×{sz} ({vol} blocks) [Drag Gizmo | X Clear]",
                &args,
            )
        } else {
            state.tr.format(
                "pill.selection",
                "Selection: {sx}×{sy}×{sz} ({vol} blocks) [Drag Gizmo | X Clear | C Default Preset]",
                &args,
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
        let bx_s = bx.to_string();
        let by_s = by.to_string();
        let bz_s = bz.to_string();
        let text = state.tr.format(
            "pill.hovered",
            "Target Block: ({bx}, {by}, {bz}) [Hold LMB & Drag to select | C Default Preset]",
            &[
                ("bx", bx_s.as_str()),
                ("by", by_s.as_str()),
                ("bz", bz_s.as_str()),
            ],
        );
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

fn draw_meshing_options_section(ui: &mut Ui, state: &mut SelectorState) {
    let header = state
        .tr
        .get("panel.meshing_header", "Meshing & Shading")
        .to_string();
    egui::CollapsingHeader::new(RichText::new(header).strong())
        .default_open(true)
        .show(ui, |ui| {
            let combo_w = (ui.available_width() - 4.0).max(120.0);

            // 1. Weld Mode (export-only topology strategy)
            ui.small(state.tr.get("panel.weld_mode", "Weld Mode"));
            let weld_label = weld_mode_label(state, &state.meshing_options.weld_mode);
            egui::ComboBox::from_id_salt("meshing_weld_mode_combo")
                .selected_text(weld_label)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    for mode in crate::protocol::MeshingOptions::VALID_WELD_MODES {
                        let lbl = weld_mode_label(state, mode);
                        ui.selectable_value(
                            &mut state.meshing_options.weld_mode,
                            mode.to_string(),
                            lbl,
                        );
                    }
                });

            ui.add_space(4.0);

            // 2. Mesh Partitioning (live blue block-seam guides in viewport)
            ui.small(state.tr.get("panel.region_chunks", "Mesh Partitioning"));
            let region_label = region_chunks_label(state, state.meshing_options.region_chunks);
            egui::ComboBox::from_id_salt("meshing_region_chunks_combo")
                .selected_text(region_label)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    for rc in crate::protocol::MeshingOptions::VALID_REGION_CHUNKS {
                        let lbl = region_chunks_label(state, rc);
                        ui.selectable_value(&mut state.meshing_options.region_chunks, rc, lbl);
                    }
                });
            if let Some(ref sel) = state.selection {
                if let Some((rx, rz, total)) = state.meshing_options.region_grid_counts(sel) {
                    let rx_s = rx.to_string();
                    let rz_s = rz.to_string();
                    let total_s = total.to_string();
                    let summary = state.tr.format(
                        "panel.region_summary",
                        "→ {rx}×{rz} grid ({total} regions)",
                        &[
                            ("rx", rx_s.as_str()),
                            ("rz", rz_s.as_str()),
                            ("total", total_s.as_str()),
                        ],
                    );
                    ui.small(RichText::new(summary).color(Color32::from_rgb(90, 175, 255)));
                }
            }

            ui.add_space(4.0);

            // 3. Boolean toggles (visual options update the 3D viewport live)
            ui.checkbox(
                &mut state.meshing_options.enable_ao,
                state.tr.get("panel.enable_ao", "Ambient Occlusion (AO)"),
            )
            .on_hover_text(state.tr.get(
                "panel.enable_ao_tip",
                "Calculate smooth 4-corner ambient occlusion lighting (live preview)",
            ));

            ui.checkbox(
                &mut state.meshing_options.mesh_fluids,
                state.tr.get("panel.mesh_fluids", "Mesh Fluids"),
            )
            .on_hover_text(state.tr.get(
                "panel.mesh_fluids_tip",
                "Mesh physically accurate water & lava fluid surfaces (live preview)",
            ));

            ui.checkbox(
                &mut state.meshing_options.enable_ctm,
                state.tr.get("panel.enable_ctm", "Connected Textures (CTM)"),
            )
            .on_hover_text(state.tr.get(
                "panel.enable_ctm_tip",
                "Enable OptiFine / Continuity connected textures (live preview)",
            ));

            ui.checkbox(
                &mut state.meshing_options.enable_animated_textures,
                state.tr.get("panel.animated_textures", "Animated Textures"),
            )
            .on_hover_text(state.tr.get(
                "panel.animated_textures_tip",
                "Enable animated texture playback for water, lava, fire, and animated blocks (live preview)",
            ));

            ui.checkbox(
                &mut state.meshing_options.smooth_biome_blend,
                state
                    .tr
                    .get("panel.smooth_biome_blend", "Smooth Biome Transition"),
            )
            .on_hover_text(state.tr.get(
                "panel.smooth_biome_blend_tip",
                "Bilinearly blend biome tints across corners for smooth gradients (live preview)",
            ));

            ui.checkbox(
                &mut state.meshing_options.enable_greedy_meshing,
                state
                    .tr
                    .get("panel.enable_greedy_meshing", "Greedy Meshing"),
            )
            .on_hover_text(state.tr.get(
                "panel.enable_greedy_meshing_tip",
                "Merge adjacent coplanar cubic faces with identical attributes to reduce polygon count",
            ));
        });
}

fn draw_world_anchor_section(ui: &mut Ui, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let is_bound = state.bound_target().is_some();
    let header = state
        .tr
        .get("panel.anchor_header", "World Anchor")
        .to_string();

    egui::CollapsingHeader::new(RichText::new(header).strong())
        .default_open(true)
        .show(ui, |ui| {
            let combo_w = (ui.available_width() - 4.0).max(120.0);

            ui.checkbox(
                &mut state.show_anchor_gizmo,
                state
                    .tr
                    .get("panel.anchor_show_gizmo", "Show 3D Anchor Gizmo"),
            );

            // Grid snap selector (synced bidirectionally with Blender Anchor Edit snap_step)
            ui.small(state.tr.get("panel.anchor_snap", "Anchor Grid Snap"));
            let snap_label = anchor_snap_label(state, state.anchor.snap_step);
            let mut chosen_snap = canonical_snap_step(state.anchor.snap_step);
            egui::ComboBox::from_id_salt("anchor_snap_combo")
                .selected_text(snap_label)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    for step in [0.0_f32, 0.5_f32, 1.0_f32] {
                        let lbl = anchor_snap_label(state, step);
                        ui.selectable_value(&mut chosen_snap, step, lbl);
                    }
                });
            if (chosen_snap - state.anchor.snap_step).abs() > 1e-4 {
                state.anchor.snap_step = chosen_snap;
            }

            ui.add_space(4.0);

            if is_bound {
                if let Some(locked) = state.anchor.locked_anchor {
                    ui.small(
                        RichText::new(format!(
                            "{}: ({:.2}, {:.2}, {:.2})",
                            state.tr.get("panel.anchor_locked", "Locked"),
                            locked[0],
                            locked[1],
                            locked[2]
                        ))
                        .color(Color32::from_rgb(255, 196, 64)),
                    );
                }

                let mut active_pos = state.effective_anchor_mc().unwrap_or([0.0, 0.0, 0.0]);
                let before_pos = active_pos;
                draw_anchor_xyz_row(ui, &mut active_pos, &theme);
                if (active_pos[0] - before_pos[0]).abs() > 1e-5
                    || (active_pos[1] - before_pos[1]).abs() > 1e-5
                    || (active_pos[2] - before_pos[2]).abs() > 1e-5
                {
                    state.set_live_anchor_mc(active_pos);
                }

                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            state.selection_bottom_center().is_some(),
                            egui::Button::new(
                                state
                                    .tr
                                    .get("panel.anchor_preset_bottom_center", "Bottom Center"),
                            ),
                        )
                        .clicked()
                    {
                        if let Some(bc) = state.selection_bottom_center() {
                            state.set_live_anchor_mc(bc);
                        }
                    }
                    if ui
                        .button(state.tr.get("panel.anchor_preset_origin", "MC Origin"))
                        .clicked()
                    {
                        state.set_live_anchor_mc([0.0, 0.0, 0.0]);
                    }
                });

                ui.checkbox(
                    &mut state.compensate_in_place,
                    state
                        .tr
                        .get("panel.anchor_compensate", "Compensate in Place"),
                )
                .on_hover_text(state.tr.get(
                    "panel.anchor_compensate_tip",
                    "Keep meshes visually stationary by moving container origin and inverse-compensating non-MTK children",
                ));

                if state.anchor.editing {
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        let accent = rgba_to_opaque_color32(theme.accent);
                        let fg = rgba_to_opaque_color32(theme.text_active);
                        if ui
                            .add_enabled(
                                !state.host_busy,
                                egui::Button::new(
                                    RichText::new(
                                        state
                                            .tr
                                            .get("panel.anchor_apply", "Apply as Center"),
                                    )
                                    .strong()
                                    .color(fg),
                                )
                                .fill(accent),
                            )
                            .clicked()
                        {
                            action = UiAction::CommitAnchor;
                        }
                        if ui
                            .button(state.tr.get("panel.cancel", "Cancel"))
                            .clicked()
                        {
                            action = UiAction::CancelAnchorEdit;
                        }
                    });
                }
            } else {
                // New container creation-time Origin Mode + live draggable anchor readout
                ui.small(state.tr.get("panel.origin_mode", "Origin Mode"));
                let origin_label = origin_mode_label(state, &state.meshing_options.origin_mode);
                egui::ComboBox::from_id_salt("meshing_origin_mode_combo")
                    .selected_text(origin_label)
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        for mode in crate::protocol::MeshingOptions::VALID_ORIGIN_MODES {
                            let lbl = origin_mode_label(state, mode);
                            ui.selectable_value(
                                &mut state.meshing_options.origin_mode,
                                mode.to_string(),
                                lbl,
                            );
                        }
                    });

                let mut active_pos = state.effective_anchor_mc().unwrap_or([0.0, 0.0, 0.0]);
                let before_pos = active_pos;
                draw_anchor_xyz_row(ui, &mut active_pos, &theme);
                if (active_pos[0] - before_pos[0]).abs() > 1e-5
                    || (active_pos[1] - before_pos[1]).abs() > 1e-5
                    || (active_pos[2] - before_pos[2]).abs() > 1e-5
                {
                    state.set_live_anchor_mc(active_pos);
                }

                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(
                            state
                                .tr
                                .get("panel.anchor_preset_bottom_center", "Bottom Center"),
                        )
                        .clicked()
                    {
                        state.meshing_options.origin_mode = "bottom_center".to_string();
                    }
                    if ui
                        .button(state.tr.get("panel.anchor_preset_origin", "MC Origin"))
                        .clicked()
                    {
                        state.meshing_options.origin_mode = "world_origin".to_string();
                        state.meshing_options.origin_anchor = [0.0, 0.0, 0.0];
                    }
                });
            }
        });

    action
}

fn canonical_snap_step(step: f32) -> f32 {
    if step <= 0.01 {
        0.0
    } else if (step - 0.5).abs() < 0.25 {
        0.5
    } else {
        1.0
    }
}

fn anchor_snap_label(state: &SelectorState, step: f32) -> String {
    match canonical_snap_step(step) {
        s if s <= 0.01 => state.tr.get("panel.anchor_snap_free", "Free").to_string(),
        s if (s - 0.5).abs() < 0.1 => state
            .tr
            .get("panel.anchor_snap_half", "0.5 m (Half Block)")
            .to_string(),
        _ => state
            .tr
            .get("panel.anchor_snap_block", "1.0 m (Block)")
            .to_string(),
    }
}

fn weld_mode_label(state: &SelectorState, mode: &str) -> String {
    match mode {
        "manifold" => state
            .tr
            .get("panel.weld_manifold", "Manifold (Blender)")
            .to_string(),
        "per_vertex" => state
            .tr
            .get("panel.weld_per_vertex", "Per-Vertex (Web / glTF)")
            .to_string(),
        _ => state.tr.get("panel.weld_none", "None").to_string(),
    }
}

fn region_chunks_label(state: &SelectorState, rc: i32) -> String {
    match rc {
        0 => state
            .tr
            .get("panel.region_0", "Unified (Single Mesh)")
            .to_string(),
        1 => state
            .tr
            .get("panel.region_1", "1×1 Chunks (16×16)")
            .to_string(),
        2 => state
            .tr
            .get("panel.region_2", "2×2 Chunks (32×32)")
            .to_string(),
        4 => state
            .tr
            .get("panel.region_4", "4×4 Chunks (64×64)")
            .to_string(),
        8 => state
            .tr
            .get("panel.region_8", "8×8 Chunks (128×128)")
            .to_string(),
        16 => state
            .tr
            .get("panel.region_16", "16×16 Chunks (256×256)")
            .to_string(),
        other => format!("{other}×{other} Chunks"),
    }
}

fn origin_mode_label(state: &SelectorState, mode: &str) -> String {
    match mode {
        "bottom_center" => state
            .tr
            .get("panel.origin_bottom_center", "Bottom Center (Default)")
            .to_string(),
        "manual" => state
            .tr
            .get("panel.origin_manual", "Manual World Coords")
            .to_string(),
        "world_origin" => state
            .tr
            .get(
                "panel.origin_world_origin",
                "Minecraft World Origin [0, 0, 0]",
            )
            .to_string(),
        other => other.to_string(),
    }
}

fn draw_anchor_xyz_row(ui: &mut Ui, coords: &mut [f32; 3], theme: &crate::protocol::ThemePalette) {
    let labels = [
        (
            "X",
            rgba_to_color32(theme.axis_x),
            -30_000_000.0..=30_000_000.0,
        ),
        ("Y", rgba_to_color32(theme.axis_y), -4096.0..=4096.0),
        (
            "Z",
            rgba_to_color32(theme.axis_z),
            -30_000_000.0..=30_000_000.0,
        ),
    ];
    ui.horizontal(|ui| {
        for (i, (label, col, range)) in labels.into_iter().enumerate() {
            ui.label(RichText::new(label).strong().color(col));
            ui.add(
                egui::DragValue::new(&mut coords[i])
                    .range(range)
                    .speed(0.5)
                    .fixed_decimals(2),
            );
        }
    });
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
