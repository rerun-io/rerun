use itertools::Itertools as _;
use re_chunk::TimelineName;
use re_entity_db::{EntityDb, LogSource};
use re_log_channel::{RecordingOpenBehavior, SaveScreenshotError, ViewerControlError};
use re_log_types::{ApplicationId, RecordingId, StoreId, StoreKind};
use re_sdk_types::blueprint::components::PlayState;
use re_ui::UICommand;
use re_viewer_context::RecordingCommand;
use re_viewer_context::viewer_url::{OpenUrlOptions, ViewerUrl};
use re_viewer_context::{
    ActiveStoreContext, AppBlueprintCtx, NeedsRepaint, RedapServerCommandKind, Route,
    StorageContext, StoreHub, SystemCommand, TableCommand, TableCommandKind,
    viewer_url::combine_with_base_url,
};
use re_viewer_context::{
    RecordingOrLocalTable, SystemCommandSender as _, TimeControl, TimeControlCommand,
    sanitize_file_name,
};
use std::sync::Arc;

use super::AppCore;
use crate::saving::RrdSnapshot;
use crate::{app_blueprint::AppBlueprint, event::ViewerEventDispatcher};

#[cfg(not(target_arch = "wasm32"))]
const MIN_ZOOM_FACTOR: f32 = 0.2;

#[cfg(not(target_arch = "wasm32"))]
const MAX_ZOOM_FACTOR: f32 = 5.0;

/// How [`AppCore::close_recording_or_table`] should treat a recording that's still rendered as a preview.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseRecording {
    /// A recording still rendered as a preview stays loaded and streaming, just no longer in the
    /// recording list.
    KeepPreview,

    /// Fully remove the recording even if it's still rendered as a preview.
    /// Used when the recording's server is going away, so leaving it loaded makes no sense.
    Force,
}

impl AppCore {
    pub(super) fn run_pending_system_commands(
        &mut self,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
    ) {
        re_tracing::profile_function!();
        while let Some((from_where, cmd)) = self.command_receiver.recv_system() {
            self.run_system_command(from_where, cmd, store_hub, egui_ctx);
        }
        self.answer_pending_viewer_control_replies(store_hub);
    }

    pub(super) fn run_pending_ui_commands(
        &mut self,
        egui_ctx: &egui::Context,
        app_blueprint: &AppBlueprint<'_>,
        storage_context: &StorageContext<'_>,
        store_context: Option<&ActiveStoreContext<'_>>,
        route: &Route,
    ) {
        re_tracing::profile_function!();
        while let Some(cmd) = self.command_receiver.recv_ui() {
            self.run_ui_command(
                egui_ctx,
                app_blueprint,
                storage_context,
                store_context,
                route,
                cmd,
            );
        }
    }

    fn run_table_command(
        &mut self,
        command: TableCommand,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
    ) {
        let TableCommand { table, kind } = command;
        match kind {
            TableCommandKind::Refresh => {
                if let re_uri::TableReference::RedapEntry { origin, entry_id } = &table {
                    self.state
                        .redap_servers
                        .refresh_entry(origin, *entry_id, egui_ctx);
                    self.state.redap_servers.refresh_entry_default_blueprint(
                        origin,
                        *entry_id,
                        &self.command_sender,
                    );
                }
            }
            TableCommandKind::ResetBlueprintToDefault => {
                if let Err(err) = self.table_blueprints.reset(&table, store_hub) {
                    re_log::warn!("Failed to reset table blueprint: {err}");
                }
                egui_ctx.request_repaint();
            }
            TableCommandKind::UndoBlueprintEdit => {
                if let Some(blueprint_id) = self.table_blueprints.active_id(&table) {
                    self.command_sender
                        .send_system(SystemCommand::UndoBlueprint {
                            blueprint_id: blueprint_id.clone(),
                        });
                }
            }
            TableCommandKind::RedoBlueprintEdit => {
                if let Some(blueprint_id) = self.table_blueprints.active_id(&table) {
                    self.command_sender
                        .send_system(SystemCommand::RedoBlueprint {
                            blueprint_id: blueprint_id.clone(),
                        });
                }
            }
        }
    }

    /// Returns the existing cursor without loading a blueprint or creating a cursor, unlike [`Self::time_control_mut`].
    fn time_control(&self, store_hub: &StoreHub, store_id: &StoreId) -> Option<&TimeControl> {
        match store_id.kind() {
            StoreKind::Blueprint => Some(&self.stores.blueprint_time_control),
            StoreKind::Recording => self
                .view_states
                .preview_time_control(store_hub, store_id)
                .or_else(|| self.stores.time_control(store_id)),
        }
    }

