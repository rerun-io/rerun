use std::borrow::Cow;
use std::sync::Arc;

use egui::{FocusDirection, Key};
use parking_lot::RwLockReadGuard;
use re_async::AsyncRuntimeHandle;
use re_auth::credentials::CredentialsProvider as _;
use re_build_info::CrateVersion;
use re_byte_size::{MemUsageTree, MemUsageTreeCapture};
use re_capabilities::MainThreadToken;
use re_data_source::{AuthErrorHandler, LogDataSource};
use re_entity_db::InstancePath;
use re_entity_db::entity_db::EntityDb;
use re_log_channel::{LogReceiverSet, RecordingOpenBehavior};
use re_log_msg::FileSource;
use re_log_types::{ApplicationId, RecordingId, StoreId};
use re_protos::viewer_control::v1alpha1::ViewerId;
use re_redap_client::ConnectionRegistryHandle;
use re_sdk_types::blueprint::components::PlayState;
use re_types_core::reflection::ComponentReflectionMap;
use re_ui::{ContextExt as _, UiExt as _, notifications};
use re_viewer_context::store_hub::{BlueprintPersistence, StoreHub};
use re_viewer_context::viewer_url::{OpenUrlOptions, ViewerUrl};
use re_viewer_context::{
    AppBlueprintCtx, AppOptions, AuthContext, CommandEnvironment, CommandReceiver, CommandSender,
    ComponentUiRegistry, EditRedapServerModalCommand, Item, NeedsRepaint, RecordingCommandKind,
    Route, SystemCommand, SystemCommandSender as _, TimeControl, TimeControlCommand, ViewClass,
    ViewClassRegistryError, command_channel,
};

use self::registries::Registries;
use crate::app_blueprint::{AppBlueprint, ToggleablePanelStateOverrides};
use crate::background_tasks::BackgroundTasks;
use crate::event::ViewerEventDispatcher;
use crate::server_connections::ServerConnections;
use crate::startup_options::StartupOptions;
use crate::{AppState, command_palette::CommandPaletteAction};

mod add_data_source;
#[cfg(not(target_arch = "wasm32"))]
mod assets;
mod command_handling;
mod logic;
#[cfg(not(target_arch = "wasm32"))]
mod profile_capture;
mod registries;
mod route_ui;
mod screenshots;
mod ui;
mod viewer_control;

#[cfg(not(target_arch = "wasm32"))]
use self::profile_capture::{PendingProfileCapture, Profiling};

/// Only `web.rs` needs this by name; on native, `logic` calls it directly.
#[cfg(target_arch = "wasm32")]
pub(crate) use viewer_control::serve_egui_inspect_request;

// ----------------------------------------------------------------------------

/// Storage key used to store the last run Rerun version.
///
/// This is then used to detect if the user has recently upgraded Rerun.
const RERUN_VERSION_KEY: &str = "rerun.version";

const REDAP_TOKEN_KEY: &str = "rerun.redap_token";

/// Storage key for how many times the viewer has been launched.
const LAUNCH_COUNT_KEY: &str = "rerun.launch_count";

/// How many times the viewer has been launched, counting this launch.
fn current_launch_count(storage: Option<&dyn eframe::Storage>) -> u32 {
    let Some(storage) = storage else {
        return 1;
    };
    let previous_launch_count = match storage.get_string(LAUNCH_COUNT_KEY) {
        Some(count) => count.parse::<u32>().unwrap_or(0),
        // Users who ran a version from before we counted launches are not new.
        None if storage.get_string(RERUN_VERSION_KEY).is_some() => {
            re_ui::discovery::PREVIOUS_LAUNCHES_OF_RETURNING_USER
        }
        None => 0,
    };
    previous_launch_count.saturating_add(1)
}

/// The egui temp-data key under which the `on_begin_pass` hook stashes the timeline
/// keyboard shortcut it consumed this frame.
///
/// The hook (which only has an [`egui::Context`]) consumes these keys early, but `App::ui`
/// pairs the stashed command with the *live* active recording and dispatches it — so it can
/// never target a stale recording.
fn pending_timeline_shortcut_key() -> egui::Id {
    egui::Id::unique("rerun_pending_timeline_shortcut")
}

/// State that only exists in the web viewer.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub struct WebState {
    /// Listens to the browser's back and forward navigation.
    pub popstate_listener: Option<crate::web_history::PopstateListener>,

    open_files_promise: Option<PendingFilePromise>,
}

#[cfg(target_arch = "wasm32")]
struct PendingFilePromise {
    recommended_store_id: Option<StoreId>,
    force_store_info: bool,
    promise: poll_promise::Promise<Vec<web_sys::File>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowDecorationsRequest {
    /// The window uses the startup default, but no synchronization commands have been sent.
    NotSent,

    Native,
    Custom,
}

/// The latest stream of a blueprint from a Rerun DB server.
struct BlueprintStream {
    source: re_log_channel::LogSource,

    /// Whether the stream has sent all of the blueprint.
    ///
    /// A stream that fails part-way ends without this being set.
    is_complete: bool,
}

/// The Rerun Viewer as an [`eframe`] application.
///
/// The [`StoreHub`] lives beside [`AppCore`] rather than inside it,
/// so that [`AppCore`] methods can take `&mut self` while borrowing from the hub.
pub struct App {
    /// Interface for all recordings and blueprints
    pub(crate) store_hub: StoreHub,

    core: AppCore,
}

/// What [`App`] was started with, and the environment it runs in.
struct Startup {
    main_thread_token: MainThreadToken,
    build_info: re_build_info::BuildInfo,
    app_env: crate::AppEnvironment,
    options: StartupOptions,
    start_time: web_time::Instant,

    /// Tells this viewer apart from every other running viewer.
    viewer_id: ViewerId,

    /// How many times the viewer has been launched, including this launch.
    ///
    /// Zero when state is not persisted, which hides all nagging.
    launch_count: u32,

