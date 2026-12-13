use std::sync::Arc;
use std::task::Poll;

use ahash::HashMap;
use datafusion::catalog::TableProvider;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use re_async::AsyncRuntimeHandle;
use re_catalog_client::CatalogClient;
use re_dataframe_ui::StreamingCacheTableProvider;
use re_datafusion::{SegmentTableProvider, TableEntryTableProvider, TableKind, TableQueryCaller};
use re_log_types::external::re_types_core::SegmentId;
use re_log_types::{EntryId, EntryName};
use re_mutex::Mutex;
use re_protos::TypeConversionError;
use re_protos::cloud::v1alpha1::ext::{DatasetEntry, EntryDetails};
use re_protos::cloud::v1alpha1::{EntryFilter, EntryKind};
use re_protos::external::prost;
use re_redap_client::{ApiError, ConnectionAnalyticsExporter, ConnectionClient, ConnectionHandle};
use re_ui::{Icon, RequestedObject, ServerValue, icons};
use re_viewer_context::{CommandSender, SystemCommand, SystemCommandSender as _};

use crate::entry_meta::{DatasetRequests, EntryMetaQuery};

pub type EntryResult<T = ()> = Result<T, ApiError>;

/// A dataset entry, with the metadata only datasets have.
#[derive(Clone, Copy)]
pub struct Dataset<'a> {
    entry: &'a Entry,
    requests: &'a DatasetRequests,
}

impl std::ops::Deref for Dataset<'_> {
    type Target = Entry;

    #[inline]
    fn deref(&self) -> &Entry {
        self.entry
    }
}

impl<'a> Dataset<'a> {
    /// Metadata not included in `FindEntries`.
    pub fn requests(&self) -> &'a DatasetRequests {
        self.requests
    }
}

pub enum EntryInner {
    /// Metadata not included in `FindEntries`.
    Dataset(Box<DatasetRequests>),
    Table,
}

pub struct Entry {
    details: EntryDetails,
    pub origin: re_uri::Origin,

    // A catalog refresh replaces the session. Register and query the table in the same generation.
    catalog_session: Arc<SessionContext>,

    /// Registers the entry's primary table in `catalog_session` on first access.
    registration: Mutex<RequestedObject<(), ApiError>>,

    inner: EntryResult<EntryInner>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Entry({:?} @ {})", self.name(), self.origin)
    }
}

impl Entry {
    pub fn details(&self) -> &EntryDetails {
        &self.details
    }

    pub fn id(&self) -> EntryId {
        self.details().id
    }

    pub fn name(&self) -> &EntryName {
        &self.details().name
    }

    pub fn icon(&self) -> Icon {
        match &self.details.kind {
            EntryKind::Dataset
            | EntryKind::DatasetView
            | EntryKind::BlueprintDataset
            | EntryKind::AssetDataset => icons::DATASET,
            EntryKind::Table | EntryKind::TableView => icons::TABLE,
            EntryKind::Unspecified => icons::VIEW_UNKNOWN,
        }
    }

    /// What the viewer shows for this entry, using a dataset's default resource.
    pub fn route_kind(&self) -> Option<re_viewer_context::EntryKind> {
        route_entry_kind(self.details.kind)
    }

    /// Which icon this entry should use.
    pub fn link_kind(&self) -> re_viewer_context::LinkKind {
        match &self.details.kind {
            EntryKind::Table | EntryKind::TableView => re_viewer_context::LinkKind::Table,
            EntryKind::Dataset
            | EntryKind::DatasetView
            | EntryKind::BlueprintDataset
            | EntryKind::AssetDataset
            | EntryKind::Unspecified => re_viewer_context::LinkKind::Dataset,
        }
    }

    pub fn inner(&self) -> &EntryResult<EntryInner> {
        &self.inner
    }

