//! Reusable Blender 5.x-styled `egui` widgets, frames, and aligned numeric controls.
//!
//! Models Blender's `interface_widgets.cc`, `interface_panel.cc`, and `interface_style.cc`:
//! - `#303030` region backdrop framing rounded `#3D3D3D` collapsible panel cards
//! - Tonal hover brightening (never accent-blue hover flashes) with zero hover expansion
//! - Crisp 1px bottom emboss (`widget_emboss`) and `BlenderIcon` atlas rendering
//! - Flush-joined segmented rows (`SegmentPos`) and stacked aligned X/Y/Z coordinate columns

use std::ops::RangeInclusive;

use egui::{Align2, Color32, CornerRadius, Margin, Rect, Response, RichText, Sense, Stroke, Ui};

use crate::anim::{
    animate_bool, animate_value, animated_collapse, lerp_color32, scale_alpha, Easing,
    DURATION_CONTROL, DURATION_MICRO, DURATION_PANEL,
};
use crate::blender_icons::{paint_blender_icon, paint_blender_icon_rotated, BlenderIcon};
use crate::theme::{
    blender_hover_color, muted_text_color, rgba_to_color32, rgba_to_opaque_color32, ThemePalette,
};

/// Corner rounding role for flush-joined Blender button/field groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentPos {
    Single,
    Left,
    Middle,
    Right,
    Top,
    Bottom,
}

impl SegmentPos {
    #[inline]
    pub fn corner_radius(self) -> CornerRadius {
        match self {
            Self::Single => CornerRadius::same(4),
            Self::Left => CornerRadius {
                nw: 4,
                sw: 4,
                ne: 0,
                se: 0,
            },
            Self::Right => CornerRadius {
                nw: 0,
                sw: 0,
                ne: 4,
                se: 4,
            },
            Self::Top => CornerRadius {
                nw: 4,
                ne: 4,
                sw: 0,
                se: 0,
            },
            Self::Bottom => CornerRadius {
                nw: 0,
                ne: 0,
                sw: 4,
                se: 4,
            },
            Self::Middle => CornerRadius::ZERO,
        }
    }
}

/// Top viewport header bar frame synced to Blender's header color with a 1px bottom border.
#[inline]
pub fn top_bar_frame(theme: &ThemePalette) -> egui::Frame {
    egui::Frame::NONE
        .fill(rgba_to_opaque_color32(theme.topbar_bg()))
        .inner_margin(Margin::symmetric(8, 3))
        .stroke(Stroke::new(
            1.0_f32,
            rgba_to_opaque_color32(theme.editor_border()),
        ))
}

/// Bottom status bar frame synced to Blender's status bar color with a 1px top border.
#[inline]
pub fn status_bar_frame(theme: &ThemePalette) -> egui::Frame {
    egui::Frame::NONE
        .fill(rgba_to_opaque_color32(theme.statusbar_bg()))
        .inner_margin(Margin::symmetric(8, 2))
        .stroke(Stroke::new(
            1.0_f32,
            rgba_to_opaque_color32(theme.editor_border()),
        ))
}

/// Right docked sidebar region frame (`#303030` backdrop behind `#3D3D3D` panel cards).
#[inline]
pub(crate) fn side_panel_frame(theme: &ThemePalette) -> egui::Frame {
    egui::Frame::NONE
        .fill(rgba_to_opaque_color32(theme.region_bg()))
        .inner_margin(Margin::ZERO)
}

/// Paints Blender's subtle 1px bottom emboss line beneath a rounded widget rect.
#[inline]
fn paint_bottom_emboss(ui: &Ui, rect: Rect, rounding: CornerRadius, theme: &ThemePalette) {
    let emb = rgba_to_color32(theme.widget_emboss());
    if emb.a() == 0 {
        return;
    }
    let inset_l = rounding.sw.max(2) as f32 * 0.5;
    let inset_r = rounding.se.max(2) as f32 * 0.5;
    let y = rect.bottom() + 0.5;
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + inset_l, y),
            egui::pos2(rect.right() - inset_r, y),
        ],
        Stroke::new(1.0_f32, emb),
    );
}