    /// Graphics backend of the wgpu adapter, or [`wgpu::Backend::Noop`] without one.
    adapter_backend: wgpu::Backend,
}

/// A single-shot callback that integration tests run at the end of a frame, with the
/// [`ViewerContext`](re_viewer_context::ViewerContext) of the active recording.
#[cfg(feature = "testing")]
pub type TestHookRecordingFn = Box<dyn FnOnce(&re_viewer_context::ViewerContext<'_>)>;

/// A single-shot callback that integration tests run at the end of a frame, with the
/// [`AppContext`](re_viewer_context::AppContext).
#[cfg(feature = "testing")]
pub type TestHookAppFn = Box<dyn FnOnce(&re_viewer_context::AppContext<'_>)>;

/// Single-shot callbacks that integration tests use to interact with the viewer.
#[cfg(feature = "testing")]
#[derive(Default)]
pub(crate) struct TestHooks {
    /// Runs if a recording is shown.
    pub recording: Option<TestHookRecordingFn>,

    /// Runs with the app context, whatever the route.
    pub app: Option<TestHookAppFn>,
}

/// Screenshots and texture readbacks in flight.
struct ScreenCapture {
    /// Takes the screenshot requested on the command line, or from the menu.
    screenshotter: crate::screenshotter::Screenshotter,

    /// Screenshots requested through commands, delivered on a later frame.
    screenshots: screenshots::ScreenshotRequests,

    /// GPU textures being read back to be saved.
    texture_readback: crate::texture_readback::TextureReadbacks,
}

/// What the viewer knows about its memory use.
pub(crate) struct MemoryTracking {
    /// Warns when the viewer gets close to its memory limit.
    ram_limit_warner: re_memory::RamLimitWarner,

    /// Memory used outside the viewer's own allocator, like the GPU and the browser.
    pub external_memory_users: crate::external_memory::ExternalMemoryUsers,

    /// Cached app overhead: total memory use minus sum of all recording chunk sizes.
    ///
    /// Updated during GC when we have a fresh memory snapshot.
    cached_app_overhead_bytes: Option<u64>,
}

/// Everything in [`App`] except the [`StoreHub`].
pub struct AppCore {
    startup: Startup,
    welcome_screen_revealed: bool,

    pub(crate) egui_ctx: egui::Context,
    egui_renderer: Option<Arc<egui::epaint::mutex::RwLock<egui_wgpu::Renderer>>>,

    capture: ScreenCapture,

    #[cfg(target_arch = "wasm32")]
    pub(crate) web: WebState,

    #[cfg(not(target_arch = "wasm32"))]
    profiling: Profiling,

    /// Listens to the local text log stream
    text_log_rx: crossbeam::channel::Receiver<re_log::LogMsg>,

    rx_log: LogReceiverSet,

    /// The latest terminal loading error for each data source.
    pub(crate) loading_errors: crate::loading_errors::LoadingErrors,

    /// What is serialized
    pub(crate) state: AppState,

    /// The ephemeral state of each recording and blueprint.
    pub(crate) stores: crate::store_states::StoreStates,

    /// The state of each view.
    ///
    /// An exclusive reference to it is passed to its users, such as
    /// [`re_viewport::ViewportUi`] and [`re_selection_panel::SelectionPanel`].
    pub(crate) view_states: re_viewer_context::ViewStates,

    /// The pages of the web views.
    #[cfg(feature = "webview")]
    webviews: re_view_web::WebViews,

    /// Where the user is, and where they have been.
    pub(crate) navigation: crate::navigation::NavigationState,

    /// Selection & hovering state.
    pub(crate) selection_state: re_viewer_context::ApplicationSelectionState,

    /// Item that got focused on the last frame if any.
    ///
    /// The focused item is cleared every frame, but views may react with side-effects
    /// that last several frames.
    pub(crate) focused_item: Option<re_viewer_context::FocusTarget>,

    /// App-level caches for data that is not tied to any particular store.
    ///
    /// See [`re_viewer_context::AppContext::app_caches`].
    pub(crate) app_caches: re_viewer_context::AppCaches,

    /// The viewer's audio output. The device opens on first use.
    pub(crate) audio_output: crate::audio_output::AudioOutput,

    #[cfg(feature = "testing")]
    pub(crate) test_hooks: TestHooks,

    /// Pending background tasks, e.g. files being saved.
    pub(crate) background_tasks: BackgroundTasks,

    pub(crate) table_blueprints: re_dataframe_ui::TableBlueprints,

    /// For each blueprint streamed from a Rerun DB server, its latest stream.
    ///
    /// Only that stream writes to the blueprint's store.
    latest_blueprint_streams: ahash::HashMap<StoreId, BlueprintStream>,

    /// For each app, the dataset blueprint that becomes its active blueprint once the stream of
    /// that blueprint ends.
    ///
    /// The entry of an app is the blueprint that the user picked last, if the viewer is still
    /// streaming it. The stream of any other blueprint from a Rerun DB server ends without a
    /// change to the active blueprint.
    pub(crate) blueprints_to_activate: ahash::HashMap<ApplicationId, StoreId>,

    /// Notification panel.
    pub(crate) notifications: notifications::NotificationUi,

    viewer_control: viewer_control::ViewerControlState,

    dev_panel: crate::dev_panel::DevPanel,

    agent_panel: re_agent_panel::ViewerAgentPanel,

    pub(crate) memory: MemoryTracking,

    egui_debug_panel_open: bool,

    /// Measures how long a frame takes to paint
    pub(crate) frame_time_history: egui::util::History<f32>,

    /// Read via [`Self::custom_window_decorations`].
    window_decorations_request: WindowDecorationsRequest,

    /// Commands to run at the end of the frame.
    pub command_sender: CommandSender,
    command_receiver: CommandReceiver,
    cmd_palette: re_ui::CommandPalette,
    pub(crate) modals: crate::ui::Modals,

    pub(crate) panel_state_overrides: ToggleablePanelStateOverrides,

    registries: Registries,

    /// External interactions with the Viewer host (JS, custom egui app, notebook, etc.).
    pub event_dispatcher: Option<ViewerEventDispatcher>,

    pub(crate) connections: ServerConnections,

    /// The async runtime that should be used for all asynchronous operations.
    ///
    /// Using the global tokio runtime should be avoided since:
    /// * we don't have a tokio runtime on web
    /// * we want the user to have full control over the runtime,
    ///   and not expect that a global runtime exists.
    async_runtime: AsyncRuntimeHandle,
}

impl App {
    pub fn new(
        main_thread_token: MainThreadToken,
        build_info: re_build_info::BuildInfo,
        app_env: crate::AppEnvironment,
        startup_options: StartupOptions,
        creation_context: &eframe::CreationContext<'_>,
        connection_registry: Option<ConnectionRegistryHandle>,
        async_runtime: AsyncRuntimeHandle,
    ) -> Self {
        Self::with_commands(
            main_thread_token,
            build_info,
            app_env,
            startup_options,
            creation_context,
            connection_registry,
            async_runtime,
            crate::register_text_log_receiver(),
            command_channel(),
        )
    }

    /// Create a viewer that receives new log messages over time
    pub fn with_commands(
        main_thread_token: MainThreadToken,
        build_info: re_build_info::BuildInfo,
        app_env: crate::AppEnvironment,
        startup_options: StartupOptions,
        creation_context: &eframe::CreationContext<'_>,
        connection_registry: Option<ConnectionRegistryHandle>,
        async_runtime: AsyncRuntimeHandle,
        text_log_rx: crossbeam::channel::Receiver<re_log::LogMsg>,
        command_channel: (CommandSender, CommandReceiver),
    ) -> Self {
        re_tracing::profile_function!();

        if cfg!(feature = "analytics") && startup_options.analytics_mode.allows_analytics() {
            re_analytics::enable_in_this_process();
        }

        re_tls::install_default_crypto_provider();

        let is_test = app_env.is_test();
        let egui_renderer = creation_context
            .wgpu_render_state
            .as_ref()
            .map(|render_state| render_state.renderer.clone());

        let connection_registry_was_provided = connection_registry.is_some();
        let connection_registry = connection_registry.unwrap_or_else(|| {
            re_redap_client::ConnectionRegistry::new_with_stored_credentials()
                .with_default_connection_pool_size(re_redap_client::STREAMING_CONNECTION_POOL_SIZE)
        });

        // Only subscribe to auth changes and load credentials if we're supposed to use stored credentials.
        // This prevents tests from being affected by stored credentials on the developer's machine.
        if connection_registry.should_use_stored_credentials() {
            let command_sender = command_channel.0.clone();
            re_auth::credentials::subscribe_auth_changes(move |user| {
                command_sender.send_system(SystemCommand::OnAuthChanged(user.map(|user| {
                    AuthContext {
                        email: user.email,
                        org_name: user.org_name,
                    }
                })));
            });

            // Call get_token once so the auth state is initialized.
            async_runtime.spawn_future(async move {
                re_auth::credentials::CliCredentialsProvider::new()
                    .get_token()
                    .await
                    .ok();
            });
        }

        if connection_registry.should_use_stored_credentials()
            && let Some(storage) = creation_context.storage
            && let Some(tokens) = eframe::get_value(storage, REDAP_TOKEN_KEY)
        {
            connection_registry.load_tokens(tokens);
        }

        let mut state: AppState = if startup_options.persist_state {
            creation_context.storage
                .and_then(|storage| {
                    // This re-implements: `eframe::get_value` so we can customize the warning message.
                    // TODO(#2849): More thorough error-handling.
                    let value = storage.get_string(eframe::APP_KEY)?;
                    match ron::from_str(&value) {
                        Ok(value) => Some(value),
                        Err(err) => {
                            re_log::warn!("Failed to restore application state. This is expected if you have just upgraded Rerun versions.");
                            re_log::debug!("Failed to decode RON for app state: {err}");
                            None
                        }
                    }
                })
                .unwrap_or_default()
        } else {
            AppState::default()
        };

        // Not in tests: the list is shared by every Rerun program on the machine.
        #[cfg(not(target_arch = "wasm32"))]
        if startup_options.persist_state
            && !is_test
            && let Some(known) = re_redap_client::KnownServers::in_config_dir()
            && let Err(err) = state.redap_servers.set_known_servers(known)
        {
            re_log::warn!("{err}");
        }

        if startup_options.persist_state {
            // Check if the user has recently upgraded Rerun.
            if let Some(storage) = creation_context.storage {
                let current_version = build_info.version;
                let previous_version: Option<CrateVersion<'_>> =
                    storage.get_string(RERUN_VERSION_KEY).and_then(|version| {
                        // `CrateVersion::try_parse` is `const` (for good reasons), and needs a `&'static str`.
                        // In order to accomplish this, we need to leak the string here.
                        let version = Box::leak(version.into_boxed_str());
                        CrateVersion::try_parse(version).ok()
                    });

                if previous_version
                    .is_none_or(|previous_version| previous_version < CrateVersion::new(0, 24, 0))
                {
                    re_log::debug!(
                        "Upgrading from {} to {}.",
                        previous_version.map_or_else(|| "<unknown>".to_owned(), |v| v.to_string()),
                        current_version
                    );
                    // We used to have Dark as the hard-coded theme preference. Let's change that!
                    creation_context
                        .egui_ctx
                        .options_mut(|o| o.theme_preference = egui::ThemePreference::System);
                }
            }
        }

        if let Some(video_decoder_hw_acceleration) = startup_options.video_decoder_hw_acceleration {
            state.app_options.video.hw_acceleration = video_decoder_hw_acceleration;
        }

        if is_test {
            creation_context.egui_ctx.mark_as_test();
            state.app_options = AppOptions::test();

            // Disable animations and override the theme to ensure consistent snapshot tests.
            creation_context.egui_ctx.set_theme(egui::Theme::Dark);
            creation_context.egui_ctx.all_styles_mut(|style| {
                style.visuals.text_cursor.blink = false;
                style.scroll_animation = egui::style::ScrollAnimation::none();
                style.animation_time = 0.0;
            });
        }

        if let Some(check_for_updates_on_startup) = startup_options.check_for_updates_on_startup {
            state.app_options.check_for_updates_on_startup = check_for_updates_on_startup;
        }

        let launch_count = if startup_options.persist_state {
            current_launch_count(creation_context.storage)
        } else {
            0
        };
        re_ui::discovery::install(&creation_context.egui_ctx, launch_count);

        if state.app_options.check_for_updates_on_startup
            && re_ui::discovery::Message::VersionCheck.is_unlocked(&creation_context.egui_ctx)
        {
            let command_sender = command_channel.0.clone();
            let egui_ctx = creation_context.egui_ctx.clone();
            crate::version_check::check_for_new_version(
                build_info.version,
                &app_env,
                |request, on_response| {
                    re_http::spawn(async move { on_response(re_http::fetch(request).await) });
                },
                move |notification| {
                    command_sender.send_system(SystemCommand::ShowNotification(notification));
                    egui_ctx.request_repaint();
                },
            );
        }

        let connection_registry = {
            if (!connection_registry_was_provided || cfg!(target_arch = "wasm32"))
                && connection_registry.internal_origin().is_none()
            {
                let catalog = cfg_select! {
                    target_arch = "wasm32" => crate::internal_catalog::build(build_info.clone()),
                    _ => crate::internal_catalog::build(
                        std::net::SocketAddr::from((
                            std::net::Ipv4Addr::LOCALHOST,
                            re_uri::DEFAULT_RELAY_PORT,
                        )),
                        build_info.clone(),
                    ),
                };

                connection_registry
                    .with_internal(catalog.connection.clone(), catalog.storage_dir().to_owned())
            } else {
                connection_registry
            }
        };

        // The blueprint validator needs to know the expected datatype of every component.
        let (registries, component_reflection) = Registries::new(&state.app_options);

        #[allow(clippy::allow_attributes, unused_mut, clippy::needless_update)]
        // false positive on web
        let mut screenshotter = crate::screenshotter::Screenshotter::default();

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(screenshot_path) = startup_options.screenshot_to_path_then_quit.clone() {
            screenshotter.screenshot_to_path_then_quit(&creation_context.egui_ctx, screenshot_path);
        }

        let (command_sender, command_receiver) = command_channel;

        let (adapter_backend, _device_tier) = creation_context.wgpu_render_state.as_ref().map_or(
            (
                wgpu::Backend::Noop,
                re_renderer::device_caps::DeviceCapabilityTier::Limited,
            ),
            |render_state| {
                let render_ctx = read_render_context(Some(&render_state.renderer));

                (
                    render_state.adapter.get_info().backend,
                    render_ctx.map_or(
                        re_renderer::device_caps::DeviceCapabilityTier::Limited,
                        |ctx| ctx.device_caps().tier,
                    ),
                )
            },
        );

        #[cfg(feature = "analytics")]
        if !is_test && let Some(analytics) = re_analytics::Analytics::global_or_init() {
            use crate::viewer_analytics::event;

            analytics.record(event::identify(
                analytics.config(),
                build_info.clone(),
                &app_env,
            ));
            analytics.record(event::viewer_started(
                &app_env,
                &creation_context.egui_ctx,
                adapter_backend,
                creation_context
                    .wgpu_render_state
                    .as_ref()
                    .map(|render_state| render_state.adapter.get_info().device_type),
                _device_tier,
            ));
        }

        let panel_state_overrides = startup_options.panel_state_overrides;

        let event_dispatcher = startup_options
            .on_event
            .clone()
            .map(ViewerEventDispatcher::new);

        if !state.redap_servers.is_empty() {
            command_sender.send_system(SystemCommand::ExpandFallbackBlueprintPanel);
        }

        creation_context.egui_ctx.on_end_pass(
            "remove copied text formatting",
            Arc::new(|ctx| {
                ctx.output_mut(|o| {
                    for command in &mut o.commands {
                        if let egui::output::OutputCommand::CopyText(text) = command {
                            *text = re_format::remove_number_formatting(text);
                        }
                    }
                });
            }),
        );

        crate::konami::install(&creation_context.egui_ctx);

        {
            // This is a workaround consuming the space and arrow keys so we can use them as timeline shortcuts.
            // Egui's built in behavior is to interact with focus, and we don't want that.
            // TODO(emilk/egui#7899): allow consuming events before egui uses them to move keyboard focus.
            // TODO(emilk/egui#7659): allow disabling certain egui shortcuts.
            creation_context.egui_ctx.on_begin_pass(
                "rerun-kb-shortcuts",
                Arc::new(move |ctx| {
                    // egui has already listened for arrow keys before this point,
                    // so in order for the arrow keys to NOT move the focus, we need to
                    // undo that focus change here:
                    let reset_focus_direction = ctx.input_mut(|i| {
                        i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowRight)
                    });

                    if reset_focus_direction {
                        ctx.memory_mut(|mem| {
                            mem.move_focus(FocusDirection::None);
                        });
                    }

                    // Consume the timeline shortcuts (space/arrows/home/end) here, before egui
                    // uses them for focus/scroll. We only stash which command was pressed; it is
                    // paired with the live active recording and dispatched later, in `App::ui`, so
                    // it can never target a stale recording.
                    if let Some(kind) = re_viewer_context::consume_timeline_shortcut(ctx) {
                        ctx.data_mut(|data| {
                            data.insert_temp(pending_timeline_shortcut_key(), kind);
                        });
                    }
                }),
            );
        }

        let store_hub = StoreHub::new(
            if is_test || !startup_options.persist_state {
                noop_blueprint_loader(component_reflection)
            } else {
                blueprint_loader(component_reflection)
            },
            &crate::app_blueprint::setup_welcome_screen_blueprint,
        );

        let core = AppCore {
            startup: Startup {
                main_thread_token,
                build_info,
                app_env,
                options: startup_options,
                start_time: web_time::Instant::now(),
                viewer_id: ViewerId::new_unique(),
                launch_count,
                adapter_backend,
            },
            welcome_screen_revealed: false,

            egui_ctx: creation_context.egui_ctx.clone(),
            egui_renderer,
            capture: ScreenCapture {
                screenshotter,
                screenshots: Default::default(),
                texture_readback: Default::default(),
            },

            #[cfg(target_arch = "wasm32")]
            web: Default::default(),

            #[cfg(not(target_arch = "wasm32"))]
            profiling: Default::default(),

            text_log_rx,
            rx_log: Default::default(),
            loading_errors: Default::default(),

            state,
            stores: Default::default(),
            view_states: Default::default(),
            #[cfg(feature = "webview")]
            webviews: re_view_web::WebViews::new(
                &creation_context.egui_ctx,
                creation_context.embedded_views(),
            ),
            navigation: Default::default(),
            selection_state: Default::default(),
            focused_item: None,
            app_caches: Default::default(),
            audio_output: Default::default(),
            #[cfg(feature = "testing")]
            test_hooks: Default::default(),
            background_tasks: Default::default(),
            table_blueprints: Default::default(),
            latest_blueprint_streams: Default::default(),
            blueprints_to_activate: Default::default(),
            notifications: notifications::NotificationUi::new(creation_context.egui_ctx.clone()),
            viewer_control: Default::default(),

            dev_panel: Default::default(),

            agent_panel: Default::default(),
            memory: MemoryTracking {
                ram_limit_warner: re_memory::RamLimitWarner::warn_at_fraction_of_max(0.75),
                external_memory_users: crate::external_memory::ExternalMemoryUsers::default_users(),
                cached_app_overhead_bytes: None,
            },

            egui_debug_panel_open: false,

            frame_time_history: egui::util::History::new(1..100, 0.5),

            window_decorations_request: WindowDecorationsRequest::NotSent,

            command_sender,
            command_receiver,
            cmd_palette: Default::default(),
            modals: Default::default(),

            panel_state_overrides: ToggleablePanelStateOverrides {
                enabled: true,
                overrides: panel_state_overrides,
            },

            registries,

            event_dispatcher,

            connections: ServerConnections::new(connection_registry),
            async_runtime,
        };

        Self { store_hub, core }
    }

    /// Interface for all recordings and blueprints.
    pub fn store_hub(&self) -> &StoreHub {
        &self.store_hub
    }

    /// Interface for all recordings and blueprints.
    pub fn store_hub_mut(&mut self) -> &mut StoreHub {
        &mut self.store_hub
    }

    /// The active recording, if any.
    pub fn recording_db(&self) -> Option<&EntityDb> {
        let recording_id = self.active_recording_id()?;
        self.store_hub.entity_db(recording_id)
    }
}

impl std::ops::Deref for App {
    type Target = AppCore;

    #[inline]
    fn deref(&self) -> &AppCore {
        &self.core
    }
}

impl std::ops::DerefMut for App {
    #[inline]
    fn deref_mut(&mut self) -> &mut AppCore {
        &mut self.core
    }
}

/// Holds the egui renderer's read lock until the returned context guard is dropped.
fn read_render_context(
    renderer: Option<&egui::epaint::mutex::RwLock<egui_wgpu::Renderer>>,
) -> Option<egui::epaint::mutex::RwLockReadGuard<'_, re_renderer::RenderContext>> {
    egui::epaint::mutex::RwLockReadGuard::try_map(renderer?.read(), |renderer| {
        renderer
            .callback_resources
            .get::<re_renderer::RenderContext>()
    })
    .ok()
}

impl AppCore {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_profiler(&mut self, profiler: re_tracing::Profiler) {
        self.profiling.profiler = profiler;
    }

