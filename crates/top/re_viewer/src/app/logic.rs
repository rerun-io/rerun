use std::str::FromStr as _;

use ahash::HashMap;
use re_entity_db::LogSource;
use re_log_channel::{
    BlueprintTarget, DataSourceMessage, DefaultBlueprintRegistration, RecordingOpenBehavior,
    ViewerControlCommand,
};
use re_log_msg::{LogMsg, TableMsg};
use re_log_types::{StoreId, StoreKind};
use re_viewer_context::{
    Item, Route, StoreHub, SystemCommand, SystemCommandSender as _, TableStore,
};

use crate::app_blueprint::AppBlueprint;

use super::viewer_control::serve_egui_inspect_request;

use super::{AppCore, BlueprintStream, WindowDecorationsRequest};

impl AppCore {
    /// Called before each call to `ui`, but ALSO when the app is
    /// hidden (occluded, minimized, …) if something has called `request_repaint`.
    ///
    /// We put things here that are unrelated to the UI,
    /// and that we still want to happen if the application is hidden.
    pub(super) fn logic_impl(
        &mut self,
        egui_ctx: &egui::Context,
        _frame: &mut eframe::Frame,
        store_hub: &mut StoreHub,
    ) {
        {
            // Respect memory budget:
            self.purge_memory_if_needed(store_hub); // Call BEFORE `begin_frame_caches`

            if self.app_options().blueprint_gc {
                store_hub.gc_blueprints(&self.stores.blueprint_undo_state);
            }
        }

        {
            // Download/ingest data:
            self.receive_messages(store_hub, egui_ctx);
            for re_agent_panel::ViewerControlCall { request, on_done } in
                self.agent_panel.take_viewer_control_calls()
            {
                self.serve_viewer_control(request, on_done, store_hub, egui_ctx);
            }
            // TODO(RR-4859, RR-4853): remove once the Rerun DB server sends an event for every change.
            for origin in self.agent_panel.take_changed_catalogs() {
                self.command_sender
                    .send_system(SystemCommand::RefreshRedapServer(origin));
            }
            self.receive_fetched_chunks(store_hub);
            self.prefetch_chunks(store_hub);
        }

        self.run_pending_system_commands(store_hub, egui_ctx);

        {
            // We also need to check for UI commands, especially `UICommand::Quit`.

            let route = self.navigation.routes.current().clone();

            store_hub.ensure_active_blueprint_for_route(&route);
            let active_time_ctrl = self.route_time_snapshot(store_hub, &route);

            let storage_context = store_hub.storage_context();
            let store_context = active_time_ctrl
                .as_ref()
                .and_then(|time_ctrl| store_hub.active_store_context(&route, time_ctrl));

            // The menu might be visible while the viewer is minimized, so we also handle these
            // commands here
            #[cfg(target_os = "macos")]
            if self.uses_native_menu() {
                let pending = crate::native_menu::take_pending();
                if !pending.is_empty() {
                    let commands =
                        self.command_context(storage_context.hub, store_context.as_ref());
                    for command in pending
                        .into_iter()
                        .filter_map(|kind| commands.resolve(kind))
                    {
                        crate::command_catalog::dispatch(command, &self.command_sender);
                    }
                }
            }

            let blueprint = store_hub.active_blueprint_for_route(&route);
            let blueprint_query = self
                .stores
                .blueprint_query_for_viewer(&self.state.app_options, blueprint);

            let app_blueprint = AppBlueprint::new(
                blueprint,
                &blueprint_query,
                egui_ctx,
                self.panel_state_overrides.active(),
            );
            self.run_pending_ui_commands(
                egui_ctx,
                &app_blueprint,
                &storage_context,
                store_context.as_ref(),
                &route,
            );
            // Here too, and not only in `ui`, so that a hidden viewer still runs them. A
            // viewer-control request waits for them.
            self.run_pending_recording_commands(
                egui_ctx,
                &app_blueprint,
                &storage_context,
                store_context.as_ref(),
            );
        }

        // The commands above may queue system commands, and answer viewer-control requests that
        // wait on them.
        self.run_pending_system_commands(store_hub, egui_ctx);

        self.stores.cleanup(store_hub);
        if let Some(preview_state) = &mut self.view_states.preview_state {
            preview_state.cleanup_recordings(|id| store_hub.store_bundle().contains(id));
        }

        // Hidden windows must advance the countdown to request the frame capture.
        #[cfg(not(target_arch = "wasm32"))]
        if self.capture.screenshotter.update(egui_ctx).quit {
            egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.capture.screenshots.process_delivered(
            egui_ctx,
            &self.command_sender,
            self.startup.main_thread_token,
        );

        self.sync_native_window_decorations(egui_ctx);
    }

    /// Hand the window decorations over to the OS, or take them over ourselves.
    ///
    /// Only this may act on [`re_viewer_context::AppOptions::custom_window_decorations`];
    /// everything that paints must use [`Self::custom_window_decorations`] instead, so
    /// that a mid-frame toggle takes effect on the next frame rather than halfway through
    /// this one.
    fn sync_native_window_decorations(&mut self, egui_ctx: &egui::Context) {
        if !re_ui::supports_custom_decorations(egui_ctx.os()) {
            return;
        }

        let desired = self.app_options().custom_window_decorations;
        let request = if desired {
            WindowDecorationsRequest::Custom
        } else {
            WindowDecorationsRequest::Native
        };
        if self.window_decorations_request == request {
            return;
        }
        self.window_decorations_request = request;

        egui_ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!desired));

