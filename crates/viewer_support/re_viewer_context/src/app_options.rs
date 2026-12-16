use re_entity_db::FetchStage;
use re_log_types::TimestampFormat;
use re_memory::MemoryLimit;
use re_video::{DecodeHardwareAcceleration, DecodeSettings};

const MAPBOX_ACCESS_TOKEN_ENV_VAR: &str = "RERUN_MAPBOX_ACCESS_TOKEN";

/// Global options for the viewer.
///
/// When adding or renaming an option, check whether agents may read and change it: see
/// `SECRET_SETTINGS` and `READ_ONLY_SETTINGS` in `re_viewer`'s `app/viewer_control/settings.rs`.
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize, Clone)]
#[serde(default)]
pub struct AppOptions {
    /// Experimental feature flags.
    pub experimental: ExperimentalAppOptions,

    /// Load `.rrd` files through the Viewer's in-process catalog instead of importing them
    /// as a live recording.
    ///
    /// When enabled, opened `.rrd` files are registered with the catalog and surfaced as redap
    /// datasets under an internal server in the recording panel. When disabled, files are imported
    /// directly into the viewer as plain recordings.
    pub use_viewer_catalog: bool,

    /// Warn if the e2e latency exceeds this value.
    pub warn_e2e_latency: f32,

    /// Show top bar diagnostics such as the debug-build warning and performance metrics.
    pub show_metrics: bool,

    /// Show toasts for log messages?
    ///
    /// If false, you can still view them in the notifications panel.
    pub show_notification_toasts: bool,

    /// Check for a newer Rerun version when the Viewer starts.
    pub check_for_updates_on_startup: bool,

    /// Use Rerun's custom window decorations instead of the native OS decorations.
    pub custom_window_decorations: bool,

    /// Move the camera of the selected 3D view with a gamepad.
    pub gamepad_navigation: bool,

    /// Show the welcome screen with the Rerun examples, and its entry in the recordings panel.
    ///
    /// Has no effect if the viewer was started with `hide_welcome_screen`.
    #[serde(
        alias = "include_rerun_examples_button_in_recordings_panel",
        alias = "include_welcome_screen_button_in_recordings_panel"
    )]
    pub enable_welcome_screen: bool,

    /// Switch to a recording as soon as it starts streaming in from an SDK.
    ///
    /// If false, such a recording is only added to the recordings panel while another
    /// recording is being shown.
    pub switch_to_streamed_recordings: bool,

    /// Displays an overlay for debugging picking.
    pub show_picking_debug_overlay: bool,

    /// Inspect the blueprint timeline.
    pub inspect_blueprint_timeline: bool,

    /// Is garbage collection of the blueprint enabled?
    pub blueprint_gc: bool,

    /// What time zone to display timestamps in.
    #[serde(rename = "timestamp_format")]
    pub timestamp_format: TimestampFormat,

    /// Video decoding options.
    pub video: VideoOptions,

    /// Whether per-visualizer instance/element limits are enabled.
    ///
    /// Several visualizers (3D shapes, time series lines, etc.) cap the number of elements
    /// they process to avoid hangs. When disabled, those caps are removed entirely,
    /// which may cause the viewer to become unresponsive with very large data sets.
    pub visualizer_limits_enabled: bool,

    /// Mapbox API key (used to enable Mapbox-based map view backgrounds).
    ///
    /// Can also be set using the `RERUN_MAPBOX_ACCESS_TOKEN` environment variable.
    pub mapbox_access_token: MapboxAccessToken,

    /// When the total process RAM reaches this limit, we GC old data.
    pub memory_limit: MemoryLimit,

    /// Only prefetch chunks up to (and including) this stage.
    ///
    /// Useful for debugging and for users who want to limit how aggressively
    /// we prefetch data ahead of what is strictly needed.
    pub max_fetch_stage: FetchStage,

    /// Path to the directory suitable for storing cache data.
    ///
    /// By cache data, we mean data that is safe to be garbage collected by the OS. Defaults to
    /// to [`directories::ProjectDirs::cache_dir`].
    ///
    /// *NOTE*: subsystems making use of the cache directory should use a unique sub-directory name,
    /// see [`AppOptions::cache_subdirectory`].
    #[cfg(not(target_arch = "wasm32"))]
    pub cache_directory: Option<std::path::PathBuf>,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self::default_with_custom_window_decorations(re_ui::custom_window_decorations_default())
    }
}

impl AppOptions {
    fn default_with_custom_window_decorations(custom_window_decorations: bool) -> Self {
        Self {
            experimental: ExperimentalAppOptions::default(),

            use_viewer_catalog: true,

            warn_e2e_latency: 1.0,

            show_metrics: cfg!(debug_assertions),

            show_notification_toasts: true,

            check_for_updates_on_startup: true,

            custom_window_decorations,

            gamepad_navigation: true,

            enable_welcome_screen: true,

            switch_to_streamed_recordings: true,

            show_picking_debug_overlay: false,

            inspect_blueprint_timeline: false,

            blueprint_gc: true,

            timestamp_format: TimestampFormat::default(),

            video: Default::default(),

            visualizer_limits_enabled: true,

            mapbox_access_token: MapboxAccessToken::default(),

            memory_limit: MemoryLimit::default_for_current_platform(),

            max_fetch_stage: FetchStage::default(),

            #[cfg(not(target_arch = "wasm32"))]
            cache_directory: Self::default_cache_directory(),
        }
    }

