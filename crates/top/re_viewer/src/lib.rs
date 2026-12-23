//! Rerun Viewer GUI.
//!
//! This crate contains all the GUI code for the Rerun Viewer,
//! including all 2D and 3D visualization code.
//!
//! # Failure handling overview
//!
//! ## High-level
//!
//! Errors that affect the Viewer broadly, either user error or general issues,
//! are reported via [`re_log`] (i.e. [`re_log::error!`] / [`re_log::warn!`]).
//! These are not scoped to a specific view or entity and are often intermittent.
//! They are shown in the notification panel.
//!
//! ## Per-visualizer-type in a view ([`re_viewer_context::VisualizerTypeReport::OverallError`])
//!
//! A specific visualizer type fails entirely for a view.
//! Rare and almost always a Viewer bug.
//!
//! ## Per-instruction (per entity × visualizer × view) ([`re_viewer_context::VisualizerInstructionReport`])
//!
//! The most common failure mode: something goes wrong for a specific entity being
//! processed by a specific visualizer in a specific view.
//! Collected in [`re_viewer_context::VisualizerTypeReport::PerInstructionReport`].
//!
//! See [`re_viewer_context::VisualizerInstructionReport`] for how these break down further.
//!
//! # Feature flags
#![doc = document_features::document_features!()]
//!

mod app;
mod app_blueprint;
mod app_state;
mod audio_output;
mod background_tasks;
mod catalog_handle;
mod command_catalog;
mod command_palette;
mod default_views;
mod docker_detection;
pub mod env_vars;
pub mod event;
mod external_memory;
mod history;
mod konami;
mod latency_tracker;
mod loading_errors;
#[cfg(target_os = "macos")]
mod macos_window_color_space;
#[cfg(target_os = "macos")]
mod native_menu;
mod navigation;
mod prefetch_chunks;
mod registrations_in_flight;
mod saving;
mod screen_highlight;
mod screenshotter;
mod server_connections;
mod startup_options;
mod store_states;
mod texture_readback;
mod ui;
mod version_check;
mod viewer_log;
mod viewer_url_description;

#[cfg(feature = "analytics")]
mod viewer_analytics;

#[cfg(feature = "testing")]
#[cfg(not(target_arch = "wasm32"))]
pub mod viewer_test_utils;

pub mod internal_catalog;

#[cfg(not(target_arch = "wasm32"))]
mod loading;

/// Auto-generated blueprint-related types.
///
/// They all implement the [`re_types_core::Component`] trait.
///
/// Unstable. Used for the ongoing blueprint experimentations.
pub mod blueprint;

pub use app::{App, AppCore};
pub(crate) use app_state::AppState;
pub use event::{SelectionChangeItem, ViewerEvent, ViewerEventKind};
pub use external_memory::ExternalMemoryUser;
pub use re_async::AsyncRuntimeHandle;
pub use re_capabilities::MainThreadToken;
pub use re_sdk_types::reflection::{ViewApplicability, ViewReflection};
pub use re_viewer_context::{
    CommandReceiver, CommandSender, SystemCommand, SystemCommandSender, command_channel,
};
pub use startup_options::{LoginOptions, StartupOptions};
pub use ui::about_rerun_ui;
pub(crate) use ui::dev_panel;

pub mod external {
    pub use re_chunk::external::*;
    pub use re_chunk_store::external::*;
    pub use re_viewer_context::external::*;
    pub use re_viewport::external::*;
    pub use {
        eframe, egui, parking_lot, re_chunk, re_chunk_store, re_data_ui, re_entity_db, re_log,
        re_log_channel, re_log_types, re_memory, re_renderer, re_sdk_types, re_ui, re_view,
        re_view_spatial, re_viewer_context, re_viewport, re_viewport_blueprint,
    };
}

/// Whether a [`WebViewRuntime`] is alive in this process.
static WEB_VIEW_RUNTIME_IS_ALIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Keeps the runtime of the web view alive.
#[must_use = "keep the runtime until the viewer has exited"]
pub struct WebViewRuntime {
    _runtime: re_view_web::Runtime,
}

