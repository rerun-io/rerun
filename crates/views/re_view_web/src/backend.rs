//! Which backend shows the pages, and the [`Runtime`] that it needs.

use egui_webview::Runtime;

// TODO(rerun-io/egui_crates#262): use `egui_webview::DefaultBackend` instead.
/// What shows the pages of the web views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebBackendKind {
    /// An `<iframe>`, on the web.
    IFrame,

    /// CEF (Chromium), which the view offers to download when it is missing.
    Cef,

    /// The webview of the system (`WKWebView`), on macOS.
    System,
}

/// The backend that `egui_webview` picks for this build, unless [`WEB_BACKEND_ENV_VAR`] is set.
///
/// This must match how `egui_webview` picks its backend, given the features we turn on.
const DEFAULT_WEB_BACKEND: WebBackendKind = if cfg!(target_arch = "wasm32") {
    WebBackendKind::IFrame
} else if cfg!(target_os = "macos") {
    WebBackendKind::System
} else {
    WebBackendKind::Cef
};

/// Set to `cef` to make `egui_webview` show pages with CEF, also where the system has a webview.
const WEB_BACKEND_ENV_VAR: &str = "EGUI_WEBVIEW_BACKEND";

/// The backend that shows the pages of the web views.
///
/// It reads [`WEB_BACKEND_ENV_VAR`] on every call, like `egui_webview` does.
pub fn web_backend() -> WebBackendKind {
    if std::env::var(WEB_BACKEND_ENV_VAR).is_ok_and(|name| name == "cef") {
        WebBackendKind::Cef
    } else {
        DEFAULT_WEB_BACKEND
    }
}

/// Creates the [`Runtime`] of the web views.
///
/// Where CEF is the backend, it is looked for in `cef_dir`, and the views offer to download it there.
/// CEF also runs `main` in its helper processes, which must get the same `cef_dir`.
/// In such a process, this runs the helper and then exits the process.
#[cfg_attr(
    target_arch = "wasm32",
    expect(clippy::needless_pass_by_value, reason = "the web has no CEF")
)]
pub fn runtime(cef_dir: Option<std::path::PathBuf>) -> Runtime {
    cfg_select! {
        target_arch = "wasm32" => {
            _ = cef_dir;
            Runtime::new()
        }
        _ => {
            Runtime::with_cef_options(egui_webview::CefInitOptions {
                cef_dir,
                ..Default::default()
            })
        }
    }
}