    pub fn connection_registry(&self) -> &ConnectionRegistryHandle {
        &self.connections.registry
    }

    /// Calls `callback` with the renderer context if WGPU rendering is available.
    ///
    /// The callback executes while the egui renderer lock is held, so it must not access the egui
    /// renderer recursively.
    pub fn with_render_ctx_mut<T>(
        &self,
        callback: impl FnOnce(&mut re_renderer::RenderContext) -> T,
    ) -> Option<T> {
        let mut egui_renderer = self.egui_renderer.as_ref()?.write();
        let render_ctx = egui_renderer
            .callback_resources
            .get_mut::<re_renderer::RenderContext>()?;
        Some(callback(render_ctx))
    }

    /// Tick time controls for all preview recordings shown in grid cards.
    ///
    /// All previews share a single playback clock in raw timeline units, so
    /// nanoseconds for timestamp timelines and frame numbers for sequence timelines.
    /// Shorter clips hold at their last frame while the longest one finishes, then
    /// everything loops together.
    pub fn update_preview_time_controls(
        &mut self,
        store_hub: &StoreHub,
        stable_dt: f32,
    ) -> re_viewer_context::NeedsRepaint {
        if let Some(preview_state) = &mut self.view_states.preview_state {
            preview_state.tick(|id| store_hub.entity_db(id), stable_dt)
        } else {
            re_viewer_context::NeedsRepaint::No
        }
    }