/// Renders an authentic Blender 4/5 collapsible panel card (`#3D3D3D` over `#303030` backdrop).
pub fn blender_panel<R>(
    ui: &mut Ui,
    id_salt: &str,
    title: &str,
    icon: Option<BlenderIcon>,
    theme: &ThemePalette,
    default_open: bool,
    add_body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let state_id = ui.make_persistent_id(("mtk_blender_panel", id_salt));
    let mut is_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(state_id))
        .unwrap_or(default_open);

    let panel_bg = rgba_to_opaque_color32(theme.panel_bg);
    let panel_header = rgba_to_opaque_color32(theme.panel_header);
    let panel_outline = rgba_to_color32(theme.panel_outline());
    let text_col = rgba_to_opaque_color32(theme.text);
    let text_hi = rgba_to_opaque_color32(theme.text_active);
    let mut body_out = None;

    egui::Frame::NONE
        .fill(panel_bg)
        .stroke(Stroke::new(1.0_f32, panel_outline))
        .corner_radius(CornerRadius::same(4))
        .outer_margin(Margin {
            left: 5,
            right: 5,
            top: 4,
            bottom: 0,
        })
        .inner_margin(Margin::ZERO)
        .show(ui, |ui| {
            let header_w = ui.available_width();
            let header_h = 24.0;
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(header_w, header_h), Sense::click());
            if resp.clicked() {
                is_open = !is_open;
                ui.ctx().data_mut(|d| d.insert_temp(state_id, is_open));
            }
            let hover_t = animate_bool(
                ui.ctx(),
                state_id.with("hov"),
                resp.hovered(),
                DURATION_MICRO,
                Easing::EaseOutCubic,
            );
            let open_t = animate_bool(
                ui.ctx(),
                state_id.with("chevron"),
                is_open,
                DURATION_PANEL,
                Easing::EaseOutCubic,
            );
            let h_bg = lerp_color32(
                panel_header,
                blender_hover_color(panel_header, theme.is_dark),
                hover_t,
            );
            let header_cr = if open_t > 0.05 {
                SegmentPos::Top.corner_radius()
            } else {
                SegmentPos::Single.corner_radius()
            };
            ui.painter().rect_filled(rect, header_cr, h_bg);

            let fg = lerp_color32(text_col, text_hi, hover_t);
            let mut x = rect.left() + 10.0;
            let cy = rect.center().y;
            paint_blender_icon_rotated(
                ui,
                BlenderIcon::Rightarrow,
                egui::pos2(x, cy),
                11.0,
                open_t * std::f32::consts::FRAC_PI_2,
                fg,
            );
            x += 13.0;
            if let Some(ic) = icon {
                paint_blender_icon(ui, ic, egui::pos2(x + 2.0, cy), 12.5, fg);
                x += 14.0;
            }
            ui.painter().text(
                egui::pos2(x, cy),
                Align2::LEFT_CENTER,
                title,
                egui::FontId::proportional(11.5),
                fg,
            );

            body_out = animated_collapse(
                ui,
                ("mtk_blender_panel_body", id_salt),
                is_open,
                DURATION_PANEL,
                |ui| {
                    egui::Frame::NONE
                        .inner_margin(Margin {
                            left: 8,
                            right: 8,
                            top: 3,
                            bottom: 7,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            add_body(ui)
                        })
                        .inner
                },
            );
        });

    body_out
}

/// Inset dark rounded sub-box (`panel_sub_bg`), matching Blender's `layout.box()`.
pub fn blender_box<R>(ui: &mut Ui, theme: &ThemePalette, add_body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(rgba_to_opaque_color32(theme.panel_sub_bg()))
        .stroke(Stroke::new(1.0_f32, rgba_to_color32(theme.widget_outline)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_body(ui)
        })
        .inner
}

/// Blender-style `use_property_split` 2-column row: muted label on left, control on right.
pub fn blender_property_row<R>(
    ui: &mut Ui,
    label: &str,
    theme: &ThemePalette,
    add_control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let total_w = ui.available_width();
    let label_w = (total_w * 0.39).clamp(68.0, 128.0);
    let gap = 6.0;
    let ctrl_w = (total_w - label_w - gap).max(72.0);
    let row_h = 20.0;
    let muted = muted_text_color(theme);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            egui::vec2(label_w, row_h),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.add(egui::Label::new(RichText::new(label).color(muted)).truncate());
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(ctrl_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            add_control,
        )
        .inner
    })
    .inner
}

