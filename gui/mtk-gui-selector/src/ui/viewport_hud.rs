//! Yefira-aligned floating selection/drag/hover status pill anchored to the central 3D viewport.

use egui::{Color32, RichText};
use mtk_gui_core::{
    animate_bool, animate_color32, blender_icon_image, format_thousands, scale_alpha, BlenderIcon,
    Easing, DURATION_CONTROL, DURATION_PANEL,
};

use crate::state::SelectorState;

/// Anchors the live selection/drag/hover pill to the bottom-left of `viewport_rect`
/// so it tracks the squeezed 3D viewport cleanly while dragging or collapsing the sidebar.
pub fn draw_viewport_pill(ctx: &egui::Context, state: &SelectorState, viewport_rect: egui::Rect) {
    if !viewport_rect.is_positive() {
        return;
    }

    let banner: Option<(BlenderIcon, String, Color32, Color32)> = if state
        .active_anchor_drag
        .is_some()
    {
        let pos = state.effective_anchor_mc().unwrap_or([0.0, 0.0, 0.0]);
        let ax_s = format!("{:.2}", pos[0]);
        let ay_s = format!("{:.2}", pos[1]);
        let az_s = format!("{:.2}", pos[2]);
        let text = state.tr.format(
            "pill.anchor_dragging",
            "World Anchor: ({ax}, {ay}, {az}) [Release LMB to set, RMB/ESC cancel]",
            &[
                ("ax", ax_s.as_str()),
                ("ay", ay_s.as_str()),
                ("az", az_s.as_str()),
            ],
        );
        Some((
            BlenderIcon::ObjectOrigin,
            text,
            Color32::from_rgba_unmultiplied(54, 38, 6, 212),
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
        let (icon, text, bg, fg) = if oversized {
            (
                BlenderIcon::Error,
                state.tr.format(
                    "pill.drag_oversized",
                    "Oversized — Drag-Selecting: {sx}×{sy}×{sz} ({vol} blocks) [RMB/ESC cancel]",
                    &args,
                ),
                Color32::from_rgba_unmultiplied(85, 10, 10, 224),
                Color32::from_rgb(255, 85, 85),
            )
        } else {
            (
                    BlenderIcon::SelectSet,
                    state.tr.format(
                        "pill.drag_selecting",
                        "Drag-Selecting: {sx}×{sy}×{sz} ({vol} blocks) [Release LMB to finish, RMB/ESC cancel]",
                        &args,
                    ),
                    Color32::from_rgba_unmultiplied(10, 48, 16, 204),
                    Color32::from_rgb(95, 255, 115),
                )
        };
        Some((icon, text, bg, fg))
    } else if let Some(ref prev) = state.drag_preview {
        let [sx, sy, sz] = prev.size();
        let sx_s = sx.to_string();
        let sy_s = sy.to_string();
        let sz_s = sz.to_string();
        let vol = format_thousands(prev.volume());
        let oversized = prev.is_oversized();
        let text = state.tr.format(
            "pill.adjusting",
            "Adjusting: {sx}×{sy}×{sz} ({vol} blocks) [Release LMB to commit, RMB/ESC cancel]",
            &[
                ("sx", sx_s.as_str()),
                ("sy", sy_s.as_str()),
                ("sz", sz_s.as_str()),
                ("vol", vol.as_str()),
            ],
        );
        let bg = if oversized {
            Color32::from_rgba_unmultiplied(85, 10, 10, 224)
        } else {
            Color32::from_rgba_unmultiplied(10, 48, 16, 204)
        };
        let fg = if oversized {
            Color32::from_rgb(255, 85, 85)
        } else {
            Color32::from_rgb(95, 255, 115)
        };
        Some((BlenderIcon::ArrowLeftright, text, bg, fg))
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
        let (icon, text, bg, fg) = if oversized {
            (
                BlenderIcon::Error,
                state.tr.format(
                    "pill.selection_oversized",
                    "Oversized: {sx}×{sy}×{sz} ({vol} blocks) [Drag Gizmo | X Clear]",
                    &args,
                ),
                Color32::from_rgba_unmultiplied(85, 10, 10, 224),
                Color32::from_rgb(255, 85, 85),
            )
        } else {
            (
                    BlenderIcon::MeshCube,
                    state.tr.format(
                        "pill.selection",
                        "Selection: {sx}×{sy}×{sz} ({vol} blocks) [Drag Gizmo | X Clear | C Default Preset]",
                        &args,
                    ),
                    Color32::from_rgba_unmultiplied(20, 20, 20, 178),
                    Color32::from_rgb(85, 240, 255),
                )
        };
        Some((icon, text, bg, fg))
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
            BlenderIcon::Cursor,
            text,
            Color32::from_rgba_unmultiplied(20, 20, 20, 178),
            Color32::from_rgb(255, 235, 95),
        ))
    } else {
        None
    };

    let cache_id = egui::Id::new("yefira_pill_last_banner");
    let vis_t = animate_bool(
        ctx,
        egui::Id::new("yefira_pill_vis"),
        banner.is_some(),
        DURATION_PANEL,
        Easing::EaseOutCubic,
    );

    if let Some(ref current) = banner {
        ctx.data_mut(|d| d.insert_temp(cache_id, current.clone()));
    }
    if vis_t <= 0.01 {
        return;
    }
    let Some((icon, text, target_bg, target_fg)) =
        banner.or_else(|| ctx.data(|d| d.get_temp(cache_id)))
    else {
        return;
    };

    let bg = scale_alpha(
        animate_color32(
            ctx,
            egui::Id::new("yefira_pill_bg"),
            target_bg,
            DURATION_CONTROL,
        ),
        vis_t,
    );
    let fg = scale_alpha(
        animate_color32(
            ctx,
            egui::Id::new("yefira_pill_fg"),
            target_fg,
            DURATION_CONTROL,
        ),
        vis_t,
    );
    let border = scale_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 28), vis_t);
    let slide_y = (1.0 - vis_t) * 6.0;

    let pos = egui::pos2(
        viewport_rect.left() + 10.0,
        viewport_rect.bottom() - 10.0 + slide_y,
    );
    egui::Area::new(egui::Id::new("yefira_viewport_pill"))
        .fixed_pos(pos)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(bg)
                .stroke(egui::Stroke::new(1.0_f32, border))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.add(blender_icon_image(ui.ctx(), icon, 12.0, fg));
                        ui.add(
                            egui::Label::new(RichText::new(text).small().strong().color(fg))
                                .extend(),
                        );
                    });
                });
        });
}