    pub fn set_examples_manifest_url(&mut self, url: String) {
        re_log::info!("Using manifest_url={url:?}");
        self.state.set_examples_manifest_url(&self.egui_ctx, url);
    }

    pub fn build_info(&self) -> &re_build_info::BuildInfo {
        &self.startup.build_info
    }

    pub fn startup_options(&self) -> &StartupOptions {
        &self.startup.options
    }

    pub fn app_options(&self) -> &AppOptions {
        self.state.app_options()
    }

    pub fn reflection(&self) -> RwLockReadGuard<'_, re_types_core::reflection::Reflection> {
        self.registries.reflection.read()
    }

    pub fn app_options_mut(&mut self) -> &mut AppOptions {
        self.state.app_options_mut()
    }

    pub fn redap_servers(&self) -> &re_redap_browser::RedapServers {
        &self.state.redap_servers
    }

    /// Open the dev panel, showing the given tab.
    pub fn show_dev_panel_tab(&mut self, tab: crate::dev_panel::DevPanelTab) {
        self.dev_panel.open = true;
        self.dev_panel.select_tab(tab);
    }

    /// Whether the agent panel is shown.
    pub fn agent_panel_open(&self) -> bool {
        self.state.agent_panel_open
    }

    /// Whether the agent panel has ever been shown, which hides the attention dot on its button.
    pub fn agent_panel_ever_opened(&self) -> bool {
        self.state.agent_panel_ever_opened
    }

    /// Open the agent panel and submit `prompt` to its agent.
    fn ask_agent(&mut self, prompt: impl Into<String>) {
        self.state.agent_panel_open = true;
        self.agent_panel.submit_prompt(prompt.into());
    }

    /// Open the agent panel and send `prompt` in a new conversation that preselects
    /// `model_preselect`.
    fn ask_agent_in_new_conversation(
        &mut self,
        model_preselect: re_agent::ModelPreselect,
        prompt: impl Into<re_agent::Prompt>,
    ) {
        self.state.agent_panel_open = true;
        self.agent_panel
            .start_conversation_with_model(model_preselect, prompt);
    }

    pub fn toggle_agent_panel(&mut self) {
        self.state.agent_panel_open ^= true;
        if self.state.agent_panel_open {
            self.agent_panel.request_input_focus();
        }
    }

    /// Graphics backend of the wgpu adapter, or [`wgpu::Backend::Noop`] without one.
    pub fn adapter_backend(&self) -> wgpu::Backend {
        self.startup.adapter_backend
    }

    pub fn app_env(&self) -> &crate::AppEnvironment {
        &self.startup.app_env
    }

    /// Whether we are responsible for painting a window frame.
    ///
    /// Not enabled on Windows ever since there the OS puts some margin & frame around the window content either way.
    pub(crate) fn custom_window_frame(&self) -> bool {
        self.custom_window_decorations() && self.egui_ctx.os() != egui::os::OperatingSystem::Windows
    }

    /// The active recording [`StoreId`], if any, derived from the current [`Route`].
    pub fn active_recording_id(&self) -> Option<&StoreId> {
        self.navigation.active_recording_id()
    }

    /// What context-dependent commands act on: the active recording, the selected Redap server,
    /// and the table being viewed.
    ///
    /// Keyboard shortcuts, the command palette, and `ViewerControlService` all bind commands
    /// against this, so they agree on what a command does.
    pub fn command_environment(&self) -> CommandEnvironment {
        let active_recording = self.navigation.routes.current().recording_id().cloned();
        let table = self.navigation.routes.current().table_reference();

        let selected_redap_server = match self.selection_state.selected_items().single_item() {
            Some(Item::RedapServer(origin)) if self.state.redap_servers.has_server(origin) => {
                Some(origin.clone())
            }
            _ => None,
        };

        CommandEnvironment {
            recording: active_recording,
            has_editable_redap_server: selected_redap_server
                .as_ref()
                .is_some_and(|origin| !self.state.redap_servers.is_internal_server(origin)),
            redap_server: selected_redap_server,
            has_table_blueprint: table
                .as_ref()
                .is_some_and(|table| self.table_blueprints.active_id(table).is_some()),
            table,
        }
    }

    /// The route for `item`, filling in what the catalog knows about a redap entry.
    ///
    /// An [`Item`] names no entry kind, so [`Route::from_item`] leaves it unresolved.
    pub(crate) fn route_for_item(&self, item: &Item) -> Option<Route> {
        let mut route = Route::from_item(item)?;

        if let Route::RedapEntry {
            origin,
            entry_id,
            kind,
        } = &mut route
            && kind.is_none()
        {
            *kind = self.state.redap_servers.entry_kind(origin, *entry_id);
        }

        Some(route)
    }

    /// Select `item` and navigate the viewer to it (if it maps to a route).
    fn select_and_navigate_to(&self, item: &Item) {
        self.command_sender
            .send_system(SystemCommand::set_selection(item.clone()));
        if let Some(route) = self.route_for_item(item) {
            self.command_sender
                .send_system(SystemCommand::SetRoute(route));
        }
    }

    /// Open a content URL in the viewer.
    pub fn open_url_or_file(&self, url: &str) {
        match ViewerUrl::parse_with_options(
            url,
            &re_data_source::FromUriOptions {
                accept_extensionless_http: true,
            },
        ) {
            Ok(url) => {
                url.open(
                    &self.egui_ctx,
                    &OpenUrlOptions {
                        recording_open_behavior: RecordingOpenBehavior::OpenAndSelect,
                        show_loader: true,
                    },
                    &self.command_sender,
                );
            }
            Err(err) => {
                if err.to_string().contains(url) {
                    re_log::error!("{err}");
                } else {
                    re_log::error!(?url, "Failed to open URL: {err}");
                }
            }
        }
    }

    pub fn is_screenshotting(&self) -> bool {
        self.capture.screenshotter.is_screenshotting()
    }

