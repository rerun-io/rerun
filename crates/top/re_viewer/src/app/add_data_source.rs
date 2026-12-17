use re_data_source::{LogDataSource, LogDataSourceAnalytics};
use re_entity_db::LogSource;
use re_log_channel::{LogReceiver, RecordingOpenBehavior};
use re_log_encoding::RrdMetadata;
use re_log_msg::FileSource;
use re_log_types::{EntryId, RecordingId, StoreId, StoreKind};
use re_uri::DatasetUri;
use re_viewer_context::{Route, StoreHub, SystemCommand, SystemCommandSender as _};

use super::AppCore;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use itertools::Itertools as _;
use re_analytics::event::CatalogKind;
use re_catalog_client::CatalogClient;
use re_protos::cloud::v1alpha1::ext::DataSource;
use re_protos::common::v1alpha1::ext::{IfDuplicateBehavior, SegmentId};
use re_types_core::LayerName;

use crate::catalog_handle::InternalCatalog;
use crate::registrations_in_flight::InFlightRegistration;

const REGISTRATION_TIMEOUT: Duration = Duration::from_mins(1);

impl AppCore {
    pub fn add_log_receiver(&mut self, rx: LogReceiver) {
        re_log::debug!("Adding new log receiver: {}", rx.source());
        self.loading_errors.clear(rx.source());

        // Make sure we wake up when a new message is available:
        rx.set_waker(re_async::UiWaker::new({
            let egui_ctx = self.egui_ctx.clone();
            move || {
                // Spend a few more milliseconds decoding incoming messages,
                // then trigger a repaint (https://github.com/rerun-io/rerun/issues/963):
                egui_ctx.request_repaint_after(std::time::Duration::from_millis(10));
            }
        }));

        // Add unknown redap servers.
        //
        // Otherwise we end up in a situation where we have a data from an unknown server,
        // which is unnecessary and can get us into a strange ui state.
        if let LogSource::RedapGrpcStream { uri, .. } = rx.source() {
            if self.connections.registry.is_internal_origin(&uri.origin) {
                self.rx_log.add(rx);
                return;
            }

            self.command_sender
                .send_system(SystemCommand::AddRedapServer(uri.origin.clone()));
        }

        self.rx_log.add(rx);
    }

    /// Add a tracker for memory external to the viewer but in the same process.
    pub fn add_external_memory_user(&mut self, user: Box<dyn crate::ExternalMemoryUser>) {
        self.memory.external_memory_users.add(user);
    }

    /// Loads a data source into the viewer.
    ///
    /// Tries to detect whether the datasource is already present (either still streaming in or already loaded),
    /// and if so, will not load the data again.
    /// Instead, it will only perform any kind of selection/mode-switching operations associated with loading the given data source.
    ///
    /// Note that we *do not* change the route here _unconditionally_.
    /// For instance if the datasource is a blueprint for a dataset that may be loaded later,
    /// we don't want to switch out to it while the user browses a server.
    pub(super) fn load_data_source(
        &mut self,
        store_hub: &mut StoreHub,
        egui_ctx: &egui::Context,
        data_source: &LogDataSource,
    ) {
        re_tracing::profile_function!();

        // Check if we've already loaded this data source and should just switch to it.
        //
        // Go through all sources that are still loading and those that are already in the store_hub.
        // (if we look only at the one from the store_hub, we might miss those that haven't hit it yet)
        let active_sources = self.rx_log.sources();
        // Only consider recordings for dedup, not blueprints.
        // Blueprints loaded alongside a recording share the same `data_source`,
        // but they should not prevent re-opening a closed recording.
        let store_sources = store_hub
            .store_bundle()
            .recordings()
            .flat_map(|db| db.data_sources().iter().map(|source| &**source));
        let mut all_sources =
            std::iter::chain(store_sources, active_sources.iter().map(|s| s.as_ref()));

        match data_source {
            LogDataSource::HttpUrl { url } => {
                let new_source = LogSource::HttpStream { url: url.clone() };

                if all_sources.any(|source| source.is_same_ignoring_uri_fragments(&new_source)) {
                    if let Some(entity_db) = store_hub.find_recording_store_by_source(&new_source) {
                        let store_id = entity_db.store_id().clone();
                        re_log::debug_assert!(store_id.is_recording()); // `find_recording_store_by_source` should have filtered for recordings rather than blueprints.
                        drop(all_sources);
                        self.make_store_active_and_highlight(store_hub, egui_ctx, &store_id);
                    }
                    return;
                }
            }

            LogDataSource::File {
                file_source,
                path,
                #[cfg(not(target_arch = "wasm32"))]
                assets,
                #[cfg(target_arch = "wasm32")]
                file,
            } => {
                if self.should_register_via_internal_catalog(file_source, path) {
                    self.register_via_internal_catalog(
                        path,
                        data_source.analytics(),
                        #[cfg(not(target_arch = "wasm32"))]
                        assets,
                        #[cfg(target_arch = "wasm32")]
                        file.clone(),
                    );
                    return;
                }

                #[cfg(target_arch = "wasm32")]
                if file.size() > f64::from(u32::MAX) {
                    if path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("rrd"))
                    {
                        re_log::error!(
                            "Failed to load file: this file is larger than the web Viewer's 4 GiB direct-load limit. Under Settings → Viewer catalog, enable \"Load files via Viewer catalog\", then open the file again.\nFile path: {}",
                            path.display()
                        );
                    } else {
                        re_log::error!(
                            "Failed to load file: this file is larger than the web Viewer's 4 GiB direct-load limit.\nFile path: {}",
                            path.display()
                        );
                    }
                    return;
                }

                // We use the file identity to check if we need to load a recording, or if we have
                // loaded it already. In the latter case, we do not load it again, and instead
                // switch to it instead.
                //
                // On web, `path` is only a display name, which is not a reliable file identity.
                //
                // TODO(grtlr): Maybe we can use the fingerprinting mechanism for this? It would
                // work on the web, and be a more reliable source for making a decision, i.e.
                // we can't know from the file path alone that a file is the same, it could have
                // changed in the meantime.
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let new_source = LogSource::File { path: path.clone() };
                    if all_sources.any(|source| source.is_same_ignoring_uri_fragments(&new_source))
                    {
                        drop(all_sources);
                        self.try_make_recording_from_source_active(
                            egui_ctx,
                            store_hub,
                            &new_source,
                        );
                        return;
                    }
                }
            }

