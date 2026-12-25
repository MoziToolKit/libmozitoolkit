//! Embedded native application & window icons for `mtk-gui`.
//!
//! - **macOS**: Embeds an Apple HIG continuous-corner squircle PNG (`824×824` body inside a
//!   `1024×1024` grid with standard Dock padding, drop shadow, and hairline bevel, rendered at
//!   `512×512`) and registers it on `NSApplication` so the Dock and Cmd+Tab switcher show the
//!   native MTK icon.
//! - **Windows**: Embeds a `256×256` desktop PNG and binds it to both `with_window_icon` and
//!   `with_taskbar_icon` (`WM_SETICON` small + big icons).
//! - **Linux (X11/Wayland)**: Embeds the `256×256` desktop PNG and binds it via `with_window_icon`
//!   (`_NET_WM_ICON`).

use winit::window::WindowAttributes;

#[cfg(any(target_os = "macos", test))]
const ICON_MACOS_PNG: &[u8] = include_bytes!("../assets/icon_macos.png");

#[cfg(any(not(target_os = "macos"), test))]
const ICON_DESKTOP_PNG: &[u8] = include_bytes!("../assets/icon_desktop.png");

/// Sets the macOS Dock & App Switcher icon via `NSApplication::setApplicationIconImage`.
/// No-op on Windows and Linux.
#[cfg(target_os = "macos")]
pub fn install_macos_dock_icon() {
    use objc2::ClassType;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(ICON_MACOS_PNG);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `app` is the main-thread `NSApplication` singleton and `image` is a valid `NSImage`.
    unsafe {
        app.setApplicationIconImage(Some(&image));
    }
}

/// No-op on non-macOS targets (icons are applied per-window via [`apply_window_icon`]).
#[cfg(not(target_os = "macos"))]
pub fn install_macos_dock_icon() {}

#[cfg(any(not(target_os = "macos"), test))]
fn decode_png_to_winit_icon(png_bytes: &[u8]) -> Option<winit::window::Icon> {
    let img = image::load_from_memory_with_format(png_bytes, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    winit::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// Attaches the embedded window & taskbar icon on Windows and Linux.
#[cfg(not(target_os = "macos"))]
pub fn apply_window_icon(mut attrs: WindowAttributes) -> WindowAttributes {
    if let Some(icon) = decode_png_to_winit_icon(ICON_DESKTOP_PNG) {
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_taskbar_icon(Some(icon.clone()));
        }
        attrs = attrs.with_window_icon(Some(icon));
    }
    attrs
}

/// On macOS, the Dock & Cmd+Tab icon is installed globally via [`install_macos_dock_icon`].
#[cfg(target_os = "macos")]
pub fn apply_window_icon(attrs: WindowAttributes) -> WindowAttributes {
    attrs
}

/// Restores, raises, and activates `window` so it comes above the host DCC (e.g. Blender).
pub fn bring_window_to_front(window: &winit::window::Window) {
    window.set_minimized(false);
    window.set_visible(true);
    window.focus_window();

    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSApplication;
        use objc2_foundation::MainThreadMarker;

        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_macos_squircle_icon_decodes_with_transparent_hig_padding() {
        let img = image::load_from_memory_with_format(ICON_MACOS_PNG, image::ImageFormat::Png)
            .expect("decode macOS icon PNG")
            .into_rgba8();
        assert_eq!(img.dimensions(), (512, 512));
        // Outer corner must be fully transparent (Apple HIG 100/1024 Dock inset).
        assert_eq!(img.get_pixel(0, 0)[3], 0);
        // Center pixel must be opaque logo geometry.
        assert_eq!(img.get_pixel(256, 256)[3], 255);
    }

    #[test]
    fn embedded_desktop_icon_decodes_to_valid_winit_icon() {
        let icon = decode_png_to_winit_icon(ICON_DESKTOP_PNG);
        assert!(icon.is_some());
    }
}