    pub fn as_dataset(&self) -> Option<Dataset<'_>> {
        match &self.inner {
            Ok(EntryInner::Dataset(requests)) => Some(Dataset {
                entry: self,
                requests,
            }),
            Ok(EntryInner::Table) | Err(_) => None,
        }
    }

    /// The session holding the entry's primary table.
    ///
    /// The primary table of a table entry is the table itself.
    /// The primary table of a dataset is its segment table.
    ///
    /// On first access this starts streaming the table's default blueprint and registers the table.
    pub fn primary_table_session(
        &self,
        client: &CatalogClient,
        egui_ctx: &egui::Context,
        command_sender: &CommandSender,
    ) -> ServerValue<Arc<SessionContext>, ApiError> {
        let dataset_entry = match &self.inner {
            Ok(EntryInner::Dataset(requests)) => {
                let query = EntryMetaQuery {
                    client,
                    egui_ctx,
                    dataset_id: self.id(),
                };
                match requests.dataset_entry(query) {
                    ServerValue::Completed(entry) => Some(entry),
                    ServerValue::Pending { .. } => return ServerValue::Pending { previous: None },
                    ServerValue::Unavailable { err, .. } => {
                        return ServerValue::Unavailable {
                            err,
                            previous: None,
                        };
                    }
                }
            }
            Ok(EntryInner::Table) => None,
            Err(err) => {
                return ServerValue::Unavailable {
                    err: err.clone(),
                    previous: None,
                };
            }
        };

        self.registration
            .lock()
            .request_value(client.runtime(), egui_ctx, || {
                let catalog = client.clone();
                let session = self.catalog_session.clone();
                let id = self.id();
                let table_name = self.name().to_string();
                let command_sender = command_sender.clone();
                async move {
                    let provider = match dataset_entry {
                        Some(dataset_entry) => {
                            segment_table_provider(&catalog, &dataset_entry, &command_sender)
                                .await?
                        }
                        None => registered_table_provider(&catalog, id, &command_sender).await?,
                    };
                    let provider =
                        StreamingCacheTableProvider::new(provider, catalog.runtime().clone());
                    session
                        .register_table(TableReference::bare(table_name), Arc::new(provider))
                        .map_err(|err| {
                            ApiError::internal_with_source(
                                catalog.origin(),
                                None,
                                err,
                                "failed registering table provider",
                            )
                        })?;
                    Ok(())
                }
            })
            .map(|()| self.catalog_session.clone())
    }

    /// The session holding the entry's primary table, if the table has been registered.
    pub fn loaded_primary_table_session(&self) -> Option<Arc<SessionContext>> {
        self.registration
            .lock()
            .get()
            .map(|()| self.catalog_session.clone())
    }

    /// Whether loading the entry's primary table has started and not failed.
    fn is_primary_table_requested(&self) -> bool {
        matches!(
            *self.registration.lock(),
            RequestedObject::Pending { .. } | RequestedObject::Completed(())
        )
    }

    /// Fetch the entry's metadata again on next access, and retry loading its table if that failed.
    ///
    /// A registered table stays in the session, and the widget refreshes its rows.
    pub fn refresh(&self) {
        match &self.inner {
            Ok(EntryInner::Dataset(requests)) => requests.refresh(),
            Ok(EntryInner::Table) | Err(_) => {}
        }
        let mut registration = self.registration.lock();
        if matches!(*registration, RequestedObject::Unavailable { .. }) {
            registration.refresh();
        }
    }
}

/// Maps what the server says an entry is onto what the viewer shows for it.
pub fn route_entry_kind(kind: EntryKind) -> Option<re_viewer_context::EntryKind> {
    match kind {
        EntryKind::Table | EntryKind::TableView => Some(re_viewer_context::EntryKind::Table),

        EntryKind::Dataset
        | EntryKind::DatasetView
        | EntryKind::BlueprintDataset
        | EntryKind::AssetDataset => Some(re_viewer_context::EntryKind::Dataset(
            re_uri::DatasetResource::default(),
        )),

        EntryKind::Unspecified => None,
    }
}

