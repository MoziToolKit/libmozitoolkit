//! Reusable, interruptible, frame-rate-independent UI transitions for `mtk-gui`.
//!
//! Built directly on `egui`'s temp context storage (`ctx.data_mut`) and `input.time` with zero
//! external dependencies. Every helper initializes at its target value on frame 0 so windows
//! never play spurious fly-in animations on launch.

use std::hash::Hash;

use egui::{Color32, Context, Id, Rect, Sense, Stroke, Ui, UiBuilder};

use crate::theme::{rgba_to_opaque_color32, ThemePalette};
use crate::widgets::side_panel_frame;

/// Micro-interaction duration (hover / press tonal lifts).
pub(crate) const DURATION_MICRO: f32 = 0.09;
/// Standard control transition duration (checkboxes, dropdown chevrons, inline reveals, pill tints).
pub const DURATION_CONTROL: f32 = 0.14;
/// Collapsible panel / floating HUD banner duration.
pub const DURATION_PANEL: f32 = 0.18;
/// Docked sidebar slide duration.
pub(crate) const DURATION_DRAWER: f32 = 0.22;

/// Normalized easing curves for UI transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    #[allow(dead_code)]
    Linear,
    EaseOutCubic,
    #[allow(dead_code)]
    EaseInOutCubic,
    EaseOutQuint,
}