/// Authentic Blender 20pt checkbox (`14×14` rounded square, accent fill + `BlenderIcon::Checkmark`).
pub fn blender_checkbox(
    ui: &mut Ui,
    checked: &mut bool,
    label: &str,
    theme: &ThemePalette,
) -> Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(11.5),
        rgba_to_opaque_color32(theme.text),
    );
    let box_sz = 14.0;
    let gap = 6.0;
    let total_w = box_sz
        + if label.is_empty() {
            0.0
        } else {
            gap + galley.size().x
        };
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(total_w, 20.0), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }

    let check_t = animate_bool(
        ui.ctx(),
        resp.id.with("chk"),
        *checked,
        DURATION_CONTROL,
        Easing::EaseOutCubic,
    );
    let hover_t = animate_bool(
        ui.ctx(),
        resp.id.with("hov"),
        resp.hovered(),
        DURATION_MICRO,
        Easing::EaseOutCubic,
    );

    let box_rect = Rect::from_center_size(
        egui::pos2(rect.left() + box_sz * 0.5, rect.center().y),
        egui::vec2(box_sz, box_sz),
    );
    let base_fill = lerp_color32(
        rgba_to_opaque_color32(theme.widget_bg),
        rgba_to_opaque_color32(theme.accent),
        check_t,
    );
    let fill = lerp_color32(
        base_fill,
        blender_hover_color(base_fill, theme.is_dark),
        hover_t,
    );
    let cr = CornerRadius::same(3);
    let outline = rgba_to_color32(theme.widget_outline);
    ui.painter().rect(
        box_rect,
        cr,
        fill,
        Stroke::new(1.0_f32, outline),
        egui::StrokeKind::Inside,
    );
    paint_bottom_emboss(ui, box_rect, cr, theme);

    if check_t > 0.02 {
        paint_blender_icon(
            ui,
            BlenderIcon::Checkmark,
            box_rect.center(),
            11.5 * (0.76 + 0.24 * check_t),
            scale_alpha(Color32::WHITE, check_t),
        );
    }
    if !label.is_empty() {
        let fg = lerp_color32(
            rgba_to_opaque_color32(theme.text),
            rgba_to_opaque_color32(theme.text_active),
            hover_t,
        );
        ui.painter().text(
            egui::pos2(box_rect.right() + gap, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.5),
            fg,
        );
    }
    resp
}

/// Authentic Blender button with optional `BlenderIcon`, tonal hover lift, and 1px emboss.
#[allow(clippy::too_many_arguments)]
pub fn blender_icon_button(
    ui: &mut Ui,
    icon: Option<BlenderIcon>,
    label: &str,
    theme: &ThemePalette,
    active: bool,
    accent_primary: bool,
    segment: SegmentPos,
    min_width: f32,
) -> Response {
    let enabled = ui.is_enabled();
    let has_text = !label.is_empty();
    let font_id = egui::FontId::proportional(11.5);
    let galley = has_text.then(|| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), font_id.clone(), Color32::WHITE)
    });
    let icon_w = if icon.is_some() { 13.0 } else { 0.0 };
    let gap = if icon.is_some() && has_text { 4.0 } else { 0.0 };
    let text_w = galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
    let pad_x = if has_text { 7.0 } else { 4.0 };
    let desired_w = (icon_w + gap + text_w + pad_x * 2.0).max(min_width);
    let height = 20.0;

    let (rect, resp) = ui.allocate_exact_size(egui::vec2(desired_w, height), Sense::click());
    let hover_t = animate_bool(
        ui.ctx(),
        resp.id.with("hov"),
        enabled && resp.hovered(),
        DURATION_MICRO,
        Easing::EaseOutCubic,
    );
    let is_active = active || accent_primary || (enabled && resp.is_pointer_button_down_on());
    let active_t = animate_bool(
        ui.ctx(),
        resp.id.with("act"),
        is_active,
        DURATION_CONTROL,
        Easing::EaseOutCubic,
    );
    let base_fill = lerp_color32(
        rgba_to_opaque_color32(theme.widget_bg),
        rgba_to_opaque_color32(theme.accent),
        active_t,
    );
    let fill = if !enabled {
        Color32::from_rgba_unmultiplied(base_fill.r(), base_fill.g(), base_fill.b(), 120)
    } else {
        lerp_color32(
            base_fill,
            blender_hover_color(base_fill, theme.is_dark),
            hover_t,
        )
    };
    let outline_base = rgba_to_color32(theme.widget_outline);
    let outline = if !enabled {
        Color32::from_rgba_unmultiplied(outline_base.r(), outline_base.g(), outline_base.b(), 110)
    } else {
        lerp_color32(
            outline_base,
            blender_hover_color(outline_base, theme.is_dark),
            hover_t,
        )
    };

    let cr = segment.corner_radius();
    ui.painter().rect(
        rect,
        cr,
        fill,
        Stroke::new(1.0_f32, outline),
        egui::StrokeKind::Inside,
    );
    if enabled {
        paint_bottom_emboss(ui, rect, cr, theme);
    }

    let hi_t = hover_t.max(active_t);
    let fg_base = lerp_color32(
        rgba_to_opaque_color32(theme.text),
        rgba_to_opaque_color32(theme.text_active),
        hi_t,
    );
    let fg = if enabled {
        fg_base
    } else {
        Color32::from_rgba_unmultiplied(fg_base.r(), fg_base.g(), fg_base.b(), 120)
    };

    let content_w = icon_w + gap + text_w;
    let mut x = (rect.center().x - content_w * 0.5).max(rect.left() + 4.0);
    if let Some(ic) = icon {
        paint_blender_icon(
            ui,
            ic,
            egui::pos2(x + icon_w * 0.5, rect.center().y),
            12.0,
            fg,
        );
        x += icon_w + gap;
    }
    if has_text {
        let clip_rect = rect.shrink2(egui::vec2(3.0, 0.0));
        ui.painter().with_clip_rect(clip_rect).text(
            egui::pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font_id,
            fg,
        );
    }
    resp
}