    /// Borrow the recording's controller if playback has been initialized. Otherwise,
    /// resolve the blueprint or automatic timeline without creating a cursor or starting playback.
    /// Use this when the recording is known; use [`Self::route_time_snapshot`] for a UI route.
    fn recording_time_control(&self, store_hub: &StoreHub, db: &EntityDb) -> Cow<'_, TimeControl> {
        if let Some(ctrl) = self.stores.time_control(db.store_id()) {
            return Cow::Borrowed(ctrl);
        }
        let blueprint = store_hub
            .active_blueprint_for_app(db.application_id())
            .or_else(|| store_hub.default_blueprint_for_app(db.application_id()));
        let ctx = blueprint.map(|bp| {
            self.stores.blueprint_ctx_for_viewer(
                &self.state.app_options,
                &self.command_sender,
                store_hub,
                bp,
            )
        });
        Cow::Owned(TimeControl::for_recording(db, ctx.as_ref()))
    }

    fn route_time_snapshot(&self, hub: &StoreHub, route: &Route) -> Option<TimeControl> {
        let db = hub.entity_db(route.recording_id()?)?;
        Some(self.recording_time_control(hub, db).into_owned())
    }

    /// Update the active [`TimeControl`]. And if the blueprint inspection
    /// panel is open, also open that time control.
    fn move_time(&mut self, store_hub: &StoreHub) {
        let stable_dt = self.egui_ctx.input(|i| i.stable_dt);

        if let Some(store_id) = self.active_recording_id()
            && let Some(blueprint) = store_hub.active_blueprint_for_app(store_id.application_id())
        {
            let bp_ctx = self.stores.blueprint_ctx_for_viewer(
                &self.state.app_options,
                &self.command_sender,
                store_hub,
                blueprint,
            );

            if let Some(recording) = store_hub.entity_db(store_id) {
                // Are we still connected to the data source for the current store?
                let connected = self.rx_log.sources();
                let more_data_is_streaming_in = connected
                    .iter()
                    .any(|source| recording.is_from_source(source));

                let time_ctrl = self.stores.time_control_mut(recording, &bp_ctx);

                // The state diffs are used to trigger callbacks if they are configured.
                // If there's no active recording, we should not trigger any callbacks, but since there's an active recording here,
                // we want to diff state changes.
                let response = time_ctrl.update(
                    recording,
                    &re_viewer_context::TimeControlUpdateParams {
                        stable_dt,
                        more_data_is_streaming_in,
                        is_buffering: recording.is_buffering(),
                        should_diff_state: true,
                    },
                    Some(&bp_ctx),
                );

                if response.needs_repaint == NeedsRepaint::Yes {
                    self.egui_ctx.request_repaint();
                }

                command_handling::handle_time_ctrl_event(
                    recording,
                    self.event_dispatcher.as_ref(),
                    &response,
                );
            }

            if self.app_options().inspect_blueprint_timeline {
                // We ignore most things from the time control response for the blueprint but still
                // need to repaint if requested.
                let re_viewer_context::TimeControlResponse {
                    needs_repaint,
                    playing_change: _,
                    timeline_change: _,
                    time_change: _,
                } = self.stores.blueprint_time_control.update(
                    blueprint,
                    &re_viewer_context::TimeControlUpdateParams {
                        stable_dt,
                        more_data_is_streaming_in: true,
                        is_buffering: false,
                        should_diff_state: false,
                    },
                    None::<&AppBlueprintCtx<'_>>,
                );

                if needs_repaint == NeedsRepaint::Yes {
                    self.egui_ctx.request_repaint();
                }

                let undo_state = self
                    .stores
                    .blueprint_undo_state
                    .entry(blueprint.store_id().clone())
                    .or_default();
                // Apply changes to the blueprint time to the undo-state:
                if self.stores.blueprint_time_control.play_state() == PlayState::Following {
                    undo_state.redo_all();
                } else if let Some(time) = self.stores.blueprint_time_control.time_int() {
                    undo_state.set_redo_time(time);
                }
            }
        }

        // Tick time controls for preview recordings shown in grid or table cards.
        // Runs even when there's no active recording.
        if self.update_preview_time_controls(store_hub, stable_dt)
            == re_viewer_context::NeedsRepaint::Yes
        {
            self.egui_ctx.request_repaint();
        }
    }

    pub fn msg_receive_set(&self) -> &LogReceiverSet {
        &self.rx_log
    }

    /// The registry of component UIs used by the viewer.
    pub fn component_ui_registry_mut(&mut self) -> &mut ComponentUiRegistry {
        &mut self.registries.component_uis
    }

    /// Registers runtime reflection metadata for a custom archetype.
    ///
    /// Make sure to make reflection edits before sending any data to the viewer:
    /// Changes do not trigger reprocessing of existing data or invalidate cached visualizer matches.
    #[expect(clippy::needless_pass_by_ref_mut)] // Require exclusive viewer access while editing reflection.
    pub fn add_archetype_reflection(
        &mut self,
        archetype_name: re_sdk_types::ArchetypeName,
        archetype_reflection: re_sdk_types::reflection::ArchetypeReflection,
    ) {
        let mut reflection = self.registries.reflection.write();
        for field in &archetype_reflection.fields {
            let descriptor = field.component_descriptor(archetype_name);
            reflection
                .component_identifiers
                .entry(descriptor.component)
                .and_modify(|reflection| {
                    reflection.update_descriptor(descriptor.component_type, descriptor.archetype);
                })
                .or_insert_with(|| descriptor.into());
        }

        reflection
            .archetypes
            .insert(archetype_name, archetype_reflection);
    }

    /// Adds a new view class to the viewer and sets its reflection metadata.
    pub fn add_view_class<T: ViewClass + Default + 'static>(
        &mut self,
        view_reflection: re_sdk_types::reflection::ViewReflection,
    ) -> Result<(), ViewClassRegistryError> {
        self.registries.view_classes.add_class::<T>(
            &self.registries.reflection,
            &self.state.app_options,
            &mut self.registries.component_fallbacks,
        )?;
        self.registries
            .reflection
            .write()
            .views
            .insert(T::identifier(), view_reflection);
        Ok(())
    }

    /// Edits the viewer's runtime reflection metadata.
    ///
    /// Make sure to make reflection edits before sending any data to the viewer:
    /// Changes do not trigger reprocessing of existing data or invalidate cached visualizer matches.
    #[expect(clippy::needless_pass_by_ref_mut)] // Require exclusive viewer access while editing reflection.
    pub fn edit_reflection(
        &mut self,
        edit: impl FnOnce(&mut re_sdk_types::reflection::Reflection),
    ) {
        edit(&mut self.registries.reflection.write());
    }

    /// Extends an already registered view class with additional systems (visualizers, context systems, fallbacks, etc.).
    ///
    /// **WARNING:** Many parts of the viewer assume that all views & visualizers are registered before the first frame is rendered.
    /// Doing so later in the application life cycle may cause unexpected behavior.
    pub fn extend_view_class(
        &mut self,
        view_class: re_sdk_types::ViewClassIdentifier,
        register_fn: impl FnOnce(
            &mut re_viewer_context::ViewSystemRegistrator<'_>,
        ) -> Result<(), ViewClassRegistryError>,
    ) -> Result<(), ViewClassRegistryError> {
        self.registries.view_classes.extend_class(
            view_class,
            &self.registries.reflection,
            &self.state.app_options,
            &mut self.registries.component_fallbacks,
            register_fn,
        )
    }

    /// If we're on web and use web history this updates the
    /// web address bar and updates history.
    ///
    /// Otherwise this updates the viewer tracked history.
    fn update_history(&mut self, store_hub: &StoreHub) {
        if self
            .navigation
            .is_resolving_route(&self.state.redap_servers)
        {
            return;
        }

        if self.startup_options().web_history_enabled() {
            // We don't want to spam the web history API with changes, because
            // otherwise it will start complaining about it being an insecure
            // operation.
            //
            // This is a kind of hacky way to fix that: If there are currently any
            // inputs, don't update the web address bar. This works for most cases
            // because you need to hold down pointer to aggressively scrub, need to
            // hold down key inputs to quickly step through the timeline.
            #[cfg(target_arch = "wasm32")]
            if !self.egui_ctx.egui_is_using_pointer()
                && self
                    .egui_ctx
                    .input(|input| !input.any_touches() && input.keys_down.is_empty())
            {
                self.update_web_history(store_hub);
            }
        } else {
            self.update_viewer_history(store_hub);
        }
    }

    /// Updates the viewer tracked history
    fn update_viewer_history(&mut self, store_hub: &StoreHub) {
        let route = self.navigation.routes.history_route();

        let time_ctrl = route
            .recording_id()
            .and_then(|id| self.stores.time_control(id));

        let selection = self.selection_state.selected_items();

        let Ok(url) = ViewerUrl::from_context_expanded(store_hub, route, time_ctrl, selection)
        else {
            return;
        };

        self.navigation.history.update_current_url(url);
    }

    /// Updates the web address and web history.
    #[cfg(target_arch = "wasm32")]
    fn update_web_history(&self, store_hub: &StoreHub) {
        let route = self.navigation.routes.history_route();

        let time_ctrl = route
            .recording_id()
            .and_then(|id| self.stores.time_control(id));
        let selection = self.selection_state.selected_items();

        let Ok(url) = ViewerUrl::from_context_expanded(store_hub, route, time_ctrl, selection)
            .map(|mut url| {
                // We don't want to update the url while playing, so we use the last paused time.
                if let Some(fragment) = url.fragment_mut() {
                    fragment.when = time_ctrl.and_then(|time_ctrl| {
                        Some((
                            *time_ctrl.timeline_name(),
                            re_log_types::TimeCell {
                                typ: time_ctrl.time_type()?,
                                value: time_ctrl.last_paused_time()?.floor().into(),
                            },
                        ))
                    });
                }

                url
            })
            // History entries expect the url parameter, not the full url, therefore don't pass a base url.
            .and_then(|url| url.sharable_url(None))
        else {
            return;
        };

        re_log::trace!("Updating navigation bar");

        use re_log::ResultExt as _;

        use crate::web_history::{HistoryEntry, HistoryExt as _};
        use crate::web_tools::JsResultExt as _;

        /// Returns the url without the fragment
        fn strip_fragment(url: &str) -> &str {
            // Split by url code for '#', which is used for fragments.
            url.rsplit_once("%23").map_or(url, |(url, _)| url)
        }

        if let Some(history) = re_web::browser::history().ok_or_log_error() {
            let current_entry = history.current_entry().ok_or_log_js_error().flatten();
            let new_entry = HistoryEntry::new(url);
            if Some(&new_entry) != current_entry.as_ref() {
                // A browser startup entry has no Rerun state, so replace it to record the stable
                // route without adding a duplicate history entry.
                // If only the fragment has changed, replace the current entry as well.
                let only_fragment_changed = current_entry
                    .as_ref()
                    .and_then(|entry| {
                        Some((
                            entry.to_url().ok_or_log_js_error()?,
                            new_entry.to_url().ok_or_log_js_error()?,
                        ))
                    })
                    .is_some_and(|(current, new)| strip_fragment(&current) == strip_fragment(&new));
                if current_entry.is_none() || only_fragment_changed {
                    history.replace_entry(new_entry).ok_or_log_js_error();
                } else {
                    history.push_entry(new_entry).ok_or_log_js_error();
                }
            }
        }
    }

    pub fn auth_error_handler(sender: CommandSender) -> AuthErrorHandler {
        Arc::new(move |url, _err| {
            sender.send_system(SystemCommand::EditRedapServerModal(
                EditRedapServerModalCommand {
                    origin: url.origin.clone(),
                    open_on_success: Some(url.to_string()),
                    title: Some("Authenticate to see this recording".to_owned()),
                },
            ));
        })
    }

    /// Applies a fragment.
    ///
    /// Does *not* switch the active recording.
    fn go_to_dataset_data(&self, store_id: StoreId, fragment: re_uri::Fragment) {
        let time_commands = TimeControlCommand::from_url_fragment(&fragment);

        if let Some(selection) = fragment.selection {
            let re_log_types::DataPath {
                entity_path,
                instance,
                component,
            } = selection;

            let item = if let Some(component) = component {
                Item::from(re_log_types::ComponentPath::new(entity_path, component))
            } else if let Some(instance) = instance {
                Item::from(InstancePath::instance(entity_path, instance))
            } else {
                Item::from(entity_path)
            };

            self.command_sender
                .send_system(SystemCommand::set_selection(item));
        }

        if !time_commands.is_empty() {
            self.command_sender
                .send_system(SystemCommand::TimeControlCommands {
                    store_id: Some(store_id),
                    time_commands,
                    reply: None,
                });
        }
    }

    /// The route currently shown in the viewer.
    pub fn route(&self) -> &Route {
        self.navigation.routes.current()
    }

    /// The notification panel.
    pub fn notifications(&self) -> &notifications::NotificationUi {
        &self.notifications
    }

    /// Returns a [`re_chunk_store::LatestAtQuery`] for the active recording's current timeline
    /// position, suitable for querying frame data from [`App::recording_db`].
    pub fn current_query(&self) -> Option<re_chunk_store::LatestAtQuery> {
        let store_id = self.active_recording_id()?;
        self.stores
            .time_controls
            .get(store_id)
            .map(|tc| tc.current_query())
    }

    /// Loads dropped files, except that images go to the agent prompt when there is an
    /// `agent_drop_target`.
    fn handle_dropping_files(
        egui_ctx: &egui::Context,
        command_sender: &CommandSender,
        route: &Route,
        central_panel_rect: Option<egui::Rect>,
        agent_drop_target: Option<&re_agent_panel::ImageDropTarget>,
    ) {
        #![allow(clippy::allow_attributes, clippy::needless_continue)] // false positive, depending on target_arch

        ui::preview_files_being_dropped(egui_ctx, central_panel_rect, agent_drop_target);

        let dropped_files = egui_ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));

        if dropped_files.is_empty() {
            return;
        }

        egui_ctx.request_repaint();

        let mut force_store_info = false;

        for file in dropped_files {
            // Dropped files carry no position, so routing uses the file type.
            // On native platforms, position-based routing needs egui to expose winit 0.31's drag-position API.
            // See https://github.com/rust-windowing/winit/issues/1550 and
            // https://github.com/rust-windowing/winit/pull/4571.
            if let Some(agent_drop_target) = agent_drop_target
                && ui::is_agent_image_path(file.path())
            {
                add_dropped_image_to_agent_panel(egui_ctx, &agent_drop_target.images, &file);
                continue;
            }

            #[cfg(target_arch = "wasm32")]
            let Some(web_file) = file.web_file().cloned() else {
                continue;
            };

            let active_store_id = route
                .recording_id()
                .cloned()
                // Don't redirect data to the welcome screen.
                .filter(|store_id| store_id.application_id() != StoreHub::welcome_screen_app_id())
                .unwrap_or_else(|| {
                    // When we're on the welcome screen, there is no recording ID to recommend.
                    // But we want one, otherwise multiple things being dropped simultaneously on the
                    // welcome screen would end up in different recordings!

                    // If we don't have any application ID to recommend, use the source path as the application ID.
                    let application_id =
                        ApplicationId::new_or_unknown(file.path().display().to_string());

                    // NOTE: We don't override blueprints' store IDs anyhow, so it is sound to assume that
                    // this can only be a recording.
                    let recording_id = RecordingId::random();

                    // We're creating a recording just-in-time, directly from the viewer.
                    // We need those store infos or the data will just be silently ignored.
                    force_store_info = true;

                    StoreId::recording(application_id, recording_id)
                });

            cfg_select! {
                target_arch = "wasm32" => {
                    command_sender.send_system(SystemCommand::LoadDataSource(
                        LogDataSource::File {
                            file_source: FileSource::DragAndDrop {
                                recommended_store_id: Some(active_store_id),
                                force_store_info,
                            },
                            path: file.path().to_owned(),
                            file: web_file,
                        },
                    ));
                }
                _ => {
                    command_sender.send_system(SystemCommand::LoadDataSource(
                        LogDataSource::File {
                            file_source: FileSource::DragAndDrop {
                                recommended_store_id: Some(active_store_id),
                                force_store_info,
                            },
                            path: file.path().to_owned(),
                            assets: Vec::new(),
                        },
                    ));
                }
            }
        }
    }
}