            #[cfg(not(target_arch = "wasm32"))]
            LogDataSource::Stdin => {
                let new_source = LogSource::Stdin;
                if all_sources.any(|source| source.is_same_ignoring_uri_fragments(&new_source)) {
                    drop(all_sources);
                    self.try_make_recording_from_source_active(egui_ctx, store_hub, &new_source);
                    return;
                }
            }

            LogDataSource::RedapDatasetSegment { uri, open_behavior } => {
                let Some(store_id) = uri.store_id() else {
                    re_log::error!(?uri, "Cannot load a dataset that names no segment");
                    return;
                };

                let new_source = LogSource::RedapGrpcStream {
                    uri: uri.clone(),
                    open_behavior: *open_behavior,
                };
                if all_sources.any(|source| source.is_same_ignoring_uri_fragments(&new_source)) {
                    // We're already receiving from the exact same data source!
                    // But we still should navigate if requested according to the fragments if any.
                    drop(all_sources);
                    match *open_behavior {
                        RecordingOpenBehavior::Background => {}
                        RecordingOpenBehavior::Open => {
                            store_hub.set_opened(&store_id, true);
                        }
                        RecordingOpenBehavior::OpenAndSelect => {
                            // First make the recording itself active.
                            // `go_to_dataset_data` may override the selection again, but this is important regardless,
                            // since `go_to_dataset_data` does not change the active recording.
                            // `make_store_active_and_highlight` also fetches the blueprint we skipped
                            // while this was a preview.
                            self.make_store_active_and_highlight(store_hub, egui_ctx, &store_id);
                        }
                    }

                    // Note that applying the fragment changes the per-recording settings like the active time cursor.
                    // Therefore, we apply it even when open_behavior is Background.
                    self.go_to_dataset_data(store_id, uri.fragment.clone());

                    return;
                }
            }

