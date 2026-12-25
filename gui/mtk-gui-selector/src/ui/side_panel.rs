//! Docked, drag-resizable Blender 5.x right sidebar inspector.

use egui::{Color32, RichText, Stroke, Ui};
use mtk_gui_core::{
    animate_bool, animated_collapse, blender_box, blender_checkbox, blender_combo,
    blender_icon_button, blender_icon_image, blender_panel, blender_property_row,
    blender_side_drawer, format_thousands, rgba_to_opaque_color32, xyz_drag_f32, xyz_drag_i32,
    BlenderIcon, Easing, SegmentPos, DURATION_CONTROL,
};

use crate::state::SelectorState;
use crate::ui::UiAction;

pub fn draw_side_panel(ctx: &egui::Context, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let max_w = (ctx.content_rect().width() * 0.55).clamp(260.0, 520.0);

    blender_side_drawer(
        ctx,
        "selector_side_panel",
        state.sidebar_open,
        284.0,
        240.0,
        max_w,
        &theme,
        |ui| {
            let can_apply = state.selection.is_some() && !state.host_busy;
            let is_bound = state.bound_target().is_some();
            let bound_t = animate_bool(
                ui.ctx(),
                egui::Id::new("selector_bound_footer_h"),
                is_bound,
                DURATION_CONTROL,
                Easing::EaseOutCubic,
            );
            let footer_h = 138.0
                + 26.0 * bound_t
                + if !state.status_message.is_empty() {
                    18.0
                } else {
                    0.0
                };
            let scroll_max_h = (ui.available_height() - footer_h).max(110.0);

            // Scrollable Blender panel card stack
            egui::ScrollArea::vertical()
                .id_salt("selector_side_scroll")
                .max_height(scroll_max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let sel_title = state.tr.get("panel.title", "3D Selection").to_string();
                    if let Some(a) = blender_panel(
                        ui,
                        "selection",
                        &sel_title,
                        Some(BlenderIcon::MeshCube),
                        &theme,
                        true,
                        |ui| draw_selection_body(ui, state),
                    ) {
                        if a != UiAction::None {
                            action = a;
                        }
                    }

                    let mesh_title = state
                        .tr
                        .get("panel.meshing_header", "Meshing & Shading")
                        .to_string();
                    blender_panel(
                        ui,
                        "meshing",
                        &mesh_title,
                        Some(BlenderIcon::MeshData),
                        &theme,
                        true,
                        |ui| draw_meshing_body(ui, state),
                    );

                    let anchor_title = state
                        .tr
                        .get("panel.anchor_header", "World Anchor")
                        .to_string();
                    if let Some(a) = blender_panel(
                        ui,
                        "world_anchor",
                        &anchor_title,
                        Some(BlenderIcon::ObjectOrigin),
                        &theme,
                        true,
                        |ui| draw_world_anchor_body(ui, state),
                    ) {
                        if a != UiAction::None && action == UiAction::None {
                            action = a;
                        }
                    }

                    let controls_title = state
                        .tr
                        .get("panel.controls_header", "Controls (Yefira-Aligned)")
                        .to_string();
                    blender_panel(
                        ui,
                        "controls",
                        &controls_title,
                        Some(BlenderIcon::Question),
                        &theme,
                        false,
                        |ui| {
                            ui.small(state.tr.get(
                                "panel.controls_body",
                                "• MMB Drag: Auto-Depth Orbit at Cursor\n• Shift+MMB: Pan\n• Ctrl+MMB / Scroll: Zoom to Cursor\n• RMB+WASD/QE: Fly\n• LMB Drag (when cleared): Create Box\n• LMB RGB Arrows: Resize / Move\n• RMB / ESC: Cancel Active Drag\n• X: Clear | C: Default Preset\n• V / F: Focus Box | T / Num7: Top Ortho\n• N: Toggle Sidebar\n• Ctrl+Z / Ctrl+Shift+Z: Undo / Redo",
                            ));
                        },
                    );
                    ui.add_space(6.0);
                });

            // Pinned bottom target-container & commit footer with crisp 1px top divider.
            let footer_action = draw_pinned_footer(ui, state, is_bound, can_apply);
            if footer_action != UiAction::None {
                action = footer_action;
            }
        },
    );

    action
}