/// Reads a dropped image file into the agent prompt.
fn add_dropped_image_to_agent_panel(
    egui_ctx: &egui::Context,
    agent_images: &re_agent_panel::DroppedImages,
    file: &egui::DroppedFileHandle,
) {
    re_tracing::profile_function!();

    cfg_select! {
        target_arch = "wasm32" => {
            let egui_ctx = egui_ctx.clone();
            let agent_images = agent_images.clone();
            let file = file.clone();
            re_async::spawn_local(async move {
                match file.bytes_async().await {
                    Ok(bytes) => {
                        agent_images.push(re_agent_panel::EncodedImage(bytes));
                        egui_ctx.request_repaint();
                    }
                    Err(err) => {
                        re_log::warn!(path = ?file.path(), "Could not read the dropped image: {err}");
                    }
                }
            });
        }
        _ => {
            let _ = egui_ctx; // The drop already requested a repaint.
            match file.bytes() {
                Ok(bytes) => agent_images.push(re_agent_panel::EncodedImage(bytes)),
                Err(err) => {
                    re_log::warn!(path = ?file.path(), "Could not read the dropped image: {err}");
                }
            }
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.custom_window_decorations() {
            [0.; 4] // transparent
        } else if visuals.dark_mode {
            [0., 0., 0., 1.]
        } else {
            [1., 1., 1., 1.]
        }
    }

    fn persist_egui_memory(&self) -> bool {
        self.startup.options.persist_state
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if !self.startup.options.persist_state {
            return;
        }

        re_tracing::profile_function!();

        storage.set_string(
            RERUN_VERSION_KEY,
            self.startup.build_info.version.to_string(),
        );
        storage.set_string(LAUNCH_COUNT_KEY, self.startup.launch_count.to_string());

        // Save the app state
        eframe::set_value(storage, eframe::APP_KEY, &self.state);
        eframe::set_value(
            storage,
            REDAP_TOKEN_KEY,
            &self.connections.registry.dump_tokens(),
        );

        // Save the blueprints
        // TODO(#2579): implement web-storage for blueprints as well
        let Self { store_hub, core } = self;
        if core.state.app_options.blueprint_gc {
            store_hub.gc_blueprints(&core.stores.blueprint_undo_state);
        }

        if let Err(err) = store_hub.save_app_blueprints() {
            re_log::error!("Saving application blueprints failed: {err}");
        }
        if let Err(err) = core.table_blueprints.save_persisted_blueprints(store_hub) {
            re_log::error!("Saving table blueprints failed: {err}");
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let Self { store_hub, core } = self;
        core.logic_impl(ctx, frame, store_hub);
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        cfg_select! {
            feature = "webview" => {
                self.core.webviews.update(ctx, output);
            }
            _ => {
                _ = (ctx, output);
            }
        }
    }

    /// Called when application need to be repainted
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // NOTE: Memory stats can be very costly to compute, so only do so if the dev panel is opened.
        let mem_usage_tree = self
            .dev_panel
            .open
            .then(|| re_byte_size::NamedMemUsageTree::new("App", self.capture_mem_usage_tree()));

        let Self { store_hub, core } = self;
        core.frame_ui(ui, frame, store_hub, mem_usage_tree);
    }

    #[cfg(target_arch = "wasm32")]
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(&mut *self)
    }
}