/// All the entries of a server.
// TODO(ab): we currently load the ENTIRE list of datasets. We will need to be more granular
// about this in the future.
#[derive(Default)]
pub struct Entries {
    entries: RequestedObject<HashMap<EntryId, Entry>, ApiError>,
}

impl Entries {
    /// Fetch the entries again, keeping the ones we have until the new ones arrive.
    pub(crate) fn refresh(&mut self) {
        self.entries.refresh();
    }

    /// Ask the server for the entries if nothing has yet, and take in whatever has arrived.
    pub(crate) fn on_frame_start(
        &mut self,
        connection: &ConnectionHandle,
        session_ctx: &Arc<SessionContext>,
        runtime: &AsyncRuntimeHandle,
        egui_ctx: &egui::Context,
    ) {
        self.entries.request(runtime, egui_ctx, || {
            fetch_entries_and_register_entries_table(
                connection.clone(),
                session_ctx.clone(),
                runtime.clone(),
            )
        });

        self.entries.poll();
    }

    /// Clear an entry's assets, so the next access refetches them.
    pub(crate) fn clear_entry_assets(&self, entry_id: EntryId) {
        if let Some(dataset) = self.find_dataset(entry_id) {
            dataset.requests.clear_assets();
        }
    }

    /// Ask the server for an entry's assets if nothing has yet.
    ///
    /// The assets are only shown on a dataset's assets tab, so this is how the list is kept up to
    /// date while that tab is off screen.
    pub(crate) fn request_entry_assets(&self, query: EntryMetaQuery<'_>) {
        if let Some(dataset) = self.find_dataset(query.dataset_id) {
            // The value is read where the assets are shown. Here we only keep the fetch going.
            dataset.requests.assets(query);
        }
    }

    /// Whether we are waiting for an entry's assets.
    ///
    /// An entry we don't have counts as waiting, since we know nothing about its assets. So does
    /// one whose assets nothing has asked for yet, until [`Self::request_entry_assets`] starts the
    /// fetch.
    pub(crate) fn entry_assets_pending(&self, entry_id: EntryId) -> bool {
        self.find_dataset(entry_id)
            .is_none_or(|dataset| dataset.requests.assets_pending())
    }

    fn find_dataset(&self, entry_id: EntryId) -> Option<Dataset<'_>> {
        self.find_entry(entry_id)?.as_dataset()
    }

    pub fn find_entry(&self, entry_id: EntryId) -> Option<&Entry> {
        self.entries.get()?.get(&entry_id)
    }

    /// Whether the request for the entries might still tell us what `entry_id` is.
    ///
    /// Once it has settled this is `false`, even if the entries we got back don't hold `entry_id`.
    pub fn is_kind_pending(&self, entry_id: EntryId) -> bool {
        self.find_entry(entry_id).is_none()
            && matches!(self.entries.value(), ServerValue::Pending { .. })
    }

    /// Iterate over all loaded entries (empty while still loading or on error).
    pub fn iter_loaded(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .get()
            .into_iter()
            .flat_map(|entries| entries.values())
    }

    pub fn state(&self) -> Poll<Result<&HashMap<EntryId, Entry>, &ApiError>> {
        match self.entries.value() {
            ServerValue::Pending { previous } => {
                previous.map_or(Poll::Pending, |entries| Poll::Ready(Ok(entries)))
            }
            ServerValue::Completed(entries) => Poll::Ready(Ok(entries)),
            ServerValue::Unavailable { err, .. } => Poll::Ready(Err(err)),
        }
    }
}