            LogDataSource::RedapRelay(uri) => {
                let new_source = LogSource::MessageRelay(uri.clone());
                if all_sources.any(|source| source.is_same_ignoring_uri_fragments(&new_source)) {
                    drop(all_sources);
                    self.try_make_recording_from_source_active(egui_ctx, store_hub, &new_source);
                    return;
                }
            }
        }

        let stream = data_source.clone().stream_with_options(
            &self.async_runtime,
            Self::auth_error_handler(self.command_sender.clone()),
            &self.connections.registry,
            if let LogDataSource::RedapDatasetSegment { uri, open_behavior } = &data_source {
                re_redap_client::StreamingOptions {
                    download: segment_download(store_hub, uri, *open_behavior),
                    ..Default::default()
                }
            } else {
                Default::default()
            },
        );

        if !matches!(
            data_source,
            LogDataSource::RedapDatasetSegment { uri, .. }
                if self.connections.registry.is_internal_origin(&uri.origin)
        ) {
            record_catalog_load_analytics(data_source.analytics(), None, stream.is_ok());
        }

        match stream {
            Ok(rx) => self.add_log_receiver(rx),
            Err(err) => {
                let error = re_error::format(err);
                if let Route::Loading(source) = self.navigation.routes.current() {
                    self.loading_errors.insert(source.as_ref().clone(), error);
                } else {
                    re_log::error!("Failed to open data source: {error}");
                }
            }
        }
    }

    /// Fetch the server blueprint for a recording that was streamed as a preview, which skips it.
    ///
    /// Does nothing unless the recording hasn't fetched its blueprint.
    pub(super) fn fetch_pending_blueprint(&mut self, store_hub: &mut StoreHub, store_id: &StoreId) {
        if !store_hub.is_blueprint_pending(store_id) {
            return;
        }

        if has_dataset_default_blueprint(store_hub, store_id.application_id()) {
            store_hub.set_blueprint_pending(store_id, false);
            return;
        }

        let Some(uri) = store_hub
            .entity_db(store_id)
            .and_then(|db| db.redap_uri().cloned())
        else {
            return;
        };
        let data_source = LogDataSource::RedapDatasetSegment {
            uri: uri.without_fragment(),
            open_behavior: RecordingOpenBehavior::Background,
        };
        match data_source.stream_with_options(
            &self.async_runtime,
            Self::auth_error_handler(self.command_sender.clone()),
            &self.connections.registry,
            re_redap_client::StreamingOptions {
                download: re_redap_client::SegmentDownload::BLUEPRINT,
                ..Default::default()
            },
        ) {
            Ok(rx) => {
                store_hub.set_blueprint_pending(store_id, false);
                self.add_log_receiver(rx);
            }
            Err(err) => {
                re_log::error!("Failed to fetch blueprint: {}", re_error::format(err));
            }
        }
    }

    /// Makes a blueprint of a catalog dataset the active blueprint of `application_id`.
    ///
    /// The blueprint becomes active right away if the viewer has all of it. Otherwise it is
    /// streamed from the server, and becomes active once its stream ends, if the user hasn't
    /// picked or reset another blueprint of the app by then. The cached copy of the blueprint
    /// becomes active if there is one, and otherwise a new clone of it.
    pub(super) fn activate_dataset_blueprint(
        &mut self,
        store_hub: &mut StoreHub,
        application_id: &re_log_types::ApplicationId,
        origin: re_uri::Origin,
        blueprint_dataset: EntryId,
        blueprint_segment: SegmentId,
    ) {
        let blueprint = ServerBlueprint {
            blueprint_id: re_redap_client::blueprint_store_id_for_segment(
                application_id.clone(),
                &blueprint_segment,
            ),
            origin,
            blueprint_dataset,
            blueprint_segment,
        };

        let has_all_of_blueprint = store_hub.entity_db(&blueprint.blueprint_id).is_some()
            && self
                .latest_blueprint_streams
                .get(&blueprint.blueprint_id)
                .is_some_and(|stream| stream.is_complete);
        if !self.is_blueprint_streaming(&blueprint) && has_all_of_blueprint {
            self.activate_blueprint(store_hub, &blueprint.blueprint_id);
            return;
        }

        self.blueprints_to_activate
            .insert(application_id.clone(), blueprint.blueprint_id.clone());
        self.stream_server_blueprint(blueprint);
    }

    /// Makes `blueprint_id` the active blueprint of its app, for a
    /// [`re_log_msg::BlueprintActivationCommand`] received from `channel_source`.
    ///
    /// A blueprint streamed from a Rerun DB server only becomes active if it is the one in
    /// [`Self::blueprints_to_activate`] for its app. Otherwise the active blueprint stays the
    /// same. The command is the last message of such a stream, and the viewer stops receiving
    /// from `channel_source`.
    ///
    /// A blueprint from any other source always becomes active, and the entry of its app in
    /// [`Self::blueprints_to_activate`] is removed.
    pub(super) fn activate_received_blueprint(
        &mut self,
        store_hub: &mut StoreHub,
        channel_source: &LogSource,
        blueprint_id: &StoreId,
    ) {
        let app_id = blueprint_id.application_id();

        if matches!(channel_source, LogSource::RedapGrpcStream { .. }) {
            self.rx_log.remove(channel_source);

            if self.blueprints_to_activate.get(app_id) != Some(blueprint_id) {
                return;
            }
        }

        self.activate_blueprint(store_hub, blueprint_id);
    }

    /// Makes `blueprint_id` the active blueprint of its app right away.
    ///
    /// Removes the entry of its app in [`Self::blueprints_to_activate`].
    fn activate_blueprint(&mut self, store_hub: &mut StoreHub, blueprint_id: &StoreId) {
        self.blueprints_to_activate
            .remove(blueprint_id.application_id());
        if let Err(err) = store_hub.activate_blueprint(blueprint_id) {
            re_log::warn!("Failed to make blueprint active: {err}");
        }
    }

    /// Removes the entry in [`Self::blueprints_to_activate`] of the app of the current route.
    ///
    /// The active blueprint of that app then stays as it is once the stream of its picked
    /// blueprint ends.
    pub(super) fn remove_blueprint_to_activate_for_current_app(&mut self) {
        if let Some(app_id) = self.navigation.routes.current().app_id() {
            self.blueprints_to_activate.remove(app_id);
        }
    }

    /// Removes the entry in [`Self::blueprints_to_activate`] of the blueprint streamed from
    /// `channel_source`, once that stream has ended.
    ///
    /// A stream that ends with a [`re_log_msg::BlueprintActivationCommand`] has already removed
    /// its entry, so this only removes the entry of a stream that failed or ended early.
    pub(super) fn remove_blueprint_to_activate_for_ended_stream(
        &mut self,
        channel_source: &LogSource,
    ) {
        let LogSource::RedapGrpcStream { uri, .. } = channel_source else {
            return;
        };
        let Some(segment) = &uri.segment_id else {
            return;
        };
        self.blueprints_to_activate.retain(|app_id, blueprint_id| {
            *blueprint_id
                != re_redap_client::blueprint_store_id_for_segment(app_id.clone(), segment)
        });
    }

    /// Whether the viewer is streaming `blueprint` from its own segment of the blueprint dataset.
    fn is_blueprint_streaming(&self, blueprint: &ServerBlueprint) -> bool {
        let ServerBlueprint {
            blueprint_id: _,
            origin,
            blueprint_dataset,
            blueprint_segment,
        } = blueprint;

        self.rx_log.sources().iter().any(|source| {
            matches!(
                source.as_ref(),
                LogSource::RedapGrpcStream { uri, .. }
                    if uri.origin == *origin
                        && EntryId::from(uri.dataset_id) == *blueprint_dataset
                        && uri.resource == re_uri::DatasetResource::Segments
                        && uri.segment_id.as_ref() == Some(blueprint_segment)
            )
        })
    }

    /// Streams `blueprint` from its server, unless the viewer is already streaming it.
    fn stream_server_blueprint(&mut self, blueprint: ServerBlueprint) {
        if self.is_blueprint_streaming(&blueprint) {
            return;
        }

        let ServerBlueprint {
            blueprint_id,
            origin,
            blueprint_dataset,
            blueprint_segment,
        } = blueprint;
        let (tx, rx) = re_redap_client::blueprint_log_channel(
            origin.clone(),
            blueprint_dataset,
            &blueprint_segment,
        );

        let connection = self.connections.registry.connection_handle(origin);
        self.async_runtime.spawn_future(async move {
            let result = async {
                let client = connection.client().await?;
                re_redap_client::stream_active_blueprint_segment_from_server(
                    client,
                    tx,
                    blueprint_id,
                    blueprint_dataset,
                    blueprint_segment,
                )
                .await
            }
            .await;

            if let Err(err) = result {
                re_log::warn!("Failed to stream blueprint: {err}");
            }
        });
        self.add_log_receiver(rx);
    }

    /// Streams every segment of a dataset that the viewer already has again.
    ///
    /// Segments keep their store id, so the route, blueprint and time cursor survive. Their data is
    /// dropped first, so data the server no longer serves goes with it.
    pub(super) fn reload_dataset_segments(
        &mut self,
        store_hub: &mut StoreHub,
        origin: &re_uri::Origin,
        dataset_id: EntryId,
        unregistered_asset: Option<&SegmentId>,
    ) {
        // Per segment: the uri to stream from, its store, and every source streaming into it.
        let mut segments: Vec<(
            DatasetUri,
            RecordingOpenBehavior,
            StoreId,
            Vec<Arc<LogSource>>,
        )> = Vec::new();

        // The recording of the unregistered asset, if the viewer has it open.
        let mut asset_to_close: Option<StoreId> = None;

        for db in store_hub.store_bundle().recordings() {
            // One segment opened through several origins shares one store, so look past the first.
            let sources: Vec<Arc<LogSource>> = db
                .data_sources()
                .iter()
                .filter(|source| {
                    matches!(
                        source.as_ref(),
                        LogSource::RedapGrpcStream { uri, .. }
                            if uri.origin == *origin && EntryId::from(uri.dataset_id) == dataset_id
                    )
                })
                .cloned()
                .collect();

            let Some(LogSource::RedapGrpcStream { uri, open_behavior }) =
                sources.first().map(|source| source.as_ref())
            else {
                continue;
            };

            // A uri that names no segment is the dataset itself, which has nothing to reload.
            let Some(store_id) = uri.store_id() else {
                continue;
            };

            if let Some(unregistered_asset) = unregistered_asset
                && uri.resource == re_uri::DatasetResource::Assets
                && uri.segment_id.as_ref() == Some(unregistered_asset)
            {
                asset_to_close = Some(store_id);
                continue;
            }

            segments.push((uri.clone(), *open_behavior, store_id, sources));
        }

        // The server dropped the segment the asset was streamed from, so there is nothing left to
        // show.
        if let Some(store_id) = asset_to_close {
            self.command_sender
                .send_system(SystemCommand::CloseRecordingOrTable(store_id.into()));
        }

        for (uri, open_behavior, store_id, sources) in segments {
            // Reusing the uri keeps this one segment where the viewer keys off its source, like the
            // recording panel.
            let data_source = LogDataSource::RedapDatasetSegment {
                uri: uri.clone(),
                open_behavior,
            };

            match data_source.stream_with_options(
                &self.async_runtime,
                Self::auth_error_handler(self.command_sender.clone()),
                &self.connections.registry,
                // Downloading the blueprint again would throw away the user's edits.
                re_redap_client::StreamingOptions {
                    download: re_redap_client::SegmentDownload::SEGMENT,
                    ..Default::default()
                },
            ) {
                Ok(rx) => {
                    // Anything still streaming into this store started before the change.
                    for source in &sources {
                        self.rx_log.remove(source);
                    }
                    store_hub.clear_store_data(&store_id);
                    self.add_log_receiver(rx);
                }
                Err(err) => {
                    re_log::error!(
                        segment = %uri,
                        "Failed to reload segment, leaving it as it is: {}",
                        re_error::format(err)
                    );
                }
            }
        }
    }

    /// Makes the first recording store active that is found for a given data source if any.
    fn try_make_recording_from_source_active(
        &mut self,
        egui_ctx: &egui::Context,
        store_hub: &mut StoreHub,
        new_source: &LogSource,
    ) {
        if let Some(entity_db) = store_hub.find_recording_store_by_source(new_source) {
            let store_id = entity_db.store_id().clone();
            re_log::debug_assert!(store_id.is_recording()); // `find_recording_store_by_source` should have filtered for recordings rather than blueprints.
            self.make_store_active_and_highlight(store_hub, egui_ctx, &store_id);
        }
    }

    /// Whether to register `path` with the internal catalog instead of importing it directly.
    ///
    /// An `.rbl` imported into an open recording is imported directly. A recommended store
    /// without forced store info means a recording is open.
    fn should_register_via_internal_catalog(&self, file_source: &FileSource, path: &Path) -> bool {
        let has_extension = |extension: &str| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        };
        let is_import_into_open_recording =
            file_source.recommended_store_id().is_some() && !file_source.force_store_info();
        let should_register =
            has_extension("rrd") || (has_extension("rbl") && !is_import_into_open_recording);

        should_register
            && self.app_options().use_viewer_catalog
            && self.connections.registry.internal_origin().is_some()
    }

    /// Registers a file with the internal catalog, then opens the segment it produced.
    ///
    /// Assets from the data source are registered with the same dataset.
    fn register_via_internal_catalog(
        &self,
        path: &Path,
        data_source_analytics: LogDataSourceAnalytics,
        #[cfg(not(target_arch = "wasm32"))] assets: &[std::path::PathBuf],
        #[cfg(target_arch = "wasm32")] file: web_sys::File,
    ) {
        let sender = self.command_sender.clone();
        let path = path.to_owned();
        #[cfg(not(target_arch = "wasm32"))]
        let assets = assets.to_vec();
        #[cfg(not(target_arch = "wasm32"))]
        let registered_files = self.connections.registered_files.clone();
        let catalog = InternalCatalog::new(&self.connections.registry, self.async_runtime.clone());
        // Count it before spawning, so that whatever checks for it right after cannot miss it.
        let registration_guard = catalog.as_ref().map(|catalog| {
            self.connections
                .registrations_in_flight
                .begin(InFlightRegistration {
                    origin: catalog.client().origin().clone(),
                    name: path.display().to_string(),
                })
        });
        self.async_runtime.spawn_future(async move {
            let registration = match &catalog {
                Some(catalog) => {
                    register_file(
                        catalog,
                        &path,
                        #[cfg(target_arch = "wasm32")]
                        file,
                    )
                    .await
                }
                None => Err(anyhow::anyhow!("internal catalog is not running")),
            };

            // Register the assets before opening the segment, so the segment streams with its
            // asset layers.
            #[cfg(not(target_arch = "wasm32"))]
            if let (Some(catalog), Ok(target)) = (&catalog, &registration) {
                super::assets::register_assets(catalog.client(), &sender, target, &assets).await;
            }

            match registration {
                Ok(RegistrationTarget::DatasetSegment(uri)) => {
                    record_catalog_load_analytics(
                        data_source_analytics,
                        Some(CatalogKind::Internal),
                        true,
                    );
                    #[cfg(not(target_arch = "wasm32"))]
                    registered_files.insert(&path, (*uri).clone());
                    sender.send_system(SystemCommand::RefreshRedapEntry {
                        origin: uri.origin.clone(),
                        entry_id: uri.dataset_id.into(),
                    });
                    // Registration can add or replace layers in an already-open segment. Its URI
                    // stays the same, so normal load deduplication would retain the old manifest.
                    sender.send_system(SystemCommand::ReloadDatasetSegments {
                        origin: uri.origin.clone(),
                        dataset_id: uri.dataset_id.into(),
                        unregistered_asset: None,
                    });
                    sender.send_system(SystemCommand::LoadDataSource(
                        LogDataSource::RedapDatasetSegment {
                            uri: *uri,
                            open_behavior: RecordingOpenBehavior::OpenAndSelect,
                        },
                    ));
                }
                Ok(RegistrationTarget::Entry(entry_id)) => {
                    record_catalog_load_analytics(
                        data_source_analytics,
                        Some(CatalogKind::Internal),
                        true,
                    );
                    if let Some(catalog) = &catalog {
                        let origin = catalog.client().origin().clone();
                        sender.send_system(SystemCommand::RefreshRedapEntry {
                            origin: origin.clone(),
                            entry_id,
                        });
                        let entry = re_uri::EntryUri::new(origin, entry_id);
                        sender.send_system(SystemCommand::set_selection(
                            re_viewer_context::Item::from(entry.clone()),
                        ));
                        sender.send_system(SystemCommand::SetRoute(entry.into()));
                    }
                }
                Err(err) => {
                    record_catalog_load_analytics(
                        data_source_analytics,
                        Some(CatalogKind::Internal),
                        false,
                    );
                    re_log::error!(
                        "Failed to load file via the Viewer catalog: {}\nFile path: {}",
                        re_error::format(err),
                        path.display(),
                    );
                }
            }

            // Only once the commands above have run, so that the file is never shown as neither
            // registering nor loading.
            sender.send_system(SystemCommand::DropAfterQueuedCommands(Box::new(
                registration_guard,
            )));
        });
    }
}

