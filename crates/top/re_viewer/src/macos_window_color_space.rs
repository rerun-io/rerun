//! Pin the viewer window's color space on macOS.

#![expect(unsafe_code)] // Reaching the NSWindow from winit's raw NSView pointer requires Objective-C interop.

use objc2_app_kit::{NSColorSpace, NSView};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

/// Pin the viewer window's color space to sRGB, so macOS color-matches its contents the same way on every display.
///
/// By default a window follows the color space of the screen it is on, and wgpu leaves the Metal layer's
/// color space unset. On a laptop with external monitors, a window that is open while the displays reconnect
/// (waking up at a desk, the lid opening or closing) can then end up flickering on every redraw, alternating
/// between two color renditions. The flicker lasts until the window is dragged to a display with a different
/// color profile (e.g. the built-in one) and back.
///
/// egui renders sRGB, so this is also the correct color space for the contents: colors now look the same on
/// every display, instead of being shown unmanaged in each display's own color space.
pub fn pin_to_srgb(cc: &eframe::CreationContext<'_>) {
    let Ok(handle) = cc.window_handle() else {
        re_log::debug!("No window handle; leaving the window color space alone");
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };

    // SAFETY: winit hands out a pointer to the window's content `NSView`, which lives as long as the window,
    // and eframe creates the app (and so calls this) on the main thread.
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };

    let Some(window) = view.window() else {
        re_log::debug!("The NSView has no window yet; leaving the window color space alone");
        return;
    };
    window.setColorSpace(Some(&NSColorSpace::sRGBColorSpace()));
    re_log::debug!("Pinned the window color space to sRGB");
}
