//! egui UI composition and user action dispatch for `mtk-gui selector`.
//!
//! Layout order matches Blender's docked region split:
//! 1. Full-width bottom status bar (`TopBottomPanel::bottom`)
//! 2. Full-height resizable/collapsible right sidebar (`SidePanel::right`)
//! 3. Top viewport header bar (`TopBottomPanel::top`), squeezed left of the sidebar
//! 4. Viewport-anchored floating selection pill inside `ctx.available_rect()`

pub mod side_panel;
pub mod status_bar;
pub mod top_bar;
pub mod viewport_hud;

use crate::camera::SelectorCamera;
use crate::state::{SelectorState, ViewMode};

/// High-level action emitted by UI controls for the main event loop to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    None,
    Apply,
    ApplyAndClose,
    Cancel,
    ClearSelection,
    CreatePresetBox,
    FocusBox,
    FocusPlayer(usize),
    FocusSpawn,
    SetViewMode(ViewMode),
    LoadYefira,
    SelectTarget(Option<String>),
    LoadTargetBounds,
    CommitAnchor,
    CancelAnchorEdit,
}

/// Draws the docked Blender-styled UI shell and returns any user-triggered action.
pub fn draw_ui(
    ctx: &egui::Context,
    state: &mut SelectorState,
    camera: &SelectorCamera,
) -> UiAction {
    let mut action = UiAction::None;

    // 1. Bottom status bar spans the full window width.
    let status_vp = status_bar::draw_status_bar(ctx, state, camera);

    // 2. Right sidebar spans from top of window down to status bar, smoothly sliding in/out
    //    while squeezing both the top header bar and the central 3D viewport.
    let side_action = side_panel::draw_side_panel(ctx, state);
    if side_action != UiAction::None {
        action = side_action;
    }

    // 3. Top viewport header bar occupies only the width left of the sidebar.
    let top_action = top_bar::draw_top_bar(ctx, state);
    if top_action != UiAction::None {
        action = top_action;
    }

    // 4. Floating selection/drag status pill and non-blocking loading overlay inside the 3D viewport.
    let viewport_rect = ctx.available_rect();
    viewport_hud::draw_viewport_pill(ctx, state, viewport_rect);
    viewport_hud::draw_loading_overlay(ctx, state, viewport_rect);
    status_bar::draw_unknown_popover(ctx, state, status_vp.unwrap_or(viewport_rect));

    action
}