/// Which parts of a dataset segment to stream.
///
/// A preview skips the blueprint, and [`AppCore::fetch_pending_blueprint`] fetches it if the user
/// opens the recording. Once one segment of a dataset has streamed the dataset's default
/// blueprint, the other segments of that dataset reuse it.
fn segment_download(
    store_hub: &StoreHub,
    uri: &DatasetUri,
    open_behavior: RecordingOpenBehavior,
) -> re_redap_client::SegmentDownload {
    let has_blueprint = uri.store_id().is_some_and(|store_id| {
        has_dataset_default_blueprint(store_hub, store_id.application_id())
    });

    if open_behavior == RecordingOpenBehavior::Background || has_blueprint {
        re_redap_client::SegmentDownload::SEGMENT
    } else {
        re_redap_client::SegmentDownload::all()
    }
}

/// Whether `app_id` has a default blueprint that a Rerun DB server streamed.
///
/// A default blueprint is only registered once its stream completes.
fn has_dataset_default_blueprint(
    store_hub: &StoreHub,
    app_id: &re_log_types::ApplicationId,
) -> bool {
    store_hub
        .default_blueprint_id_for_app(app_id)
        .is_some_and(|blueprint_id| !blueprint_id.is_heuristic_blueprint())
}

fn record_catalog_load_analytics(
    data_source: LogDataSourceAnalytics,
    catalog_kind: Option<CatalogKind>,
    started_successfully: bool,
) {
    #[cfg(feature = "analytics")]
    if let Some(analytics) = re_analytics::Analytics::global_or_init() {
        use re_analytics::event::DataSourceType;
        use re_data_source::LogDataSourceType;

        analytics.record(re_analytics::event::LoadDataSource {
            source_type: match data_source.source_type {
                LogDataSourceType::FilePath => DataSourceType::FilePath,
                LogDataSourceType::HttpUrl => DataSourceType::HttpUrl,
                LogDataSourceType::RedapDatasetSegment => DataSourceType::RedapDatasetSegment,
                LogDataSourceType::RedapRelay => DataSourceType::RedapProxy,
                LogDataSourceType::Stdin => DataSourceType::Stdin,
            },
            file_extension: data_source.file_extension,
            file_source: data_source.file_source,
            catalog_kind,
            started_successfully,
        });
    }

    // relint: allow(non_additive_feature): silences unused arguments when analytics is disabled
    #[cfg(not(feature = "analytics"))]
    let _ = (data_source, catalog_kind, started_successfully);
}

