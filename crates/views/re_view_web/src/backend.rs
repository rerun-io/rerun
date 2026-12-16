//! The [`Runtime`] that the web views need.

use egui_webview::Runtime;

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