impl AppCore {
    fn frame_ui(
        &mut self,
        ui: &mut egui::Ui,
        frame: &eframe::Frame,
        store_hub: &mut StoreHub,
        mem_usage_tree: Option<re_byte_size::NamedMemUsageTree>,
    ) {
        ui.name_panel("Viewer");

        #[cfg(all(not(target_arch = "wasm32"), feature = "perf_telemetry_tracy"))]
        if let Some(tracy) = re_perf_telemetry::external::tracing_tracy::client::Client::running() {
            tracy.frame_mark();
        }

        #[cfg(not(target_arch = "wasm32"))]
        PendingProfileCapture::poll(&mut self.profiling.capture, ui.ctx());

        if let Some(seconds) = frame.info().cpu_usage {
            self.frame_time_history.add(ui.input(|i| i.time), seconds);
        }

        self.memory.external_memory_users.update();

        #[cfg(target_arch = "wasm32")]
        if self.startup.options.enable_history {
            // Handle pressing the back/forward mouse buttons explicitly, since eframe catches those.
            let back_pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1));
            let fwd_pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra2));

            if back_pressed {
                crate::web_history::go_back();
            }
            if fwd_pressed {
                crate::web_history::go_forward();
            }
        }

        self.connections
            .latency_trackers
            .update(&self.async_runtime, &self.connections.registry);

        // We move the time at the very start of the frame,
        // so that we always show the latest data when we're in "follow" mode.
        self.move_time(store_hub);

        // Update data source order so it's based on opening order.
        store_hub.update_data_source_order(&self.rx_log.sources());

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(resolution_in_points) = self.startup.options.resolution_in_points.take() {
            ui.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                resolution_in_points.into(),
            ));
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.capture.screenshotter.update(ui).quit {
            ui.send_viewport_cmd(egui::ViewportCommand::Close);
            // More frames may run before the window actually closes.
            return;
        }

        if self.app_options().memory_limit.is_unlimited() {
            // we only warn about high memory usage if the user hasn't specified a limit
            self.memory.ram_limit_warner.update();
        }

        #[cfg(target_arch = "wasm32")]
        if let Some(PendingFilePromise {
            recommended_store_id,
            force_store_info,
            promise,
        }) = &self.web.open_files_promise
            && let Some(files) = promise.ready()
        {
            for file in files {
                self.command_sender
                    .send_system(SystemCommand::LoadDataSource(LogDataSource::File {
                        file_source: FileSource::FileDialog {
                            recommended_store_id: recommended_store_id.clone(),
                            force_store_info: *force_store_info,
                        },
                        path: file.name().into(),
                        file: file.clone(),
                    }));
            }
            self.web.open_files_promise = None;
        }

        // NOTE: GPU resource stats are cheap to compute so we always do.
        let gpu_resource_stats = {
            re_tracing::profile_scope!("gpu_resource_stats");

            let egui_renderer = frame
                .wgpu_render_state()
                .expect("Failed to get frame render state")
                .renderer
                .read();

            let render_ctx = egui_renderer
                .callback_resources
                .get::<re_renderer::RenderContext>()
                .expect("Failed to get render context");

            // Query statistics before begin_frame as this might be more accurate if there's resources that we recreate every frame.
            render_ctx.gpu_resources.statistics()
        };

        // NOTE: Store and caching stats are very costly to compute: only do so if the dev panel
        // is opened.
        let store_stats = self.dev_panel.open.then(|| store_hub.stats());

        // do early, before doing too many allocations
        let store_bundle_for_streaming = self
            .dev_panel
            .open
            .then(|| store_hub.store_bundle() as &re_entity_db::StoreBundle);
        self.dev_panel.update(
            &gpu_resource_stats,
            store_stats.as_ref(),
            store_bundle_for_streaming,
        );

        self.purge_memory_if_needed(store_hub); // Call BEFORE `begin_frame_caches`

        // In some (rare) circumstances we run two egui passes in a single frame.
        // This happens on call to `egui::Context::request_discard`.
        let is_start_of_new_frame = ui.current_pass_index() == 0;
        if is_start_of_new_frame {
            // IMPORTANT: only call this once per FRAME even if we run multiple passes.
            // Otherwise we might incorrectly evict something that was invisible in the first (discarded) pass.
            store_hub.begin_frame_caches(self.active_recording_id()); // Call AFTER `purge_memory_if_needed`
            self.app_caches.begin_frame();
        }

        ui::file_saver_progress_ui(ui, &mut self.background_tasks); // toasts for background file saver

        if let Route::Loading(source) = self.navigation.routes.current() {
            if !self.msg_receive_set().contains(source) {
                // The stream finished and may have produced a recording without triggering
                // automatic navigation. So we try that before defaulting to showing the
                // Welcome screen.
                let loaded_recording = store_hub
                    .find_recording_store_by_source(source)
                    .map(|db| db.store_id().clone());

                if let Some(store_id) = loaded_recording {
                    re_log::debug!("Stream completed, navigating to loaded recording {store_id:?}");
                    store_hub.load_blueprint_and_caches(&store_id, &self.registries.view_classes);
                    self.selection_state
                        .set_selection(Item::StoreId(store_id.clone()));
                    self.navigation.routes.replace(Route::LocalRecording {
                        recording_id: store_id,
                    });
                } else if self.loading_errors.get(source).is_none() {
                    self.loading_errors.insert(
                        (**source).clone(),
                        "Data source finished without loading a recording".to_owned(),
                    );
                }
            }
        } else if !matches!(
            self.navigation.routes.current(),
            Route::ChunkStoreBrowser { .. }
        ) {
            // If the current route points to a stale recording, find a new valid state.
            let route_is_valid = self
                .navigation
                .routes
                .current()
                .recording_id()
                .is_none_or(|recording_id| store_hub.entity_db(recording_id).is_some());

            if !route_is_valid {
                let any_other_app_id: Option<ApplicationId> = store_hub
                    .store_bundle()
                    .entity_dbs()
                    .map(|db| db.application_id())
                    .filter(|app_id| *app_id != StoreHub::welcome_screen_app_id())
                    .min()
                    .cloned();
                if let Some(app_id) = any_other_app_id {
                    store_hub.load_legacy_path_blueprint_for_app(&app_id);
                    if let Some(recording_id) = store_hub.earliest_recording_for_app(&app_id) {
                        store_hub.load_blueprint_and_caches(
                            &recording_id,
                            &self.registries.view_classes,
                        );
                        self.selection_state
                            .set_selection(Item::StoreId(recording_id.clone()));
                        self.navigation
                            .routes
                            .replace(Route::LocalRecording { recording_id });
                    } else {
                        self.navigation.routes.reset();
                    }
                } else {
                    self.navigation.routes.reset();
                }
            }
        }

        {
            let active_route = self.navigation.routes.current();

            if let Some(table_ref) = active_route.table_reference()
                && let Err(err) = self
                    .table_blueprints
                    .ensure_active_blueprint(&table_ref, store_hub)
            {
                re_log::error_once!("Failed to ensure an active table blueprint: {err}");
            }

            store_hub.ensure_active_blueprint_for_route(active_route);
            let active_time_ctrl = self.route_time_snapshot(store_hub, active_route);

            let storage_context = store_hub.storage_context();
            let store_context = active_time_ctrl
                .as_ref()
                .and_then(|time_ctrl| store_hub.active_store_context(active_route, time_ctrl));

            let blueprint = store_hub.active_blueprint_for_route(active_route);
            let blueprint_query = self
                .stores
                .blueprint_query_for_viewer(&self.state.app_options, blueprint);

            let app_blueprint = AppBlueprint::new(
                blueprint,
                &blueprint_query,
                ui,
                self.panel_state_overrides.active(),
            );

            let central_panel_rect = self.ui_impl(
                ui,
                frame,
                &app_blueprint,
                &gpu_resource_stats,
                store_context.as_ref(),
                &storage_context,
                mem_usage_tree,
                store_stats.as_ref(),
            );

            self.modals.ui(
                ui,
                &self.startup.build_info,
                frame.wgpu_render_state(),
                &mut self.state.app_options,
                &self.command_sender,
                store_context.as_ref().map(|ctx| ctx.recording_store_id()),
            );

            if self.custom_window_frame() {
                ui::paint_custom_window_frame(ui);
            }

            let commands = self.command_context(storage_context.hub, store_context.as_ref());
            let cmd_env = &commands.environment;

            #[cfg(target_os = "macos")]
            if self.uses_native_menu() {
                crate::native_menu::update(ui.ctx(), &commands);
            }

            // Handle keyboard shortcuts, now that we have a live `CommandEnvironment`:
            {
                use re_viewer_context::RecordingCommandSender as _;

                // Non-timeline shortcuts, resolved against the current environment:
                if let Some(bound) = re_viewer_context::listen_for_kb_shortcuts(ui.ctx(), cmd_env)
                    .and_then(|command| commands.resolve(command.kind()))
                {
                    self.command_sender.send_command(bound);
                }

                // Timeline shortcuts (space/arrows/home/end) were consumed early in
                // `on_begin_pass` and stashed; pair them with the live recording here:
                let pending_timeline = ui.ctx().data_mut(|data| {
                    let key = pending_timeline_shortcut_key();
                    let kind = data.get_temp::<RecordingCommandKind>(key);
                    data.remove::<RecordingCommandKind>(key);
                    kind
                });
                if let Some(cmd) = pending_timeline.and_then(|kind| kind.for_environment(cmd_env)) {
                    self.command_sender.send_recording_command(cmd);
                }
            }

            let mut cmd_palette_provider = crate::command_palette::CommandPaletteProviderImpl {
                agent_setup_done: self.state.agent_settings.setup_done,
                recording: store_context.as_ref().map(|ctx| ctx.recording()),
                redap_servers: &self.state.redap_servers,
                commands,
            };
            if let Some(cmd) = self.cmd_palette.show(ui.ctx(), &mut cmd_palette_provider) {
                match cmd {
                    CommandPaletteAction::AskAgent(prompt) => self.ask_agent(prompt),
                    CommandPaletteAction::SetUpAgent => {
                        self.state.agent_panel_open = true;
                    }
                    CommandPaletteAction::Command(cmd) => self.command_sender.send_command(cmd),
                    CommandPaletteAction::SelectEntityPath(entity_path) => {
                        self.command_sender
                            .send_system(SystemCommand::set_selection(Item::from(
                                entity_path.clone(),
                            )));
                        self.command_sender
                            .send_system(SystemCommand::SetFocus(entity_path.into()));
                    }
                    CommandPaletteAction::SelectComponentPath(component_path) => {
                        let item = Item::from(component_path);
                        self.command_sender
                            .send_system(SystemCommand::set_selection(item.clone()));
                        self.command_sender
                            .send_system(SystemCommand::SetFocus(item.into()));
                    }
                    CommandPaletteAction::SelectRedapServer(origin) => {
                        self.select_and_navigate_to(&Item::RedapServer(origin));
                    }
                    CommandPaletteAction::SelectRedapEntry {
                        origin, entry_id, ..
                    } => {
                        self.select_and_navigate_to(&Item::RedapEntry {
                            origin,
                            kind: re_viewer_context::RedapEntryKind::Entry(entry_id),
                        });
                    }
                    CommandPaletteAction::OpenUrl(url) => {
                        match ViewerUrl::parse_with_options(
                            url.as_str(),
                            &re_data_source::FromUriOptions {
                                accept_extensionless_http: true,
                            },
                        ) {
                            Ok(url) => {
                                url.open(
                                    ui,
                                    &OpenUrlOptions {
                                        recording_open_behavior:
                                            RecordingOpenBehavior::OpenAndSelect,
                                        show_loader: true,
                                    },
                                    &self.command_sender,
                                );
                            }
                            Err(err) => {
                                re_log::warn!("{err}");
                            }
                        }

                        // Note that we can't use `ui.open_url(egui::OpenUrl::same_tab(uri))` here because..
                        // * the url redirect in `check_for_clicked_hyperlinks` wouldn't be hit
                        // * we don't actually want to open any URLs in the browser here ever, only ever into the current viewer
                    }
                }
            }

            let route = self.navigation.routes.current().clone();
            let agent_drop_target = self
                .agent_panel_open()
                .then(|| self.agent_panel.image_drop_target())
                .flatten();
            Self::handle_dropping_files(
                ui,
                &self.command_sender,
                &route,
                central_panel_rect,
                agent_drop_target.as_ref(),
            );

            // Run pending commands last (so we don't have to wait for a repaint before they are run):
            self.run_pending_ui_commands(
                ui,
                &app_blueprint,
                &storage_context,
                store_context.as_ref(),
                &route,
            );
            self.run_pending_recording_commands(
                ui,
                &app_blueprint,
                &storage_context,
                store_context.as_ref(),
            );
        }
        self.run_pending_system_commands(store_hub, ui);

        self.update_history(store_hub);

        self.capture.screenshots.process_delivered(
            &self.egui_ctx,
            &self.command_sender,
            self.startup.main_thread_token,
        );

        self.audio_output.finish_ui_pass(ui.will_discard());
    }
}

