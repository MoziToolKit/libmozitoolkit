//! Docked Blender-style top viewport header bar with always-visible sidebar toggle button.

use egui::RichText;
use mtk_gui_core::{
    animate_bool, blender_checkbox, blender_combo, blender_icon_button, blender_num_slider_i32,
    header_icon_toggle, top_bar_frame, BlenderIcon, Easing, SegmentPos, DURATION_CONTROL,
};

use crate::state::{SelectorState, ViewMode};
use crate::ui::UiAction;

pub fn draw_top_bar(ctx: &egui::Context, state: &mut SelectorState) -> UiAction {
    let mut action = UiAction::None;
    let theme = state.config.theme.clone();
    let frame = top_bar_frame(&theme);

    egui::TopBottomPanel::top("selector_top_bar")
        .frame(frame)
        .exact_height(30.0)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                // Pin sidebar collapse/expand button to the far right FIRST so it never gets
                // pushed off-screen when the viewport is narrow or the sidebar is dragged wide.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (toggle_icon, tip_key, tip_fallback) = if state.sidebar_open {
                        (
                            BlenderIcon::TriaRightBar,
                            "top.sidebar_hide",
                            "Hide Sidebar (N)",
                        )
                    } else {
                        (
                            BlenderIcon::TriaLeftBar,
                            "top.sidebar_show",
                            "Show Sidebar (N)",
                        )
                    };
                    if header_icon_toggle(ui, toggle_icon, &theme, state.sidebar_open)
                        .on_hover_text(state.tr.get(tip_key, tip_fallback))
                        .clicked()
                    {
                        state.sidebar_open = !state.sidebar_open;
                    }

                    // Remaining space hosts the viewport header controls clipped cleanly on overflow.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let avail_w = ui.available_width();
                        if avail_w < 24.0 {
                            return;
                        }
                        ui.set_clip_rect(ui.max_rect());
                        ui.spacing_mut().item_spacing.x = 5.0;

                        // World identity badge
                        ui.add(mtk_gui_core::blender_icon_image(
                            ui.ctx(),
                            BlenderIcon::World,
                            13.0,
                            mtk_gui_core::rgba_to_opaque_color32(theme.text),
                        ));
                        let world_label = if state.level_data.version_name.is_empty() {
                            state.level_data.level_name.clone()
                        } else {
                            format!(
                                "{} ({})",
                                state.level_data.level_name, state.level_data.version_name
                            )
                        };
                        ui.label(RichText::new(world_label).strong());
                        ui.separator();

                        // Dimension selector
                        let current_dim = state.dimension.clone();
                        let mut chosen_dim = current_dim.clone();
                        blender_combo(
                            ui,
                            "dimension_combo",
                            &current_dim,
                            Some(BlenderIcon::SceneData),
                            112.0,
                            false,
                            &theme,
                            |ui| {
                                for d in &state.dimensions {
                                    ui.selectable_value(&mut chosen_dim, d.clone(), d);
                                }
                            },
                        );
                        if chosen_dim != current_dim {
                            state.switch_dimension(chosen_dim);
                        }

                        ui.separator();

                        // Flush-joined View Mode toggle: 3D Persp | Top Ortho (T)
                        let is_3d = state.view_mode == ViewMode::Perspective3D;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = -1.0;
                            if blender_icon_button(
                                ui,
                                Some(BlenderIcon::ViewPerspective),
                                state.tr.get("top.view_3d", "3D Persp"),
                                &theme,
                                is_3d,
                                false,
                                SegmentPos::Left,
                                0.0,
                            )
                            .clicked()
                                && !is_3d
                            {
                                action = UiAction::SetViewMode(ViewMode::Perspective3D);
                            }
                            if blender_icon_button(
                                ui,
                                Some(BlenderIcon::ViewOrtho),
                                state.tr.get("top.view_top_ortho", "Top Ortho (T)"),
                                &theme,
                                !is_3d,
                                false,
                                SegmentPos::Right,
                                0.0,
                            )
                            .clicked()
                                && is_3d
                            {
                                action = UiAction::SetViewMode(ViewMode::TopDownOrtho);
                            }
                        });

                        ui.separator();

                        // Y-Clip ceiling cut (essential for Nether bedrock & caves)
                        blender_checkbox(
                            ui,
                            &mut state.y_clip_enabled,
                            state.tr.get("top.y_clip", "Y-Clip"),
                            &theme,
                        );
                        let y_clip_t = animate_bool(
                            ui.ctx(),
                            ui.id().with("y_clip_reveal"),
                            state.y_clip_enabled,
                            DURATION_CONTROL,
                            Easing::EaseOutCubic,
                        );
                        if y_clip_t > 0.01 {
                            let full_slider_w = 92.0;
                            let cur_w = (full_slider_w * y_clip_t).max(1.0);
                            let (slot, _) = ui
                                .allocate_exact_size(egui::vec2(cur_w, 20.0), egui::Sense::hover());
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(egui::Rect::from_min_size(
                                        slot.min,
                                        egui::vec2(full_slider_w, 20.0),
                                    ))
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            child.set_clip_rect(ui.clip_rect().intersect(slot));
                            child.multiply_opacity(y_clip_t.clamp(0.0, 1.0));
                            blender_num_slider_i32(
                                &mut child,
                                &mut state.y_clip_max,
                                -64..=320,
                                "Y≤",
                                full_slider_w,
                                &theme,
                            );
                        }

                        ui.separator();

                        // Quick focus buttons
                        if !state.players.is_empty() {
                            let pl_label = state.tr.get("top.player", "Player");
                            if state.players.len() == 1 {
                                if blender_icon_button(
                                    ui,
                                    Some(BlenderIcon::User),
                                    pl_label,
                                    &theme,
                                    false,
                                    false,
                                    SegmentPos::Single,
                                    0.0,
                                )
                                .clicked()
                                {
                                    action = UiAction::FocusPlayer(0);
                                }
                            } else {
                                let singleplayer_label =
                                    state.tr.get("top.singleplayer", "Singleplayer");
                                blender_combo(
                                    ui,
                                    "player_jump_combo",
                                    pl_label,
                                    Some(BlenderIcon::User),
                                    96.0,
                                    false,
                                    &theme,
                                    |ui| {
                                        for (idx, p) in state.players.iter().enumerate() {
                                            let name = p
                                                .player_id
                                                .as_deref()
                                                .unwrap_or(singleplayer_label);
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
                                    },
                                );
                            }
                        }

                        if blender_icon_button(
                            ui,
                            Some(BlenderIcon::Home),
                            state.tr.get("top.spawn", "Spawn"),
                            &theme,
                            false,
                            false,
                            SegmentPos::Single,
                            0.0,
                        )
                        .clicked()
                        {
                            action = UiAction::FocusSpawn;
                        }

                        if ui
                            .add_enabled_ui(state.selection.is_some(), |ui| {
                                blender_icon_button(
                                    ui,
                                    Some(BlenderIcon::ZoomSelected),
                                    state.tr.get("top.focus", "Focus (V)"),
                                    &theme,
                                    false,
                                    false,
                                    SegmentPos::Single,
                                    0.0,
                                )
                            })
                            .inner
                            .clicked()
                        {
                            action = UiAction::FocusBox;
                        }
                    });
                });
            });
        });

    action
}
