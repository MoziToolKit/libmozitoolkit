//! System CJK fallback font registration for `egui`.

use std::path::Path;
use std::sync::{Arc, OnceLock};

static CJK_FONT_DATA: OnceLock<Option<Arc<egui::FontData>>> = OnceLock::new();

fn load_system_cjk_font_once() -> Option<Arc<egui::FontData>> {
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
                return Some(Arc::new(egui::FontData::from_owned(bytes)));
            }
        }
    }
    None
}

/// Registers a system CJK fallback font so Chinese UI renders cleanly without bundling megabytes of TTFs.
/// Font bytes are loaded from disk at most once per process and shared across all windows via `Arc`.
pub fn install_cjk_fallback_font(ctx: &egui::Context) {
    let Some(font_data) = CJK_FONT_DATA.get_or_init(load_system_cjk_font_once) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("system_cjk".to_owned(), Arc::clone(font_data));
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        prop.push("system_cjk".to_owned());
    }
    if let Some(mono) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        mono.push("system_cjk".to_owned());
    }
    ctx.set_fonts(fonts);
}