/// Compact ghost header icon toggle button (used for sidebar collapse/expand in the top bar).
pub fn header_icon_toggle(
    ui: &mut Ui,
    icon: BlenderIcon,
    theme: &ThemePalette,
    active: bool,
) -> Response {
    let size = egui::vec2(22.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover_t = animate_bool(
        ui.ctx(),
        resp.id.with("hov"),
        resp.hovered(),
        DURATION_MICRO,
        Easing::EaseOutCubic,
    );
    let active_t = animate_bool(
        ui.ctx(),
        resp.id.with("act"),
        active,
        DURATION_CONTROL,
        Easing::EaseOutCubic,
    );
    let bg_t = hover_t.max(active_t);
    let cr = CornerRadius::same(3);
    if bg_t > 0.01 {
        let base = lerp_color32(
            rgba_to_opaque_color32(theme.topbar_bg()),
            rgba_to_opaque_color32(theme.widget_bg),
            active_t,
        );
        let fill = lerp_color32(base, blender_hover_color(base, theme.is_dark), hover_t);
        ui.painter().rect(
            rect,
            cr,
            scale_alpha(fill, bg_t),
            Stroke::new(
                1.0_f32,
                scale_alpha(rgba_to_color32(theme.widget_outline), bg_t),
            ),
            egui::StrokeKind::Inside,
        );
    }
    let fg = lerp_color32(
        rgba_to_opaque_color32(theme.text),
        rgba_to_opaque_color32(theme.text_active),
        bg_t,
    );
    paint_blender_icon(ui, icon, rect.center(), 13.0, fg);
    resp
}

/// Authentic dark Blender dropdown button (`wcol_menu` `#282828`) with popup menu (`#181818`).
#[allow(clippy::too_many_arguments)]
pub fn blender_combo(
    ui: &mut Ui,
    id_salt: &str,
    selected_text: &str,
    leading_icon: Option<BlenderIcon>,
    width: f32,
    open_upward: bool,
    theme: &ThemePalette,
    add_menu: impl FnOnce(&mut Ui),
) -> Response {
    let popup_id = ui.make_persistent_id(("mtk_blender_combo", id_salt));
    let is_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width.max(56.0), 20.0), Sense::click());

    let hover_t = animate_bool(
        ui.ctx(),
        popup_id.with("hov"),
        resp.hovered(),
        DURATION_MICRO,
        Easing::EaseOutCubic,
    );
    let open_t = animate_bool(
        ui.ctx(),
        popup_id.with("open"),
        is_open,
        DURATION_CONTROL,
        Easing::EaseOutCubic,
    );
    let hi_t = hover_t.max(open_t);
    let base_fill = rgba_to_opaque_color32(theme.menu_bg());
    let fill = lerp_color32(
        base_fill,
        blender_hover_color(base_fill, theme.is_dark),
        hi_t,
    );
    let w_outline = rgba_to_color32(theme.widget_outline);
    let outline = lerp_color32(
        lerp_color32(
            w_outline,
            blender_hover_color(w_outline, theme.is_dark),
            hover_t,
        ),
        rgba_to_opaque_color32(theme.accent),
        open_t,
    );
    let cr = CornerRadius::same(4);
    ui.painter().rect(
        rect,
        cr,
        fill,
        Stroke::new(1.0_f32, outline),
        egui::StrokeKind::Inside,
    );
    paint_bottom_emboss(ui, rect, cr, theme);

    let fg = lerp_color32(
        rgba_to_opaque_color32(theme.text),
        rgba_to_opaque_color32(theme.text_active),
        hi_t,
    );
    let mut text_left = rect.left() + 6.0;
    if let Some(ic) = leading_icon {
        paint_blender_icon(
            ui,
            ic,
            egui::pos2(rect.left() + 10.0, rect.center().y),
            11.5,
            fg,
        );
        text_left = rect.left() + 20.0;
    }
    let arrow_x = rect.right() - 10.0;
    let text_clip = Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2((arrow_x - 8.0).max(text_left), rect.bottom()),
    );
    ui.painter().with_clip_rect(text_clip).text(
        egui::pos2(text_left, rect.center().y),
        Align2::LEFT_CENTER,
        selected_text,
        egui::FontId::proportional(11.5),
        fg,
    );
    paint_blender_icon_rotated(
        ui,
        BlenderIcon::DownarrowHlt,
        egui::pos2(arrow_x, rect.center().y),
        10.0,
        open_t * std::f32::consts::PI,
        fg,
    );

    let popup = egui::Popup::menu(&resp)
        .id(popup_id)
        .width(rect.width())
        .frame(
            egui::Frame::NONE
                .fill(rgba_to_opaque_color32(theme.window_bg()))
                .stroke(Stroke::new(1.0_f32, rgba_to_color32(theme.panel_outline())))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::same(3))
                .shadow(egui::Shadow {
                    offset: [0, 3],
                    blur: 6,
                    spread: 0,
                    color: Color32::from_black_alpha(if theme.is_dark { 95 } else { 42 }),
                }),
        );
    let popup = if open_upward {
        popup
            .align(egui::RectAlign::TOP_START)
            .align_alternatives(&[egui::RectAlign::TOP_END, egui::RectAlign::BOTTOM_START])
    } else {
        popup
            .align(egui::RectAlign::BOTTOM_START)
            .align_alternatives(&[egui::RectAlign::BOTTOM_END, egui::RectAlign::TOP_START])
    };
    popup.show(|ui| {
        ui.set_min_width(ui.available_width());
        add_menu(ui);
    });
    resp
}