/// Register an `.rrd` file the user picked with `catalog`.
///
/// Staging lets the internal catalog read the original file in place on native, or a copy in
/// OPFS in the browser. Only the OPFS path reuses an existing copy based on its fingerprint
/// and size.
async fn register_file(
    catalog: &InternalCatalog,
    path: &Path,
    #[cfg(target_arch = "wasm32")] file: web_sys::File,
) -> anyhow::Result<RegistrationTarget> {
    #[cfg(not(target_arch = "wasm32"))]
    let (reader, abs_path) = {
        let abs_path = std::path::absolute(path).with_context(|| {
            format!(
                "failed to resolve absolute path\nFile path: {}",
                path.display()
            )
        })?;
        // TODO(tokio-rs/tokio#1529): positional reads block the reactor; use `std::fs::File` until
        // an async positional file API lands (or push reads to `spawn_blocking`).
        let reader = std::fs::File::open(&abs_path)
            .with_context(|| format!("failed to open RRD\nFile path: {}", abs_path.display()))?;
        (reader, abs_path)
    };
    #[cfg(target_arch = "wasm32")]
    let reader = re_web::fs::File::from(file.clone());

    let rrd_metadata = read_rrd_metadata(&reader)
        .await
        .with_context(|| format!("failed to read RRD metadata\nFile path: {}", path.display()))?;
    rrd_metadata.store_ids.first().with_context(|| {
        format!(
            "no application id found in RRD\nFile path: {}",
            path.display()
        )
    })?;

    let fingerprint = re_log_encoding::RrdFingerprint::compute_for_rrd(&reader)
        .await
        .with_context(|| format!("failed to fingerprint RRD\nFile path: {}", path.display()))?;
    let filename = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let layer = LayerName::try_new(format!(
        "{filename}-{}",
        re_chunk_index::sha256_to_hex(fingerprint.as_bytes())
    ))?;

    let file_url = catalog
        .stage_file(
            fingerprint,
            #[cfg(not(target_arch = "wasm32"))]
            abs_path,
            #[cfg(target_arch = "wasm32")]
            file,
        )
        .await?;

    register_rrd_file_url(catalog.client(), file_url, rrd_metadata, layer).await
}