        // The window always has an alpha-capable surface where custom decorations are
        // possible (see `eframe_options`), because that cannot be changed after creation.
        // Send this even when `desired` is false, or the window may stay transparent.
        egui_ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(desired));
    }

    fn receive_messages(&mut self, store_hub: &mut StoreHub, egui_ctx: &egui::Context) {
        re_tracing::profile_function!();

        let start = web_time::Instant::now();

        while let Some((channel_source, msg)) = self.rx_log.try_recv() {
            re_log::trace!("Received a message from {channel_source:?}"); // Used by `test_ui_wakeup` test app!

            self.loading_errors.clear(&channel_source);

            let msg = match msg.payload {
                re_log_channel::SmartMessagePayload::Msg(msg) => msg,

                re_log_channel::SmartMessagePayload::Flush { on_flush_done } => {
                    re_tracing::profile_scope!("on_flush_done");
                    on_flush_done();
                    continue;
                }

                re_log_channel::SmartMessagePayload::Quit(err) => {
                    if let Some(err) = err {
                        re_log::error!(
                            "{}",
                            re_error::format_with_details(
                                format!("Data source failed: {err}"),
                                format!("Source: {}", msg.source),
                            )
                        );
                        let error = err.to_string();
                        self.loading_errors
                            .insert(channel_source.as_ref().clone(), error);
                    } else {
                        re_log::debug!("Data source {} has finished", msg.source);
                    }
                    self.remove_blueprint_to_activate_for_ended_stream(&channel_source);
                    continue;
                }
            };

            // We centralize "new store" detection and `data_source` attachment here, so that the `on_new_store`
            // side effects (like `set_opened(true)` for `OpenAndSelect`) fire regardless of which message type
            // happens to come first.
            let msg_store_id = match &msg {
                DataSourceMessage::RrdManifest { store_id, .. }
                | DataSourceMessage::RrdManifestComplete(store_id) => Some(store_id.clone()),
                DataSourceMessage::LogMsg(log_msg) => Some(log_msg.store_id().clone()),
                DataSourceMessage::DefaultBlueprintRegistration(_)
                | DataSourceMessage::TableMsg(_)
                | DataSourceMessage::ViewerControl(_) => None,
            };

            if !self.is_from_latest_blueprint_stream(&msg, &channel_source) {
                re_log::debug!(
                    "Ignoring a message from an older stream of the same blueprint from {channel_source}"
                );
                continue;
            }

            let maybe_new_store = msg_store_id
                .as_ref()
                .filter(|sid| !store_hub.store_bundle().contains(sid));

            if let Some(sid) = &msg_store_id {
                let entity_db = store_hub.entity_db_entry(sid);
                entity_db.add_data_source(&channel_source);
            }

            match msg {
                DataSourceMessage::RrdManifest { store_id, manifest } => {
                    let entity_db = store_hub.entity_db_entry(&store_id);
                    let store_events = entity_db.add_rrd_manifest_message(manifest);

                    if let Some((entity_db, cache)) =
                        store_hub.entity_db_and_cache(&store_id, &self.registries.view_classes)
                    {
                        cache.on_store_events(&store_events, entity_db);
                    }
                }

                DataSourceMessage::RrdManifestComplete(store_id) => {
                    let entity_db = store_hub.entity_db_entry(&store_id);
                    entity_db.mark_rrd_manifest_complete();
                }

                DataSourceMessage::LogMsg(msg) => {
                    self.receive_log_msg(&msg, store_hub, egui_ctx, &channel_source);
                }

                DataSourceMessage::DefaultBlueprintRegistration(registration) => {
                    self.receive_default_blueprint_registration(registration, store_hub);
                }

                DataSourceMessage::TableMsg(table) => {
                    self.receive_table_msg(store_hub, egui_ctx, table);
                }

                DataSourceMessage::ViewerControl(command) => {
                    self.receive_viewer_control_command(
                        command,
                        &channel_source,
                        store_hub,
                        egui_ctx,
                    );
                }
            }

            // Handle any action that is triggered by a new store _after_ processing the message
            // that caused it.
            if let Some(sid) = &maybe_new_store {
                self.on_new_store(egui_ctx, sid, &channel_source, store_hub);
            }

            if start.elapsed() > web_time::Duration::from_millis(10) {
                egui_ctx.request_repaint(); // make sure we keep receiving messages asap
                break; // don't block the main thread for too long
            }
        }

        // Run pending system commands in case any of the messages resulted in additional commands.
        // This avoid further frame delays on these commands.
        self.run_pending_system_commands(store_hub, egui_ctx);
    }

    /// Returns false for a blueprint message from a Rerun DB server stream when a later stream of
    /// the same blueprint has started.
    ///
    /// Each stream of a blueprint starts with a [`LogMsg::SetStoreInfo`], which makes that stream
    /// the latest one. A Rerun DB server sends a [`LogMsg::BlueprintActivationCommand`] or a
    /// [`DefaultBlueprintRegistration`] once it has sent all of a blueprint, which makes the
    /// latest stream of that blueprint complete.
    fn is_from_latest_blueprint_stream(
        &mut self,
        msg: &DataSourceMessage,
        channel_source: &LogSource,
    ) -> bool {
        if !matches!(channel_source, LogSource::RedapGrpcStream { .. }) {
            return true;
        }

        let blueprint_id = match msg {
            DataSourceMessage::LogMsg(log_msg) => log_msg.store_id(),
            DataSourceMessage::RrdManifest { store_id, .. }
            | DataSourceMessage::RrdManifestComplete(store_id) => store_id,
            DataSourceMessage::DefaultBlueprintRegistration(registration) => {
                &registration.blueprint_id
            }
            DataSourceMessage::TableMsg(_) | DataSourceMessage::ViewerControl(_) => return true,
        };
        if !blueprint_id.is_blueprint() {
            return true;
        }

        if matches!(msg, DataSourceMessage::LogMsg(LogMsg::SetStoreInfo(_))) {
            self.latest_blueprint_streams.insert(
                blueprint_id.clone(),
                BlueprintStream {
                    source: channel_source.clone(),
                    is_complete: false,
                },
            );
            return true;
        }

        let Some(latest) = self.latest_blueprint_streams.get_mut(blueprint_id) else {
            return true;
        };
        if latest.source != *channel_source {
            return false;
        }

        if matches!(
            msg,
            DataSourceMessage::LogMsg(LogMsg::BlueprintActivationCommand(_))
                | DataSourceMessage::DefaultBlueprintRegistration(_)
        ) {
            latest.is_complete = true;
        }
        true
    }

    fn receive_default_blueprint_registration(
        &mut self,
        registration: DefaultBlueprintRegistration,
        store_hub: &mut StoreHub,
    ) {
        let DefaultBlueprintRegistration {
            blueprint_id,
            target,
        } = registration;

        match target {
            BlueprintTarget::Application(app_id) => {
                if blueprint_id.application_id() != &app_id {
                    re_log::warn!(
                        "Received a blueprint registration whose application target does not match its store ID"
                    );
                    return;
                }
                if let Err(err) = store_hub.set_default_blueprint_for_app(&blueprint_id) {
                    re_log::warn!("Failed to register application blueprint: {err}");
                }
            }

            BlueprintTarget::Table(table_ref) => {
                if let Err(err) = self.table_blueprints.set_default_blueprint(
                    &table_ref,
                    &blueprint_id,
                    store_hub,
                ) {
                    re_log::warn!("Failed to register table blueprint: {err}");
                }
            }
        }
    }

    /// There is logic duplicated between this and [`Self::prefetch_chunks`].
    /// Make sure they are kept in sync!
    fn receive_log_msg(
        &mut self,
        msg: &LogMsg,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
        channel_source: &LogSource,
    ) {
        re_tracing::profile_function!();

        let store_id = msg.store_id();

        if store_hub.is_active_blueprint(store_id) {
            // TODO(#5514): handle loading of active blueprints.
            re_log::warn_once!(
                "Loading a blueprint {store_id:?} that is active. See https://github.com/rerun-io/rerun/issues/5514 for details."
            );
        }

        // A blueprint from a Rerun DB server has the same store id every time it is streamed, and
        // each stream holds all of its data, so a new stream replaces what the store had.
        if matches!(msg, LogMsg::SetStoreInfo(_))
            && store_id.is_blueprint()
            && matches!(channel_source, LogSource::RedapGrpcStream { .. })
            && store_hub
                .entity_db(store_id)
                .is_some_and(|db| db.num_physical_chunks() > 0)
        {
            store_hub.clear_store_data(store_id);
        }

        // NOTE: store materialization, `data_source` attachment, and the `on_new_store`
        // dispatch are handled in `receive_messages` so that they also fire for stores first
        // introduced by `RrdManifest` / `RrdManifestComplete` messages.
        let entity_db = store_hub.entity_db_entry(store_id);
        let was_empty = entity_db.num_physical_chunks() == 0;
        let entity_db_add_result = entity_db.add_log_msg(msg);

        match entity_db_add_result {
            Ok(store_events) => {
                self.process_store_events_for_db(store_hub, store_id, &store_events);
            }

            Err(err) => {
                re_log::error_once!("Failed to add incoming msg: {err}");
            }
        }

        // Need to reborrow as read-only since we passed store_hub as mutable earlier.
        let entity_db = store_hub
            .entity_db(store_id)
            .expect("Just queried it mutable and that was fine.");

        // Note: some of the logic above is duplicated in `fn prefetch_chunks`.
        // Make sure they are kept in sync!

        let is_empty = entity_db.num_physical_chunks() == 0;
        if was_empty && !is_empty {
            // Hack: we cannot go to a specific timeline or entity until we know about it.
            // Now we _hopefully_ do. The `LogMsg` could also belong to the blueprint, so
            // we need to check for that as well.
            if let LogSource::RedapGrpcStream { uri, .. } = channel_source
                && let Some(uri_store_id) = uri.store_id()
                && &uri_store_id == store_id
            {
                self.go_to_dataset_data(uri_store_id, uri.fragment.clone());
            }
        }

        #[expect(clippy::match_same_arms)]
        match &msg {
            LogMsg::SetStoreInfo(_) => {
                // Causes a new store typically. But that's handled below via `on_new_store`.
            }

            LogMsg::ArrowMsg(_, _) => {
                // Handled by `EntityDb::add`.
            }

            LogMsg::BlueprintActivationCommand(cmd) => match store_id.kind() {
                StoreKind::Recording => {
                    re_log::debug!(
                        "Unexpected `BlueprintActivationCommand` message for {store_id:?}"
                    );
                }
                StoreKind::Blueprint => {
                    if let Some(info) = entity_db.store_info() {
                        re_log::trace!(
                            "Activating blueprint that was loaded from {channel_source}"
                        );
                        let app_id = info.application_id().clone();
                        if cmd.make_default {
                            store_hub
                                .set_default_blueprint_for_app(store_id)
                                .unwrap_or_else(|err| {
                                    re_log::warn!("Failed to make blueprint default: {err}");
                                });
                        }
                        if cmd.make_active {
                            self.activate_received_blueprint(store_hub, channel_source, store_id);
                        }

                        // A blueprint streamed from a Rerun DB server becomes active without a
                        // change of route.
                        if cmd.make_active
                            && !matches!(channel_source, LogSource::RedapGrpcStream { .. })
                        {
                            // Switch to this app, e.g. on drag-and-drop of a blueprint file

                            if self.navigation.routes.current().app_id() != Some(&app_id) {
                                // Switch to this app:

                                store_hub.load_legacy_path_blueprint_for_app(&app_id);
                                if let Some(recording_id) =
                                    store_hub.earliest_recording_for_app(&app_id)
                                {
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
                                    // TODO(RR-3713): show a blueprint for it anyway
                                    re_log::debug_once!(
                                        "Received BlueprintActivationCommand for app '{app_id}', but we have no recording for it"
                                    );
                                }
                            }

                            // If the viewer is in the background, tell the user that it has received something new.
                            egui_ctx.send_viewport_cmd(
                                egui::ViewportCommand::RequestUserAttention(
                                    egui::UserAttentionType::Informational,
                                ),
                            );
                        }
                    } else {
                        re_log::warn!(
                            "Got ActivateStore message without first receiving a SetStoreInfo"
                        );
                    }
                }
            },
        }
    }

    fn process_store_events_for_db(
        &self,
        store_hub: &mut StoreHub,
        store_id: &StoreId,
        store_events: &[re_chunk_store::ChunkStoreEvent],
    ) {
        re_tracing::profile_function!();

        // Keep all caches up to date, even if they're in the background.
        // This ensures that when we switch to a different recording, the caches are already valid.
        if let Some((entity_db, cache)) =
            store_hub.entity_db_and_cache(store_id, &self.registries.view_classes)
        {
            cache.on_store_events(store_events, entity_db);
            Self::detect_static_temporal_components(entity_db, store_events);
        }

        self.validate_loaded_events(store_events);
    }

    fn detect_static_temporal_components(
        entity_db: &re_entity_db::EntityDb,
        store_events: &[re_chunk_store::ChunkStoreEvent],
    ) {
        if entity_db.store_kind() != StoreKind::Recording {
            return;
        }

        use std::sync::atomic::{AtomicBool, Ordering};

        static DETECTED: AtomicBool = AtomicBool::new(false);
        if DETECTED.load(Ordering::Relaxed) {
            return;
        }

        let engine = entity_db.storage_engine();
        let store = engine.store();
        for event in store_events {
            let Some(addition) = event.to_addition() else {
                continue;
            };
            let chunk = addition.delta_chunk();
            let entity_path = chunk.entity_path();
            for descriptor in chunk.components().component_descriptors() {
                let component = descriptor.component;
                if store.num_physical_static_events_for_component(entity_path, component) > 0
                    && store.num_physical_temporal_events_for_component_on_all_timelines(
                        entity_path,
                        component,
                    ) > 0
                {
                    if !DETECTED.swap(true, Ordering::Relaxed) {
                        re_analytics::record(|| {
                            re_analytics::event::StaticTemporalComponentDetected {}
                        });
                    }
                    return;
                }
            }
        }
    }

    fn receive_table_msg(
        &self,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
        table: TableMsg,
    ) {
        re_tracing::profile_function!();

        let TableMsg { id, data } = table;

        // TODO(grtlr): For now we don't append anything to existing stores and always replace.
        // TODO(ab): When we actually append to existing table, we will have to clear the UI
        // cache by calling `DataFusionTableWidget::clear_state`.
        let store = TableStore::default();
        if let Err(err) = store.add_record_batch(data) {
            re_log::error!("Failed to load table {id}: {err}");
        } else {
            if store_hub.insert_table_store(id.clone(), store).is_some() {
                re_log::debug!("Overwritten table store with id: `{id}`");
            } else {
                re_log::debug!("Inserted table store with id: `{id}`");
            }
            self.command_sender
                .send_system(SystemCommand::set_selection(
                    re_viewer_context::Item::TableId(id),
                ));

            // If the viewer is in the background, tell the user that it has received something new.
            egui_ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
    }

    fn on_new_store(
        &mut self,
        egui_ctx: &egui::Context,
        store_id: &StoreId,
        channel_source: &LogSource,
        store_hub: &mut StoreHub,
    ) {
        let mut open_behavior = channel_source.open_behavior();
        if open_behavior == RecordingOpenBehavior::OpenAndSelect
            && matches!(channel_source, LogSource::Sdk | LogSource::MessageRelay(_))
            && !self.app_options().switch_to_streamed_recordings
            && shown_recording_id(self.navigation.routes.current())
                .is_some_and(|id| id != store_id && store_hub.entity_db(id).is_some())
        {
            open_behavior = RecordingOpenBehavior::Open;
        }

        match open_behavior {
            RecordingOpenBehavior::Background => {
                // Background streams (previews) skip the blueprint download.
                if store_id.kind() == StoreKind::Recording {
                    store_hub.set_blueprint_pending(store_id, true);

                    // The user may have already opened the segment while this preview stream was
                    // still in flight.
                    if store_hub.is_opened(store_id) {
                        self.fetch_pending_blueprint(store_hub, store_id);
                    }
                }
            }

            RecordingOpenBehavior::Open => {
                if store_id.kind() == StoreKind::Recording {
                    store_hub.set_opened(store_id, true);
                }
            }

            RecordingOpenBehavior::OpenAndSelect => {
                // Set the recording-id after potentially creating the store in the hub.
                // This ordering is important because the `StoreHub` internally
                // updates the app-id when changing the recording.
                match store_id.kind() {
                    StoreKind::Recording => {
                        re_log::trace!("Opening a new recording: '{store_id:?}'");
                        self.make_store_active_and_highlight(store_hub, egui_ctx, store_id);
                    }
                    StoreKind::Blueprint => {
                        // We wait with activating blueprints until they are fully loaded,
                        // so that we don't run heuristics on half-loaded blueprints.
                        // Otherwise on a mixed connection (SDK sending both blueprint and recording)
                        // the blueprint won't be activated until the whole _recording_ has finished loading.
                    }
                }
            }
        }

        let entity_db = store_hub.entity_db_entry(store_id);
        let is_example = entity_db.store_class().is_example();

        if cfg!(target_arch = "wasm32")
            && !self.startup.options.is_in_notebook
            && !is_example
            && re_ui::discovery::Message::NativeViewerTip.is_unlocked(egui_ctx)
        {
            use std::sync::Once;
            static ONCE: Once = Once::new();
            ONCE.call_once(|| {
                // Tell the user there is a faster native viewer they can use instead of the web viewer:
                let notification = re_ui::notifications::Notification::new(
                    re_ui::notifications::NotificationLevel::Tip,
                    "For better performance, try the native Rerun Viewer!",
                )
                .with_link(re_ui::Link {
                    text: "Install…".into(),
                    url: "https://rerun.com/docs/getting-started/install-rerun#viewer".into(),
                })
                .no_toast()
                .permanent_dismiss_id(egui::Id::unique("install_native_viewer_prompt"));
                self.command_sender
                    .send_system(SystemCommand::ShowNotification(notification));
            });
        }

        if entity_db.store_kind() == StoreKind::Recording {
            #[cfg(feature = "analytics")]
            if let Some(analytics) = re_analytics::Analytics::global_or_init() {
                analytics.record(crate::viewer_analytics::event::open_recording(
                    &self.startup.app_env,
                    entity_db,
                ));
            }

            self.event_dispatcher.on_recording_open(entity_db);
        }
    }

    /// Run one [`ViewerControlCommand`] on the UI thread.
    ///
    /// Most of these are operations of the `ViewerControlService` API, defined by
    /// `viewer_control.proto`. That file lists every place an operation has to be added.
    fn receive_viewer_control_command(
        &mut self,
        command: ViewerControlCommand,
        channel_source: &LogSource,
        store_hub: &StoreHub,
        egui_ctx: &egui::Context,
    ) {
        re_tracing::profile_function!();
        match command {
            ViewerControlCommand::EguiInspect { request, on_done } => {
                serve_egui_inspect_request(egui_ctx, &request, on_done);
            }

            ViewerControlCommand::SetUrlFragment { store_id, fragment } => {
                match re_uri::Fragment::from_str(&fragment) {
                    Ok(fragment) => {
                        self.command_sender
                            .send_system(SystemCommand::SetUrlFragment { store_id, fragment });
                    }

                    Err(err) => {
                        re_log::warn!(
                            "Failed to parse fragment received from {channel_source:?}: {err}"
                        );
                    }
                }
            }

            ViewerControlCommand::ViewerControl { request, on_done } => {
                self.serve_viewer_control(request, on_done, store_hub, egui_ctx);
            }
        }
    }

    /// Receive in-transit chunks (previously prefetched):
    fn receive_fetched_chunks(&self, store_hub: &mut StoreHub) {
        re_tracing::profile_function!();

        let store_ids: Vec<_> = store_hub
            .store_bundle()
            .recordings()
            .map(|db| db.store_id().clone())
            .collect();

        for store_id in store_ids {
            let db = store_hub.entity_db_entry(&store_id);

            if cfg!(debug_assertions) && db.can_fetch_chunks_from_redap() {
                re_tracing::profile_scope!("debug-sanity-check");
                let storage_engine = db.storage_engine();
                let store = storage_engine.store();

                #[expect(clippy::iter_over_hash_type)] // sanity checks don't care about order
                for (missing_chunk_id, reported_at) in store.tracked_chunk_ids().missing_virtual {
                    let roots = store.find_root_chunks(&missing_chunk_id);
                    re_log::debug_assert!(!roots.is_empty(), "Missing chunk has no roots");

                    // An entry can outlive the chunk being loaded, so only count the roots
                    // that were already loaded when the query ran.
                    let all_roots_are_fully_loaded = roots.iter().all(|root_id| {
                        let root_info = db.rrd_manifest_index().root_chunk_info(root_id);
                        if let Some(root_info) = root_info {
                            root_info.was_fully_loaded_at(reported_at)
                        } else {
                            re_log::debug_warn_once!("Failed to find root chunk");
                            false
                        }
                    });

                    if all_roots_are_fully_loaded {
                        re_log::warn_once!(
                            "A chunk was reported missing, but all its roots are marked as fully loaded."
                        );
                        re_log::debug_once!(
                            "Missing: {missing_chunk_id}, roots: {roots:?}, Chunk lineage: {}",
                            store.format_lineage(&missing_chunk_id)
                        );
                    }
                }
            }

            if db.can_fetch_chunks_from_redap() {
                re_tracing::profile_scope!("recording");

                let re_entity_db::ReceivedChunks {
                    chunks,
                    loaded_root_chunks,
                } = db
                    .rrd_manifest_index_mut()
                    .receive_finished_requests(self.egui_ctx.time(), web_time::Instant::now());

                let mut store_events = Vec::new();
                for chunk in chunks {
                    match db.add_chunk(&std::sync::Arc::new(chunk)) {
                        Ok(events) => {
                            store_events.extend(events);
                        }
                        Err(err) => {
                            re_log::warn_once!("add_chunk failed: {err}");
                        }
                    }
                }

                self.process_store_events_for_db(store_hub, &store_id, &store_events);

                // Need to reborrow since we pass `&mut store_hub` above.
                let db = store_hub.entity_db_entry(&store_id);
                db.rrd_manifest_index_mut()
                    .abandon_roots_not_added(&loaded_root_chunks);

                // Note: some of the logic above is duplicated in `fn receive_log_msg`.
                // Make sure they are kept in sync!

                // We cancel right after resoliving (above), so that
                // we give each fetch as much time as possible to finish.
                db.rrd_manifest_index_mut()
                    .cancel_outdated_requests(self.egui_ctx.time());
            }
        }
    }

    /// Makes the given store active and request user attention if Rerun in the background.
    ///
    /// A recording that was streamed as a preview, and whose app has neither an active nor a
    /// default blueprint, shows the loading screen until its server blueprint has streamed in.
    /// A recording whose store doesn't exist yet, because its stream hasn't sent anything, shows
    /// the loading screen for that stream.
    pub(super) fn make_store_active_and_highlight(
        &mut self,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
        store_id: &StoreId,
    ) {
        if store_id.is_blueprint() {
            re_log::warn!(
                "Can't make a blueprint active: {store_id:?}. This is likely a bug in Rerun."
            );
            return;
        }

        store_hub.set_opened(store_id, true);

        // A recording has no store until its first message arrives. Until then the loading screen
        // stays up, and the viewer shows and selects the recording once every stream for its
        // segment has finished.
        if store_hub.entity_db(store_id).is_none() {
            let is_loading = matches!(self.navigation.routes.current(), Route::Loading(_));
            if !is_loading && let Some(source) = self.receiving_source_for(store_id) {
                self.navigation
                    .routes
                    .replace(Route::Loading(Box::new(source)));
            }
            return;
        }

        store_hub.load_blueprint_and_caches(store_id, &self.registries.view_classes);

        let app_id = store_id.application_id();
        let waits_for_blueprint = store_hub.is_blueprint_pending(store_id)
            && store_hub.active_blueprint_for_app(app_id).is_none()
            && store_hub.default_blueprint_for_app(app_id).is_none();

        // If this recording was streamed as a preview, fetch the blueprint we skipped back then.
        self.fetch_pending_blueprint(store_hub, store_id);

        if waits_for_blueprint
            && let Some(data_source) = store_hub
                .entity_db(store_id)
                .and_then(|db| db.primary_data_source().cloned())
        {
            // The viewer shows and selects the recording once every stream for its segment has
            // finished.
            self.navigation
                .routes
                .replace(Route::Loading(Box::new(data_source)));
        } else {
            self.navigation.routes.replace(Route::LocalRecording {
                recording_id: store_id.clone(),
            });

            // Also select the new recording:
            self.command_sender
                .send_system(SystemCommand::set_selection(
                    re_viewer_context::Item::StoreId(store_id.clone()),
                ));
        }

        // If the viewer is in the background, tell the user that it has received something new.
        egui_ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }

    /// The source of a connected stream for the given dataset segment, if any.
    fn receiving_source_for(&self, store_id: &StoreId) -> Option<LogSource> {
        self.rx_log.sources().into_iter().find_map(|source| {
            let re_uri::RedapUri::Dataset(uri) = source.redap_uri()? else {
                return None;
            };
            (uri.store_id().as_ref() == Some(store_id)).then(|| source.as_ref().clone())
        })
    }

    /// After loading some data; check if the loaded data makes sense.
    fn validate_loaded_events(&self, store_events: &[re_chunk_store::ChunkStoreEvent]) {
        re_tracing::profile_function!();
        let reflection = self.registries.reflection.read();

        for event in store_events {
            let Some(chunk) = event.delta_chunk() else {
                continue;
            };

            // For speed, we don't care about the order of the following log statements, so we silence this warning
            for component_descr in chunk.components().component_descriptors() {
                if let Some(archetype_name) = component_descr.archetype {
                    if !reflection.archetypes.contains_key(&archetype_name) {
                        re_log::trace_once!("Unknown archetype: {archetype_name}");
                        continue;
                    }

                    for view_class in reflection.views_for_archetype(archetype_name) {
                        if self
                            .registries
                            .view_classes
                            .class_entry(view_class)
                            .is_none()
                        {
                            re_log::warn_once!(
                                "Found data associated with unavailable view class {view_class}. This viewer was compiled without support for that view class."
                            );
                        }
                    }
                }
            }
        }
    }

    pub(super) fn purge_memory_if_needed(&mut self, store_hub: &mut StoreHub) {
        re_tracing::profile_function!();

        use re_format::format_bytes;
        use re_memory::MemoryUse;

        let limit = self.app_options().memory_limit;
        let default_limit = re_memory::MemoryLimit::default_for_current_platform();

        // If we are at the default limit, which is derived from system memory,
        // we actually do want to count external to avoid OOM.
        let external_mem = if limit.as_bytes() >= default_limit.as_bytes()
            || default_limit
                .is_exceeded_by(&MemoryUse::capture())
                .is_some()
        {
            0
        } else {
            self.memory.external_memory_users.total_external_memory()
        };

        // Memory use as the limit sees it. We measure again between the steps of a purge, so that
        // each step only has to deal with what the previous ones left behind.
        let memory_use = || {
            let mut mem_use = MemoryUse::capture();

            if let Some(counted) = &mut mem_use.counted {
                *counted = counted.saturating_sub(external_mem);
            }

            if let Some(resident) = &mut mem_use.resident {
                *resident = resident.saturating_sub(external_mem);
            }

            mem_use
        };

        let mem_use_before = memory_use();

        if limit.is_exceeded_by(&mem_use_before).is_none() {
            return;
        }

        re_log::info_once!("Reached memory limit of {limit}. Freeing up data…");

        re_log::trace!("RAM limit: {limit}");
        if let Some(resident) = mem_use_before.resident {
            re_log::trace!("Resident: {}", format_bytes(resident as _),);
        }
        if let Some(counted) = mem_use_before.counted {
            re_log::trace!("Counted: {}", format_bytes(counted as _));
        }
        if external_mem > 0 {
            re_log::trace!("External: {}", format_bytes(external_mem as _));
        }

        re_tracing::profile_scope!("pruning");

        // Free data in order of how expensive it is to get back, and re-check the limit between
        // each step, so that we never drop more than we have to.

        // The app caches hold data the viewer derives locally, so they are the cheapest to rebuild.
        self.app_caches.purge_memory();

        let mem_use_after_app_caches = memory_use();
        if let Some(minimum_fraction_to_purge) = limit.is_exceeded_by(&mem_use_after_app_caches) {
            let fraction_to_purge = (minimum_fraction_to_purge + 0.2).clamp(0.25, 1.0);

            if let Some(counted) = mem_use_after_app_caches.counted {
                re_log::trace!(
                    "Attempting to purge {:.1}% of used RAM ({})…",
                    100.0 * fraction_to_purge,
                    format_bytes(counted as f64 * fraction_to_purge as f64)
                );
            }

            store_hub.purge_fraction_of_ram(
                fraction_to_purge,
                self.active_recording_id(),
                &|store_id| self.stores.time_cursor_for(store_id).map(|t| t.time_cursor),
            );
        }

        // The network-level chunk cache goes last. Its chunks are shared between segments, so
        // dropping them means downloading the same asset again for the next segment that wants it,
        // which is exactly what the cache exists to avoid.
        if limit.is_exceeded_by(&memory_use()).is_some() {
            self.connections.registry.purge_memory();
        }

        let mem_use_after = MemoryUse::capture();

        let freed_memory = mem_use_before - mem_use_after;

        if let (Some(counted_before), Some(counted_diff)) =
            (mem_use_before.counted, freed_memory.counted)
            && 0 < counted_diff
        {
            re_log::debug!(
                "GC result: -{} (-{:.1}%).",
                format_bytes(counted_diff as _),
                100.0 * counted_diff as f32 / counted_before as f32
            );
        }

        // Cache app overhead = total memory use minus all recording chunk data.
        // This captures fonts, UI state, indices, and other unevictable memory.
        if let Some(current_mem_use) = mem_use_after.counted.or(mem_use_after.resident) {
            let total_chunk_bytes: u64 = store_hub
                .store_bundle()
                .recordings()
                .map(|r| r.byte_size_of_physical_chunks())
                .sum();
            self.memory.cached_app_overhead_bytes =
                Some(current_mem_use.saturating_sub(total_chunk_bytes));
        }

        self.dev_panel.note_memory_purge();
    }

    /// Prefetch chunks for the open recording (stream from server)
    ///
    /// There is logic duplicated between this and [`Self::receive_log_msg`].
    /// Make sure they are kept in sync!
    fn prefetch_chunks(&self, store_hub: &mut StoreHub) {
        re_tracing::profile_function!();

        use crate::prefetch_chunks::{RecordingOpenKind, RecordingPrefetchInfo};
        use re_entity_db::ChunkPrefetchOptions;

        let active_recording_id = self.active_recording_id();

        // Fixed overhead for the app (fonts, icons, caches, etc.) that we cannot purge.
        // We also want some headroom for spikes.
        const APP_OVERHEAD_BYTES: u64 = 300_000_000;

        // When we have a measured overhead we need less extra headroom.
        // When we don't, use a larger fraction to be safe.
        const FIXED_FRACTION_OVERHEAD: f32 = 0.10;
        const FALLBACK_FIXED_FRACTION_OVERHEAD: f32 = 0.20;

        let overhead = self
            .memory
            .cached_app_overhead_bytes
            .unwrap_or(APP_OVERHEAD_BYTES);
        let fixed_fraction_overhead = if self.memory.cached_app_overhead_bytes.is_some() {
            FIXED_FRACTION_OVERHEAD
        } else {
            FALLBACK_FIXED_FRACTION_OVERHEAD
        };

        let memory_limit = self
            .app_options()
            .memory_limit
            .saturating_sub(overhead)
            .split(fixed_fraction_overhead)
            .1;

        if memory_limit == re_memory::MemoryLimit::ZERO {
            re_log::warn_once!("Very little memory budget left for prefetching recordings.");
        }

        let mut recordings_info: HashMap<StoreId, RecordingPrefetchInfo> = HashMap::default();

        for recording in store_hub.store_bundle().recordings() {
            if !recording.can_fetch_chunks_from_redap() {
                // Clear tracked chunk ids.
                recording.storage_engine().store().take_tracked_chunk_ids();

                continue;
            }
            if recording.is_downloading_first_part_of_manifest() {
                // We need at least ONE part of the manifest before prefetching chunks.
                continue;
            }

            let is_active = Some(recording.store_id()) == active_recording_id;
            let usage = store_hub.usage(recording.store_id());

            let open_kind = if is_active {
                RecordingOpenKind::Active
            } else if usage.was_short_lived() {
                RecordingOpenKind::Preview
            } else if usage.opened {
                RecordingOpenKind::Inactive
            } else {
                continue;
            };

            let time_cursor = match open_kind {
                RecordingOpenKind::Active => self.stores.time_cursor_for(recording.store_id()),
                RecordingOpenKind::Preview => self
                    .view_states
                    .preview_time_control(store_hub, recording.store_id())
                    .and_then(|cursor| cursor.time_cursor()),
                RecordingOpenKind::Inactive => None,
            };
            if let Some(redap_uri) = recording.redap_uri() {
                let store_id = recording.store_id().clone();
                recordings_info.insert(
                    store_id.clone(),
                    RecordingPrefetchInfo {
                        store_id,
                        open_kind,
                        time_cursor,
                        origin: redap_uri.origin.clone(),
                    },
                );
            }
        }

        let total_bytes_in_memory = memory_limit.at_least(100 * 1024 * 1024).as_bytes();

        crate::prefetch_chunks::prefetch_chunks_for_recordings(
            &self.egui_ctx,
            &self.async_runtime,
            store_hub.store_bundle_mut(),
            &recordings_info,
            total_bytes_in_memory,
            self.connection_registry(),
            &ChunkPrefetchOptions {
                max_fetch_stage: self.app_options().max_fetch_stage,
                ..ChunkPrefetchOptions::default()
            },
        );
    }
}