impl Drop for WebViewRuntime {
    fn drop(&mut self) {
        WEB_VIEW_RUNTIME_IS_ALIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl WebViewRuntime {
    /// Whether a [`WebViewRuntime`] is alive.
    ///
    /// Always `true` on the web, where the browser shows the pages without one.
    pub fn is_alive() -> bool {
        cfg!(target_arch = "wasm32")
            || WEB_VIEW_RUNTIME_IS_ALIVE.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Initializes the web view.
    ///
    /// Call it early in `main`, after logging is set up but before parsing any arguments, and
    /// keep the runtime until the viewer has exited.
    /// A native backend can run helper processes from this executable: in such a process this
    /// runs the helper and then exits the process.
    #[expect(clippy::new_without_default, reason = "creating it has side effects")]
    pub fn new() -> Self {
        re_tracing::profile_function!();
        WEB_VIEW_RUNTIME_IS_ALIVE.store(true, std::sync::atomic::Ordering::SeqCst);
        Self {
            _runtime: re_view_web::runtime(
                std::env::var_os(crate::env_vars::RERUN_CEF_PATH)
                    .filter(|path| !path.is_empty())
                    .map(std::path::PathBuf::from)
                    .or_else(|| {
                        re_viewer_context::AppOptions::default_cache_directory()
                            .map(|dir| dir.join("cef"))
                    }),
            ),
        }
    }
}

// ----------------------------------------------------------------------------
// When compiling for native:

#[cfg(not(target_arch = "wasm32"))]
pub mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::run_native_app;

#[cfg(not(target_arch = "wasm32"))]
pub mod headless;
#[cfg(not(target_arch = "wasm32"))]
pub use headless::run_headless_app;

#[cfg(not(target_arch = "wasm32"))]
mod viewer_control_service;
#[cfg(not(target_arch = "wasm32"))]
pub use viewer_control_service::ViewerControlHandler;

// ----------------------------------------------------------------------------
// When compiling for web:

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
mod web_tools;

#[cfg(target_arch = "wasm32")]
mod web_history;

// ---------------------------------------------------------------------------

/// Where is this App running in?
/// Used for analytics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEnvironment {
    /// Created from the Rerun C SDK.
    CSdk,

    /// Created from the Rerun Python SDK.
    PythonSdk(re_log_msg::PythonVersion),

    /// Created from the Rerun Rust SDK.
    RustSdk,

    /// Running the Rust `rerun` binary from the CLI.
    RerunCli {
        rustc_version: String,
        llvm_version: String,
    },

    /// We are a web-viewer running in a browser as Wasm.
    Web {
        /// The URL of the page, or `None` if it could not be parsed.
        url: Option<url::Url>,
    },

    /// Some custom application wrapping `re_viewer`.
    Custom(String),

    /// Running as part of a test.
    Test,
}

impl AppEnvironment {
    pub fn from_store_source(source: &re_log_msg::StoreSource) -> Self {
        use re_log_msg::StoreSource;
        match source {
            StoreSource::CSdk => Self::CSdk,

            StoreSource::PythonSdk(python_version) => Self::PythonSdk(python_version.clone()),

            StoreSource::RustSdk => Self::RustSdk,

            StoreSource::File { .. }
            | StoreSource::Unknown
            | StoreSource::Viewer
            | StoreSource::Other(_) => {
                // We should not really get here

                #[cfg(debug_assertions)]
                re_log::warn_once!("Asked to create an AppEnvironment from {source:?}");

                Self::RustSdk
            }
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::CSdk => "c_sdk",
            Self::PythonSdk(_) => "python_sdk",
            Self::RustSdk => "rust_sdk",
            Self::RerunCli { .. } => "rerun_cli",
            Self::Web { .. } => "web_viewer",
            Self::Custom(_) => "custom",
            Self::Test => "test",
        }
    }

    pub fn url(&self) -> Option<&url::Url> {
        match self {
            Self::Web { url } => url.as_ref(),
            _ => None,
        }
    }

    pub fn is_test(&self) -> bool {
        matches!(self, Self::Test)
    }
}

// ---------------------------------------------------------------------------

pub(crate) fn wgpu_options(
    force_wgpu_backend: Option<wgpu::Backend>,
) -> egui_wgpu::WgpuConfiguration {
    re_tracing::profile_function!();

    let instance_descriptor = re_renderer::device_caps::instance_descriptor(force_wgpu_backend);

    let mut config = egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(egui_wgpu::WgpuSetupCreateNew {
            instance_descriptor,

            // Set below, once the backends are final.
            native_adapter_selector: None,
            device_descriptor: std::sync::Arc::new(|adapter| {
                re_renderer::device_caps::DeviceCaps::from_adapter_without_validation(adapter)
                    .device_descriptor()
            }),

            ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
        }),

        surface: egui_wgpu::SurfaceConfig {
            // Explicitly stick with wgpu's latency default which is more optimized for high throughput than
            // what egui may have in mind.
            desired_maximum_frame_latency: None,

            ..egui_wgpu::SurfaceConfig::HIGH_THROUGHPUT
        },

        ..Default::default()
    };

    #[cfg(target_os = "windows")]
    draw_over_web_views(&mut config);

    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        // The selector names the backends it looked through when it finds no adapter.
        let backends = setup.instance_descriptor.backends;

        // TODO(#8475): Add the ability to pick adapter by name.
        // (user may e.g. request "nvidia" or "intel" and it should just work!)
        // Should ideally produce structured reasoning of why which one was picked in the process.
        setup.native_adapter_selector = Some(std::sync::Arc::new(move |adapters, surface| {
            re_renderer::device_caps::select_adapter(adapters, backends, surface)
                // relint: allow(map_err_to_string): `egui_wgpu`'s adapter selector returns `Result<_, String>`
                .map_err(|err| err.to_string())
        }));
    }