/// Blender `wcol_numslider`: recessed track with accent-blue filled bar and horizontal drag scrub.
pub fn blender_num_slider_i32(
    ui: &mut Ui,
    value: &mut i32,
    range: RangeInclusive<i32>,
    prefix: &str,
    width: f32,
    theme: &ThemePalette,
) -> Response {
    let min_v = *range.start();
    let max_v = *range.end();
    let span = (max_v - min_v).max(1) as f32;
    let (rect, mut resp) =
        ui.allocate_exact_size(egui::vec2(width.max(72.0), 20.0), Sense::click_and_drag());

    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
            let next = (min_v as f32 + t * span).round() as i32;
            if next != *value {
                *value = next.clamp(min_v, max_v);
                resp.mark_changed();
            }
        }
    }

    let cr = CornerRadius::same(4);
    let hover_t = animate_bool(
        ui.ctx(),
        resp.id.with("hov"),
        resp.hovered() || resp.dragged(),
        DURATION_MICRO,
        Easing::EaseOutCubic,
    );
    let bg = rgba_to_opaque_color32(theme.menu_bg());
    let track_bg = lerp_color32(bg, blender_hover_color(bg, theme.is_dark), hover_t);
    ui.painter().rect(
        rect,
        cr,
        track_bg,
        Stroke::new(1.0_f32, rgba_to_color32(theme.widget_outline)),
        egui::StrokeKind::Inside,
    );

    let target_frac = ((*value - min_v) as f32 / span).clamp(0.0, 1.0);
    // Keep dragging 1:1 responsive; glide smoothly on click jumps or external updates.
    let frac = if resp.dragged() {
        animate_value(
            ui.ctx(),
            resp.id.with("frac"),
            target_frac,
            0.0001,
            Easing::Linear,
        )
    } else {
        animate_value(
            ui.ctx(),
            resp.id.with("frac"),
            target_frac,
            0.08,
            Easing::EaseOutCubic,
        )
    };
    if frac > 0.001 {
        let fill_rect = Rect::from_min_max(
            rect.min + egui::vec2(1.0, 1.0),
            egui::pos2(
                (rect.left() + frac * rect.width()).clamp(rect.left() + 2.0, rect.right() - 1.0),
                rect.bottom() - 1.0,
            ),
        );
        ui.painter().rect_filled(
            fill_rect,
            CornerRadius::same(3),
            rgba_to_opaque_color32(theme.accent),
        );
    }
    paint_bottom_emboss(ui, rect, cr, theme);

    let fg = lerp_color32(
        rgba_to_opaque_color32(theme.text),
        rgba_to_opaque_color32(theme.text_active),
        hover_t,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        format!("{prefix}{value}"),
        egui::FontId::proportional(11.0),
        fg,
    );
    resp
}

