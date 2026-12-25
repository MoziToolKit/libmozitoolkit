//! egui UI composition and user action dispatch for `mtk-gui selector`.

pub mod hud;
pub mod status_bar;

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

/// Draws the entire egui overlay (top bar, side inspector, bottom status bar) and returns any action.
pub fn draw_ui(
    ctx: &egui::Context,
    state: &mut SelectorState,
    camera: &SelectorCamera,
) -> UiAction {
    let mut action = hud::draw_top_bar(ctx, state);
    let side_action = hud::draw_side_panel(ctx, state);
    if side_action != UiAction::None {
        action = side_action;
    }
    status_bar::draw_status_bar(ctx, state, camera);
    action
}