fn draw_selection_body(ui: &mut Ui, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let row_w = ui.available_width();
    let half_w = ((row_w + 1.0) * 0.5).max(60.0);

    // Segmented action row: Clear (X) | Default Preset (C)
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = -1.0;
        if ui
            .add_enabled_ui(state.selection.is_some(), |ui| {
                blender_icon_button(
                    ui,
                    Some(BlenderIcon::X),
                    state.tr.get("panel.clear", "Clear (X)"),
                    &theme,
                    false,
                    false,
                    SegmentPos::Left,
                    half_w,
                )
            })
            .inner
            .on_hover_text(state.tr.get(
                "panel.clear_tip",
                "Clear active selection to freely LMB-drag a new box (undoable with Ctrl+Z)",
            ))
            .clicked()
        {
            action = UiAction::ClearSelection;
        }
        if blender_icon_button(
            ui,
            Some(BlenderIcon::Add),
            state.tr.get("panel.preset", "Default Preset (C)"),
            &theme,
            false,
            false,
            SegmentPos::Right,
            (row_w - half_w + 1.0).max(60.0),
        )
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
        let gap = 6.0;
        let col_w = ((ui.available_width() - gap) * 0.5).max(80.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_width(col_w);
                ui.small(RichText::new(state.tr.get("panel.min_block", "Min Block")).strong());
                edited_done |= xyz_drag_i32(ui, &mut sel.min, &theme, -64..=320);
            });
            ui.vertical(|ui| {
                ui.set_width(col_w);
                ui.small(RichText::new(state.tr.get("panel.max_block", "Max Block")).strong());
                edited_done |= xyz_drag_i32(ui, &mut sel.max, &theme, -64..=320);
            });
        });

        if edited_done {
            state.commit_selection();
        }

        if let Some(ref sel) = state.selection {
            ui.add_space(4.0);
            let [dx, dy, dz] = sel.size();
            let vol = sel.volume();
            let oversized = sel.is_oversized();
            let vol_color = if oversized {
                Color32::from_rgb(255, 85, 85)
            } else {
                Color32::from_rgb(85, 235, 255)
            };
            blender_box(ui, &theme, |ui| {
                ui.horizontal(|ui| {
                    ui.small(
                        RichText::new(format!(
                            "{}: {} × {} × {}",
                            state.tr.get("panel.size", "Size"),
                            dx,
                            dy,
                            dz
                        ))
                        .color(vol_color),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.small(
                            RichText::new(format!(
                                "{} {}",
                                format_thousands(vol),
                                state.tr.get("panel.blocks_unit", "blocks")
                            ))
                            .color(vol_color),
                        );
                    });
                });
                if oversized {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.add(blender_icon_image(
                            ui.ctx(),
                            BlenderIcon::Error,
                            11.5,
                            Color32::from_rgb(255, 85, 85),
                        ));
                        ui.small(
                            RichText::new(state.tr.get(
                                "panel.oversized_warn",
                                "Large selection; sync may take longer",
                            ))
                            .color(Color32::from_rgb(255, 85, 85)),
                        );
                    });
                }
            });
        }
    } else {
        blender_box(ui, &theme, |ui| {
            ui.label(
                RichText::new(state.tr.get("panel.no_selection", "No active selection"))
                    .strong()
                    .color(Color32::from_rgb(255, 235, 95)),
            );
            ui.small(state.tr.get(
                "panel.no_selection_hint",
                "• Hold LMB and drag on terrain to select\n• Press C for a default 49×49×49 preset box\n• Press Ctrl+Z to restore previous box",
            ));
            if let Some([bx, by, bz]) = state.hovered_block {
                ui.small(
                    RichText::new(format!(
                        "{}: ({bx}, {by}, {bz})",
                        state.tr.get("panel.hovered_block", "Hovered")
                    ))
                    .color(Color32::from_rgb(0, 240, 230)),
                );
            }
        });
    }

    ui.add_space(5.0);

    // Segmented History row: Undo | Redo | Reset
    let third_w = ((row_w + 2.0) / 3.0).max(52.0);
    let last_w = (row_w + 2.0 - third_w * 2.0).max(52.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = -1.0;
        let can_undo = state.history.can_undo();
        let can_redo = state.history.can_redo();
        let can_reset = state.history.is_modified();
        if ui
            .add_enabled_ui(can_undo, |ui| {
                blender_icon_button(
                    ui,
                    Some(BlenderIcon::LoopBack),
                    state.tr.get("panel.undo", "Undo"),
                    &theme,
                    false,
                    false,
                    SegmentPos::Left,
                    third_w,
                )
            })
            .inner
            .on_hover_text("Ctrl+Z / Cmd+Z")
            .clicked()
        {
            state.undo();
        }
        if ui
            .add_enabled_ui(can_redo, |ui| {
                blender_icon_button(
                    ui,
                    Some(BlenderIcon::LoopForwards),
                    state.tr.get("panel.redo", "Redo"),
                    &theme,
                    false,
                    false,
                    SegmentPos::Middle,
                    third_w,
                )
            })
            .inner
            .on_hover_text("Ctrl+Shift+Z")
            .clicked()
        {
            state.redo();
        }
        if ui
            .add_enabled_ui(can_reset, |ui| {
                blender_icon_button(
                    ui,
                    Some(BlenderIcon::FileRefresh),
                    state.tr.get("panel.reset", "Reset"),
                    &theme,
                    false,
                    false,
                    SegmentPos::Right,
                    last_w,
                )
            })
            .inner
            .clicked()
        {
            state.reset_selection();
        }
    });

    if state
        .config
        .world_dir
        .join(mtk_save::YEFIRA_SELECTION_FILENAME)
        .is_file()
    {
        ui.add_space(4.0);
        if blender_icon_button(
            ui,
            Some(BlenderIcon::Import),
            state.tr.get("panel.load_yefira", "Load Yefira Selection"),
            &theme,
            false,
            false,
            SegmentPos::Single,
            ui.available_width(),
        )
        .clicked()
        {
            action = UiAction::LoadYefira;
        }
    }

    action
}