/// Makes use of the fact that we don't need to scan for `default_blueprint_by_app_id`,
/// if we don't have blueprints in the RRD.
///
/// For an RRD with a footer, only the stores that have a manifest are listed: these are the ones
/// the server can register.
async fn read_rrd_metadata(reader: &impl re_async::AsyncReadAt) -> anyhow::Result<RrdMetadata> {
    let Some(footer) = re_log_encoding::read_rrd_footer(reader).await? else {
        return Ok(re_log_encoding::enumerate_legacy_metadata(reader).await?);
    };

    if footer
        .manifests
        .keys()
        .all(|store_id| !store_id.is_blueprint())
    {
        return Ok(RrdMetadata {
            store_ids: footer.manifests.into_keys().collect(),
            default_blueprint_by_app_id: Default::default(),
        });
    }

    let mut metadata = re_log_encoding::enumerate_legacy_metadata(reader).await?;
    metadata
        .store_ids
        .retain(|store_id| footer.manifests.contains_key(store_id));
    metadata
        .default_blueprint_by_app_id
        .retain(|_, store_id| footer.manifests.contains_key(store_id));
    Ok(metadata)
}

/// A blueprint registered for a catalog dataset, and the store it streams into.
struct ServerBlueprint {
    blueprint_id: StoreId,
    origin: re_uri::Origin,

    /// The dataset that holds the blueprints of the catalog dataset.
    blueprint_dataset: EntryId,

    /// The segment of `blueprint_dataset` that holds the blueprint.
    blueprint_segment: SegmentId,
}

/// Depending on the content of the file, we want to navigate to different parts of the catalog.
pub enum RegistrationTarget {
    /// Whenever there is a recording in the file.
    DatasetSegment(Box<re_uri::DatasetUri>),

    /// Used when there is no recording, e.g. in an `.rbl` file.
    Entry(EntryId),
}

/// Register a URL the server can read with the catalog behind `catalog_client`.
async fn register_rrd_file_url(
    catalog_client: &CatalogClient,
    file_url: url::Url,
    rrd_metadata: re_log_encoding::RrdMetadata,
    layer: LayerName,
) -> anyhow::Result<RegistrationTarget> {
    let application_id = rrd_metadata
        .store_ids
        .first()
        .map(StoreId::application_id)
        .context("no application id found in RRD")?;

    if rrd_metadata
        .store_ids
        .iter()
        .any(|store_id| store_id.application_id() != application_id)
    {
        re_log::warn!(
            "RRD contains multiple application ids; using the first as the dataset name: {application_id}"
        );
    }

    let origin = catalog_client.origin().clone();
    let recording_data_sources =
        store_data_sources(&file_url, &rrd_metadata, StoreKind::Recording, &layer);
    // The hidden blueprint dataset keeps its base layer; only recordings get per-file layers.
    let blueprint_data_sources = store_data_sources(
        &file_url,
        &rrd_metadata,
        StoreKind::Blueprint,
        &LayerName::base(),
    );
    let dataset_name = re_log_types::EntryName::from(application_id.clone());

    // If there are recordings in the file, register them with the dataset.
    // Otherwise, create the dataset so it can hold the blueprints.
    let dataset_id = catalog_client.find_or_create_dataset(&dataset_name).await?;
    let segment_id = if recording_data_sources.is_empty() {
        None
    } else {
        catalog_client
            .register_with_dataset(
                dataset_id,
                recording_data_sources,
                IfDuplicateBehavior::Overwrite,
            )
            .await?
            .wait(REGISTRATION_TIMEOUT)
            .await?
            .into_iter()
            .next()
            .context("server did not successfully register any recording segments")?
            .into()
    };

    if let Err(err) = register_blueprints(
        catalog_client,
        dataset_id,
        blueprint_data_sources,
        &rrd_metadata,
        application_id,
    )
    .await
    {
        re_log::warn!("Failed to register blueprints for catalog RRD load: {err:#}");
    }

    if let Some(segment_id) = segment_id {
        let uri = DatasetUri {
            origin,
            dataset_id: dataset_id.id,
            resource: re_uri::DatasetResource::Segments,
            segment_id: Some(segment_id),
            fragment: Default::default(),
        };
        Ok(RegistrationTarget::DatasetSegment(Box::new(uri)))
    } else {
        Ok(RegistrationTarget::Entry(dataset_id))
    }
}

/// One data source per store of kind `store_kind` in the RRD at `file_url`, in store id order,
/// all under `layer`.
///
/// A data source registers a single store, as the segment named by its recording id. Of the
/// stores sharing a recording id, only the first in store id order gets a data source.
fn store_data_sources(
    file_url: &url::Url,
    rrd_metadata: &RrdMetadata,
    store_kind: StoreKind,
    layer: &LayerName,
) -> Vec<DataSource> {
    let mut registered: BTreeMap<&RecordingId, &StoreId> = BTreeMap::new();
    for store_id in rrd_metadata
        .store_ids
        .iter()
        .filter(|store_id| store_id.kind() == store_kind)
    {
        match registered.entry(store_id.recording_id()) {
            Entry::Vacant(entry) => {
                entry.insert(store_id);
            }
            Entry::Occupied(entry) => {
                re_log::warn!(
                    "Not loading store {store_id:?}: store {:?} of the same RRD has the same recording id and is loaded instead",
                    entry.get(),
                );
            }
        }
    }

    registered
        .into_values()
        .sorted()
        .map(|store_id| {
            let mut data_source =
                DataSource::new_rrd_url(file_url.clone(), None).with_store_id(store_id.clone());
            data_source.layer = layer.clone();
            data_source
        })
        .collect()
}