/// Compact high-visibility warning/error pill button with an optional `BlenderIcon`.
pub fn danger_pill_button(
    ui: &mut Ui,
    icon: Option<BlenderIcon>,
    label: &str,
    theme: &ThemePalette,
) -> Response {
    let error_col = rgba_to_opaque_color32(theme.error);
    let font_id = egui::FontId::proportional(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id.clone(), Color32::WHITE);
    let icon_w = if icon.is_some() { 11.5 } else { 0.0 };
    let gap = if icon.is_some() { 4.0 } else { 0.0 };
    let w = icon_w + gap + galley.size().x + 12.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 18.0), Sense::click());
    let hover_t = animate_bool(
        ui.ctx(),
        resp.id.with("hov"),
        resp.hovered(),
        DURATION_MICRO,
        Easing::EaseOutCubic,
    );
    let fill = lerp_color32(error_col, blender_hover_color(error_col, true), hover_t);
    ui.painter().rect_filled(rect, CornerRadius::same(3), fill);
    let mut x = rect.left() + 6.0;
    if let Some(ic) = icon {
        paint_blender_icon(
            ui,
            ic,
            egui::pos2(x + icon_w * 0.5, rect.center().y),
            10.5,
            Color32::WHITE,
        );
        x += icon_w + gap;
    }
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font_id,
        Color32::WHITE,
    );
    resp
}

/// Blender stacked aligned 3-row integer X/Y/Z coordinate control (`60pt` total height).
/// Returns `true` when any drag ends or loses focus (suitable for committing undo history).
pub fn xyz_drag_i32(
    ui: &mut Ui,
    coords: &mut [i32; 3],
    theme: &ThemePalette,
    y_range: RangeInclusive<i32>,
) -> bool {
    let mut committed = false;
    let rows = [
        (
            "X",
            rgba_to_color32(theme.axis_x),
            -30_000_000..=30_000_000,
            SegmentPos::Top,
        ),
        (
            "Y",
            rgba_to_color32(theme.axis_y),
            y_range,
            SegmentPos::Middle,
        ),
        (
            "Z",
            rgba_to_color32(theme.axis_z),
            -30_000_000..=30_000_000,
            SegmentPos::Bottom,
        ),
    ];
    let width = ui.available_width();
    let num_bg = rgba_to_opaque_color32(theme.input_bg());
    let outline = rgba_to_color32(theme.widget_outline);
    let muted = muted_text_color(theme);

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, (axis_lbl, axis_col, range, seg)) in rows.into_iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), Sense::hover());
            let hovered = ui.rect_contains_pointer(rect);
            let hover_t = animate_bool(
                ui.ctx(),
                ui.id().with(("xyz_i32_hov", i)),
                hovered,
                DURATION_MICRO,
                Easing::EaseOutCubic,
            );
            let cr = seg.corner_radius();
            let fill = lerp_color32(num_bg, blender_hover_color(num_bg, theme.is_dark), hover_t);
            ui.painter().rect(
                rect,
                cr,
                fill,
                Stroke::new(1.0_f32, outline),
                egui::StrokeKind::Inside,
            );

            // Crisp 3pt left axis stripe
            let stripe = Rect::from_min_max(
                rect.min + egui::vec2(1.0, 1.0),
                egui::pos2(rect.left() + 4.0, rect.bottom() - 1.0),
            );
            ui.painter()
                .rect_filled(stripe, seg.corner_radius(), axis_col);

            ui.painter().text(
                egui::pos2(rect.left() + 10.0, rect.center().y),
                Align2::LEFT_CENTER,
                axis_lbl,
                egui::FontId::proportional(11.0),
                muted,
            );

            // Interactive drag value aligned right inside the row
            let val_rect = Rect::from_min_max(
                egui::pos2(rect.left() + 22.0, rect.top() + 1.0),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 1.0),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(val_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            child.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.inactive.bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
            child.visuals_mut().widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.hovered.bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
            let resp = child.add(egui::DragValue::new(&mut coords[i]).range(range).speed(0.5));
            if resp.drag_stopped() || resp.lost_focus() {
                committed = true;
            }
        }
    });
    committed
}