fn draw_meshing_body(ui: &mut Ui, state: &mut SelectorState) {
    let theme = state.config.theme.clone();

    let weld_lbl = state.tr.get("panel.weld_mode", "Weld Mode").to_string();
    let weld_val = weld_mode_label(state, &state.meshing_options.weld_mode);
    blender_property_row(ui, &weld_lbl, &theme, |ui| {
        blender_combo(
            ui,
            "meshing_weld_mode_combo",
            &weld_val,
            None,
            ui.available_width(),
            false,
            &theme,
            |ui| {
                for mode in crate::protocol::MeshingOptions::VALID_WELD_MODES {
                    let lbl = weld_mode_label(state, mode);
                    ui.selectable_value(
                        &mut state.meshing_options.weld_mode,
                        mode.to_string(),
                        lbl,
                    );
                }
            },
        );
    });

    let region_lbl = state
        .tr
        .get("panel.region_chunks", "Mesh Partitioning")
        .to_string();
    let region_val = region_chunks_label(state, state.meshing_options.region_chunks);
    blender_property_row(ui, &region_lbl, &theme, |ui| {
        blender_combo(
            ui,
            "meshing_region_chunks_combo",
            &region_val,
            None,
            ui.available_width(),
            false,
            &theme,
            |ui| {
                for rc in crate::protocol::MeshingOptions::VALID_REGION_CHUNKS {
                    let lbl = region_chunks_label(state, rc);
                    ui.selectable_value(&mut state.meshing_options.region_chunks, rc, lbl);
                }
            },
        );
    });

    if let Some(ref sel) = state.selection {
        if let Some((rx, rz, total)) = state.meshing_options.region_grid_counts(sel) {
            let rx_s = rx.to_string();
            let rz_s = rz.to_string();
            let total_s = total.to_string();
            let summary = state.tr.format(
                "panel.region_summary",
                "{rx}×{rz} grid ({total} regions)",
                &[
                    ("rx", rx_s.as_str()),
                    ("rz", rz_s.as_str()),
                    ("total", total_s.as_str()),
                ],
            );
            ui.small(RichText::new(summary).color(Color32::from_rgb(100, 180, 255)));
        }
    }

    ui.add_space(4.0);

    blender_checkbox(
        ui,
        &mut state.meshing_options.enable_ao,
        state.tr.get("panel.enable_ao", "Ambient Occlusion (AO)"),
        &theme,
    )
    .on_hover_text(state.tr.get(
        "panel.enable_ao_tip",
        "Calculate smooth 4-corner ambient occlusion lighting (live preview)",
    ));

    blender_checkbox(
        ui,
        &mut state.meshing_options.mesh_fluids,
        state.tr.get("panel.mesh_fluids", "Mesh Fluids"),
        &theme,
    )
    .on_hover_text(state.tr.get(
        "panel.mesh_fluids_tip",
        "Mesh physically accurate water & lava fluid surfaces (live preview)",
    ));

    blender_checkbox(
        ui,
        &mut state.meshing_options.enable_ctm,
        state.tr.get("panel.enable_ctm", "Connected Textures (CTM)"),
        &theme,
    )
    .on_hover_text(state.tr.get(
        "panel.enable_ctm_tip",
        "Enable OptiFine / Continuity connected textures (live preview)",
    ));

    blender_checkbox(
        ui,
        &mut state.meshing_options.enable_animated_textures,
        state.tr.get("panel.animated_textures", "Animated Textures"),
        &theme,
    )
    .on_hover_text(state.tr.get(
        "panel.animated_textures_tip",
        "Enable animated texture playback for water, lava, fire, and animated blocks (live preview)",
    ));

    blender_checkbox(
        ui,
        &mut state.meshing_options.smooth_biome_blend,
        state
            .tr
            .get("panel.smooth_biome_blend", "Smooth Biome Transition"),
        &theme,
    )
    .on_hover_text(state.tr.get(
        "panel.smooth_biome_blend_tip",
        "Bilinearly blend biome tints across corners for smooth gradients (live preview)",
    ));

    blender_checkbox(
        ui,
        &mut state.meshing_options.enable_greedy_meshing,
        state
            .tr
            .get("panel.enable_greedy_meshing", "Greedy Meshing"),
        &theme,
    )
    .on_hover_text(state.tr.get(
        "panel.enable_greedy_meshing_tip",
        "Merge adjacent coplanar cubic faces with identical attributes to reduce polygon count",
    ));
}