    /// Returns the cursor, its store, and the blueprint context to use when applying time commands.
    ///
    /// Blueprint and active preview cursors need no setup and return no blueprint context.
    /// For a regular recording, this can load caches and load or create the application's active
    /// blueprint, even if the cursor already exists. If the recording has no cursor, this creates
    /// one from the blueprint and initializes playback before the caller applies any commands.
    fn time_control_mut<'a, 'db: 'a>(
        &'a mut self,
        sent_from: &std::panic::Location<'_>,
        store_hub: &'db mut StoreHub,
        store_id: &StoreId,
    ) -> Result<
        (
            &'a mut TimeControl,
            &'db EntityDb,
            Option<AppBlueprintCtx<'a>>,
        ),
        ViewerControlError,
    > {
        let not_open =
            || ViewerControlError::invalid_argument(format!("store {store_id} is not open"));
        let without_blueprint = |time_ctrl, hub: &'db StoreHub| {
            Ok((
                time_ctrl,
                hub.entity_db(store_id).ok_or_else(not_open)?,
                None,
            ))
        };
        match store_id.kind() {
            StoreKind::Blueprint => {
                return without_blueprint(&mut self.stores.blueprint_time_control, store_hub);
            }
            StoreKind::Recording => {
                if let Some(cursor) = self
                    .view_states
                    .preview_time_control_mut(store_hub, store_id)
                {
                    return without_blueprint(cursor, store_hub);
                }
            }
        }

        if store_hub.entity_db(store_id).is_none() {
            return Err(not_open());
        }

        let app_id = store_id.application_id();
        store_hub.load_blueprint_and_caches(store_id, &self.registries.view_classes);
        store_hub.ensure_active_blueprint_for_app(app_id);

        let unavailable =
            || ViewerControlError::invalid_argument(format!("store {store_id} is not available"));
        let Some(target_blueprint) = store_hub.active_blueprint_for_app(app_id) else {
            re_log::debug_panic!(
                "No active blueprint found for recording {store_id:?} when handling time control commands sent from {sent_from}. This should never happen for local recording routes.",
            );
            re_log::error_once!(
                "Can't change time for recording {store_id:?} because it is not active."
            );
            return Err(unavailable());
        };
        let blueprint_ctx = AppBlueprintCtx {
            command_sender: &self.command_sender,
            current_blueprint: target_blueprint,
            default_blueprint: store_hub.default_blueprint_for_app(app_id),
            blueprint_query: self
                .stores
                .blueprint_query_for_viewer(&self.state.app_options, Some(target_blueprint)),
        };
        let Some(recording) = store_hub.entity_db(store_id) else {
            re_log::error_once!(
                "Can't change time for recording {store_id:?} because it is not loaded."
            );
            return Err(unavailable());
        };
        let time_ctrl = self.stores.time_control_mut(recording, &blueprint_ctx);
        Ok((time_ctrl, recording, Some(blueprint_ctx)))
    }

    fn apply_time_commands(
        &mut self,
        sent_from: &std::panic::Location<'_>,
        store_hub: &mut StoreHub,
        store_id: &StoreId,
        commands: &[TimeControlCommand],
    ) -> Result<(), ViewerControlError> {
        let (time_ctrl, db, blueprint_ctx) =
            self.time_control_mut(sent_from, store_hub, store_id)?;
        let is_recording_cursor = blueprint_ctx.is_some();
        let response = time_ctrl.handle_time_commands(blueprint_ctx.as_ref(), db, commands);
        if response.needs_repaint == NeedsRepaint::Yes {
            self.egui_ctx.request_repaint();
        }
        if is_recording_cursor {
            handle_time_ctrl_event(db, &self.event_dispatcher, &response);
        }
        Ok(())
    }

    fn run_system_command(
        &mut self,
        sent_from: &std::panic::Location<'_>, // Who sent this command? Useful for debugging!
        cmd: SystemCommand,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
    ) {
        re_tracing::profile_function!(cmd.debug_name());

        match cmd {
            SystemCommand::TimeControlCommands {
                store_id,
                time_commands,
                reply,
            } => {
                let result = store_id
                    .or_else(|| self.active_recording_id().cloned())
                    .ok_or_else(|| {
                        ViewerControlError::invalid_argument(
                            "no active recording to set the time for",
                        )
                    })
                    .and_then(|store_id| {
                        if !time_commands.is_empty() {
                            self.apply_time_commands(
                                sent_from,
                                store_hub,
                                &store_id,
                                &time_commands,
                            )?;
                        }
                        Ok(store_id)
                    });
                if let Some(reply) = reply {
                    let response = result.and_then(|store_id| {
                        let db = store_hub.entity_db(&store_id).ok_or_else(|| {
                            ViewerControlError::invalid_argument(format!(
                                "store {store_id} is not open"
                            ))
                        })?;
                        let time_ctrl = self.time_control(store_hub, &store_id);
                        let (timeline, time) = if let Some(cursor) = time_ctrl {
                            (*cursor.timeline_name(), cursor.time_i64())
                        } else {
                            let cursor = self.recording_time_control(store_hub, db);
                            (*cursor.timeline_name(), cursor.time_i64())
                        };
                        Ok(re_protos::viewer_control::v1alpha1::SetTimeCursorResponse {
                            store_id: store_id.to_string(),
                            timeline: Some(timeline.into()),
                            time: time.map(Into::into),
                            time_type: db
                                .storage_engine()
                                .schema()
                                .time_column_type(&timeline)
                                .map(re_protos::common::v1alpha1::TimeType::from)
                                .unwrap_or_default() as i32,
                        }
                        .into())
                    });
                    self.reply_after_commands(reply, response, egui_ctx);
                }
            }
            SystemCommand::SetUrlFragment { store_id, fragment } => {
                // This adds new system commands, which will be handled later in the loop.
                self.go_to_dataset_data(store_id, fragment);
            }
            SystemCommand::CopyViewerUrl(url) => {
                if cfg!(target_arch = "wasm32") {
                    match combine_with_base_url(
                        self.startup.options.web_viewer_base_url().as_ref(),
                        [url],
                    ) {
                        Ok(url) => {
                            self.copy_text(url);
                        }
                        Err(err) => {
                            re_log::error!("{err}");
                        }
                    }
                } else {
                    self.copy_text(url);
                }
            }
            SystemCommand::ActivateApp(app_id) => {
                store_hub.load_legacy_path_blueprint_for_app(&app_id);
                if let Some(recording_id) = store_hub.earliest_recording_for_app(&app_id) {
                    store_hub
                        .load_blueprint_and_caches(&recording_id, &self.registries.view_classes);
                    self.navigation
                        .routes
                        .replace(Route::LocalRecording { recording_id });
                } else {
                    // TODO(RR-3713): show a blueprint for it anyway
                    re_log::warn_once!("Can't switch app-id - we have no recording for it");
                    // If we can't go where we want to go, then go nowhere.
                }
            }

            SystemCommand::CloseApp(app_id) => {
                store_hub.close_app(&app_id);
            }

            SystemCommand::CloseRecordingOrTable(entry) => {
                // The active recording we're closing, if that's what this is. When set, we move off
                // it after closing.
                let active_being_closed = match &entry {
                    RecordingOrLocalTable::Recording { store_id }
                        if self.active_recording_id() == Some(store_id) =>
                    {
                        Some(store_id.clone())
                    }
                    _ => None,
                };

                let new_navigation = active_being_closed.as_ref().and_then(|closing| {
                    // Look back through history for the closest entry that's still an open destination.
                    let back_target = self
                        .navigation
                        .history
                        .find_back(|url| {
                            self.is_back_destination_open(store_hub, url, Some(closing))
                        })
                        .cloned();

                    back_target.or_else(|| {
                        ViewerUrl::from_route(
                            store_hub,
                            &Self::fallback_route_after_close(store_hub, closing),
                        )
                        .ok()
                    })
                });

                self.close_recording_or_table(store_hub, &entry, CloseRecording::KeepPreview);

                if let Some(new_navigation) = new_navigation {
                    self.navigate_to(egui_ctx, &new_navigation);
                } else if active_being_closed.is_some() {
                    self.navigation.routes.reset();
                }
            }

            SystemCommand::CloseAllEntries => {
                self.navigation.routes.reset();
                self.table_blueprints.close_all_tables(store_hub);
                store_hub.clear_entries();

                // Stop receiving into the old recordings.
                // This is most important when going back to the example screen by using the "Back"
                // button in the browser, and there is still a connection downloading an .rrd.
                // That's the case of `LogSource::HttpStream`.
                // TODO(emilk): exactly what things get kept and what gets cleared?
                self.rx_log.retain(|r| match r.source() {
                    LogSource::File { .. } | LogSource::HttpStream { .. } => false,

                    LogSource::JsChannel { .. }
                    | LogSource::RrdWebEvent
                    | LogSource::Sdk
                    | LogSource::RedapGrpcStream { .. }
                    | LogSource::MessageRelay { .. }
                    | LogSource::ReverseViewerControl { .. }
                    | LogSource::Stdin => true,
                });
            }

            SystemCommand::AddReceiver(rx) => {
                re_log::debug!("Received AddReceiver");
                self.add_log_receiver(rx);
            }

            SystemCommand::SetRoute(new_route) => {
                if &new_route == self.navigation.routes.current() {
                    return;
                }

                self.view_states.preview_state = None;

                // Suppress loading screen if we're loading a recording that's already loaded, even if only partially.
                if let Route::Loading(source) = &new_route
                    && let Some(re_uri::RedapUri::Dataset(dataset_uri)) = source.redap_uri()
                    && let Some(dataset_store_id) = dataset_uri.store_id()
                    && store_hub
                        .store_bundle()
                        .entity_dbs()
                        .any(|db| db.store_id() == &dataset_store_id)
                {
                    return;
                }

                if let Some(recording_id) = new_route.recording_id() {
                    store_hub.set_opened(recording_id, true);
                    store_hub
                        .load_blueprint_and_caches(recording_id, &self.registries.view_classes);
                    // If we're navigating to a recording that was only ever a preview, fetch the
                    // blueprint we skipped while previewing it.
                    self.fetch_pending_blueprint(store_hub, recording_id);
                }

                self.navigation.routes.replace(new_route);

                egui_ctx.request_repaint(); // Make sure we actually see the new mode.
            }

            SystemCommand::TriggerPrompt { model, prompt } => {
                self.ask_agent_in_new_conversation(model, prompt);
            }
            SystemCommand::OpenSettings => {
                let settings = Route::settings(self.navigation.routes.current());
                self.navigation.routes.replace(settings);

                #[cfg(feature = "analytics")]
                re_analytics::record(|| re_analytics::event::SettingsOpened {});
            }

            SystemCommand::OpenChunkStoreBrowser {
                store_id,
                selected_chunk,
            } => {
                let browser = Route::chunk_store_browser(
                    self.navigation.routes.current(),
                    store_id,
                    selected_chunk,
                );
                self.navigation.routes.replace(browser);
            }

            SystemCommand::ResetRoute => {
                self.navigation.routes.reset();

                egui_ctx.request_repaint(); // Make sure we actually see the new mode.
            }

            SystemCommand::ReturnFromLoading => {
                self.navigation.routes.return_from_loading();

                egui_ctx.request_repaint(); // Make sure we actually see the new mode.
            }

            SystemCommand::AddRedapServer(origin) => {
                if origin == *re_redap_browser::EXAMPLES_ORIGIN {
                    return;
                }
                if self.state.redap_servers.has_server(&origin) {
                    return;
                }

                self.state.redap_servers.add_server(origin.clone());

                if self.navigation.routes.current().recording_id().is_none() {
                    self.navigation.routes.replace(Route::RedapServer(origin));
                }
                self.command_sender
                    .send_system(SystemCommand::ExpandFallbackBlueprintPanel);
            }

            SystemCommand::ExpandFallbackBlueprintPanel => {
                // Without a blueprint store, `AppBlueprint` reads and writes the fallback panel states.
                let app_blueprint = AppBlueprint::new(
                    None,
                    &self
                        .stores
                        .blueprint_query_for_viewer(&self.state.app_options, None),
                    egui_ctx,
                    self.panel_state_overrides.active(),
                );
                if !app_blueprint.blueprint_panel_state().is_expanded() {
                    app_blueprint.toggle_blueprint_panel(&self.command_sender);
                }
            }

            SystemCommand::RefreshRedapServer(origin) => {
                // Only refresh servers we already know about; adding a new server already fetches
                // its catalog, so there's nothing to refresh in that case.
                if self.state.redap_servers.has_server(&origin) {
                    self.state
                        .redap_servers
                        .send_command(re_redap_browser::Command::RefreshCollection(origin));
                }
            }

            SystemCommand::RefreshRedapEntry { origin, entry_id } => {
                self.state
                    .redap_servers
                    .refresh_entry(&origin, entry_id, egui_ctx);
            }

            SystemCommand::RemoveRedapServer(origin) => {
                // Clearing blueprints must happen before closing the recordings (so we can know
                // what to close)
                store_hub.clear_blueprints_for_origin(&origin);

                // Close any recordings streaming from this server, otherwise their
                // still-open connections keep emitting "Failed to connect to remote
                // data source" warnings.
                let recordings_to_close: Vec<_> = store_hub
                    .store_bundle()
                    .recordings_for_origin(&origin)
                    .map(|db| db.store_id().clone())
                    .collect();

                // Were we viewing one of the recordings we're about to close? Then we need to move
                // off it once the server is gone.
                let viewing_closed_recording = self
                    .active_recording_id()
                    .is_some_and(|active| recordings_to_close.contains(active));

                // Close the recordings before removing the server, to avoid a race.
                // `Force` because a recording rendered as a preview last frame would otherwise stay
                // loaded and streaming even though its server is being removed.
                for store_id in recordings_to_close {
                    self.close_recording_or_table(
                        store_hub,
                        &store_id.into(),
                        CloseRecording::Force,
                    );
                }

                self.state
                    .redap_servers
                    .remove_server(&origin, &self.connections.registry);

                let current_route = self.navigation.routes.current();
                let on_removed_server = match current_route {
                    Route::RedapServer(route_origin)
                    | Route::RedapEntry {
                        origin: route_origin,
                        ..
                    } => route_origin == &origin,
                    _ => false,
                };

                if on_removed_server || viewing_closed_recording {
                    if let Some(url) = self
                        .navigation
                        .history
                        .find_back(|url| self.is_back_destination_open(store_hub, url, None))
                        .cloned()
                    {
                        self.navigate_to(egui_ctx, &url);
                    } else {
                        self.navigation.routes.reset();
                    }
                }
            }

            SystemCommand::ReloadDatasetSegments {
                origin,
                dataset_id,
                unregistered_asset,
            } => {
                self.reload_dataset_segments(
                    store_hub,
                    &origin,
                    dataset_id,
                    unregistered_asset.as_ref(),
                );
            }

            SystemCommand::EditRedapServerModal(command) => {
                self.state.redap_servers.open_edit_server_modal(command);
            }

            SystemCommand::RedapServer(command) => {
                let re_viewer_context::RedapServerCommand { origin, kind } = command;
                match kind {
                    RedapServerCommandKind::Refresh => {
                        self.command_sender
                            .send_system(SystemCommand::RefreshRedapServer(origin));
                    }
                    RedapServerCommandKind::OpenEditDialog => {
                        self.command_sender
                            .send_system(SystemCommand::EditRedapServerModal(
                                re_viewer_context::EditRedapServerModalCommand::new(origin),
                            ));
                    }
                    RedapServerCommandKind::CopyUrlToClipboard => {
                        let url = origin.to_string();
                        re_log::info!("Copied {url:?} to clipboard");
                        egui_ctx.copy_text(url);
                    }
                    RedapServerCommandKind::Remove => {
                        self.command_sender
                            .send_system(SystemCommand::RemoveRedapServer(origin));
                    }
                }
            }

            SystemCommand::Table(command) => {
                self.run_table_command(command, store_hub, egui_ctx);
            }

            SystemCommand::EnsureTableBlueprint(table) => {
                if let Err(err) = self
                    .table_blueprints
                    .ensure_active_blueprint(&table, store_hub)
                {
                    re_log::warn!("Failed to create table blueprint: {err}");
                }
            }

            SystemCommand::EnsureRecordingBlueprint(store_id) => {
                store_hub.ensure_active_blueprint_for_app(store_id.application_id());
            }

            SystemCommand::ActivateDatasetBlueprint {
                application_id,
                origin,
                blueprint_dataset,
                blueprint_segment,
            } => {
                self.activate_dataset_blueprint(
                    store_hub,
                    &application_id,
                    origin,
                    blueprint_dataset,
                    blueprint_segment,
                );
                egui_ctx.request_repaint(); // Many changes take a frame delay to show up.
            }

            SystemCommand::LoadDataSource(data_source) => {
                self.load_data_source(store_hub, egui_ctx, &data_source);
            }

            SystemCommand::DropAfterQueuedCommands(value) => drop(value),

            SystemCommand::ResetViewer => self.reset_viewer(store_hub, egui_ctx),
            SystemCommand::TrustBlueprint(blueprint_id) => {
                self.state.trusted_blueprints.insert(blueprint_id);
            }
            SystemCommand::ClearActiveBlueprintAndEnableHeuristics => {
                re_log::debug!("Clear and generate new blueprint");
                self.remove_blueprint_to_activate_for_current_app();
                store_hub.clear_active_blueprint_and_generate(self.navigation.routes.current());
                egui_ctx.request_repaint(); // Many changes take a frame delay to show up.
            }
            SystemCommand::ActivateHeuristicBlueprint(application_id) => {
                re_log::debug!("Activate heuristic blueprint");
                self.blueprints_to_activate.remove(&application_id);
                store_hub.activate_heuristic_blueprint(&application_id);
                egui_ctx.request_repaint(); // Many changes take a frame delay to show up.
            }
            SystemCommand::ResetActiveBlueprint => {
                re_log::debug!("Reset active blueprint");
                self.remove_blueprint_to_activate_for_current_app();
                store_hub.reset_active_blueprint(self.navigation.routes.current());
                egui_ctx.request_repaint(); // Many changes take a frame delay to show up.
            }
            SystemCommand::ClearActiveBlueprint => {
                // By clearing the blueprint the default blueprint will be restored
                // at the beginning of the next frame.
                re_log::debug!("Reset blueprint to default");

                if let Some(table_ref) = self.navigation.routes.current().table_reference() {
                    if let Err(err) = self.table_blueprints.reset(&table_ref, store_hub) {
                        re_log::warn!("Failed to reset table blueprint: {err}");
                    }
                } else {
                    self.remove_blueprint_to_activate_for_current_app();
                    store_hub.clear_active_blueprint(self.navigation.routes.current());
                }

                egui_ctx.request_repaint(); // Many changes take a frame delay to show up.
            }

            SystemCommand::AppendToStore {
                store_id,
                chunks,
                from_heuristics,
            } => {
                self.append_to_store(sent_from, store_hub, &store_id, chunks, from_heuristics);
            }

            SystemCommand::UndoBlueprint { blueprint_id } => {
                let inspect_blueprint_timeline = self.app_options().inspect_blueprint_timeline;
                let blueprint_db = store_hub.entity_db_entry(&blueprint_id);
                let undo_state = self
                    .stores
                    .blueprint_undo_state
                    .entry(blueprint_id.clone())
                    .or_default();

                undo_state.undo(blueprint_db);

                // Update blueprint inspector timeline.
                if inspect_blueprint_timeline {
                    if let Some(redo_time) = undo_state.redo_time() {
                        self.command_sender
                            .send_system(SystemCommand::TimeControlCommands {
                                store_id: Some(blueprint_id),
                                time_commands: vec![
                                    TimeControlCommand::SetPlayState(PlayState::Paused),
                                    TimeControlCommand::SetTime(redo_time.into()),
                                ],
                                reply: None,
                            });
                    } else {
                        self.command_sender
                            .send_system(SystemCommand::TimeControlCommands {
                                store_id: Some(blueprint_id),
                                time_commands: vec![TimeControlCommand::SetPlayState(
                                    PlayState::Following,
                                )],
                                reply: None,
                            });
                    }
                }
            }
            SystemCommand::RedoBlueprint { blueprint_id } => {
                let inspect_blueprint_timeline = self.app_options().inspect_blueprint_timeline;
                let undo_state = self
                    .stores
                    .blueprint_undo_state
                    .entry(blueprint_id.clone())
                    .or_default();

                undo_state.redo();

                // Update blueprint inspector timeline.
                if inspect_blueprint_timeline {
                    if let Some(redo_time) = undo_state.redo_time() {
                        self.command_sender
                            .send_system(SystemCommand::TimeControlCommands {
                                store_id: Some(blueprint_id),
                                time_commands: vec![
                                    TimeControlCommand::SetPlayState(PlayState::Paused),
                                    TimeControlCommand::SetTime(redo_time.into()),
                                ],
                                reply: None,
                            });
                    } else {
                        self.command_sender
                            .send_system(SystemCommand::TimeControlCommands {
                                store_id: Some(blueprint_id),
                                time_commands: vec![TimeControlCommand::SetPlayState(
                                    PlayState::Following,
                                )],
                                reply: None,
                            });
                    }
                }
            }

            SystemCommand::DropEntity {
                store_id,
                entity_path,
            } => {
                let blueprint_db = store_hub.entity_db_entry(&store_id);
                blueprint_db.drop_entity_path_recursive(&entity_path);
            }

            #[cfg(debug_assertions)]
            SystemCommand::EnableInspectBlueprintTimeline(show) => {
                self.app_options_mut().inspect_blueprint_timeline = show;
            }

            SystemCommand::SetSelection(set) => {
                if let Some(item) = set.selection.single_item() {
                    // If the selected item has its own page, switch to it.
                    if let Some(route) = self.route_for_item(item) {
                        if let Route::LocalRecording { recording_id } = &route {
                            store_hub.load_blueprint_and_caches(
                                recording_id,
                                &self.registries.view_classes,
                            );
                        }
                        self.navigation.routes.replace(route);
                    }
                }

                self.selection_state.set_selection(set);
                egui_ctx.request_repaint(); // Make sure we actually see the new selection.
            }

            SystemCommand::SetFocus(item) => {
                self.focused_item = Some(item);
            }

            SystemCommand::ShowNotification(notification) => {
                self.notifications.add(notification);
            }

            SystemCommand::ReadbackAndSaveTexture { texture, action } => {
                self.capture.texture_readback.push(texture, action);
            }

            #[cfg(not(target_arch = "wasm32"))]
            SystemCommand::FileSaver(file_saver) => {
                if let Err(err) = self.background_tasks.spawn_file_saver(file_saver) {
                    re_log::error!("Failed to save file: {err}");
                }
            }

            SystemCommand::OnAuthChanged(auth) => {
                self.connections.auth = auth;
            }

            SystemCommand::SetAuthCredentials {
                access_token,
                email,
            } => {
                let credentials =
                    match re_auth::oauth::Credentials::try_new(access_token, None, email) {
                        Ok(credentials) => credentials,
                        Err(err) => {
                            re_log::error!("Failed to create credentials: {err}");
                            return;
                        }
                    };
                if let Err(err) = credentials.ensure_stored() {
                    re_log::error!("Failed to store credentials: {err}");
                }
            }
            SystemCommand::Logout => {
                let signed_out_url = self
                    .startup
                    .options
                    .login
                    .as_ref()
                    .map(|l| &l.signed_out_url);
                match re_auth::oauth::clear_credentials(signed_out_url) {
                    Ok(Some(outcome)) => {
                        // Open the WorkOS logout URL to also end the browser session.
                        // This opens in a new tab/window so the viewer state is preserved.
                        // WorkOS clears its session cookies and redirects to /signed-out.
                        egui_ctx.open_url(egui::output::OpenUrl {
                            url: outcome.logout_url.into(),
                            new_tab: true,
                        });
                    }
                    Ok(None) => {
                        re_log::debug!("No session to logout from");
                    }
                    Err(err) => {
                        re_log::error!("Failed to logout: {err}");
                    }
                }
                let logged_out_origins = self.state.redap_servers.logout();

                // Close any open recordings that came from the logged-out servers.
                store_hub.retain_recordings(|db| {
                    db.redap_uris()
                        .all(|uri| !logged_out_origins.contains(&uri.origin))
                });

                // Also stop receiving data from those servers.
                self.rx_log.retain(|r| match r.source() {
                    LogSource::RedapGrpcStream { uri, .. } => {
                        !logged_out_origins.contains(&uri.origin)
                    }
                    _ => true,
                });
            }
            SystemCommand::SaveScreenshot {
                target,
                view_id,
                notify,
            } => {
                self.save_screenshot(target, view_id, notify);
            }

            SystemCommand::ViewerControl { request, on_done } => {
                self.serve_viewer_control(request, on_done, store_hub, egui_ctx);
            }
        }
    }

    /// Handles [`SystemCommand::AppendToStore`].
    fn append_to_store(
        &mut self,
        sent_from: &std::panic::Location<'_>,
        store_hub: &mut StoreHub,
        store_id: &StoreId,
        chunks: Vec<re_chunk::Chunk>,
        from_heuristics: bool,
    ) {
        re_log::trace!(
            "{}:{} Update {} entities: {}",
            sent_from.file(),
            sent_from.line(),
            store_id.kind(),
            chunks.iter().map(|c| c.entity_path()).join(", ")
        );

        let records_heuristics_write = from_heuristics && !store_hub.is_blueprint_edited(store_id);
        let db = store_hub.entity_db_entry(store_id);

        // No need to clear undo buffer if we're just appending static data.
        //
        // It would be nice to be able to undo edits to a recording, but
        // we haven't implemented that yet.
        if store_id.is_blueprint() && chunks.iter().any(|c| !c.is_static()) {
            self.stores
                .blueprint_undo_state
                .entry(store_id.clone())
                .or_default()
                .clear_redo_buffer(db);

            if self.app_options().inspect_blueprint_timeline {
                self.command_sender
                    .send_system(SystemCommand::TimeControlCommands {
                        store_id: Some(store_id.clone()),
                        time_commands: vec![TimeControlCommand::SetPlayState(PlayState::Following)],
                        reply: None,
                    });
            }
        }

        for chunk in chunks {
            if let Err(err) =
                store_hub.add_chunk(store_id, &Arc::new(chunk), &self.registries.view_classes)
            {
                re_log::warn_once!("Failed to append chunk: {err}");
            }
        }

        if records_heuristics_write {
            store_hub.record_heuristics_wrote_to_blueprint(store_id);
        }
    }

    fn save_screenshot(
        &self,
        target: re_viewer_context::ScreenshotTarget,
        view_id: Option<re_viewer_context::ViewId>,
        notify: bool,
    ) {
        if let Some(view_id) = view_id {
            // Screenshot a specific view
            if let Some(view_info) = self.egui_ctx.memory_mut(|mem| {
                mem.caches
                    .cache::<re_viewer_context::ViewRectPublisher>()
                    .get(&view_id)
                    .cloned()
            }) {
                let re_viewer_context::PublishedViewInfo { name, rect } = view_info;
                let rect = rect.shrink(2.5); // Hacky: Shrink so we don't accidentally include the border of the view.
                if !rect.is_positive() {
                    re_log::warn!("View too small for a screenshot");
                    target.report_failure(SaveScreenshotError::ViewTooSmall {
                        view_id: view_id.uuid(),
                    });
                    return;
                }

                self.capture.screenshots.request(
                    &self.egui_ctx,
                    re_viewer_context::ScreenshotInfo {
                        ui_rect: Some(rect),
                        pixels_per_point: self.egui_ctx.pixels_per_point(),
                        name,
                        target,
                        notify,
                    },
                );
            } else {
                re_log::warn!("View {view_id} not found for screenshot");
                target.report_failure(SaveScreenshotError::ViewNotFound {
                    view_id: view_id.uuid(),
                });
                return;
            }
        } else {
            // Screenshot the entire viewer
            self.capture.screenshots.request(
                &self.egui_ctx,
                re_viewer_context::ScreenshotInfo {
                    ui_rect: None,
                    pixels_per_point: self.egui_ctx.pixels_per_point(),
                    name: "screenshot".to_owned(),
                    target,
                    notify,
                },
            );
        }

        // Screenshot commands may be triggered from receiving messages over the network, so we may not actually do any painting right now.
        // Make sure we do at least once, so the screenshot gets saved out.
        self.egui_ctx.request_repaint();

        // TODO(#12481): Depending on the platform we a request repaint alone isn't enough to wake up the viewer.
        // For now we do a focus switch but this isn't ideal since it breaks the flow of programmatic screenshot taking.
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn run_ui_command(
        &mut self,
        egui_ctx: &egui::Context,
        app_blueprint: &AppBlueprint<'_>,
        storage_context: &StorageContext<'_>,
        store_context: Option<&ActiveStoreContext<'_>>,
        route: &Route,
        cmd: UICommand,
    ) {
        let mut force_store_info = false;
        let active_store_id = store_context
            .map(|ctx| ctx.recording_store_id().clone())
            // Don't redirect data to the welcome screen.
            .filter(|store_id| store_id.application_id() != StoreHub::welcome_screen_app_id())
            .unwrap_or_else(|| {
                // If we don't have any application ID to recommend (which means we are on the welcome screen),
                // then just generate a new one using a UUID.
                let application_id = ApplicationId::random();

                // NOTE: We don't override blueprints' store IDs anyhow, so it is sound to assume that
                // this can only be a recording.
                let recording_id = RecordingId::random();

                // We're creating a recording just-in-time, directly from the viewer.
                // We need those store infos or the data will just be silently ignored.
                force_store_info = true;

                StoreId::recording(application_id, recording_id)
            });

        match cmd {
            UICommand::About => {
                self.modals.about.open();
            }

            #[cfg(not(target_arch = "wasm32"))]
            UICommand::OpenFile => {
                use re_data_source::LogDataSource;
                use re_log_msg::FileSource;
                for file_path in open_file_dialog_native(self.startup.main_thread_token) {
                    self.command_sender
                        .send_system(SystemCommand::LoadDataSource(LogDataSource::File {
                            file_source: FileSource::FileDialog {
                                recommended_store_id: None,
                                force_store_info,
                            },
                            path: file_path,
                            assets: Vec::new(),
                        }));
                }
            }
            #[cfg(target_arch = "wasm32")]
            UICommand::OpenFile => {
                let egui_ctx = egui_ctx.clone();

                let promise = poll_promise::Promise::spawn_local(async move {
                    let files = async_open_rrd_dialog().await;
                    egui_ctx.request_repaint(); // Wake ui thread
                    files
                });

                self.web.open_files_promise = Some(super::PendingFilePromise {
                    recommended_store_id: None,
                    force_store_info,
                    promise,
                });
            }

            #[cfg(not(target_arch = "wasm32"))]
            UICommand::ImportFileIntoCurrentRecording => {
                use re_data_source::LogDataSource;
                use re_log_msg::FileSource;
                for file_path in open_file_dialog_native(self.startup.main_thread_token) {
                    self.command_sender
                        .send_system(SystemCommand::LoadDataSource(LogDataSource::File {
                            file_source: FileSource::FileDialog {
                                recommended_store_id: Some(active_store_id.clone()),
                                force_store_info,
                            },
                            path: file_path,
                            assets: Vec::new(),
                        }));
                }
            }
            #[cfg(target_arch = "wasm32")]
            UICommand::ImportFileIntoCurrentRecording => {
                let egui_ctx = egui_ctx.clone();

                let promise = poll_promise::Promise::spawn_local(async move {
                    let files = async_open_rrd_dialog().await;
                    egui_ctx.request_repaint(); // Wake ui thread
                    files
                });

                self.web.open_files_promise = Some(super::PendingFilePromise {
                    recommended_store_id: Some(active_store_id.clone()),
                    force_store_info,
                    promise,
                });
            }

            UICommand::OpenUrlDialog => {
                self.modals.open_url.open();
            }

            UICommand::CloseAllRecordings => {
                self.command_sender
                    .send_system(SystemCommand::CloseAllEntries);
            }

            UICommand::SwitchToNextRecording => {
                self.state
                    .recording_panel
                    .send_command(re_recording_panel::RecordingPanelCommand::SelectNextRecording);
            }
            UICommand::SwitchToPreviousRecording => {
                self.state.recording_panel.send_command(
                    re_recording_panel::RecordingPanelCommand::SelectPreviousRecording,
                );
            }

            UICommand::NavigateBackInHistory => {
                let url = cfg_select! {
                    target_arch = "wasm32" => {
                        if self.startup_options().web_history_enabled() {
                            crate::web_history::go_back();
                            None
                        } else {
                            self.navigation.history.go_back().cloned()
                        }
                    }
                    _ => self.navigation.history.go_back().cloned(),
                };

                if let Some(url) = url {
                    url.open(
                        egui_ctx,
                        &OpenUrlOptions {
                            recording_open_behavior: RecordingOpenBehavior::OpenAndSelect,
                            show_loader: true,
                        },
                        &self.command_sender,
                    );
                }
            }
            UICommand::NavigateForwardInHistory => {
                let url = cfg_select! {
                    target_arch = "wasm32" => {
                        if self.startup_options().web_history_enabled() {
                            crate::web_history::go_forward();
                            None
                        } else {
                            self.navigation.history.go_forward().cloned()
                        }
                    }
                    _ => self.navigation.history.go_forward().cloned(),
                };

                if let Some(url) = url {
                    url.open(
                        egui_ctx,
                        &OpenUrlOptions {
                            recording_open_behavior: RecordingOpenBehavior::OpenAndSelect,
                            show_loader: true,
                        },
                        &self.command_sender,
                    );
                }
            }

            #[cfg(not(target_arch = "wasm32"))]
            UICommand::Quit => {
                egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }

            UICommand::OpenRerunWebsite => {
                egui_ctx.open_url(egui::output::OpenUrl {
                    url: "https://rerun.io/".to_owned(),
                    new_tab: true,
                });
            }
            UICommand::OpenDocsWebsite => {
                egui_ctx.open_url(egui::output::OpenUrl {
                    url: "https://rerun.io/docs/visualize/inspect-recordings#navigate-a-recording-layout"
                        .to_owned(),
                    new_tab: true,
                });
            }
            UICommand::OpenDiscordWebsite => {
                egui_ctx.open_url(egui::output::OpenUrl {
                    url: "https://discord.gg/Gcm8BbTaAj".to_owned(),
                    new_tab: true,
                });
            }

            UICommand::ResetViewer => self.command_sender.send_system(SystemCommand::ResetViewer),
            UICommand::ForgetTrustedBlueprints => {
                self.state.trusted_blueprints.clear();
            }
            #[cfg(not(target_arch = "wasm32"))]
            UICommand::OpenProfiler => {
                self.profiling.profiler.start();
            }

            #[cfg(not(target_arch = "wasm32"))]
            UICommand::CaptureProfileTrace => {
                if self.profiling.capture.is_none() {
                    self.profiling.capture = Some(super::PendingProfileCapture::to_save_dialog());
                    egui_ctx.request_repaint();
                }
            }

            UICommand::ToggleDevPanel => {
                self.dev_panel.open ^= true;
            }
            UICommand::ToggleChunkStoreBrowser => match route {
                Route::ChunkStoreBrowser { return_route, .. } => {
                    self.navigation.routes.replace((**return_route).clone());
                }
                current => {
                    let store_id = current.recording_id().cloned().or_else(|| {
                        let table_ref = current.table_reference()?;
                        self.table_blueprints.active_id(&table_ref).cloned()
                    });
                    self.command_sender
                        .send_system(SystemCommand::OpenChunkStoreBrowser {
                            store_id,
                            selected_chunk: None,
                        });
                }
            },
            UICommand::TogglePanelStateOverrides => {
                self.panel_state_overrides.enabled ^= true;
            }
            UICommand::ToggleTopPanel => {
                app_blueprint.toggle_top_panel(&self.command_sender);
            }
            UICommand::ToggleBlueprintPanel => {
                app_blueprint.toggle_blueprint_panel(&self.command_sender);
            }
            UICommand::ExpandBlueprintPanel => {
                if !app_blueprint.blueprint_panel_state().is_expanded() {
                    app_blueprint.toggle_blueprint_panel(&self.command_sender);
                }
            }
            UICommand::ToggleSelectionPanel => {
                app_blueprint.toggle_selection_panel(&self.command_sender);
            }
            UICommand::ExpandSelectionPanel => {
                if !app_blueprint.selection_panel_state().is_expanded() {
                    app_blueprint.toggle_selection_panel(&self.command_sender);
                }
            }
            UICommand::ToggleAgentPanel => {
                self.toggle_agent_panel();
            }
            #[cfg(debug_assertions)]
            UICommand::ToggleEguiDebugPanel => {
                self.egui_debug_panel_open ^= true;
            }
            #[cfg(debug_assertions)]
            UICommand::DebugTools => {
                self.modals.debug_tools.open();
            }

            UICommand::ToggleFullscreen => {
                self.toggle_fullscreen();
            }

            UICommand::OpenSettings => {
                self.command_sender.send_system(SystemCommand::OpenSettings);
            }

            #[cfg(not(target_arch = "wasm32"))]
            UICommand::ZoomInUi => {
                let mut zoom_factor = egui_ctx.zoom_factor();
                zoom_factor += 0.1;
                zoom_factor = zoom_factor.clamp(MIN_ZOOM_FACTOR, MAX_ZOOM_FACTOR);
                zoom_factor = (zoom_factor * 10.).round() / 10.;
                egui_ctx.set_zoom_factor(zoom_factor);
            }
            #[cfg(not(target_arch = "wasm32"))]
            UICommand::ZoomOutUi => {
                let mut zoom_factor = egui_ctx.zoom_factor();
                zoom_factor -= 0.1;
                zoom_factor = zoom_factor.clamp(MIN_ZOOM_FACTOR, MAX_ZOOM_FACTOR);
                zoom_factor = (zoom_factor * 10.).round() / 10.;
                egui_ctx.set_zoom_factor(zoom_factor);
            }
            #[cfg(not(target_arch = "wasm32"))]
            UICommand::ResetUiZoom => {
                egui_ctx.set_zoom_factor(1.0);
            }

            UICommand::ToggleCommandPalette => {
                self.cmd_palette.toggle();
            }

            #[cfg(not(target_arch = "wasm32"))]
            UICommand::CopyScreenshotToClipboard => {
                self.capture.screenshotter.request_screenshot(egui_ctx);
            }
            #[cfg(debug_assertions)]
            UICommand::ResetEguiMemory => {
                egui_ctx.memory_mut(|mem| *mem = Default::default());

                // re-apply style, which is lost when resetting memory
                re_ui::apply_style_and_install_loaders(egui_ctx);
            }
            #[cfg(debug_assertions)]
            UICommand::PlayTestSound => {
                self.audio_output.play_test_sound();
            }

            UICommand::OpenShareDialog => {
                let selection = self.selection_state.selected_items();
                let rec_cfg = route
                    .recording_id()
                    .and_then(|id| self.stores.time_controls.get(id));
                if let Err(err) =
                    self.modals
                        .share
                        .open(storage_context.hub, route, rec_cfg, selection)
                {
                    re_log::error!("Cannot share link to current screen: {err}");
                }
            }
            UICommand::CopyDirectLinkToClipboard => {
                match ViewerUrl::from_route(storage_context.hub, route) {
                    Ok(url) => self.run_copy_link_command(&url),
                    Err(err) => re_log::error!("{err}"),
                }
            }

            UICommand::CopyTimeSelectionLinkToClipboard => {
                match ViewerUrl::from_route(storage_context.hub, route) {
                    Ok(mut url) => {
                        if let Some(fragment) = url.fragment_mut() {
                            let time_ctrl = route
                                .recording_id()
                                .and_then(|id| self.stores.time_control(id));

                            if let Some(time_ctrl) = &time_ctrl
                                && let Some(time_selection) = time_ctrl.time_selection()
                                && let Some(timeline) = time_ctrl.timeline()
                            {
                                fragment.time_selection = Some(re_uri::TimeSelection {
                                    timeline: *timeline,
                                    range: time_selection.to_int(),
                                });
                            } else {
                                re_log::warn!("No timeline selection to copy");
                            }
                        } else {
                            re_log::warn!(
                                "The current recording doesn't support sharing a time range"
                            );
                        }

                        self.run_copy_link_command(&url);
                    }
                    Err(err) => re_log::error!("{err}"),
                }
            }

            #[cfg(target_arch = "wasm32")]
            UICommand::RestartWithWebGl => {
                if let Err(err) =
                    re_web::browser::set_url_parameter_and_refresh("renderer", "webgl")
                {
                    re_log::error!(
                        "Failed to set URL parameter `renderer=webgl` and refresh page: {err}"
                    );
                }
            }

            #[cfg(target_arch = "wasm32")]
            UICommand::RestartWithWebGpu => {
                if let Err(err) =
                    re_web::browser::set_url_parameter_and_refresh("renderer", "webgpu")
                {
                    re_log::error!(
                        "Failed to set URL parameter `renderer=webgpu` and refresh page: {err}"
                    );
                }
            }

            UICommand::CopyEntityHierarchyToClipboard => {
                self.copy_entity_hierarchy_to_clipboard(egui_ctx, store_context);
            }

            UICommand::OpenAddServerDialog => {
                self.state.redap_servers.open_add_server_modal();
            }
        }
    }

    pub(super) fn run_pending_recording_commands(
        &mut self,
        egui_ctx: &egui::Context,
        app_blueprint: &AppBlueprint<'_>,
        storage_context: &StorageContext<'_>,
        store_context: Option<&ActiveStoreContext<'_>>,
    ) {
        re_tracing::profile_function!();
        while let Some(cmd) = self.command_receiver.recv_recording() {
            self.run_recording_command(
                egui_ctx,
                app_blueprint,
                storage_context,
                store_context,
                cmd,
            );
        }
    }

    #[allow(clippy::allow_attributes, unused_variables)] // some parameters are only used on some platforms
    fn run_recording_command(
        &mut self,
        egui_ctx: &egui::Context,
        app_blueprint: &AppBlueprint<'_>,
        storage_context: &StorageContext<'_>,
        store_context: Option<&ActiveStoreContext<'_>>,
        cmd: RecordingCommand,
    ) {
        use re_viewer_context::RecordingCommandKind;

        let RecordingCommand { recording_id, kind } = cmd;

        match kind {
            RecordingCommandKind::Save => {
                #[cfg(target_arch = "wasm32")] // Web
                {
                    if let Err(err) = save_active_recording(self, store_context) {
                        re_log::error!("Failed to save recording: {err}");
                    }
                }

                #[cfg(not(target_arch = "wasm32"))] // Native
                {
                    let mut selected_stores = vec![];
                    for item in self.selection_state.selected_items().iter_items() {
                        use re_viewer_context::Item;

                        match item {
                            Item::AppId(selected_app_id) => {
                                for recording in storage_context.bundle.recordings() {
                                    if recording.application_id() == selected_app_id {
                                        selected_stores.push(recording.store_id().clone());
                                    }
                                }
                            }
                            Item::StoreId(store_id) => {
                                selected_stores.push(store_id.clone());
                            }
                            _ => {}
                        }
                    }

                    let selected_stores = selected_stores
                        .iter()
                        .filter_map(|store_id| storage_context.bundle.get(store_id))
                        .collect_vec();

                    if selected_stores.is_empty() {
                        if let Err(err) = save_active_recording(self, store_context) {
                            re_log::error!("Failed to save recording: {err}");
                        }
                    } else if selected_stores.len() == 1 {
                        // Common case: saving a single recording.
                        // In this case we want the user to be able to pick a file name (not just a folder):
                        if let Err(err) = save_recording(self, selected_stores[0], None) {
                            re_log::error!("Failed to save recording: {err}");
                        }
                    } else {
                        // Save all selected recordings to a folder:
                        if let Some(folder) = rfd::FileDialog::new()
                            .set_title("Save recordings to folder")
                            .pick_folder()
                        {
                            self.save_many_recordings(&selected_stores, &folder);
                        } else {
                            re_log::info!("No folder selected - recordings not saved.");
                        }
                    }
                }
            }
            RecordingCommandKind::SaveTimeSelection => {
                if let Err(err) = save_active_recording(self, store_context) {
                    re_log::error!("Failed to save recording: {err}");
                }
            }

            RecordingCommandKind::SaveBlueprint => {
                if let Err(err) = save_blueprint(self, store_context) {
                    re_log::error!("Failed to save blueprint: {err}");
                }
            }

            RecordingCommandKind::Close => {
                self.command_sender
                    .send_system(SystemCommand::CloseRecordingOrTable(recording_id.into()));
            }
            RecordingCommandKind::UndoBlueprintEdit => {
                if let Some(store_context) = store_context {
                    let blueprint_id = store_context.blueprint.store_id().clone();
                    self.command_sender
                        .send_system(SystemCommand::UndoBlueprint { blueprint_id });
                }
            }
            RecordingCommandKind::RedoBlueprintEdit => {
                if let Some(store_context) = store_context {
                    let blueprint_id = store_context.blueprint.store_id().clone();
                    self.command_sender
                        .send_system(SystemCommand::RedoBlueprint { blueprint_id });
                }
            }

            RecordingCommandKind::OpenAddViewOrContainerDialog => {
                if let Some(ctx) = store_context {
                    let blueprint_query = self
                        .stores
                        .blueprint_query_for_viewer(&self.state.app_options, Some(ctx.blueprint));
                    let viewport = re_viewport_blueprint::ViewportBlueprint::from_db(
                        ctx.blueprint,
                        &blueprint_query,
                    );

                    // If a single container is selected, we use it as target.
                    // Otherwise, we target the root container.
                    let target_container_id =
                        if let Some(re_viewer_context::Item::Container(container_id)) =
                            self.selection_state.selected_items().single_item()
                        {
                            *container_id
                        } else {
                            viewport.root_container
                        };

                    re_viewport_blueprint::ui::show_add_view_or_container_modal(
                        target_container_id,
                    );
                }
            }
            RecordingCommandKind::ResetBlueprintToDefault => {
                self.command_sender
                    .send_system(SystemCommand::ClearActiveBlueprint);
            }
            RecordingCommandKind::ResetBlueprintToHeuristic => {
                self.command_sender
                    .send_system(SystemCommand::ClearActiveBlueprintAndEnableHeuristics);
            }
            RecordingCommandKind::ResetBlueprint => {
                self.command_sender
                    .send_system(SystemCommand::ResetActiveBlueprint);
            }

            RecordingCommandKind::ToggleTimePanel => {
                app_blueprint.toggle_time_panel(&self.command_sender);
            }

            #[cfg(debug_assertions)]
            RecordingCommandKind::ToggleBlueprintInspectionPanel => {
                self.app_options_mut().inspect_blueprint_timeline ^= true;
            }

            RecordingCommandKind::TogglePlayPause
            | RecordingCommandKind::SeekToPreviousEvent
            | RecordingCommandKind::SeekToNextEvent
            | RecordingCommandKind::SeekBackwardShort
            | RecordingCommandKind::SeekForwardShort
            | RecordingCommandKind::SeekBackwardLong
            | RecordingCommandKind::SeekForwardLong
            | RecordingCommandKind::SeekToStart
            | RecordingCommandKind::SeekToEndAndFollow
            | RecordingCommandKind::PlaybackSpeed(_) => {
                if let Some(time_command) = TimeControlCommand::from_recording_command(kind) {
                    self.command_sender
                        .send_system(SystemCommand::TimeControlCommands {
                            store_id: Some(recording_id),
                            time_commands: vec![time_command],
                            reply: None,
                        });
                }
            }

            #[cfg(not(target_arch = "wasm32"))]
            RecordingCommandKind::PrintChunkStore => {
                if let Some(ctx) = store_context {
                    let text = format!("{}", ctx.recording.storage_engine().store());
                    egui_ctx.copy_text(text.clone());
                    let _err = re_error::try_println!("{text}");
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            RecordingCommandKind::PrintBlueprintStore => {
                if let Some(ctx) = store_context {
                    let text = format!("{}", ctx.blueprint.storage_engine().store());
                    egui_ctx.copy_text(text.clone());
                    let _err = re_error::try_println!("{text}");
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            RecordingCommandKind::PrintPrimaryCache => {
                if let Some(ctx) = store_context {
                    let text = format!("{:?}", ctx.recording.storage_engine().cache());
                    egui_ctx.copy_text(text.clone());
                    let _err = re_error::try_println!("{text}");
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_many_recordings(&mut self, stores: &[&EntityDb], folder: &std::path::Path) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use itertools::Itertools as _;
        use re_log::ResultExt as _;
        use tap::Pipe as _;

        re_tracing::profile_function!();

        let num_stores = stores.len();
        let any_error = Arc::new(AtomicBool::new(false));
        let num_remaining = Arc::new(AtomicUsize::new(stores.len()));

        re_log::info!("Saving {num_stores} recordings to {}…", folder.display());

        for store in stores {
            let messages = store.to_messages(None).collect_vec();

            let file_name = if let Some(rec_name) = store
                .recording_info_property::<re_sdk_types::components::Name>(
                    re_sdk_types::archetypes::RecordingInfo::descriptor_name().component,
                ) {
                rec_name.to_string()
            } else {
                format!("{}-{}", store.application_id(), store.recording_id())
            }
            .pipe(|name| sanitize_file_name(&name))
            .pipe(|stem| format!("{stem}.rrd"));

            let file_path = folder.join(file_name.clone());
            let any_error = any_error.clone();
            let num_remaining = num_remaining.clone();
            let folder = folder.display().to_string();

            self.background_tasks
                .spawn_threaded_promise(file_name, move || {
                    let res = crate::saving::encode_to_file(
                        re_build_info::CrateVersion::LOCAL,
                        &file_path,
                        messages.into_iter(),
                    );

                    if res.is_err() {
                        any_error.store(true, Ordering::Relaxed);
                    }

                    let num_remaining = num_remaining.fetch_sub(1, Ordering::Relaxed) - 1;

                    if num_remaining == 0 {
                        if any_error.load(Ordering::Relaxed) {
                            re_log::error!("Some recordings failed to save.");
                        } else {
                            re_log::info!("{num_stores} recordings successfully saved to {folder}");
                        }
                    }

                    res
                })
                .ok_or_log_error_once();
        }
    }

    fn run_copy_link_command(&mut self, content_url: &ViewerUrl) {
        let base_url = self.startup.options.web_viewer_base_url();

        match content_url.sharable_url(base_url.as_ref()) {
            Ok(url) => {
                self.copy_text(url);
            }
            Err(err) => {
                re_log::error!("{err}");
            }
        }
    }

    /// Copies text to the clipboard, and gives a notification about it.
    fn copy_text(&mut self, url: String) {
        self.notifications
            .success(format!("Copied {url:?} to clipboard"));
        self.egui_ctx.copy_text(url);
    }

    fn copy_entity_hierarchy_to_clipboard(
        &mut self,
        egui_ctx: &egui::Context,
        store_context: Option<&ActiveStoreContext<'_>>,
    ) {
        let Some(entity_db) = store_context.as_ref().map(|ctx| ctx.recording) else {
            re_log::warn!("Could not copy entity hierarchy: No active recording");
            return;
        };

        use std::fmt::Write as _;

        let mut hierarchy_text = String::new();

        // Add application ID and recording ID header
        write!(
            hierarchy_text,
            "Application ID: {}\nRecording ID: {}\n\n",
            entity_db.application_id(),
            entity_db.recording_id()
        )
        .ok();

        hierarchy_text.push_str(&entity_db.format_with_components());

        if hierarchy_text.is_empty() {
            hierarchy_text = "(no entities)".to_owned();
        }

        egui_ctx.copy_text(hierarchy_text.clone());
        self.notifications
            .success("Copied entity hierarchy with schema to clipboard".to_owned());
    }

    /// Reset the viewer to how it looked the first time you ran it.
    fn reset_viewer(&mut self, store_hub: &mut StoreHub, egui_ctx: &egui::Context) {
        // The shared server list belongs to every Rerun program on the machine, not to this
        // viewer's state, so it survives the reset.
        #[cfg(not(target_arch = "wasm32"))]
        let known_servers = self.state.redap_servers.known_servers().cloned();
        self.state = Default::default();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(known) = known_servers
            && let Err(err) = self.state.redap_servers.set_known_servers(known)
        {
            re_log::warn!("{err}");
        }
        // The panel keeps its own copy of the settings, including typed-in API keys, which it
        // would otherwise write back into the state.
        self.agent_panel = Default::default();

        store_hub.clear_all_cloned_blueprints();
        self.table_blueprints.clear_all_cloned_blueprints(store_hub);

        // Reset egui:
        egui_ctx.memory_mut(|mem| *mem = Default::default());

        // Restore style:
        re_ui::apply_style_and_install_loaders(egui_ctx);

        if let Err(err) = crate::reset_viewer_persistence() {
            re_log::warn!("Failed to reset viewer: {err}");
        }

        // Treat this session as the first launch, so the next launch is the second.
        if self.startup.options.persist_state {
            self.startup.launch_count = 1;
            re_ui::discovery::set_launch_count(egui_ctx, 1);
        }
    }

    pub(crate) fn toggle_fullscreen(&self) {
        cfg_select! {
            target_arch = "wasm32" => {
                if let Some(options) = &self.startup.options.fullscreen_options {
                    // Tell JS to toggle fullscreen.
                    if let Err(err) = options.on_toggle.call0() {
                        re_log::error!("{err}");
                    }
                }
            }
            _ => {
                let fullscreen = self
                    .egui_ctx
                    .input(|i| i.viewport().fullscreen.unwrap_or(false));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn is_fullscreen_allowed(&self) -> bool {
        self.startup.options.fullscreen_options.is_some()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn is_fullscreen_mode(&self) -> bool {
        if let Some(options) = &self.startup.options.fullscreen_options {
            // Ask JS if fullscreen is on or not.
            match options.get_state.call0() {
                Ok(v) => return v.is_truthy(),
                Err(err) => re_log::error_once!("{err}"),
            }
        }

        false
    }

    /// Opens `url` through the normal navigation flow.
    fn navigate_to(&self, egui_ctx: &egui::Context, url: &ViewerUrl) {
        url.clone().open(
            egui_ctx,
            &OpenUrlOptions {
                recording_open_behavior: RecordingOpenBehavior::OpenAndSelect,
                show_loader: true,
            },
            &self.command_sender,
        );
    }

    /// Whether navigating back to `url` still leads to an open route.
    ///
    /// `closing` is the recording being closed, if any.
    fn is_back_destination_open(
        &self,
        store_hub: &StoreHub,
        url: &ViewerUrl,
        closing: Option<&StoreId>,
    ) -> bool {
        // A redap origin is reachable as long as its server is still registered.
        let origin_reachable = |origin: &re_uri::Origin| {
            origin == &*re_redap_browser::EXAMPLES_ORIGIN
                || self.state.redap_servers.has_server(origin)
        };

        // Whether some still-open recording, other than the one we're closing, was loaded from
        // `url`.
        let recording_loaded_from = |url: &ViewerUrl| {
            store_hub.store_bundle().recordings().any(|db| {
                closing.is_none_or(|closing| db.store_id() != closing)
                    && store_hub.is_opened(db.store_id())
                    && db.data_sources().iter().any(|source| {
                        ViewerUrl::from_data_source(source).is_ok_and(|loaded| &loaded == url)
                    })
            })
        };

        match url {
            // Points into the recording we're closing, so there's nothing left to step back to.
            ViewerUrl::IntraRecordingSelection(_) => false,

            ViewerUrl::WebViewer { url_parameters, .. } => {
                url_parameters.len() == 1
                    && self.is_back_destination_open(store_hub, url_parameters.first(), closing)
            }

            // Not a place to land on after closing a recording.
            ViewerUrl::Settings => false,

            // Resolve to a recording loaded from that source: only step back while it's still open.
            ViewerUrl::HttpUrl(_) | ViewerUrl::WebEventListener => recording_loaded_from(url),
            #[cfg(not(target_arch = "wasm32"))]
            ViewerUrl::FilePath(_) => recording_loaded_from(url),

            // Resolves to a recording: it must still be loaded, and not be the one we're closing.
            // We don't re-stream a closed recording, that would land us on a blank, unloaded one.
            // Without a segment it resolves to the dataset, which stays reachable with its server.
            ViewerUrl::RedapDataset(uri) => match uri.store_id() {
                Some(store_id) => {
                    closing.is_none_or(|closing| &store_id != closing)
                        && store_hub.is_opened(&store_id)
                }
                None => origin_reachable(&uri.origin),
            },

            // Redap destinations are reachable while their server is still registered.
            ViewerUrl::RedapRelay(uri) => origin_reachable(&uri.origin),
            ViewerUrl::RedapCatalog(uri) => origin_reachable(&uri.origin),
            ViewerUrl::RedapEntry(uri) => origin_reachable(&uri.origin),
            ViewerUrl::RedapFolder(uri) => origin_reachable(&uri.origin),

            // Tied to a specific store: it must exist, still be opened, and not be the one we're
            // closing. Without an explicit store it falls back to the active recording, which is the
            // one we're closing, so there's nowhere to step back to.
            ViewerUrl::ChunkStoreBrowser { recording_id, .. } => {
                recording_id.as_ref().is_some_and(|id| {
                    closing.is_none_or(|closing| id != closing) && store_hub.is_opened(id)
                })
            }

            ViewerUrl::LocalRecording(store_id) => {
                closing.is_none_or(|closing| store_id != closing) && store_hub.is_opened(store_id)
            }

            ViewerUrl::LocalTable(table_id) => store_hub.has_table(table_id),
        }
    }

    /// Where to navigate after closing the active recording `closing`, when there's no usable
    /// history entry to step back to.
    ///
    /// - If viewing a recording in a dataset, go to said dataset.
    /// - Otherwise go to the start page.
    fn fallback_route_after_close(store_hub: &StoreHub, closing: &StoreId) -> Route {
        match store_hub.entity_db(closing).and_then(|db| db.redap_uri()) {
            Some(uri) => Route::RedapEntry {
                origin: uri.origin.clone(),
                entry_id: uri.dataset_id.into(),
                kind: Some(re_viewer_context::EntryKind::Dataset(uri.resource)),
            },
            None => Route::welcome_page(),
        }
    }

    fn close_recording_or_table(
        &mut self,
        store_hub: &mut StoreHub,
        entry: &RecordingOrLocalTable,
        mode: CloseRecording,
    ) {
        match entry {
            RecordingOrLocalTable::Recording { store_id } => {
                store_hub.set_opened(store_id, false);

                // A recording that's still rendered as a preview should stay loaded and streaming, just
                // no longer in the recording list. Removing it would make the preview re-download it.
                // `Force` overrides this and removes it regardless.
                if mode != CloseRecording::Force && store_hub.was_short_lived(store_id) {
                    return;
                }

                for data_source in store_hub.entity_db_entry(store_id).data_sources() {
                    // Only certain sources should be closed.
                    #[expect(clippy::match_same_arms)]
                    let should_close = match &**data_source {
                        // Specific files should stop streaming when closing them.
                        LogSource::File { .. } => true,

                        // Specific HTTP streams should stop streaming when closing them.
                        LogSource::HttpStream { .. } => true,

                        // Specific GRPC streams should stop streaming when closing them.
                        // TODO(#10967): We still stream in some data after that.
                        LogSource::RedapGrpcStream { .. } => true,

                        // Don't close generic connections (like to an SDK) that may feed in different recordings over time.
                        LogSource::RrdWebEvent
                        | LogSource::JsChannel { .. }
                        | LogSource::Sdk
                        | LogSource::Stdin
                        | LogSource::MessageRelay(_)
                        | LogSource::ReverseViewerControl { .. } => false,
                    };

                    if should_close {
                        self.rx_log.retain(|r| r.source() != &**data_source);
                    }
                }
            }
            RecordingOrLocalTable::LocalTable { table_id } => {
                // Remove any existing table blueprints associated with this table.
                self.table_blueprints
                    .close_table(&table_id.clone().into(), store_hub);
            }
        }

        store_hub.remove(entry);
    }
}

/// Propagates [`re_viewer_context::TimeControlResponse`] to [`ViewerEventDispatcher`].
pub(super) fn handle_time_ctrl_event(
    recording: &EntityDb,
    events: &ViewerEventDispatcher,
    response: &re_viewer_context::TimeControlResponse,
) {
    if let Some(playing) = response.playing_change {
        events.on_play_state_change(recording, playing);
    }

    if let Some((timeline, time)) = response.timeline_change {
        events.on_timeline_change(recording, timeline, time);
    }

    if let Some(time) = response.time_change {
        events.on_time_update(recording, time);
    }
}

/// [This may only be called on the main thread](https://docs.rs/rfd/latest/rfd/#macos-non-windowed-applications-async-and-threading).
#[cfg(not(target_arch = "wasm32"))]
fn open_file_dialog_native(_: crate::MainThreadToken) -> Vec<std::path::PathBuf> {
    re_tracing::profile_function!();

    let supported: Vec<_> = if re_importer::iter_external_importers().len() == 0 {
        re_importer::supported_extensions().collect()
    } else {
        vec![]
    };

    let mut dialog = rfd::FileDialog::new();

    // If there's at least one external loader registered, then literally anything goes!
    if !supported.is_empty() {
        dialog = dialog.add_filter("Supported files", &supported);
    }

    dialog.pick_files().unwrap_or_default()
}

#[cfg(target_arch = "wasm32")]
async fn async_open_rrd_dialog() -> Vec<web_sys::File> {
    let supported: Vec<_> = re_importer::supported_extensions().collect();

    rfd::AsyncFileDialog::new()
        .add_filter("Supported files", &supported)
        .pick_files()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|file_handle| file_handle.inner().clone())
        .collect()
}

fn save_active_recording(
    app: &mut AppCore,
    store_context: Option<&ActiveStoreContext<'_>>,
) -> anyhow::Result<()> {
    let Some(store_context) = store_context else {
        // NOTE: Can only happen if saving through the command palette.
        anyhow::bail!("No recording data to save");
    };

    save_recording(app, store_context.recording, store_context.loop_selection())
}

fn save_recording(
    app: &mut AppCore,
    entity_db: &EntityDb,
    loop_selection: Option<(TimelineName, re_log_types::AbsoluteTimeRangeF)>,
) -> anyhow::Result<()> {
    let file_name = if let Some(recording_name) = entity_db
        .recording_info_property::<re_sdk_types::components::Name>(
            re_sdk_types::archetypes::RecordingInfo::descriptor_name().component,
        ) {
        format!("{}.rrd", sanitize_file_name(&recording_name))
    } else {
        "data.rrd".to_owned()
    };
    let title = if loop_selection.is_some() {
        "Save loop selection"
    } else {
        "Save recording"
    };
    save_entity_db(
        app,
        RrdSnapshot::recording(entity_db, loop_selection),
        file_name,
        title.to_owned(),
    )
}

fn save_blueprint(
    app: &mut AppCore,
    store_context: Option<&ActiveStoreContext<'_>>,
) -> anyhow::Result<()> {
    let Some(store_context) = store_context else {
        anyhow::bail!("No blueprint to save");
    };

    let snapshot = RrdSnapshot::blueprint(
        store_context.blueprint,
        app.stores
            .blueprint_undo_state
            .get(store_context.blueprint.store_id()),
    )?;
    let file_name = format!(
        "{}.rbl",
        crate::saving::sanitize_app_id(store_context.application_id())
    );

    save_entity_db(app, snapshot, file_name, "Save blueprint".to_owned())
}

// TODO(emilk): unify this with `ViewerContext::save_file_dialog`
#[allow(clippy::allow_attributes, clippy::needless_pass_by_ref_mut)] // `app` is only used on native
#[allow(clippy::unnecessary_wraps)] // cannot return error on web
fn save_entity_db(
    #[allow(clippy::allow_attributes, unused_variables)] app: &mut AppCore, // only used on native
    snapshot: crate::saving::RrdSnapshot,
    file_name: String,
    title: String,
) -> anyhow::Result<()> {
    re_tracing::profile_function!();

    let RrdSnapshot { version, messages } = snapshot;

    cfg_select! {
        target_arch = "wasm32" => {
            // Web
            re_async::spawn_local(async move {
                if let Err(err) =
                    async_save_dialog(version, &file_name, &title, messages.into_iter()).await
                {
                    re_log::error!("File saving failed: {err}");
                }
            });
        }
        _ => {
            // Native
            let path = {
                re_tracing::profile_scope!("file_dialog");
                rfd::FileDialog::new()
                    .set_file_name(file_name)
                    .set_title(title)
                    .save_file()
            };
            if let Some(path) = path {
                app.background_tasks.spawn_file_saver(move || {
                    crate::saving::encode_to_file(version, &path, messages.into_iter())?;
                    Ok(path)
                })?;
            }
        }
    }

    Ok(())
}

#[cfg(target_arch = "wasm32")]
async fn async_save_dialog(
    rrd_version: re_build_info::CrateVersion<'static>,
    file_name: &str,
    title: &str,
    messages: impl Iterator<Item = re_chunk::ChunkResult<re_log_msg::LogMsg>>,
) -> anyhow::Result<()> {
    use anyhow::Context as _;

    let file_handle = rfd::AsyncFileDialog::new()
        .set_file_name(file_name)
        .set_title(title)
        .save_file()
        .await;

    let Some(file_handle) = file_handle else {
        return Ok(()); // aborted
    };

    let options = re_log_encoding::rrd::EncodingOptions::PROTOBUF_COMPRESSED;
    let mut bytes = Vec::new();
    re_log_encoding::Encoder::encode_into(rrd_version, options, messages, &mut bytes)?;
    file_handle.write(&bytes).await.context("Failed to save")
}
