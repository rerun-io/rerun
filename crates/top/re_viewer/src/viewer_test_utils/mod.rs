mod app_testing_ext;

use crate::{
    App, AppEnvironment, AsyncRuntimeHandle, MainThreadToken, StartupOptions,
    customize_eframe_and_setup_renderer,
};
#[cfg(feature = "testing")]
pub use app_testing_ext::AppTestingExt;
use egui_kittest::Harness;
use re_viewer_context::AppOptions;

pub type AppOptionsEditor = Box<dyn Fn(&mut AppOptions)>;

pub struct HarnessOptions {
    pub window_size: Option<egui::Vec2>,
    pub max_steps: Option<u64>,
    pub step_dt: Option<f32>,
    pub startup_url: Option<String>,
    pub enable_component_mapping: bool,

    /// Snapshot tolerance policy for the rendered view.
    pub snapshot_test_options: re_ui::testing::TestOptions,

    /// Allows tests to emulate platform-specific UI behavior.
    pub os: Option<egui::os::OperatingSystem>,

    /// Allows the test to set `AppOptions` at start.
    pub app_options_editor: Option<AppOptionsEditor>,
}

impl Default for HarnessOptions {
    fn default() -> Self {
        Self {
            window_size: None,
            max_steps: None,
            step_dt: None,
            startup_url: None,
            enable_component_mapping: false,
            snapshot_test_options: re_ui::testing::TestOptions::Gui,
            os: None,
            app_options_editor: None,
        }
    }
}

/// Convenience function for creating a kittest harness of the viewer App.
pub fn viewer_harness(options: &HarnessOptions) -> Harness<'static, App> {
    viewer_harness_and_catalog_subscribers(options).0
}

/// Like [`viewer_harness`], plus the subscribers to the events of the internal catalog.
///
/// The catalog does not replay events, so a test that expects the viewer to react to one must
/// first wait for the viewer to be counted there.
pub fn viewer_harness_and_catalog_subscribers(
    options: &HarnessOptions,
) -> (Harness<'static, App>, re_db_local::WatchEventsSubscribers) {
    let window_size = options.window_size.unwrap_or(egui::vec2(1024.0, 768.0));

    let mut harness_builder =
        re_ui::testing::new_harness(options.snapshot_test_options, window_size);
    if let Some(max_steps) = options.max_steps {
        harness_builder = harness_builder.with_max_steps(max_steps);
    }
    if let Some(step_dt) = options.step_dt {
        harness_builder = harness_builder.with_step_dt(step_dt);
    }
    if let Some(os) = options.os {
        harness_builder = harness_builder.with_os(os);
    }

    // Tests don't spawn a Viewer server, so the catalog is only reached in-process; the
    // origin's port is just a label here.
    let addr =
        std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, re_uri::DEFAULT_RELAY_PORT));
    let build_info = re_build_info::cargo_build_info!();
    let catalog = crate::internal_catalog::build(addr, build_info.clone());
    let catalog_subscribers = catalog.watch_events_subscribers();

    let mut harness = harness_builder.build_eframe(|cc| {
        customize_eframe_and_setup_renderer(cc).expect("Failed to customize eframe");
        let connection_registry =
            re_redap_client::ConnectionRegistry::new_without_stored_credentials()
                .with_internal(catalog.connection.clone(), catalog.storage_dir().to_owned());
        let mut app = App::new(
            MainThreadToken::i_promise_i_am_only_using_this_for_a_test(),
            build_info,
            AppEnvironment::Test,
            StartupOptions {
                // Don't show the welcome / example screen in tests.
                // See also: https://github.com/rerun-io/rerun/issues/10989
                hide_welcome_screen: true,
                ..Default::default()
            },
            cc,
            Some(connection_registry),
            AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()
                .expect("Failed to create AsyncRuntimeHandle"),
        );

        if let Some(editor) = &options.app_options_editor {
            editor(app.app_options_mut());
        }

        // This is slightly different than calling this after we created the harness since
        // the harness will do some stepping upon creation.
        // Opening a URL directly after creation is much closer to the behavior when opening URL from command line start.
        if let Some(startup_url) = &options.startup_url {
            app.open_url_or_file(startup_url);
        }

        app
    });

    // A test must not start while the catalog fetch can still request a repaint from another
    // thread. A current-thread runtime only runs the fetch when the test itself awaits.
    let runtime_flavor = tokio::runtime::Handle::current().runtime_flavor();
    if runtime_flavor != tokio::runtime::RuntimeFlavor::CurrentThread {
        step_until(
            "the internal catalog loads its entries",
            &mut harness,
            |harness| {
                !harness
                    .state()
                    .redap_servers()
                    .is_internal_catalog_loading()
            },
        );
    }

    (harness, catalog_subscribers)
}

pub use re_ui::testing::{
    DEFAULT_POLL_INTERVAL, DEFAULT_WAIT_TIMEOUT, step_until, step_until_with_custom_timeout,
};