fn draw_world_anchor_body(ui: &mut Ui, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let is_bound = state.bound_target().is_some();

    blender_checkbox(
        ui,
        &mut state.show_anchor_gizmo,
        state
            .tr
            .get("panel.anchor_show_gizmo", "Show 3D Anchor Gizmo"),
        &theme,
    );

    let snap_lbl = state
        .tr
        .get("panel.anchor_snap", "Anchor Grid Snap")
        .to_string();
    let snap_val = anchor_snap_label(state, state.anchor.snap_step);
    let mut chosen_snap = canonical_snap_step(state.anchor.snap_step);
    blender_property_row(ui, &snap_lbl, &theme, |ui| {
        blender_combo(
            ui,
            "anchor_snap_combo",
            &snap_val,
            Some(BlenderIcon::SnapGrid),
            ui.available_width(),
            false,
            &theme,
            |ui| {
                for step in [0.0_f32, 0.5_f32, 1.0_f32] {
                    let lbl = anchor_snap_label(state, step);
                    ui.selectable_value(&mut chosen_snap, step, lbl);
                }
            },
        );
    });
    if (chosen_snap - state.anchor.snap_step).abs() > 1e-4 {
        state.anchor.snap_step = chosen_snap;
    }

    if !is_bound {
        let origin_lbl = state.tr.get("panel.origin_mode", "Origin Mode").to_string();
        let origin_val = origin_mode_label(state, &state.meshing_options.origin_mode);
        blender_property_row(ui, &origin_lbl, &theme, |ui| {
            blender_combo(
                ui,
                "meshing_origin_mode_combo",
                &origin_val,
                None,
                ui.available_width(),
                false,
                &theme,
                |ui| {
                    for mode in crate::protocol::MeshingOptions::VALID_ORIGIN_MODES {
                        let lbl = origin_mode_label(state, mode);
                        ui.selectable_value(
                            &mut state.meshing_options.origin_mode,
                            mode.to_string(),
                            lbl,
                        );
                    }
                },
            );
        });
    } else if let Some(locked) = state.anchor.locked_anchor {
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

    ui.add_space(3.0);
    let mut active_pos = state.effective_anchor_mc().unwrap_or([0.0, 0.0, 0.0]);
    if xyz_drag_f32(ui, &mut active_pos, &theme, -4096.0..=4096.0) {
        state.set_live_anchor_mc(active_pos);
    }

    ui.add_space(4.0);
    let row_w = ui.available_width();
    let half_w = ((row_w + 1.0) * 0.5).max(60.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = -1.0;
        let can_bc = !is_bound || state.selection_bottom_center().is_some();
        if ui
            .add_enabled_ui(can_bc, |ui| {
                blender_icon_button(
                    ui,
                    Some(BlenderIcon::PivotCursor),
                    state
                        .tr
                        .get("panel.anchor_preset_bottom_center", "Bottom Center"),
                    &theme,
                    false,
                    false,
                    SegmentPos::Left,
                    half_w,
                )
            })
            .inner
            .clicked()
        {
            if is_bound {
                if let Some(bc) = state.selection_bottom_center() {
                    state.set_live_anchor_mc(bc);
                }
            } else {
                state.meshing_options.origin_mode = "bottom_center".to_string();
            }
        }
        if blender_icon_button(
            ui,
            Some(BlenderIcon::World),
            state.tr.get("panel.anchor_preset_origin", "MC Origin"),
            &theme,
            false,
            false,
            SegmentPos::Right,
            (row_w - half_w + 1.0).max(60.0),
        )
        .clicked()
        {
            if is_bound {
                state.set_live_anchor_mc([0.0, 0.0, 0.0]);
            } else {
                state.meshing_options.origin_mode = "world_origin".to_string();
                state.meshing_options.origin_anchor = [0.0, 0.0, 0.0];
            }
        }
    });

    if is_bound {
        ui.add_space(3.0);
        blender_checkbox(
            ui,
            &mut state.compensate_in_place,
            state
                .tr
                .get("panel.anchor_compensate", "Compensate in Place"),
            &theme,
        )
        .on_hover_text(state.tr.get(
            "panel.anchor_compensate_tip",
            "Keep meshes visually stationary by moving container origin and inverse-compensating non-MTK children",
        ));

        if let Some(a) = animated_collapse(
            ui,
            "anchor_edit_commit_row",
            state.anchor.editing,
            DURATION_CONTROL,
            |ui| {
                let mut row_action = UiAction::None;
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let w_ok = (row_w - 4.0) * 0.62;
                    let w_cancel = row_w - 4.0 - w_ok;
                    if ui
                        .add_enabled_ui(!state.host_busy, |ui| {
                            blender_icon_button(
                                ui,
                                Some(BlenderIcon::Checkmark),
                                state.tr.get("panel.anchor_apply", "Apply as Center"),
                                &theme,
                                false,
                                true,
                                SegmentPos::Single,
                                w_ok,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        row_action = UiAction::CommitAnchor;
                    }
                    if blender_icon_button(
                        ui,
                        Some(BlenderIcon::X),
                        state.tr.get("panel.cancel", "Cancel"),
                        &theme,
                        false,
                        false,
                        SegmentPos::Single,
                        w_cancel,
                    )
                    .clicked()
                    {
                        row_action = UiAction::CancelAnchorEdit;
                    }
                });
                row_action
            },
        ) {
            if a != UiAction::None {
                action = a;
            }
        }
    }

    action
}

