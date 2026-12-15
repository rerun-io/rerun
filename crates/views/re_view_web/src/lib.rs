//! Rerun Web View
//!
//! Shows a web page, loaded from a URL or given as raw HTML in the blueprint.
//! On the web it shows the page in an `<iframe>`, and on macOS and Windows in the webview of the
//! system (`WKWebView`, `WebView2`).
//! On Linux it uses CEF (Chromium), which the view offers to download when it is missing.
//! `EGUI_WEBVIEW_BACKEND=cef` makes it use CEF on macOS and Windows too.
//!
//! Create a [`Runtime`] with [`runtime`] early in `main`.

mod backend;
mod bridge;
mod trust_ui;
mod view_class;

cfg_select! {
    target_arch = "wasm32" => {
        /// The web has no CEF, so it never shows a CEF install UI.
        fn cef_install_ui(_ui: &mut egui::Ui) -> bool {
            false
        }
    }
    _ => {
        mod cef_install_ui;
        use cef_install_ui::cef_install_ui;
    }
}

pub use backend::runtime;
pub use view_class::WebView;

pub use egui_webview::{Runtime, WebBackend, WebViews, is_supported};

/// Makes egui draw over the `WebView2` pages: egui presents into a `DirectComposition` visual
/// above them, which needs wgpu's DX12 backend and a transparent window.
#[cfg(target_os = "windows")]
pub use egui_webview::platform::win32::apply_wgpu_configuration;
