//! Rerun Web View
//!
//! Shows a web page, loaded from a URL or given as raw HTML in the blueprint.
//! On the web it shows the page in an `<iframe>`, and on macOS in the webview of the system.
//! On Linux and Windows it uses CEF (Chromium), which the view offers to download when it is missing.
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
use backend::{WebBackendKind, web_backend};
pub use view_class::WebView;

pub use egui_webview::{Runtime, WebViews, is_supported};