/// Registers all embedded blueprints into the dataset's hidden blueprint dataset.
///
/// The blueprint stores live in the same RRD, so the server can select and serve them lazily from
/// the same file.
async fn register_blueprints(
    catalog_client: &CatalogClient,
    dataset_id: EntryId,
    data_sources: Vec<DataSource>,
    rrd_metadata: &RrdMetadata,
    application_id: &re_log_types::ApplicationId,
) -> anyhow::Result<()> {
    if data_sources.is_empty() {
        return Ok(());
    }

    let mut client = catalog_client.client().await?;
    let mut dataset_details = client.read_dataset_entry(dataset_id).await?.dataset_details;
    let Some(blueprint_dataset_id) = dataset_details.blueprint_dataset else {
        re_log::warn!("Dataset {dataset_id} has no hidden blueprint dataset");
        return Ok(());
    };

    let registration = catalog_client
        .register_with_dataset(
            blueprint_dataset_id,
            data_sources,
            IfDuplicateBehavior::Overwrite,
        )
        .await?;
    let segment_ids = registration.wait(REGISTRATION_TIMEOUT).await?;

    let Some(default_blueprint_store_id) =
        rrd_metadata.default_blueprint_by_app_id.get(application_id)
    else {
        if !rrd_metadata.default_blueprint_by_app_id.is_empty() {
            let blueprint_application_ids = rrd_metadata
                .default_blueprint_by_app_id
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            re_log::warn!(
                "RRD contains default blueprints for application ids [{blueprint_application_ids}], \
                 but not for dataset application id {application_id}; keeping the existing default blueprint"
            );
        }
        return Ok(());
    };

    let default_blueprint_segment_id = SegmentId::from(default_blueprint_store_id.recording_id());
    if !segment_ids.contains(&default_blueprint_segment_id) {
        re_log::warn!(
            "Registered RRD into the blueprint dataset, but default blueprint segment \
             {default_blueprint_segment_id} was not returned; keeping the existing default blueprint"
        );
        return Ok(());
    }

    dataset_details.default_blueprint_segment = Some(default_blueprint_segment_id);
    client
        .update_dataset_entry(dataset_id, dataset_details)
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use re_chunk::{Chunk, RowId, TimePoint};
    use re_redap_client::SegmentDownload;
    use re_sdk_types::archetypes::Points2D;

    use super::*;

    fn segment_uri(dataset_id: EntryId, segment: &str) -> DatasetUri {
        DatasetUri {
            origin: re_uri::Origin::http_local_host(re_uri::DEFAULT_RELAY_PORT),
            dataset_id: dataset_id.id,
            resource: re_uri::DatasetResource::Segments,
            segment_id: Some(SegmentId::from(segment)),
            fragment: Default::default(),
        }
    }

    /// The first segment the user opens downloads the dataset's default blueprint, and a preview
    /// skips it. Once that blueprint has streamed, opening another segment of the same dataset
    /// reuses it.
    #[test]
    fn later_segment_reuses_dataset_blueprint() {
        let mut store_hub = StoreHub::test_hub();
        let dataset_id = EntryId::new();
        let first = segment_uri(dataset_id, "first");

        assert_eq!(
            segment_download(&store_hub, &first, RecordingOpenBehavior::OpenAndSelect),
            SegmentDownload::all()
        );
        assert_eq!(
            segment_download(&store_hub, &first, RecordingOpenBehavior::Background),
            SegmentDownload::SEGMENT
        );

        let app_id = first
            .store_id()
            .expect("uri names a segment")
            .application_id()
            .clone();
        let blueprint_id = re_redap_client::blueprint_store_id_for_segment(
            app_id,
            &SegmentId::from("default_blueprint"),
        );
        let chunk = Chunk::builder("foo")
            .with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &Points2D::new([(0.0, 0.0)]),
            )
            .build()
            .expect("chunk builds");
        store_hub.entity_db_entry(&blueprint_id);
        store_hub
            .add_chunk_for_tests(&blueprint_id, &Arc::new(chunk))
            .expect("chunk is added");
        store_hub
            .set_default_blueprint_for_app(&blueprint_id)
            .expect("blueprint is valid");

        let second = segment_uri(dataset_id, "second");
        assert_eq!(
            segment_download(&store_hub, &second, RecordingOpenBehavior::OpenAndSelect),
            SegmentDownload::SEGMENT
        );
    }

    /// Writes an RRD that holds `store_ids`, each with one chunk, and announces
    /// `empty_store_ids`, which get no chunk.
    fn write_rrd(path: &Path, store_ids: &[StoreId], empty_store_ids: &[StoreId]) {
        use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo, StoreSource};

        let set_store_info = |store_id: &StoreId| {
            LogMsg::SetStoreInfo(SetStoreInfo {
                row_id: *RowId::ZERO,
                info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
            })
        };

        let empty_stores = empty_store_ids.iter().map(set_store_info);
        let stores = store_ids.iter().flat_map(|store_id| {
            let chunk = Chunk::builder("points")
                .with_archetype(
                    RowId::new(),
                    TimePoint::STATIC,
                    &Points2D::new([(0.0, 0.0)]),
                )
                .build()
                .expect("chunk builds");
            [
                set_store_info(store_id),
                LogMsg::ArrowMsg(
                    store_id.clone(),
                    chunk.to_arrow_msg().expect("chunk encodes"),
                ),
            ]
        });
        let bytes =
            re_log_encoding::Encoder::encode(std::iter::chain(empty_stores, stores).map(Ok))
                .expect("RRD encodes");
        std::fs::write(path, bytes).expect("RRD is written");
    }

    /// A catalog client for an in-process server that reads files under `dir`.
    fn in_process_catalog(dir: &Path) -> CatalogClient {
        let handler =
            re_db_local::RerunCloudHandlerBuilder::new(re_build_info::cargo_build_info!())
                .build()
                .expect("handler builds");
        let origin = re_uri::Origin::http_local_host(1);
        let registry = re_redap_client::ConnectionRegistry::new_without_stored_credentials()
            .with_internal(
                re_redap_client::Connection::from_service(
                    origin.clone(),
                    Arc::new(handler),
                    re_db_local::capabilities(),
                    re_db_local::PROTOCOL_LEVEL,
                ),
                dir.to_path_buf(),
            );
        CatalogClient::new(
            registry.connection_handle(origin),
            re_async::AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()
                .expect("test runtime is running"),
        )
    }

    async fn sorted_segment_ids(catalog: &CatalogClient, dataset_id: EntryId) -> Vec<String> {
        catalog
            .get_dataset_segment_ids(dataset_id)
            .await
            .expect("segments are listed")
            .into_iter()
            .map(|segment_id| segment_id.to_string())
            .sorted()
            .collect()
    }

    /// The server registers a single store per data source, so loading a file must name each of
    /// its recordings and blueprints for all of them to reach the catalog.
    #[tokio::test(flavor = "multi_thread")]
    async fn every_store_of_a_file_is_registered() {
        let application_id = re_log_types::ApplicationId::from("multi_store_app");
        let store_ids = [
            StoreId::recording(application_id.clone(), "recording_b"),
            StoreId::recording(application_id.clone(), "recording_a"),
            StoreId::new(StoreKind::Blueprint, application_id.clone(), "blueprint_b"),
            StoreId::new(StoreKind::Blueprint, application_id.clone(), "blueprint_a"),
        ];
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("multi_store.rrd");
        write_rrd(&path, &store_ids, &[]);
        let catalog = in_process_catalog(dir.path());

        let file = std::fs::File::open(&path).expect("RRD opens");
        let rrd_metadata = read_rrd_metadata(&file).await.expect("metadata is read");
        let file_url = url::Url::from_file_path(&path).expect("absolute path");
        register_rrd_file_url(&catalog, file_url, rrd_metadata, LayerName::base())
            .await
            .expect("file registers");

        let dataset_id = catalog
            .find_or_create_dataset(&re_log_types::EntryName::from(application_id))
            .await
            .expect("dataset exists");
        assert_eq!(
            sorted_segment_ids(&catalog, dataset_id).await,
            ["recording_a", "recording_b"]
        );

        let blueprint_dataset_id = catalog
            .client()
            .await
            .expect("client connects")
            .read_dataset_entry(dataset_id)
            .await
            .expect("dataset is read")
            .dataset_details
            .blueprint_dataset
            .expect("dataset has a blueprint dataset");
        assert_eq!(
            sorted_segment_ids(&catalog, blueprint_dataset_id).await,
            ["blueprint_a", "blueprint_b"]
        );
    }

    /// A store that is announced but holds no data has no manifest, so the server cannot register
    /// it. Naming it would fail the registration of the whole file.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_store_without_data_is_not_registered() {
        let application_id = re_log_types::ApplicationId::from("empty_store_app");
        let store_ids = [
            StoreId::recording(application_id.clone(), "recording"),
            StoreId::new(StoreKind::Blueprint, application_id.clone(), "blueprint"),
        ];
        let empty_store_ids = [StoreId::recording(
            application_id.clone(),
            "empty_recording",
        )];
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("empty_store.rrd");
        write_rrd(&path, &store_ids, &empty_store_ids);
        let catalog = in_process_catalog(dir.path());

        let file = std::fs::File::open(&path).expect("RRD opens");
        let rrd_metadata = read_rrd_metadata(&file).await.expect("metadata is read");
        let file_url = url::Url::from_file_path(&path).expect("absolute path");
        register_rrd_file_url(&catalog, file_url, rrd_metadata, LayerName::base())
            .await
            .expect("file registers");

        let dataset_id = catalog
            .find_or_create_dataset(&re_log_types::EntryName::from(application_id))
            .await
            .expect("dataset exists");
        assert_eq!(
            sorted_segment_ids(&catalog, dataset_id).await,
            ["recording"]
        );
    }

    /// The dataset is named after the first application id in store id order, whatever the order
    /// in which the file lists its stores.
    #[tokio::test(flavor = "multi_thread")]
    async fn dataset_is_named_after_the_first_application_id_in_store_id_order() {
        let store_ids = [
            "app_7", "app_6", "app_5", "app_4", "app_3", "app_2", "app_1", "app_0",
        ]
        .map(|application_id| {
            StoreId::recording(
                re_log_types::ApplicationId::from(application_id),
                format!("recording_of_{application_id}"),
            )
        });
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("multi_app.rrd");
        write_rrd(&path, &store_ids, &[]);
        let catalog = in_process_catalog(dir.path());

        let file = std::fs::File::open(&path).expect("RRD opens");
        let rrd_metadata = read_rrd_metadata(&file).await.expect("metadata is read");
        let file_url = url::Url::from_file_path(&path).expect("absolute path");
        let target = register_rrd_file_url(&catalog, file_url, rrd_metadata, LayerName::base())
            .await
            .expect("file registers");

        let RegistrationTarget::DatasetSegment(uri) = target else {
            panic!("a file with recordings registers a segment");
        };
        let dataset = catalog
            .read_dataset(EntryId::from(uri.dataset_id))
            .await
            .expect("dataset is read");
        assert_eq!(dataset.details.name.to_string(), "app_0");
    }

    /// Stores that share a recording id would be the same segment, so only the first one in store
    /// id order gets a data source.
    #[test]
    fn stores_sharing_a_recording_id_get_one_data_source() {
        let recording = |application_id: &'static str, recording_id: &'static str| {
            StoreId::recording(
                re_log_types::ApplicationId::from(application_id),
                recording_id,
            )
        };
        let rrd_metadata = RrdMetadata {
            store_ids: [
                recording("app_b", "shared"),
                recording("app_a", "shared"),
                recording("app_a", "other"),
                StoreId::new(
                    StoreKind::Blueprint,
                    re_log_types::ApplicationId::from("app_a"),
                    "shared",
                ),
            ]
            .into(),
            default_blueprint_by_app_id: Default::default(),
        };
        let file_url = url::Url::parse("file:///does/not/exist.rrd").expect("valid url");

        let store_ids: Vec<Option<StoreId>> = store_data_sources(
            &file_url,
            &rrd_metadata,
            StoreKind::Recording,
            &LayerName::base(),
        )
        .into_iter()
        .map(|data_source| data_source.store_id)
        .collect();

        assert_eq!(
            store_ids,
            [
                Some(recording("app_a", "other")),
                Some(recording("app_a", "shared")),
            ]
        );
    }
}