/// Renders a non-blocking, centered Blender-styled loading progress card inside `viewport_rect`
/// while world metadata, `.mtkcache` assets, GPU atlases, or initial chunks stream in.
pub fn draw_loading_overlay(ctx: &egui::Context, state: &SelectorState, viewport_rect: egui::Rect) {
    if !viewport_rect.is_positive() {
        return;
    }
    let cache_id = egui::Id::new("mtk_loading_last_state");
    let vis_t = animate_bool(
        ctx,
        egui::Id::new("mtk_loading_vis"),
        state.loading.is_some(),
        DURATION_PANEL,
        Easing::EaseOutCubic,
    );
    if let Some(ref cur) = state.loading {
        ctx.data_mut(|d| d.insert_temp(cache_id, cur.clone()));
    }
    if vis_t <= 0.01 {
        return;
    }
    let Some(loading) = state
        .loading
        .clone()
        .or_else(|| ctx.data(|d| d.get_temp(cache_id)))
    else {
        return;
    };

    let target_frac = if state.loading.is_none() {
        1.0
    } else {
        loading.fraction.clamp(0.0, 1.0)
    };
    let smooth_frac = ctx.animate_value_with_time(
        egui::Id::new("mtk_loading_frac"),
        target_frac,
        DURATION_CONTROL,
    );
    let is_error = loading.error.is_some();
    let theme = &state.config.theme;
    let base_bg = mtk_gui_core::rgba_to_opaque_color32(theme.panel_bg);
    let base_border = mtk_gui_core::rgba_to_opaque_color32(theme.panel_outline());
    let base_text = mtk_gui_core::rgba_to_opaque_color32(theme.text);
    let base_track = mtk_gui_core::rgba_to_opaque_color32(theme.input_bg());
    let base_accent = if is_error {
        mtk_gui_core::rgba_to_opaque_color32(theme.error)
    } else {
        mtk_gui_core::rgba_to_opaque_color32(theme.accent)
    };

    let bg = scale_alpha(
        Color32::from_rgba_unmultiplied(base_bg.r(), base_bg.g(), base_bg.b(), 236),
        vis_t,
    );
    let border = scale_alpha(base_border, vis_t);
    let text_col = scale_alpha(base_text, vis_t);
    let muted_col = scale_alpha(base_text, vis_t * 0.72);
    let track_col = scale_alpha(base_track, vis_t);
    let fill_col = scale_alpha(base_accent, vis_t);
    let stage_label = state.tr.get(loading.stage_key, loading.stage_fallback);
    let icon = if is_error {
        BlenderIcon::Error
    } else {
        BlenderIcon::World
    };

    let center = viewport_rect.center();
    egui::Area::new(egui::Id::new("mtk_viewport_loading_overlay"))
        .fixed_pos(center)
        .pivot(egui::Align2::CENTER_CENTER)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(bg)
                .stroke(egui::Stroke::new(1.0_f32, border))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(18, 14))
                .show(ui, |ui| {
                    ui.set_min_width(276.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add(blender_icon_image(ui.ctx(), icon, 14.0, fill_col));
                            ui.label(RichText::new(stage_label).strong().color(text_col));
                            if !is_error {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let pct = (smooth_frac * 100.0).round() as i32;
                                        ui.label(
                                            RichText::new(format!("{pct}%"))
                                                .small()
                                                .color(muted_col),
                                        );
                                    },
                                );
                            }
                        });

                        if !is_error {
                            let (bar_rect, _) = ui
                                .allocate_exact_size(egui::vec2(260.0, 6.0), egui::Sense::hover());
                            let painter = ui.painter();
                            painter.rect_filled(bar_rect, 3.0, track_col);
                            let fill_w = (bar_rect.width() * smooth_frac).max(6.0);
                            let fill_rect = egui::Rect::from_min_size(
                                bar_rect.min,
                                egui::vec2(fill_w.min(bar_rect.width()), bar_rect.height()),
                            );
                            painter.rect_filled(fill_rect, 3.0, fill_col);
                        }

                        if !loading.detail.is_empty() {
                            ui.label(RichText::new(&loading.detail).small().color(muted_col));
                        }
                    });
                });
        });
}
