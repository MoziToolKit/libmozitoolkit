//! egui UI composition, Blender theme application, CJK font fallback, and user action dispatch.

pub mod hud;
pub mod i18n;
pub mod status_bar;
pub mod theme;

use std::path::Path;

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

/// Attempts to register a system CJK fallback font so Chinese UI renders cleanly without bundling megabytes of TTFs.
pub fn install_cjk_fallback_font(ctx: &egui::Context) {
    const CANDIDATES: &[&str] = &[
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\simhei.ttf",
    ];

    for path in CANDIDATES {
        let p = Path::new(path);
        if p.is_file() {
            if let Ok(bytes) = std::fs::read(p) {
                let mut fonts = egui::FontDefinitions::default();
                fonts.font_data.insert(
                    "system_cjk".to_owned(),
                    std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                );
                if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                    prop.push("system_cjk".to_owned());
                }
                if let Some(mono) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                    mono.push("system_cjk".to_owned());
                }
                ctx.set_fonts(fonts);
                return;
            }
        }
    }
}