impl Easing {
    /// Evaluates the easing curve for normalized progress `t`, clamped to `[0.0, 1.0]`.
    #[inline]
    pub fn eval(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseOutCubic => {
                let inv = 1.0 - t;
                1.0 - inv * inv * inv
            }
            Self::EaseInOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    let f = -2.0 * t + 2.0;
                    1.0 - (f * f * f) * 0.5
                }
            }
            Self::EaseOutQuint => {
                let inv = 1.0 - t;
                1.0 - inv * inv * inv * inv * inv
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct AnimState {
    value: f32,
    start: f32,
    target: f32,
    elapsed: f32,
    duration: f32,
    last_time: f64,
}

#[derive(Debug, Clone, Copy)]
struct ColorAnimState {
    value: [f32; 4],
    start: [f32; 4],
    target: [f32; 4],
    elapsed: f32,
    duration: f32,
    last_time: f64,
}

#[inline]
fn color_to_arr(c: Color32) -> [f32; 4] {
    let u = c.to_srgba_unmultiplied();
    [u[0] as f32, u[1] as f32, u[2] as f32, u[3] as f32]
}

#[inline]
fn arr_to_color(a: [f32; 4]) -> Color32 {
    let clamp_u8 = |v: f32| v.clamp(0.0, 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(
        clamp_u8(a[0]),
        clamp_u8(a[1]),
        clamp_u8(a[2]),
        clamp_u8(a[3]),
    )
}

/// Linearly interpolates between two `Color32` values in RGBA byte space (`t` clamped to `[0, 1]`).
#[inline]
pub fn lerp_color32(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    // `Color32` stores premultiplied RGBA bytes; blend in straight RGBA space to preserve hue/brightness.
    let ua = a.to_srgba_unmultiplied();
    let ub = b.to_srgba_unmultiplied();
    let mix = |x: u8, y: u8| {
        ((x as f32) * inv + (y as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_unmultiplied(
        mix(ua[0], ub[0]),
        mix(ua[1], ub[1]),
        mix(ua[2], ub[2]),
        mix(ua[3], ub[3]),
    )
}

/// Scales the alpha channel of `color` by `factor` (clamped to `[0.0, 1.0]`).
#[inline]
pub fn scale_alpha(color: Color32, factor: f32) -> Color32 {
    let u = color.to_srgba_unmultiplied();
    let a = (u[3] as f32 * factor.clamp(0.0, 1.0))
        .round()
        .clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(u[0], u[1], u[2], a)
}

/// Interruptible, frame-rate-independent scalar tween stored in `ctx` temp memory.
///
/// - Initializes directly at `target` on frame 0 (no startup animation).
/// - Retargets smoothly from the current in-flight value whenever `target` changes.
/// - Calls `ctx.request_repaint()` while in flight.
pub(crate) fn animate_value(
    ctx: &Context,
    id: Id,
    target: f32,
    duration: f32,
    easing: Easing,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let duration = duration.max(1e-4);

    let mut state = ctx
        .data(|d| d.get_temp::<AnimState>(id))
        .unwrap_or(AnimState {
            value: target,
            start: target,
            target,
            elapsed: duration,
            duration,
            last_time: now,
        });

    if (target - state.target).abs() > 1e-5 {
        state.start = state.value;
        state.target = target;
        state.elapsed = 0.0;
        state.duration = duration;
        // Anchor `last_time` to `now` so time elapsed while idle never fast-forwards the new tween.
        state.last_time = now;
    }

    let dt = if now > state.last_time {
        (now - state.last_time).clamp(0.0, 0.05) as f32
    } else {
        0.0
    };
    state.last_time = now;

    if state.elapsed < state.duration {
        state.elapsed = (state.elapsed + dt).min(state.duration);
        let k = easing.eval(state.elapsed / state.duration);
        state.value = state.start + (state.target - state.start) * k;
        if state.elapsed < state.duration {
            ctx.request_repaint();
        } else {
            state.value = state.target;
        }
    } else {
        state.value = state.target;
    }

    ctx.data_mut(|d| d.insert_temp(id, state));
    state.value
}

/// Interruptible boolean transition returning `0.0` (false) ..= `1.0` (true).
#[inline]
pub fn animate_bool(ctx: &Context, id: Id, on: bool, duration: f32, easing: Easing) -> f32 {
    animate_value(ctx, id, if on { 1.0 } else { 0.0 }, duration, easing)
}

/// Interruptible RGBA `Color32` tween stored in `ctx` temp memory.
pub fn animate_color32(ctx: &Context, id: Id, target: Color32, duration: f32) -> Color32 {
    let now = ctx.input(|i| i.time);
    let duration = duration.max(1e-4);
    let target_arr = color_to_arr(target);

    let mut state = ctx
        .data(|d| d.get_temp::<ColorAnimState>(id))
        .unwrap_or(ColorAnimState {
            value: target_arr,
            start: target_arr,
            target: target_arr,
            elapsed: duration,
            duration,
            last_time: now,
        });

    let changed = (0..4).any(|i| (target_arr[i] - state.target[i]).abs() > 0.5);
    if changed {
        state.start = state.value;
        state.target = target_arr;
        state.elapsed = 0.0;
        state.duration = duration;
        // Anchor `last_time` to `now` so time elapsed while idle never fast-forwards the new tween.
        state.last_time = now;
    }

    let dt = if now > state.last_time {
        (now - state.last_time).clamp(0.0, 0.05) as f32
    } else {
        0.0
    };
    state.last_time = now;

    if state.elapsed < state.duration {
        state.elapsed = (state.elapsed + dt).min(state.duration);
        let k = Easing::EaseOutCubic.eval(state.elapsed / state.duration);
        for i in 0..4 {
            state.value[i] = state.start[i] + (state.target[i] - state.start[i]) * k;
        }
        if state.elapsed < state.duration {
            ctx.request_repaint();
        } else {
            state.value = state.target;
        }
    } else {
        state.value = state.target;
    }

    ctx.data_mut(|d| d.insert_temp(id, state));
    arr_to_color(state.value)
}

/// Vertical collapsible container with smooth height clip and content opacity fade.
pub fn animated_collapse<R>(
    ui: &mut Ui,
    id_salt: impl Hash,
    open: bool,
    duration: f32,
    add_body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let state_id = ui.make_persistent_id(("mtk_anim_collapse", id_salt));
    let t = animate_bool(
        ui.ctx(),
        state_id.with("t"),
        open,
        duration,
        Easing::EaseOutCubic,
    );
    if t <= 0.001 {
        return None;
    }

    let height_id = state_id.with("h");
    if t >= 0.999 {
        let top = ui.cursor().min.y;
        let out = add_body(ui);
        let measured = (ui.cursor().min.y - top).max(0.0);
        if measured > 1.0 {
            ui.ctx().data_mut(|d| d.insert_temp(height_id, measured));
        }
        return Some(out);
    }

    let cached_h = ui.ctx().data(|d| d.get_temp::<f32>(height_id));
    let avail_w = ui.available_width();
    let visible_h = cached_h.map(|h| (h * t).max(1.0)).unwrap_or(1.0);
    let (alloc_rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, visible_h), Sense::hover());

    let child_max = Rect::from_min_size(
        alloc_rect.min,
        egui::vec2(avail_w, cached_h.unwrap_or(1000.0).max(1.0)),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(child_max)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(alloc_rect));
    child.multiply_opacity(t.clamp(0.0, 1.0));

    let out = add_body(&mut child);
    let measured = child.min_rect().height().max(1.0);
    ui.ctx().data_mut(|d| d.insert_temp(height_id, measured));
    Some(out)
}

/// Docked, drag-resizable right sidebar that smoothly slides in and out while preserving the
/// user's dragged width across collapse/expand cycles.
///
/// Uses a distinct transient panel ID while sliding so `egui`'s persistent resizable width state
/// for `id_salt` is never overwritten with intermediate animation widths.
#[allow(clippy::too_many_arguments)]
pub fn blender_side_drawer<R>(
    ctx: &Context,
    id_salt: &str,
    open: bool,
    default_width: f32,
    min_width: f32,
    max_width: f32,
    theme: &ThemePalette,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let base_id = Id::new(("mtk_blender_side_drawer", id_salt));
    let open_t = animate_bool(
        ctx,
        base_id.with("open_t"),
        open,
        DURATION_DRAWER,
        Easing::EaseOutQuint,
    );
    let width_id = base_id.with("remembered_w");
    let remembered_w = ctx
        .data(|d| d.get_temp::<f32>(width_id))
        .unwrap_or(default_width)
        .clamp(min_width, max_width);
    let border_col = rgba_to_opaque_color32(theme.editor_border());

    if open_t <= 0.001 {
        return None;
    }

    if open_t >= 0.999 {
        let panel_resp = egui::SidePanel::right(base_id.with("panel"))
            .frame(side_panel_frame(theme))
            .resizable(true)
            .default_width(remembered_w)
            .width_range(min_width..=max_width)
            .show_separator_line(true)
            .show(ctx, add_contents);
        let rect = panel_resp.response.rect;
        let clamped_w = rect.width().clamp(min_width, max_width);
        ctx.data_mut(|d| d.insert_temp(width_id, clamped_w));
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            base_id.with("seam"),
        ))
        .line_segment(
            [rect.left_top(), rect.left_bottom()],
            Stroke::new(1.0_f32, border_col),
        );
        return Some(panel_resp.inner);
    }

    let cur_w = (remembered_w * open_t).max(1.0);
    let slide_id = format!("{id_salt}_anim_slide");
    let panel_resp = egui::SidePanel::right(slide_id)
        .frame(side_panel_frame(theme))
        .resizable(false)
        .exact_width(cur_w)
        .show_separator_line(false)
        .show(ctx, |ui| {
            let panel_rect = ui.max_rect();
            let content_rect = Rect::from_min_size(
                panel_rect.min,
                egui::vec2(remembered_w, panel_rect.height()),
            );
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(content_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(ui.clip_rect().intersect(panel_rect));
            child.multiply_opacity(open_t.sqrt().clamp(0.0, 1.0));
            add_contents(&mut child)
        });
    let rect = panel_resp.response.rect;
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        base_id.with("seam_anim"),
    ))
    .line_segment(
        [rect.left_top(), rect.left_bottom()],
        Stroke::new(1.0_f32, scale_alpha(border_col, open_t)),
    );
    Some(panel_resp.inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step_ctx(ctx: &Context, time: f64, f: impl FnMut(&Context)) {
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let _ = ctx.run(input, f);
    }

    #[test]
    fn easing_curves_clamp_and_stay_monotonic() {
        for easing in [
            Easing::Linear,
            Easing::EaseOutCubic,
            Easing::EaseInOutCubic,
            Easing::EaseOutQuint,
        ] {
            assert_eq!(easing.eval(-0.5), 0.0);
            assert_eq!(easing.eval(0.0), 0.0);
            assert_eq!(easing.eval(1.0), 1.0);
            assert_eq!(easing.eval(1.5), 1.0);

            let mut prev = 0.0;
            for step in 1..=20 {
                let v = easing.eval(step as f32 / 20.0);
                assert!(v >= prev && v <= 1.0);
                prev = v;
            }
        }
        assert!(Easing::EaseOutCubic.eval(0.5) > 0.5);
        assert!(Easing::EaseOutQuint.eval(0.5) > Easing::EaseOutCubic.eval(0.5));
        assert!((Easing::EaseInOutCubic.eval(0.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn color_helpers_interpolate_and_scale_alpha() {
        let a = Color32::from_rgba_unmultiplied(0, 100, 200, 200);
        let b = Color32::from_rgba_unmultiplied(100, 200, 0, 100);
        let mid = lerp_color32(a, b, 0.5);
        assert_eq!(mid, Color32::from_rgba_unmultiplied(50, 150, 100, 150));
        assert_eq!(lerp_color32(a, b, -1.0), a);
        assert_eq!(lerp_color32(a, b, 2.0), b);

        assert_eq!(scale_alpha(a, 0.5).a(), 100);
        assert_eq!(scale_alpha(a, 0.0).a(), 0);
        assert_eq!(scale_alpha(a, 2.0).a(), 200);
    }

    #[test]
    fn animate_bool_initializes_settled_advances_and_reverses_mid_flight() {
        let ctx = Context::default();
        let id = Id::new("test_anim_bool");
        let mut out = 0.0;

        // Frame 0 initializes directly at target (false -> 0.0).
        step_ctx(&ctx, 0.0, |c| {
            out = animate_bool(c, id, false, 0.10, Easing::Linear);
        });
        assert_eq!(out, 0.0);

        // Toggle on at t=0.04s -> retargets starting at 0.0.
        step_ctx(&ctx, 0.04, |c| {
            out = animate_bool(c, id, true, 0.10, Easing::Linear);
        });
        assert_eq!(out, 0.0);

        // Advance 0.04s -> 40% complete.
        step_ctx(&ctx, 0.08, |c| {
            out = animate_bool(c, id, true, 0.10, Easing::Linear);
        });
        assert!((out - 0.4).abs() < 1e-4);

        // Reverse mid-flight -> retargets smoothly from 0.4 back toward 0.0 without jumping.
        step_ctx(&ctx, 0.10, |c| {
            out = animate_bool(c, id, false, 0.10, Easing::Linear);
        });
        assert!((out - 0.4).abs() < 1e-4);

        // Advance in 0.04s chunks (below 0.05s dt clamp) until settled at 0.0.
        for t in [0.14, 0.18, 0.22] {
            step_ctx(&ctx, t, |c| {
                out = animate_bool(c, id, false, 0.10, Easing::Linear);
            });
        }
        assert_eq!(out, 0.0);
    }

    #[test]
    fn animate_color32_initializes_settled_and_interpolates() {
        let ctx = Context::default();
        let id = Id::new("test_anim_color");
        let c0 = Color32::from_rgba_unmultiplied(0, 0, 0, 200);
        let c1 = Color32::from_rgba_unmultiplied(200, 100, 50, 100);
        let mut out = c0;

        step_ctx(&ctx, 0.0, |c| {
            out = animate_color32(c, id, c0, 0.10);
        });
        assert_eq!(out, c0);

        step_ctx(&ctx, 0.02, |c| {
            out = animate_color32(c, id, c1, 0.10);
        });
        step_ctx(&ctx, 0.07, |c| {
            out = animate_color32(c, id, c1, 0.10);
        });
        assert!(out.r() > c0.r() && out.r() < c1.r());
        assert!(out.a() < c0.a() && out.a() > c1.a());

        step_ctx(&ctx, 0.12, |c| {
            out = animate_color32(c, id, c1, 0.10);
        });
        step_ctx(&ctx, 0.17, |c| {
            out = animate_color32(c, id, c1, 0.10);
        });
        assert_eq!(out, c1);
    }
}