async fn fetch_entries_and_register_entries_table(
    connection: ConnectionHandle,
    session_ctx: Arc<SessionContext>,
    runtime: AsyncRuntimeHandle,
) -> EntryResult<HashMap<EntryId, Entry>> {
    let origin = connection.origin().clone();
    let connection = connection.connection().await?;
    let mut client = connection.client;
    let analytics = connection.analytics;

    let entries = client
        .find_entries(EntryFilter::default().with_all_kinds())
        .await?;

    let mut listing = HashMap::default();
    let mut entries_table = None;
    for details in entries {
        let inner = match details.kind {
            EntryKind::Dataset => Ok(EntryInner::Dataset(Box::default())),
            EntryKind::Table if details.name == EntryName::entries_table() => {
                entries_table = Some(details);
                continue;
            }
            EntryKind::Table => Ok(EntryInner::Table),
            EntryKind::BlueprintDataset
            | EntryKind::AssetDataset
            | EntryKind::DatasetView
            | EntryKind::TableView => continue,
            EntryKind::Unspecified => Err(ApiError::deserialization_with_source(
                &origin,
                None,
                TypeConversionError::from(prost::UnknownEnumValue(details.kind as i32)),
                "unknown entry kind",
            )),
        };
        listing.insert(
            details.id,
            Entry {
                details,
                origin: origin.clone(),
                catalog_session: session_ctx.clone(),
                registration: Mutex::default(),
                inner,
            },
        );
    }

    // The server overview uses the system table. Servers reserve its name, so it is found in the
    // listing by name and left out of it.
    if let Some(details) = entries_table {
        let provider = table_entry_provider(
            client,
            details.id,
            TableKind::SystemEntries,
            analytics,
            &runtime,
        )
        .into_provider()
        .await;
        match provider {
            Ok(provider) => {
                let provider = StreamingCacheTableProvider::new(provider, runtime.clone());
                session_ctx
                    .register_table(
                        TableReference::bare(details.name.as_str()),
                        Arc::new(provider),
                    )
                    .ok();
            }
            Err(err) => re_log::warn!("Failed to load the entries table: {err}"),
        }
    }
    Ok(listing)
}

/// Stream an entry's default table blueprint, if it has one, and associate it with the entry's
/// table view.
fn start_table_blueprint_stream(
    client: ConnectionClient,
    entry_id: EntryId,
    default_blueprint: Option<(EntryId, SegmentId)>,
    origin: &re_uri::Origin,
    runtime: &AsyncRuntimeHandle,
    command_sender: &CommandSender,
) {
    let Some((blueprint_dataset, blueprint_segment)) = default_blueprint else {
        return;
    };

    #[expect(deprecated)]
    let application_id = re_log_types::ApplicationId::from_entry_id(entry_id);
    let blueprint_store_id =
        re_log_types::StoreId::random(re_log_types::StoreKind::Blueprint, application_id);
    let table_ref = re_uri::TableReference::RedapEntry {
        origin: origin.clone(),
        entry_id,
    };

    let (tx, rx) = re_redap_client::blueprint_log_channel(
        origin.clone(),
        blueprint_dataset,
        &blueprint_segment,
    );

    command_sender.send_system(SystemCommand::AddReceiver(rx));

    runtime.spawn_future(async move {
        if let Err(err) = re_redap_client::stream_table_blueprint_segment_from_server(
            client,
            tx,
            blueprint_store_id,
            table_ref,
            blueprint_dataset,
            blueprint_segment,
        )
        .await
        {
            re_log::warn!("Failed to stream table blueprint: {err}");
        }
    });
}

/// Re-read an entry from the server and stream its current default table blueprint.
///
/// The default can change after the entries were fetched, for instance by `register_blueprint`.
pub fn refresh_default_table_blueprint(
    connection: ConnectionHandle,
    entry: &Entry,
    runtime: &AsyncRuntimeHandle,
    command_sender: &CommandSender,
) {
    // An entry whose table is not loading or loaded streams its default blueprint when it is
    // opened.
    if !entry.is_primary_table_requested() {
        return;
    }
    let entry_id = entry.id();
    let is_dataset = match entry.inner() {
        Ok(EntryInner::Dataset(_)) => true,
        Ok(EntryInner::Table) => false,
        Err(_) => return,
    };
    let runtime = runtime.clone();
    let command_sender = command_sender.clone();

    runtime.clone().spawn_future(async move {
        let origin = connection.origin().clone();
        let result: EntryResult = async {
            let mut client = connection.client().await?;
            let default_blueprint = if is_dataset {
                client
                    .read_dataset_entry(entry_id)
                    .await?
                    .dataset_details
                    .default_segment_table_blueprint()
            } else {
                client
                    .read_table_entry(entry_id)
                    .await?
                    .table_details
                    .default_blueprint()
            };
            start_table_blueprint_stream(
                client,
                entry_id,
                default_blueprint,
                &origin,
                &runtime,
                &command_sender,
            );
            Ok(())
        }
        .await;

        if let Err(err) = result {
            re_log::warn!("Failed to refresh the default table blueprint: {err}");
        }
    });
}

