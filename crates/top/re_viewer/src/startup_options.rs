use crate::app_blueprint::PanelStateOverrides;
use crate::event::ViewerEventCallback;

/// `OAuth` login configuration for the web viewer.
///
/// On native, login is always available via the callback server
/// and this struct is unused.
///
/// Both URLs must be absolute (e.g. `https://example.com/signed-in`).
/// The JS layer resolves relative URLs before passing them here.
#[derive(Clone, serde::Deserialize)]
// The web viewer's JavaScript callers pass camelCase or snake_case keys, like for the web `AppOptions`.
#[serde(rename_all = "camelCase")]
pub struct LoginOptions {
    /// Absolute URL to redirect to after successful `OAuth` login.
    #[serde(alias = "signed_in_url")]
    pub signed_in_url: url::Url,

    /// Absolute URL to redirect to after logout.
    #[serde(alias = "signed_out_url")]
    pub signed_out_url: url::Url,
}

/// Settings set once at startup (e.g. via command-line options) and not serialized.
#[derive(Clone)]
pub struct StartupOptions {
    pub persist_state: bool,

    /// Overrides the saved startup update-check preference when set.
    pub check_for_updates_on_startup: Option<bool>,

    /// Whether or not the app is running in the context of a Jupyter Notebook.
    pub is_in_notebook: bool,

    /// Set to identify the web page the viewer is running on.
    #[cfg(target_arch = "wasm32")]
    pub location: Option<eframe::Location>,

    /// Take a screenshot of the app and quit.
    /// We use this to generate screenshots of our examples.
    #[cfg(not(target_arch = "wasm32"))]
    pub screenshot_to_path_then_quit: Option<std::path::PathBuf>,

    /// A user has specifically requested the welcome screen be hidden.
    pub hide_welcome_screen: bool,

    /// Detach Rerun Viewer process from the application process.
    #[cfg(not(target_arch = "wasm32"))]
    pub detach_process: bool,

    /// Set the screen resolution in logical points.
    #[cfg(not(target_arch = "wasm32"))]
    pub resolution_in_points: Option<[f32; 2]>,

    /// This is a hint that we expect a recording to stream in very soon.
    ///
    /// This is set by the `spawn()` method in our logging SDK.
    ///
    /// The viewer will respond by fading in the welcome screen,
    /// instead of showing it directly.
    /// This ensures that it won't blink for a few frames before switching to the recording.
    pub expect_data_soon: Option<bool>,

    /// Forces wgpu backend to use the specified graphics API, e.g. `webgl` or `webgpu`.
    pub force_wgpu_backend: Option<String>,

    /// Overwrites hardware acceleration option for video decoding.
    ///
    /// By default uses the last provided setting, which is `auto` if never configured.
    /// This also can be changed in the viewer's option menu.
    pub video_decoder_hw_acceleration: Option<re_video::DecodeHardwareAcceleration>,

    /// External interactions with the Viewer host (JS, custom egui app, notebook, etc.).
    pub on_event: Option<ViewerEventCallback>,

    /// Fullscreen is handled by JS on web.
    ///
    /// This holds some callbacks which we use to communicate
    /// about fullscreen state to JS.
    #[cfg(target_arch = "wasm32")]
    pub fullscreen_options: Option<crate::web::FullscreenOptions>,

    /// Default overrides for state of top/side/bottom panels.
    pub panel_state_overrides: PanelStateOverrides,

    /// Whether or not to enable usage of the `History` API on web.
    ///
    /// It is disabled by default.
    ///
    /// This should only be enabled when it is acceptable for `rerun`
    /// to push its own entries into browser history.
    ///
    /// That only makes sense if it has "taken over" a page, and is
    /// the only thing on that page. If you are embedding multiple
    /// viewers onto the same page, then it's better to turn this off.
    ///
    /// We use browser history in a limited way to track the currently
    /// open example or redap recording, see [`crate::history`].
    #[cfg(target_arch = "wasm32")]
    pub enable_history: bool,

    /// `OAuth` login configuration for the web viewer.
    ///
    /// When set, the viewer shows login UI and uses the provided URLs for `OAuth` redirects.
    /// When `None`, login UI is hidden but token-based auth still works.
    ///
    /// On native, this is always `None` (native uses the callback server instead).
    pub login: Option<LoginOptions>,