/// Blender stacked aligned 3-row floating-point X/Y/Z coordinate control (`60pt` total height).
/// Returns `true` when any coordinate changes by more than `1e-5`.
pub fn xyz_drag_f32(
    ui: &mut Ui,
    coords: &mut [f32; 3],
    theme: &ThemePalette,
    y_range: RangeInclusive<f32>,
) -> bool {
    let before = *coords;
    let rows = [
        (
            "X",
            rgba_to_color32(theme.axis_x),
            -30_000_000.0..=30_000_000.0,
            SegmentPos::Top,
        ),
        (
            "Y",
            rgba_to_color32(theme.axis_y),
            y_range,
            SegmentPos::Middle,
        ),
        (
            "Z",
            rgba_to_color32(theme.axis_z),
            -30_000_000.0..=30_000_000.0,
            SegmentPos::Bottom,
        ),
    ];
    let width = ui.available_width();
    let num_bg = rgba_to_opaque_color32(theme.input_bg());
    let outline = rgba_to_color32(theme.widget_outline);
    let muted = muted_text_color(theme);

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, (axis_lbl, axis_col, range, seg)) in rows.into_iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), Sense::hover());
            let hovered = ui.rect_contains_pointer(rect);
            let hover_t = animate_bool(
                ui.ctx(),
                ui.id().with(("xyz_i32_hov", i)),
                hovered,
                DURATION_MICRO,
                Easing::EaseOutCubic,
            );
            let cr = seg.corner_radius();
            let fill = lerp_color32(num_bg, blender_hover_color(num_bg, theme.is_dark), hover_t);
            ui.painter().rect(
                rect,
                cr,
                fill,
                Stroke::new(1.0_f32, outline),
                egui::StrokeKind::Inside,
            );

            let stripe = Rect::from_min_max(
                rect.min + egui::vec2(1.0, 1.0),
                egui::pos2(rect.left() + 4.0, rect.bottom() - 1.0),
            );
            ui.painter()
                .rect_filled(stripe, seg.corner_radius(), axis_col);

            ui.painter().text(
                egui::pos2(rect.left() + 10.0, rect.center().y),
                Align2::LEFT_CENTER,
                axis_lbl,
                egui::FontId::proportional(11.0),
                muted,
            );

            let val_rect = Rect::from_min_max(
                egui::pos2(rect.left() + 22.0, rect.top() + 1.0),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 1.0),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(val_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            child.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.inactive.bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
            child.visuals_mut().widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.hovered.bg_fill = Color32::TRANSPARENT;
            child.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
            child.add(
                egui::DragValue::new(&mut coords[i])
                    .range(range)
                    .speed(0.5)
                    .fixed_decimals(2),
            );
        }
    });
    (coords[0] - before[0]).abs() > 1e-5
        || (coords[1] - before[1]).abs() > 1e-5
        || (coords[2] - before[2]).abs() > 1e-5
}

/// Formats an unsigned integer with comma thousands separators.
pub fn format_thousands(n: u64) -> String {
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
