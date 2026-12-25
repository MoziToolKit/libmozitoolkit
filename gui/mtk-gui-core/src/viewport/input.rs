//! Shared 3D viewport navigation input helpers (Blender-aligned wheel normalization & UI hit-testing).

use winit::event::MouseScrollDelta;

/// Active camera navigation drag mode in a 3D viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDragMode {
    None,
    Orbit,
    Pan,
    Zoom,
    Fly,
}

/// Returns whether physical pixel coordinate `cursor_px` falls inside the central 3D viewport rect
/// (expressed in `egui` logical points via `pixels_per_point`).
#[inline]
pub fn is_point_in_viewport(
    cursor_px: (f32, f32),
    pixels_per_point: f32,
    viewport_rect: egui::Rect,
) -> bool {
    if !viewport_rect.is_positive() {
        return true;
    }
    let ppp = pixels_per_point.max(1.0);
    let pt = egui::pos2(cursor_px.0 / ppp, cursor_px.1 / ppp);
    viewport_rect.contains(pt)
}

/// Returns whether a viewport LMB press is allowed to start a Gizmo drag or creation gesture.
/// Blocked whenever a camera navigation drag is active or `Shift` (pan modifier) is held.
#[inline]
pub fn can_begin_lmb_viewport_action(nav_drag: NavDragMode, shift_held: bool) -> bool {
    nav_drag == NavDragMode::None && !shift_held
}

/// Normalizes a `winit` mouse-wheel / trackpad scroll event into consistent Blender zoom steps
/// (matching `GHOST_SystemCocoa.mm` + `view3d_navigate_view_zoom.cc`).
pub fn normalize_wheel_steps(
    delta: MouseScrollDelta,
    scale_factor: f32,
    shift_held: bool,
) -> Option<f32> {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => {
            // Blender `GHOST_SystemCocoa.mm` parity:
            // 1. On macOS, AppKit remaps Shift + vertical wheel into horizontal deltaX; map back.
            // 2. macOS injects non-linear scroll-wheel acceleration into `scrollingDeltaY`
            //    (0.1 on slow clicks up to 20+ on fast flicks). Normalize each discrete wheel
            //    event to a deterministic ±1.0 notch step (`event.deltaY > 0.0 ? 1 : -1`).
            let raw = if y.abs() > 1e-6 {
                y
            } else if shift_held && x.abs() > 1e-6 {
                x
            } else {
                return None;
            };
            Some(raw.signum())
        }
        MouseScrollDelta::PixelDelta(p) => {
            let scale = scale_factor.max(1.0);
            let raw_logical = if p.y.abs() > 1e-6 {
                (p.y as f32) / scale
            } else if shift_held && p.x.abs() > 1e-6 {
                (p.x as f32) / scale
            } else {
                return None;
            };
            // Smooth proportional zoom for trackpads / Magic Mouse / smooth-scroll drivers:
            // 60 logical px == 1 Blender notch (1.2x), clamped per event against velocity spikes.
            let steps = (raw_logical / 60.0).clamp(-1.5, 1.5);
            (steps.abs() > 1e-4).then_some(steps)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;

    #[test]
    fn shift_and_active_nav_block_accidental_lmb_actions() {
        assert!(can_begin_lmb_viewport_action(NavDragMode::None, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::None, true));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Pan, true));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Pan, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Orbit, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Zoom, false));
        assert!(!can_begin_lmb_viewport_action(NavDragMode::Fly, false));
    }

    #[test]
    fn viewport_hit_test_separates_3d_canvas_from_docked_ui_panels() {
        // 1360x860 logical window with 34pt top bar, 26pt status bar, and 268pt right side panel.
        let vp = egui::Rect::from_min_max(egui::pos2(0.0, 34.0), egui::pos2(1092.0, 834.0));
        // Retina 2x with 1.25x Blender ui_scale => pixels_per_point = 2.5
        let ppp = 2.5;
        // Center of 3D canvas: (500, 400) pt -> (1250, 1000) px
        assert!(is_point_in_viewport((1250.0, 1000.0), ppp, vp));
        // Inside right side panel: (1150, 400) pt -> (2875, 1000) px
        assert!(!is_point_in_viewport((2875.0, 1000.0), ppp, vp));
        // Inside top bar: (500, 20) pt -> (1250, 50) px
        assert!(!is_point_in_viewport((1250.0, 50.0), ppp, vp));
        // Inside bottom status bar: (500, 850) pt -> (1250, 2125) px
        assert!(!is_point_in_viewport((1250.0, 2125.0), ppp, vp));
    }

    #[test]
    fn macos_accelerated_line_deltas_normalize_to_fixed_blender_steps() {
        // Slow macOS mouse click (0.1) and fast accelerated flick (18.5) must both yield 1.0 step.
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, 0.1), 2.0, false),
            Some(1.0)
        );
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, 18.5), 2.0, false),
            Some(1.0)
        );
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, -12.0), 2.0, false),
            Some(-1.0)
        );
        // Zero delta produces None.
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.0, 0.0), 2.0, false),
            None
        );
        // macOS Shift+vertical scroll remapped to horizontal deltaX is recovered when Shift is held.
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.4, 0.0), 2.0, true),
            Some(1.0)
        );
        assert_eq!(
            normalize_wheel_steps(MouseScrollDelta::LineDelta(0.4, 0.0), 2.0, false),
            None
        );
    }

    #[test]
    fn pixel_delta_trackpad_scroll_scales_by_dpi_and_clamps() {
        // 120 physical px at 2x Retina = 60 logical px = 1.0 step.
        let s = normalize_wheel_steps(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 120.0)),
            2.0,
            false,
        )
        .expect("non-zero pixel delta");
        assert!((s - 1.0).abs() < 1e-4);

        // Extreme burst is clamped to 1.5 steps.
        let clamped = normalize_wheel_steps(
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, 5000.0)),
            1.0,
            false,
        )
        .expect("clamped pixel delta");
        assert!((clamped - 1.5).abs() < 1e-4);
    }
}