    /// The base viewer url that's used when sharing a link in this viewer.
    ///
    /// If not set:
    /// * notebooks & native: use rerun.io/viewer with the crate's last known stable version
    /// * web viewers: use the url of the page it is embedded in
    pub viewer_base_url: Option<String>,

    /// Whether the application embedding the viewer allows analytics.
    ///
    /// Has no effect unless the `analytics` feature is compiled in.
    pub analytics_mode: re_analytics::AnalyticsMode,
}

impl StartupOptions {
    /// Whether `OAuth` login is enabled.
    ///
    /// On web, this is `true` when the `login` option is set.
    /// On native, login is always enabled (uses callback server).
    pub fn login_enabled(&self) -> bool {
        if cfg!(target_arch = "wasm32") {
            self.login.is_some()
        } else {
            true
        }
    }

    /// Returns `StartupOptions::enable_history` on web, and `false` on native.
    #[allow(clippy::allow_attributes, clippy::unused_self)] // Only used on web.
    pub fn web_history_enabled(&self) -> bool {
        cfg_select! {
            target_arch = "wasm32" => self.enable_history,
            _ => false,
        }
    }

    /// The url to use for the web viewer when sharing links.
    #[allow(clippy::allow_attributes, clippy::unused_self)] // Only used on web.
    pub fn web_viewer_base_url(&self) -> Option<url::Url> {
        // TODO(RR-1878): Would be great to grab this from the Rerun DB server when available.

        if let Some(url) = &self.viewer_base_url
            && let Ok(url) = url.parse::<url::Url>()
        {
            Some(url)
        } else if self.is_in_notebook || cfg!(not(target_arch = "wasm32")) {
            // Notebooks behave like native viewers here because just like on native,
            // there's no useful base url in the address bar to use.
            let version = re_build_info::CrateVersion::LOCAL.latest_stable();

            url::Url::parse(&format!("https://rerun.io/viewer/version/{version}")).ok()
        } else {
            cfg_select! {
                target_arch = "wasm32" => re_web::browser::current_page_url()
                    .ok()
                    .and_then(|url| url.parse().ok())
                    .map(|url| re_viewer_context::viewer_url::base_url(&url)),
                _ => None,
            }
        }
    }
}

impl Default for StartupOptions {
    fn default() -> Self {
        Self {
            persist_state: true,
            check_for_updates_on_startup: None,
            is_in_notebook: false,

            #[cfg(target_arch = "wasm32")]
            location: None,

            #[cfg(not(target_arch = "wasm32"))]
            screenshot_to_path_then_quit: None,

            hide_welcome_screen: false,

            #[cfg(not(target_arch = "wasm32"))]
            detach_process: true,

            #[cfg(not(target_arch = "wasm32"))]
            resolution_in_points: None,

            expect_data_soon: None,
            force_wgpu_backend: None,
            video_decoder_hw_acceleration: None,

            on_event: None,

            #[cfg(target_arch = "wasm32")]
            fullscreen_options: Default::default(),

            panel_state_overrides: Default::default(),

            #[cfg(target_arch = "wasm32")]
            enable_history: false,

            login: None,

            viewer_base_url: None,

            analytics_mode: re_analytics::AnalyticsMode::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LoginOptions;

    #[test]
    fn login_options_accept_one_spelling_per_key() {
        let parse =
            |json| serde_json::from_str::<LoginOptions>(json).map(|l| l.signed_in_url.to_string());

        assert_eq!(
            parse(r#"{"signedInUrl": "https://a.com/in", "signedOutUrl": "https://a.com/out"}"#)
                .ok()
                .as_deref(),
            Some("https://a.com/in")
        );
        assert_eq!(
            parse(
                r#"{"signed_in_url": "https://a.com/in", "signed_out_url": "https://a.com/out"}"#
            )
            .ok()
            .as_deref(),
            Some("https://a.com/in")
        );
        assert!(
            parse(
                r#"{"signedInUrl": "https://a.com/in", "signed_in_url": "https://a.com/in", "signedOutUrl": "https://a.com/out"}"#
            )
            .is_err()
        );
        assert!(parse(r#"{"signedInUrl": "/in", "signedOutUrl": "/out"}"#).is_err());
    }
}