/// Start streaming a dataset's default segment table blueprint and create its segment table
/// provider.
async fn segment_table_provider(
    catalog: &CatalogClient,
    dataset_entry: &DatasetEntry,
    command_sender: &CommandSender,
) -> EntryResult<Arc<dyn TableProvider>> {
    let client = catalog.client().await?;
    let id = dataset_entry.details.id;
    start_table_blueprint_stream(
        client.clone(),
        id,
        dataset_entry
            .dataset_details
            .default_segment_table_blueprint(),
        catalog.origin(),
        catalog.runtime(),
        command_sender,
    );
    SegmentTableProvider::new(client, id)
        .into_provider()
        .await
        .map_err(|err| {
            ApiError::internal_with_source(
                catalog.origin(),
                None,
                err,
                "failed creating segment table provider",
            )
        })
}

/// Read a table entry, start streaming its default blueprint and create its provider.
async fn registered_table_provider(
    catalog: &CatalogClient,
    id: EntryId,
    command_sender: &CommandSender,
) -> EntryResult<Arc<dyn TableProvider>> {
    let connection = catalog.connection().connection().await?;
    let mut client = connection.client;
    let table_entry = client.read_table_entry(id).await?;

    start_table_blueprint_stream(
        client.clone(),
        id,
        table_entry.table_details.default_blueprint(),
        catalog.origin(),
        catalog.runtime(),
        command_sender,
    );

    let table_kind = TableKind::from(&table_entry.provider_details);
    table_entry_provider(
        client,
        id,
        table_kind,
        connection.analytics,
        catalog.runtime(),
    )
    .into_provider()
    .await
    .map_err(|err| {
        ApiError::internal_with_source(
            catalog.origin(),
            None,
            err,
            "failed creating table-entry table provider",
        )
    })
}

fn table_entry_provider(
    client: ConnectionClient,
    id: EntryId,
    table_kind: TableKind,
    analytics: Option<ConnectionAnalyticsExporter>,
    runtime: &AsyncRuntimeHandle,
) -> TableEntryTableProvider {
    let tokio_runtime = cfg_select! {
        target_arch = "wasm32" => None,
        _ => Some(runtime.inner().clone()),
    };

    let caller = match table_kind {
        TableKind::SystemEntries | TableKind::SystemNamespaces => TableQueryCaller::EntriesTable,
        TableKind::Lance | TableKind::Unknown => TableQueryCaller::BrowserDetailView,
    };

    let mut table_provider = TableEntryTableProvider::new(client, id, tokio_runtime)
        .with_caller(caller)
        .with_table_kind(table_kind);
    if let Some(exporter) = analytics {
        table_provider = table_provider.with_analytics(exporter, runtime.clone());
    }
    table_provider
}

#[cfg(test)]
impl Entries {
    /// A listing that has arrived and holds nothing.
    pub fn settled_empty() -> Self {
        Self {
            entries: RequestedObject::Completed(HashMap::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry we haven't heard about is only pending while the request for the entries is in
    /// flight. Once the entries have arrived without it, we know as much about it as we ever will.
    #[test]
    fn unknown_entry_is_pending_until_the_entries_arrive() {
        let entry_id = EntryId::new();

        let in_flight = Entries::default();
        assert!(in_flight.is_kind_pending(entry_id));

        let arrived = Entries::settled_empty();
        assert!(!arrived.is_kind_pending(entry_id));
    }
}