fn draw_pinned_footer(
    ui: &mut Ui,
    state: &mut SelectorState,
    is_bound: bool,
    can_apply: bool,
) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let border_col = rgba_to_opaque_color32(theme.editor_border());
    let bg = rgba_to_opaque_color32(theme.panel_bg);

    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border_col))
        .inner_margin(egui::Margin::symmetric(8, 8))
        .show(ui, |ui| {
            let full_w = ui.available_width();
            ui.set_width(full_w);

            // Target container label + upward-opening Blender dropdown
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add(blender_icon_image(
                    ui.ctx(),
                    BlenderIcon::OutlinerCollection,
                    12.0,
                    rgba_to_opaque_color32(theme.text),
                ));
                ui.small(RichText::new(state.tr.get("panel.target_label", "Target Container")).strong());
            });
            ui.add_space(2.0);

            let new_label = state.tr.get("panel.target_new", "New Container");
            let selected_name = state
                .bound_target()
                .map(|t| t.name.as_str())
                .unwrap_or(new_label);
            let leading = if is_bound {
                BlenderIcon::OutlinerCollection
            } else {
                BlenderIcon::CollectionNew
            };
            let mut chosen_target = state.bound_target_id.clone();
            blender_combo(
                ui,
                "target_container_popup",
                selected_name,
                Some(leading),
                full_w,
                true,
                &theme,
                |ui| {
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
                },
            );
            if chosen_target != state.bound_target_id && action == UiAction::None {
                action = UiAction::SelectTarget(chosen_target);
            }

            if let Some(a) = animated_collapse(
                ui,
                "bound_target_actions_row",
                is_bound,
                DURATION_CONTROL,
                |ui| {
                    let mut row_action = UiAction::None;
                    ui.add_space(3.0);
                    let half_w = ((full_w + 1.0) * 0.5).max(60.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = -1.0;
                        if blender_icon_button(
                            ui,
                            Some(BlenderIcon::ZoomSelected),
                            state.tr.get("panel.target_load_bounds", "Focus Bounds"),
                            &theme,
                            false,
                            false,
                            SegmentPos::Left,
                            half_w,
                        )
                        .on_hover_text(state.tr.get(
                            "panel.target_load_bounds_tip",
                            "Load and focus this container's current selection bounds (undoable with Ctrl+Z)",
                        ))
                        .clicked()
                        {
                            row_action = UiAction::LoadTargetBounds;
                        }
                        if blender_icon_button(
                            ui,
                            Some(BlenderIcon::Unlinked),
                            state.tr.get("panel.target_unbind", "Unbind"),
                            &theme,
                            false,
                            false,
                            SegmentPos::Right,
                            (full_w - half_w + 1.0).max(60.0),
                        )
                        .on_hover_text(state.tr.get(
                            "panel.target_unbind_tip",
                            "Unbind container and switch back to creating a new container",
                        ))
                        .clicked()
                        {
                            row_action = UiAction::SelectTarget(None);
                        }
                    });
                    row_action
                },
            ) {
                if a != UiAction::None {
                    action = a;
                }
            }

            if !state.status_message.is_empty() {
                ui.add_space(2.0);
                ui.small(&state.status_message);
            }

            ui.add_space(5.0);

            // Primary action button (accent fill)
            let (apply_icon, apply_label) = if state.host_busy {
                (
                    BlenderIcon::FileRefresh,
                    state.tr.get("panel.syncing", "Syncing..."),
                )
            } else if is_bound {
                (
                    BlenderIcon::FileRefresh,
                    state.tr.get("panel.update", "Update Container"),
                )
            } else {
                (
                    BlenderIcon::Import,
                    state.tr.get("panel.import", "Import to Blender"),
                )
            };
            if ui
                .add_enabled_ui(can_apply, |ui| {
                    blender_icon_button(
                        ui,
                        Some(apply_icon),
                        apply_label,
                        &theme,
                        false,
                        true,
                        SegmentPos::Single,
                        full_w,
                    )
                })
                .inner
                .clicked()
            {
                action = UiAction::Apply;
            }

            ui.add_space(3.0);

            // Secondary row: Apply & Close | Cancel
            let apply_close_label = if is_bound {
                state.tr.get("panel.update_and_close", "Update & Close")
            } else {
                state.tr.get("panel.import_and_close", "Import & Close")
            };
            let gap = 4.0;
            let close_w = (full_w - gap) * 0.62;
            let cancel_w = full_w - gap - close_w;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if ui
                    .add_enabled_ui(can_apply, |ui| {
                        blender_icon_button(
                            ui,
                            Some(BlenderIcon::Checkmark),
                            apply_close_label,
                            &theme,
                            false,
                            false,
                            SegmentPos::Single,
                            close_w,
                        )
                    })
                    .inner
                    .clicked()
                {
                    action = UiAction::ApplyAndClose;
                }
                if blender_icon_button(
                    ui,
                    Some(BlenderIcon::X),
                    state.tr.get("panel.cancel", "Cancel"),
                    &theme,
                    false,
                    false,
                    SegmentPos::Single,
                    cancel_w,
                )
                .clicked()
                {
                    action = UiAction::Cancel;
                }
            });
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