    config
}

/// Makes egui draw over the `WebView2` pages of the web views, so that menus, tooltips and
/// modals show over them.
///
/// egui then presents into a `DirectComposition` visual above the pages. That needs:
/// * DX12. So the configuration is left alone when the backends don't include it
///   (e.g. `--renderer vulkan`). Web views still work then: `egui_webview` puts the pages above
///   egui and cuts egui's windows and popups out of them, without their shadows.
///   It also narrows the instance to DX12, so these builds don't fall back to Vulkan or GL.
///   On Windows 10 and later there's always a DX12 adapter: WARP, if nothing else.
/// * `WebView2` pages. With `EGUI_WEBVIEW_BACKEND=cef` CEF draws them inside egui instead.
/// * A transparent window, which `re_ui::viewport_with_window_chrome` makes on Windows.
///
/// Headless runs get the DX12-only instance too, though they have no window to present in.
#[cfg(target_os = "windows")]
fn draw_over_web_views(config: &mut egui_wgpu::WgpuConfiguration) {
    let egui_wgpu::WgpuSetup::CreateNew(setup) = &config.wgpu_setup else {
        return;
    };
    let uses_webview2 = re_view_web::WebBackend::current() == re_view_web::WebBackend::Platform;
    if uses_webview2
        && setup
            .instance_descriptor
            .backends
            .contains(wgpu::Backends::DX12)
    {
        re_view_web::apply_wgpu_configuration(config);
    }
}