    pub fn test() -> Self {
        Self {
            memory_limit: MemoryLimit::UNLIMITED,
            show_metrics: false, // flaky in snapshot tests
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            custom_window_decorations: false,
            video: VideoOptions::test(),

            // Always show the full date so timestamps render as `YYYY-MM-DD HH:MM:SS`
            // regardless of when the test runs. The default `HideDateToday` would
            // silently break snapshots once the calendar day rolls over.
            timestamp_format: TimestampFormat::default()
                .with_date_visibility(re_log_types::DateVisibility::ShowDate),

            // Hide toast notifications by default in tests since they have a show-timeout and can cause flakiness in snapshot tests.
            show_notification_toasts: false,

            // Ensure to not probe the Wayland compositor, because tests run without one.
            ..Self::default_with_custom_window_decorations(false)
        }
    }

    pub fn mapbox_access_token(&self) -> Option<MapboxAccessToken> {
        if self.mapbox_access_token.is_empty() {
            std::env::var(MAPBOX_ACCESS_TOKEN_ENV_VAR)
                .ok()
                .map(MapboxAccessToken::new)
        } else {
            Some(self.mapbox_access_token.clone())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn cache_subdirectory(
        &self,
        sub_dir: impl AsRef<std::path::Path>,
    ) -> Option<std::path::PathBuf> {
        self.cache_directory
            .as_ref()
            .map(|cache_dir| cache_dir.join(sub_dir))
    }

    /// Default cache directory
    pub fn default_cache_directory() -> Option<std::path::PathBuf> {
        directories::ProjectDirs::from("io", "rerun", "Rerun")
            .map(|dirs| dirs.cache_dir().to_owned())
    }

    /// Get the video decoder settings.
    pub fn video_decoder_settings(&self) -> DecodeSettings {
        DecodeSettings {
            hw_acceleration: self.video.hw_acceleration,
            allow_slow_av1_decoding: self.video.allow_slow_av1_decoding,

            #[cfg(not(target_arch = "wasm32"))]
            ffmpeg_path: self
                .video
                .override_ffmpeg_path
                .then(|| std::path::PathBuf::from(&self.video.ffmpeg_path)),
        }
    }
}

/// A Mapbox access token.
///
/// `Debug` does not show the token: use [`Self::as_str`] for the text.
///
/// Serialized as the token text. An empty token means that none is set.
#[derive(Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct MapboxAccessToken(String);

static_assertions::assert_not_impl_any!(MapboxAccessToken: std::fmt::Display);

impl MapboxAccessToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The token text, to send to Mapbox.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The token text, for a text field that edits it.
    pub fn as_mut_string(&mut self) -> &mut String {
        &mut self.0
    }
}

impl std::fmt::Debug for MapboxAccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MapboxAccessToken").field(&"…").finish()
    }
}

#[derive(Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, Clone)]
#[serde(default)]
pub struct VideoOptions {
    /// Preferred method for video decoding on web.
    pub hw_acceleration: DecodeHardwareAcceleration,

    /// Allow native AV1 decoding without assembly optimizations.
    pub allow_slow_av1_decoding: bool,

    /// Override the path to the FFmpeg binary.
    ///
    /// If set, use `video_decoder_ffmpeg_path` as the path to the FFmpeg binary.
    /// Don't use this field directly, use [`AppOptions::video_decoder_settings`] instead.
    ///
    /// Implementation note: we avoid using `Option<PathBuf>` here to avoid losing the user-defined
    /// path when disabling the override.
    #[expect(clippy::doc_markdown)]
    pub override_ffmpeg_path: bool,

    /// Custom path to the FFmpeg binary.
    ///
    /// Don't use this field directly, use [`AppOptions::video_decoder_settings`] instead.
    #[expect(clippy::doc_markdown)]
    pub ffmpeg_path: String,
}

impl VideoOptions {
    pub fn test() -> Self {
        Self {
            hw_acceleration: DecodeHardwareAcceleration::default(),
            allow_slow_av1_decoding: true,
            override_ffmpeg_path: true,
            // Force the FFmpeg path to be wrong so we have a reproducible behavior.
            ffmpeg_path: "/fake/ffmpeg/path".to_owned(),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, Clone)]
#[serde(default)]
pub struct ExperimentalAppOptions {
    /// Enable alpha-blending of semi-transparent point clouds.
    ///
    /// Off by default: transparent point clouds are sorted on the CPU every frame, which is
    /// slow for large clouds. Opaque point clouds render much faster.
    pub point_cloud_transparency: bool,
}