impl MemUsageTreeCapture for App {
    fn capture_mem_usage_tree(&self) -> MemUsageTree {
        re_tracing::profile_function!();
        let mut node = re_byte_size::MemUsageNode::default();
        node.add("app_caches", self.app_caches.capture_mem_usage_tree());
        node.add("store_states", self.stores.capture_mem_usage_tree());
        node.add("view_states", self.view_states.capture_mem_usage_tree());
        node.add("rx_log", self.rx_log.capture_mem_usage_tree());
        node.add("store_hub", self.store_hub.capture_mem_usage_tree());
        node.add(
            "connection_registry",
            self.connections.registry.capture_mem_usage_tree(),
        );
        node.add(
            "store_subscribers",
            re_chunk_store::ChunkStore::capture_all_subscribers_mem_usage_tree(),
        );

        let mut globals = re_byte_size::MemUsageNode::new();
        globals.add(
            "forgiving_parse_cache",
            re_log_types::forgiving_parse_cache_bytes_used(),
        );
        globals.add("string_interner", re_string_interner::bytes_used() as u64);
        node.add("globals", globals.into_tree());

        node.into_tree()
    }
}

#[cfg(target_arch = "wasm32")]
fn blueprint_loader(component_reflection: Arc<ComponentReflectionMap>) -> BlueprintPersistence {
    // TODO(#2579): implement persistence for web
    noop_blueprint_loader(component_reflection)
}

#[cfg(not(target_arch = "wasm32"))]
fn blueprint_loader(component_reflection: Arc<ComponentReflectionMap>) -> BlueprintPersistence {
    use anyhow::Context as _;
    use re_entity_db::StoreBundle;
    use re_viewer_context::store_hub::BlueprintPersistenceKey;

    use crate::saving::blueprint_path;

    fn load_blueprint_from_disk(
        key: &BlueprintPersistenceKey,
    ) -> anyhow::Result<Option<StoreBundle>> {
        let blueprint_path = blueprint_path(key)?;
        if !blueprint_path.exists() {
            return Ok(None);
        }

        re_log::debug!("Trying to load blueprint from {blueprint_path:?}");

        Ok(crate::loading::load_blueprint_file(&blueprint_path))
    }

    fn save_blueprint_to_disk(
        key: &BlueprintPersistenceKey,
        blueprint: &EntityDb,
    ) -> anyhow::Result<()> {
        let blueprint_path = blueprint_path(key)?;
        if let Some(parent) = blueprint_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Could not create blueprint directory: {parent:?}"))?;
        }

        let messages = blueprint.to_messages(None);
        let rrd_version = blueprint
            .store_info()
            .and_then(|info| info.store_version)
            .unwrap_or(re_build_info::CrateVersion::LOCAL);

        // TODO(jleibs): Should we push this into a background thread? Blueprints should generally
        // be small & fast to save, but maybe not once we start adding big pieces of user data?
        crate::saving::encode_to_file(rrd_version, &blueprint_path, messages)?;

        re_log::debug!("Saved blueprint to {blueprint_path:?}");

        Ok(())
    }

    BlueprintPersistence {
        loader: Some(Box::new(load_blueprint_from_disk)),
        exists_check: Some(Box::new(|key| {
            blueprint_path(key).is_ok_and(|path| path.exists())
        })),
        saver: Some(Box::new(save_blueprint_to_disk)),
        validator: Some(Box::new(move |blueprint| {
            crate::blueprint::validate_blueprint(blueprint, &component_reflection)
        })),
        deleter: Some(Box::new(crate::saving::delete_blueprint)),
        table_blueprint_clearer: Some(Box::new(crate::saving::clear_table_blueprints)),
        app_blueprint_clearer: Some(Box::new(crate::saving::clear_app_blueprints)),
        legacy_path_blueprint_loader: Some(Box::new(crate::saving::load_legacy_path_blueprint)),
        legacy_path_blueprint_deleter: Some(Box::new(crate::saving::delete_legacy_path_blueprint)),
    }
}

/// No-op blueprint persistence used on wasm. Also used in tests so that on-disk blueprints from
/// the developer's running viewer don't leak into the test environment.
fn noop_blueprint_loader(
    component_reflection: Arc<ComponentReflectionMap>,
) -> BlueprintPersistence {
    BlueprintPersistence {
        validator: Some(Box::new(move |blueprint| {
            crate::blueprint::validate_blueprint(blueprint, &component_reflection)
        })),
        ..Default::default()
    }
}