/// The recording the user is looking at, also through the settings page and the chunk store
/// browser, which return to it when closed.
fn shown_recording_id(route: &Route) -> Option<&StoreId> {
    match route {
        Route::Settings { return_route } | Route::ChunkStoreBrowser { return_route, .. } => {
            shown_recording_id(return_route)
        }
        route => route.recording_id(),
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    /// Shows a recording on the route that `route` returns, with switching off,
    /// then streams in another recording from an SDK.
    ///
    /// Returns the route before and after, and whether the streamed recording was opened.
    fn stream_in_without_switching(route: impl FnOnce(&StoreId) -> Route) -> (Route, Route, bool) {
        let mut harness = crate::viewer_test_utils::viewer_harness(&Default::default());
        let egui_ctx = harness.ctx.clone();
        let crate::App {
            store_hub,
            core: app,
        } = harness.state_mut();
        app.app_options_mut().switch_to_streamed_recordings = false;

        let shown = StoreId::random(StoreKind::Recording, "test_app");
        store_hub.entity_db_entry(&shown);
        let before = route(&shown);
        app.navigation.routes.replace(before.clone());

        let streamed = StoreId::random(StoreKind::Recording, "test_app");
        store_hub.entity_db_entry(&streamed);
        app.on_new_store(&egui_ctx, &streamed, &LogSource::Sdk, store_hub);

        let after = app.navigation.routes.current().clone();
        (before, after, store_hub.is_opened(&streamed))
    }

    #[tokio::test]
    async fn settings_has_an_app_blueprint_but_no_active_store_context() {
        let mut harness = crate::viewer_test_utils::viewer_harness(&Default::default());
        let app = harness.state_mut();
        let recording_id = StoreId::random(StoreKind::Recording, "test_app");
        app.store_hub.entity_db_entry(&recording_id);
        app.store_hub
            .entity_db_and_cache(&recording_id, &app.core.registries.view_classes);
        let recording = Route::LocalRecording { recording_id };
        app.store_hub.ensure_active_blueprint_for_route(&recording);
        let time = app
            .core
            .route_time_snapshot(&app.store_hub, &recording)
            .expect("loaded recording");
        assert!(
            app.store_hub
                .active_store_context(&recording, &time)
                .is_some()
        );

        let settings = Route::settings(&recording);
        assert!(
            app.store_hub
                .active_blueprint_for_route(&settings)
                .is_some()
        );
        assert!(
            app.core
                .route_time_snapshot(&app.store_hub, &settings)
                .is_none()
        );
    }

    #[tokio::test]
    async fn reserved_welcome_app_has_no_active_recording_context() {
        let mut harness = crate::viewer_test_utils::viewer_harness(&Default::default());
        let app = harness.state_mut();
        let recording_id = StoreId::random(
            StoreKind::Recording,
            StoreHub::welcome_screen_app_id().clone(),
        );
        app.store_hub.entity_db_entry(&recording_id);
        app.store_hub
            .entity_db_and_cache(&recording_id, &app.core.registries.view_classes)
            .expect("loaded recording and cache");
        app.store_hub
            .ensure_active_blueprint_for_app(recording_id.application_id());
        let route = Route::LocalRecording { recording_id };
        let time = app
            .core
            .route_time_snapshot(&app.store_hub, &route)
            .expect("loaded recording");
        assert!(
            app.store_hub
                .active_blueprint_for_app(StoreHub::welcome_screen_app_id())
                .is_some()
        );
        assert!(app.store_hub.active_store_context(&route, &time).is_none());
    }

    /// After the command queue drains, the background recording's app has an active
    /// heuristic blueprint with auto-layout and auto-views enabled, but no views.
    /// The viewport creates views when the recording is shown.
    #[tokio::test]
    async fn heuristic_blueprint_is_active_before_its_recording_is_shown() {
        let mut harness = crate::viewer_test_utils::viewer_harness(&Default::default());
        let ctx = harness.ctx.clone();
        let crate::App {
            store_hub,
            core: app,
        } = harness.state_mut();

        let rec = StoreId::random(StoreKind::Recording, "background_generation");
        let chunk = re_chunk::Chunk::builder("document")
            .with_archetype_auto_row(
                re_log_types::TimePoint::STATIC,
                &re_sdk_types::archetypes::TextDocument::new("test document"),
            )
            .build()
            .unwrap();
        store_hub
            .entity_db_entry(&rec)
            .add_chunk(&std::sync::Arc::new(chunk))
            .unwrap();
        store_hub.load_blueprint_and_caches(&rec, &app.registries.view_classes);

        let app_id = rec.application_id().clone();
        let blueprint_id = StoreId::heuristic_blueprint(app_id.clone());

        app.command_sender
            .send_system(SystemCommand::ActivateHeuristicBlueprint(app_id.clone()));
        app.run_pending_system_commands(store_hub, &ctx);

        assert_eq!(
            store_hub.active_blueprint_id_for_app(&app_id),
            Some(&blueprint_id)
        );

        let viewport = re_viewport_blueprint::ViewportBlueprint::from_db(
            store_hub.entity_db(&blueprint_id).unwrap(),
            &re_chunk::LatestAtQuery::latest(re_viewer_context::blueprint_timeline()),
        );
        assert!(viewport.auto_layout() && viewport.auto_views() && viewport.views.is_empty());

        app.navigation
            .routes
            .replace(Route::LocalRecording { recording_id: rec });

        harness.step();
        harness.run();

        let viewport = re_viewport_blueprint::ViewportBlueprint::from_db(
            harness.state().store_hub.entity_db(&blueprint_id).unwrap(),
            &re_chunk::LatestAtQuery::latest(re_viewer_context::blueprint_timeline()),
        );
        assert!(
            !viewport.views.is_empty(),
            "expected a generated document view"
        );
    }

    #[tokio::test]
    async fn streamed_recording_stays_in_the_background() {
        let (before, after, opened) = stream_in_without_switching(|shown| Route::LocalRecording {
            recording_id: shown.clone(),
        });

        assert_eq!(after, before);
        assert!(
            opened,
            "the streamed recording should be in the recordings panel"
        );
    }

    #[tokio::test]
    async fn streamed_recording_keeps_the_settings_open() {
        let (before, after, opened) = stream_in_without_switching(|shown| {
            Route::settings(&Route::LocalRecording {
                recording_id: shown.clone(),
            })
        });

        assert_eq!(after, before);
        assert!(
            opened,
            "the streamed recording should be in the recordings panel"
        );
    }
}