/// Customize eframe and egui to suit the rerun viewer.
pub fn customize_eframe_and_setup_renderer(
    cc: &eframe::CreationContext<'_>,
) -> Result<(), re_renderer::RenderContextError> {
    re_tracing::profile_function!();

    #[cfg(target_os = "macos")]
    macos_window_color_space::pin_to_srgb(cc);

    if let Some(render_state) = &cc.wgpu_render_state {
        use re_renderer::RenderContext;

        // Put the renderer into paint callback resources, so we have access to the renderer
        // when we need to process egui draw callbacks.
        let paint_callback_resources = &mut render_state.renderer.write().callback_resources;
        let render_ctx = RenderContext::new(
            &render_state.adapter,
            render_state.device.clone(),
            render_state.queue.clone(),
            render_state.target_format,
            re_renderer::RenderConfig::best_for_device_caps,
        )?;
        paint_callback_resources.insert(render_ctx);
    }

    re_ui::apply_style_and_install_loaders(&cc.egui_ctx);

    // Any glyph we cannot render is a bug, so make tests fail loudly instead of drawing tofu.
    if cfg!(feature = "testing") {
        cc.egui_ctx
            .set_missing_glyph_policy(egui::MissingGlyphPolicy::Panic);
    }

    Ok(())
}

// ---------------------------------------------------------------------------

/// Reset the viewer state as stored on disk and local storage,
/// keeping only the analytics state.
#[allow(clippy::allow_attributes, clippy::unnecessary_wraps)] // wasm only
pub fn reset_viewer_persistence() -> anyhow::Result<()> {
    cfg_select! {
        target_arch = "wasm32" => {
            // TODO(emilk): eframe should have an API for this.
            if let Some(storage) = web_sys::window()
                .and_then(|w| w.local_storage().ok())
                .flatten()
            {
                storage.delete("egui_memory_ron").ok();
                storage.delete(eframe::APP_KEY).ok();
            }

            // TODO(#2579): implement web-storage for blueprints as well, and clear it here
        }
        _ => {
            let Some(data_dir) = eframe::storage_dir(native::APP_ID) else {
                anyhow::bail!("Failed to figure out where Rerun stores its data.")
            };

            if data_dir.exists() {
                if let Err(err) = clear_dir_except(&data_dir, KEPT_ON_RESET) {
                    anyhow::bail!("Failed to clear {data_dir:?}: {err}");
                }
                re_log::info!("Cleared {data_dir:?}.");
            } else {
                re_log::info!("Rerun state was already cleared.");
            }

            // Clear the default cache directory if it exists
            //TODO(#8064): should clear the _actual_ cache directory, not the default one
            if let Some(cache_dir) = re_viewer_context::AppOptions::default_cache_directory() {
                if let Err(err) = std::fs::remove_dir_all(&cache_dir) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        anyhow::bail!("Failed to remove {cache_dir:?}: {err}");
                    }
                } else {
                    re_log::info!("Cleared {cache_dir:?}.");
                }
            }
        }
    }

    Ok(())
}

/// Entries in the viewer’s data directory that a reset keeps.
///
/// `analytics.json` identifies users over time. `servers.json` is the Rerun DB server list that the
/// `rerun` CLI and `rerun mcp` share, which on macOS is in this same directory. The catalog’s
/// default storage contains user recordings, not viewer state.
#[cfg(not(target_arch = "wasm32"))]
const KEPT_ON_RESET: &[&str] = &["analytics.json", "default_storage", "servers.json"];

/// Remove everything in `dir` except the entries named in `keep`.
#[cfg(not(target_arch = "wasm32"))]
fn clear_dir_except(dir: &std::path::Path, keep: &[&str]) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if keep.iter().any(|name| entry.file_name() == *name) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Hook into [`re_log`] to receive copies of text log messages on a channel,
/// which we will then show in the notification panel.
pub fn register_text_log_receiver() -> crossbeam::channel::Receiver<re_log::LogMsg> {
    re_log::add_log_msg_receiver(re_log::LevelFilter::INFO)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod reset_tests {
    #[test]
    fn a_reset_keeps_analytics_and_the_server_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        for name in ["analytics.json", "servers.json", "app.ron"] {
            std::fs::write(dir.path().join(name), name).expect("write");
        }
        std::fs::create_dir(dir.path().join("blueprints")).expect("create dir");

        super::clear_dir_except(dir.path(), super::KEPT_ON_RESET).expect("clear");

        let mut left: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["analytics.json", "servers.json"]);
    }
}
