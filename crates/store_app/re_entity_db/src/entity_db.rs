use std::{
    collections::BTreeSet,
    fmt::{Debug, Formatter, Write as _},
    ops::Deref,
    sync::Arc,
};

use itertools::chain;
use nohash_hasher::IntMap;
use re_byte_size::{MemUsageNode, MemUsageTree, MemUsageTreeCapture, SizeBytes as _};
use re_chunk::{
    Chunk, ChunkBuilder, ChunkId, ChunkResult, ComponentIdentifier, LatestAtQuery, RowId, TimeInt,
    TimePoint, Timeline, TimelineName,
};
use re_chunk_index::RrdManifest;
use re_chunk_store::{
    ChunkStore, ChunkStoreChunkStats, ChunkStoreConfig, ChunkStoreEvent, ChunkStoreHandle,
    ChunkStoreSubscriber as _, ChunkTrackingMode, GarbageCollectionOptions,
    GarbageCollectionTarget, IsStartOfGop,
};
use re_log::{debug_assert, debug_assert_eq};
use re_log_channel::LogSource;
use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo};
use re_log_types::{
    AbsoluteTimeRange, AbsoluteTimeRangeF, ApplicationId, EntityPath, EntityPathHash, RecordingId,
    StoreId, StoreKind, TimeType, TimelinePoint,
};
use re_mutex::Mutex;
use re_query::{
    QueryCache, QueryCacheHandle, StorageEngine, StorageEngineArcReadGuard, StorageEngineReadGuard,
};

use crate::Error;
use crate::ingestion_statistics::IngestionStatistics;
use crate::rrd_manifest_index::RrdManifestIndex;

// ----------------------------------------------------------------------------

/// See [`GarbageCollectionOptions::time_budget`].
pub const DEFAULT_GC_TIME_BUDGET: std::time::Duration = std::time::Duration::from_micros(3500); // empirical

/// A time range to export with [`EntityDb::to_messages`].
#[derive(Clone)]
pub struct ExportTimeSelection {
    /// The timeline the selection is on.
    pub timeline: TimelineName,

    /// The selected time range, rounded outwards to whole time points.
    pub range: AbsoluteTimeRangeF,

    /// Used to start video streams on a keyframe, see [`ChunkStore::split_by_time_ranges`].
    pub is_start_of_gop: Option<IsStartOfGop>,
}

// ----------------------------------------------------------------------------¨

/// What class of [`EntityDb`] is this?
///
/// The class is used to semantically group recordings in the UI (e.g. in the recording panel) and
/// to determine how to source the default blueprint. For example, `DatasetSegment` dbs might have
/// their default blueprint sourced remotely.
#[derive(Debug, PartialEq, Eq)]
pub enum EntityDbClass<'a> {
    /// This is a regular local recording (e.g. loaded from a `.rrd` file or logged to the viewer).
    LocalRecording,

    /// This is an official rerun example recording.
    ExampleRecording,

    /// This is a recording loaded from a remote dataset segment.
    DatasetSegment(&'a re_uri::DatasetUri),

    /// This is a recording that a view layout of a table shows, with one instance per row of
    /// the table.
    ///
    /// Its application id is [`Self::TABLE_ROWS_APPLICATION_ID`].
    TableRows,

    /// This is a blueprint.
    Blueprint,
}

impl<'a> EntityDbClass<'a> {
    /// The application id of every [`Self::TableRows`] recording.
    pub const TABLE_ROWS_APPLICATION_ID: &'static str = "___table_rows___";

    /// Classifies a recording from its source, including before its [`EntityDb`] exists.
    pub fn for_recording(data_source: Option<&'a LogSource>) -> Self {
        match data_source {
            Some(LogSource::HttpStream { url, .. })
                if url.as_str().starts_with("https://app.rerun.io") =>
            {
                Self::ExampleRecording
            }

            Some(LogSource::RedapGrpcStream { uri, .. }) => Self::DatasetSegment(uri),

            _ => Self::LocalRecording,
        }
    }

    pub fn is_example(&self) -> bool {
        matches!(self, Self::ExampleRecording)
    }
}

// ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedapConnectionState {
    /// We are not connected to redap
    NotConnected,

    /// We are downloading the manifest (no parts received yet).
    DownloadingFirstManifestPart,

    /// Connected but manifest is missing or failed to download.
    MissingManifest,

    /// We have some manifest data, but more parts are still arriving.
    PartialManifest,

    /// The full manifest has been received and we are ready to fetch chunks.
    Ready,
}

// ---

struct StoreSizeBytes(Mutex<Option<u64>>);

impl Clone for StoreSizeBytes {
    fn clone(&self) -> Self {
        Self(Mutex::new(*self.0.lock()))
    }
}

impl Deref for StoreSizeBytes {
    type Target = Mutex<Option<u64>>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

// ---

/// An in-memory database built from a stream of [`LogMsg`]es.
///
/// NOTE: all mutation is to be done via public functions!
#[cfg_attr(feature = "testing", derive(Clone))]
pub struct EntityDb {
    /// Store id associated with this [`EntityDb`]. Must be identical to the `storage_engine`'s store id.
    store_id: StoreId,

    /// Whether the `EntityDb` should maintain various secondary indexes using store events.
    ///
    /// These indexes are costly to maintain and only useful when running in the viewer.
    /// For CLI tools, prefer disabling this to improve performance, unless you specifically need
    /// these indexes for some reason.
    enable_viewer_indexes: bool,

    /// Every source this database got data from, in the order they first sent some.
    ///
    /// Usually one, but data with the same store id from several sources lands in one database:
    /// one recording split across several files, a file opened twice under different paths, etc.
    /// Use [`Self::add_data_source`] to add one.
    ///
    /// Clones of an [`EntityDb`] get no sources.
    data_sources: Vec<Arc<LogSource>>,

    /// If this database is a clone, the ID of the source database.
    cloned_from: Option<StoreId>,

    rrd_manifest_index: RrdManifestIndex,

    /// Comes in a special message, [`LogMsg::SetStoreInfo`].
    set_store_info: Option<SetStoreInfo>,

    /// Keeps track of the last time data was inserted into this store (viewer wall-clock).
    last_modified_at: web_time::Instant,

    /// The highest `RowId` in the store,
    /// which corresponds to the last edit time.
    /// Ignores deletions.
    latest_row_id: Option<RowId>,

    /// All the entity paths in this database, sorted for use in GUIs.
    entity_paths: BTreeSet<EntityPath>,

    /// In many places we just store the hashes, so we need a way to translate back.
    entity_path_from_hash: IntMap<EntityPathHash, EntityPath>,

    /// Keeps track of meta per timeline.
    ///
    /// This includes:
    /// - Row count.
    data_meta_per_timeline: crate::data_meta_per_timeline::DataMetaPerTimeline,

    /// The [`StorageEngine`] that backs this [`EntityDb`].
    ///
    /// This object and all its internal fields are **never** allowed to be publicly exposed,
    /// whether that is directly or through methods, _even if that's just shared references_.
    ///
    /// The only way to get access to the [`StorageEngine`] from the outside is to use
    /// [`EntityDb::storage_engine`], which returns a read-only guard.
    /// The design statically guarantees the absence of deadlocks and race conditions that normally
    /// results from letting store and cache handles arbitrarily loose all across the codebase.
    storage_engine: StorageEngine,

    /// Lazily calculated
    store_size_bytes: StoreSizeBytes,

    stats: IngestionStatistics,
}

impl Debug for EntityDb {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntityDb")
            .field("enable_viewer_indexes", &self.enable_viewer_indexes)
            .field("store_id", &self.store_id)
            .field("data_sources", &self.data_sources)
            .field("set_store_info", &self.set_store_info)
            .finish_non_exhaustive()
    }
}

impl EntityDb {
    /// [Secondary viewer indexes] are enabled by default.
    ///
    /// Use [`Self::with_store_config`] for more control.
    ///
    /// [Secondary viewer indexes]: [`Self::enable_viewer_indexes`]
    pub fn new(store_id: StoreId) -> Self {
        let enable_viewer_indexes = true;
        Self::with_store_config(
            store_id,
            enable_viewer_indexes,
            ChunkStoreConfig::from_env().unwrap_or_default(),
        )
    }

    pub fn with_store_config(
        store_id: StoreId,
        enable_viewer_indexes: bool,
        mut store_config: ChunkStoreConfig,
    ) -> Self {
        // If we don't care about inline indexes, we definitely don't care about remote subscribers either.
        store_config.enable_changelog = enable_viewer_indexes;

        let store = ChunkStoreHandle::new(ChunkStore::new(store_id.clone(), store_config));
        let cache = QueryCacheHandle::new(QueryCache::new(store.clone()));

        // Safety: these handles are never going to be leaked outside of the `EntityDb`.
        #[expect(unsafe_code)]
        let storage_engine = unsafe { StorageEngine::new(store, cache) };

        Self {
            store_id,
            enable_viewer_indexes,
            data_sources: Vec::new(),
            cloned_from: None,
            rrd_manifest_index: Default::default(),
            set_store_info: None,
            last_modified_at: web_time::Instant::now(),
            latest_row_id: None,
            entity_paths: Default::default(),
            entity_path_from_hash: Default::default(),
            data_meta_per_timeline: Default::default(),
            storage_engine,
            store_size_bytes: StoreSizeBytes(Mutex::new(None)),
            stats: IngestionStatistics::default(),
        }
    }

    /// Formats the entity tree into a human-readable text representation with component schema information.
    pub fn format_with_components(&self) -> String {
        let mut text = String::new();

        let storage_engine = self.storage_engine();
        let store = storage_engine.store();

        store
            .entity_tree()
            .visit_children_recursively(|entity_path| {
                if entity_path.is_root() {
                    return;
                }
                let depth = entity_path.len() - 1;
                let indent = "  ".repeat(depth);
                writeln!(text, "{indent}{entity_path}").ok();
                let Some(components) = store.schema().all_components_for_entity(entity_path) else {
                    return;
                };
                for &component in components {
                    let component_indent = "  ".repeat(depth + 1);
                    if let Some((component_type, datatype)) =
                        store.schema().lookup_component_type(entity_path, component)
                    {
                        let name = component_type
                            .map_or_else(|| component.to_string(), |ct| ct.short_name().to_owned());
                        writeln!(text, "{component_indent}{name}: {datatype}").ok();
                    } else {
                        writeln!(text, "{component_indent}{component}").ok();
                    }
                }
            });
        text
    }

    /// Returns a read-only guard to the backing [`StorageEngine`].
    #[inline]
    pub fn storage_engine(&self) -> StorageEngineReadGuard<'_> {
        self.storage_engine.read()
    }

    /// Number of physical chunks currently loaded.
    pub fn num_physical_chunks(&self) -> usize {
        re_tracing::profile_function!();
        self.storage_engine().store().num_physical_chunks()
    }

    /// The total size of the physical chunks currently loaded in memory.
    ///
    /// This is the evictable data — the raw arrow chunk data that can be GC'd.
    pub fn byte_size_of_physical_chunks(&self) -> u64 {
        re_tracing::profile_function!();
        self.storage_engine()
            .store()
            .physical_chunks()
            .map(|chunk| Chunk::total_size_bytes(chunk.as_ref()))
            .sum()
    }

    pub fn rrd_manifest_index_mut_and_storage_engine(
        &mut self,
    ) -> (&mut RrdManifestIndex, StorageEngineReadGuard<'_>) {
        (&mut self.rrd_manifest_index, self.storage_engine.read())
    }

    /// Returns a reference to the backing [`StorageEngine`].
    ///
    /// This can be used to obtain a clone of the [`StorageEngine`].
    ///
    /// # Safety
    ///
    /// Trying to lock the [`StorageEngine`] (whether read or write) while the computation of a viewer's
    /// frame is already in progress will lead to data inconsistencies, livelocks and deadlocks.
    /// The viewer runs a synchronous work-stealing scheduler (`rayon`) as well as an asynchronous
    /// one (`tokio`): when and where locks are taken is entirely non-deterministic (even unwanted reentrancy
    /// is a possibility).
    ///
    /// Don't use this unless you know what you're doing. Use [`Self::storage_engine`] instead.
    #[expect(unsafe_code)]
    pub unsafe fn storage_engine_raw(&self) -> &StorageEngine {
        &self.storage_engine
    }

    /// Returns a read-only guard to the backing [`StorageEngine`].
    ///
    /// That guard can be cloned at will and has a static lifetime.
    ///
    /// It is not possible to insert any more data in this [`EntityDb`] until the returned guard,
    /// and any clones, have been dropped.
    #[inline]
    pub fn storage_engine_arc(&self) -> StorageEngineArcReadGuard {
        self.storage_engine.read_arc()
    }

    #[inline]
    pub fn rrd_manifest_index(&self) -> &RrdManifestIndex {
        &self.rrd_manifest_index
    }

    #[inline]
    pub fn rrd_manifest_index_mut(&mut self) -> &mut RrdManifestIndex {
        &mut self.rrd_manifest_index
    }

    pub fn redap_connection_state(&self) -> RedapConnectionState {
        // TODO(RR-3670): Check that connection is healthy and pick the correct icon to show the user based on that
        let is_connected_to_redap = self.data_sources.iter().any(|source| source.is_redap());

        if is_connected_to_redap {
            if self.rrd_manifest_index.has_manifest() {
                if self.rrd_manifest_index.is_manifest_complete() {
                    RedapConnectionState::Ready
                } else {
                    RedapConnectionState::PartialManifest
                }
            } else if self.num_physical_chunks() == 0 {
                RedapConnectionState::DownloadingFirstManifestPart
            } else {
                // This handles the case where we tried and failed to download the manifest,
                // but managed to download the data anyhow.
                RedapConnectionState::MissingManifest
            }
        } else {
            RedapConnectionState::NotConnected
        }
    }

    /// True if this recording has chunks we're actively keeping in memory.
    ///
    /// Recordings with protected chunks should not be auto-closed during memory pressure,
    /// since we'd immediately need to re-download them.
    pub fn has_protected_chunks(&self) -> bool {
        self.rrd_manifest_index.has_protected_chunks()
    }

    /// Are we connected to redap, and can fetch missing chunks?
    pub fn can_fetch_chunks_from_redap(&self) -> bool {
        match self.redap_connection_state() {
            RedapConnectionState::NotConnected | RedapConnectionState::MissingManifest => false,
            RedapConnectionState::DownloadingFirstManifestPart
            | RedapConnectionState::PartialManifest
            | RedapConnectionState::Ready => true,
        }
    }

    /// Are we currently in the process of downloading the RRD Manifest?
    pub fn is_downloading_manifest(&self) -> bool {
        matches!(
            self.redap_connection_state(),
            RedapConnectionState::DownloadingFirstManifestPart
                | RedapConnectionState::PartialManifest
        )
    }

    /// Are we currently waiting for the first part of the RRD Manifest?
    pub fn is_downloading_first_part_of_manifest(&self) -> bool {
        self.redap_connection_state() == RedapConnectionState::DownloadingFirstManifestPart
    }

    /// True if we're are currently waiting for necessary
    /// data to be loaded before we can show it.
    pub fn is_buffering(&self) -> bool {
        match self.redap_connection_state() {
            RedapConnectionState::NotConnected | RedapConnectionState::MissingManifest => false,
            RedapConnectionState::DownloadingFirstManifestPart
            | RedapConnectionState::PartialManifest => true,

            RedapConnectionState::Ready => {
                if let Some(state) = self
                    .rrd_manifest_index()
                    .chunk_prioritizer()
                    .latest_result()
                {
                    state.all_required_are_loaded != Some(true)
                } else {
                    true // no prefetch done yet
                }
            }
        }
    }

    #[inline]
    pub fn store_info_msg(&self) -> Option<&SetStoreInfo> {
        self.set_store_info.as_ref()
    }

    #[inline]
    pub fn store_info(&self) -> Option<&StoreInfo> {
        self.store_info_msg().map(|msg| &msg.info)
    }

    #[inline]
    pub fn application_id(&self) -> &ApplicationId {
        self.store_id().application_id()
    }

    #[inline]
    pub fn recording_id(&self) -> &RecordingId {
        self.store_id().recording_id()
    }

    #[inline]
    pub fn store_kind(&self) -> StoreKind {
        self.store_id().kind()
    }

    /// Every source this database got data from, in the order they first sent some.
    #[inline]
    pub fn data_sources(&self) -> &[Arc<LogSource>] {
        &self.data_sources
    }

    /// Where the first data came from, if anywhere. See [`Self::data_sources`].
    #[inline]
    pub fn primary_data_source(&self) -> Option<&LogSource> {
        self.data_sources.first().map(|source| &**source)
    }

    /// Remember that data arrived from `source`, unless it already did.
    ///
    /// Called for every message, so it checks identity before comparing by value: a `data:` URL
    /// source can hold a whole recording.
    pub fn add_data_source(&mut self, source: &Arc<LogSource>) {
        let is_known = self
            .data_sources
            .iter()
            .any(|known| Arc::ptr_eq(known, source))
            || self.data_sources.iter().any(|known| known == source);
        if !is_known {
            self.data_sources.push(Arc::clone(source));
        }
    }

    /// Whether any data came from `source`, ignoring URI fragments.
    pub fn is_from_source(&self, source: &re_log_channel::LogSource) -> bool {
        self.data_sources
            .iter()
            .any(|data_source| data_source.is_same_ignoring_uri_fragments(source))
    }

    #[inline]
    pub fn store_id(&self) -> &StoreId {
        &self.store_id
    }

    /// Every redap URI this got data from. See [`Self::redap_uri`].
    ///
    /// Several only if one segment was opened through several origins, or with different URI
    /// fragments.
    pub fn redap_uris(&self) -> impl Iterator<Item = &re_uri::DatasetUri> {
        self.data_sources
            .iter()
            .filter_map(|source| match &**source {
                re_log_channel::LogSource::RedapGrpcStream { uri, .. } => Some(uri),
                _ => None,
            })
    }

    /// What redap URI does this thing live on?
    ///
    /// A recording should come from at most one, ignoring URI fragments.
    /// If it comes from several, this warns and returns the first.
    /// Use [`Self::redap_uris`] where every origin matters.
    pub fn redap_uri(&self) -> Option<&re_uri::DatasetUri> {
        let mut uris = self.redap_uris();
        let first = uris.next()?;

        if let Some(other) =
            uris.find(|&uri| uri.clone().without_fragment() != first.clone().without_fragment())
        {
            re_log::warn_once!(
                "Recording {} has data from several redap URIs: {first} and {other}",
                self.store_id.recording_id()
            );
        }

        Some(first)
    }

    /// Returns the [`EntityDbClass`] of this entity db.
    pub fn store_class(&self) -> EntityDbClass<'_> {
        match self.store_kind() {
            StoreKind::Blueprint => EntityDbClass::Blueprint,

            StoreKind::Recording
                if *self.application_id()
                    == ApplicationId::from(EntityDbClass::TABLE_ROWS_APPLICATION_ID) =>
            {
                EntityDbClass::TableRows
            }

            StoreKind::Recording => EntityDbClass::for_recording(self.primary_data_source()),
        }
    }

    /// Read one of the built-in `RecordingInfo` properties.
    pub fn recording_info_property<C: re_types_core::Component>(
        &self,
        component: ComponentIdentifier,
    ) -> Option<C> {
        debug_assert!(
            component.starts_with("RecordingInfo:"),
            "This function should only be used for built-in RecordingInfo components, which are the only recording properties at {}",
            EntityPath::properties()
        );

        self.latest_at_component::<C>(
            &EntityPath::properties(),
            &LatestAtQuery::latest(TimelineName::log_tick()),
            component,
        )
        .map(|(_, value)| value)
    }

    /// Use can use this both for setting the built-in `RecordingInfo` components,
    /// and for setting custom properties on the recording.
    pub fn set_recording_property<Component: re_types_core::Component>(
        &mut self,
        entity_path: EntityPath,
        component_descr: re_types_core::ComponentDescriptor,
        value: &Component,
    ) -> Result<(), Error> {
        debug_assert_eq!(component_descr.component_type, Some(Component::name()));
        debug_assert!(entity_path.starts_with(&EntityPath::properties()));
        debug_assert!(
            (entity_path == EntityPath::properties())
                == (component_descr.archetype == Some("rerun.archetypes.RecordingInfo".into())),
            "RecordingInfo should be logged at {}. Custom properties should be under a child entity",
            EntityPath::properties()
        );

        let chunk = ChunkBuilder::new(ChunkId::new(), entity_path)
            .with_component(RowId::new(), TimePoint::STATIC, component_descr, value)
            .map_err(|err| Error::Chunk(err.into()))?
            .build()?;

        self.add_chunk(&Arc::new(chunk))?;

        Ok(())
    }

    pub fn timeline_type(&self, timeline_name: &TimelineName) -> TimeType {
        self.storage_engine()
            .schema()
            .time_column_type(timeline_name)
            .unwrap_or_else(|| {
                if timeline_name == &TimelineName::log_time() {
                    Timeline::log_time().typ()
                } else if timeline_name == &TimelineName::log_tick() {
                    Timeline::log_tick().typ()
                } else {
                    re_log::warn_once!("Timeline {timeline_name:?} not found");
                    TimeType::Sequence
                }
            })
    }

    /// Queries for the given components using latest-at semantics.
    ///
    /// See [`re_query::LatestAtResults`] for more information about how to handle the results.
    ///
    /// This is a cached API -- data will be lazily cached upon access.
    #[inline]
    pub fn latest_at(
        &self,
        query: &re_chunk_store::LatestAtQuery,
        entity_path: &EntityPath,
        components: impl IntoIterator<Item = ComponentIdentifier>,
    ) -> re_query::LatestAtResults {
        self.storage_engine.read().cache().latest_at(
            re_chunk_store::ChunkTrackingMode::Report,
            query,
            entity_path,
            components,
        )
    }

    /// Get the latest index and value for a given dense [`re_types_core::Component`].
    ///
    /// This assumes that the row we get from the store contains at most one instance for this
    /// component; it will log a warning otherwise.
    ///
    /// This should only be used for "mono-components" such as `Transform` and `Tensor`.
    ///
    /// This is a best-effort helper, it will merely log errors on failure.
    #[inline]
    pub fn latest_at_component<C: re_types_core::Component>(
        &self,
        entity_path: &EntityPath,
        query: &re_chunk_store::LatestAtQuery,
        component: ComponentIdentifier,
    ) -> Option<((TimeInt, RowId), C)> {
        let results = self.latest_at(query, entity_path, [component]);
        results
            .component_mono(component)
            .map(|value| (results.max_index(), value))
    }

    /// Get the latest index and value for a given dense [`re_types_core::Component`].
    ///
    /// This assumes that the row we get from the store contains at most one instance for this
    /// component; it will log a warning otherwise.
    ///
    /// This should only be used for "mono-components" such as `Transform` and `Tensor`.
    ///
    /// This is a best-effort helper, and will quietly swallow any errors.
    #[inline]
    pub fn latest_at_component_quiet<C: re_types_core::Component>(
        &self,
        entity_path: &EntityPath,
        query: &re_chunk_store::LatestAtQuery,
        component: ComponentIdentifier,
    ) -> Option<((TimeInt, RowId), C)> {
        let results = self.latest_at(query, entity_path, [component]);
        results
            .component_mono_quiet(component)
            .map(|value| (results.max_index(), value))
    }

    #[inline]
    pub fn latest_at_component_at_closest_ancestor<C: re_types_core::Component>(
        &self,
        entity_path: &EntityPath,
        query: &re_chunk_store::LatestAtQuery,
        component: ComponentIdentifier,
    ) -> Option<(EntityPath, (TimeInt, RowId), C)> {
        re_tracing::profile_function!();

        let mut cur_entity_path = Some(entity_path.clone());
        while let Some(entity_path) = cur_entity_path {
            if let Some((index, value)) = self.latest_at_component(&entity_path, query, component) {
                return Some((entity_path, index, value));
            }
            cur_entity_path = entity_path.parent();
        }

        None
    }

    /// Can we load this recording more right now?
    pub fn can_load_more(&self) -> bool {
        if !self.can_fetch_chunks_from_redap() {
            return false;
        }

        self.is_buffering() || !self.rrd_manifest_index.is_fully_loaded()
    }

    /// Check if we have all loaded chunk for the given entity and component at `query.at()`.
    pub fn has_fully_loaded_query(
        &self,
        entity_path: &EntityPath,
        component: ComponentIdentifier,
        query: &LatestAtQuery,
    ) -> bool {
        let Some(timeline) = query.timeline() else {
            return true; // Static-only query: there are no temporal chunks to load.
        };

        !self
            .rrd_manifest_index()
            .unloaded_temporal_entries_for(&timeline, entity_path, Some(component))
            .any(|chunk| chunk.time_range.contains(query.at()))
    }

    /// If this entity db is the result of a clone, which store was it cloned from?
    ///
    /// A cloned store always gets a new unique ID.
    ///
    /// We currently only use entity db cloning for blueprints:
    /// when we activate a _default_ blueprint that was received on the wire (e.g. from a recording),
    /// we clone it and make the clone the _active_ blueprint.
    /// This means all active blueprints are clones.
    #[inline]
    pub fn cloned_from(&self) -> Option<&StoreId> {
        self.cloned_from.as_ref()
    }

    pub fn timelines(&self) -> std::collections::BTreeMap<TimelineName, Timeline> {
        self.storage_engine().schema().timelines()
    }

    /// Returns the time range of data on the given timeline, ignoring any static times.
    pub fn time_range_for(&self, timeline: &TimelineName) -> Option<AbsoluteTimeRange> {
        self.storage_engine.read().store().time_range(timeline)
    }

    /// Data time ranges for gap collapsing in the time panel.
    ///
    /// Only available for redap connections with manifests.
    pub fn data_time_ranges_for(&self, timeline: &TimelineName) -> Option<&[AbsoluteTimeRange]> {
        self.rrd_manifest_index.data_time_ranges_for(timeline)
    }

    /// Returns the total number of temporal rows on the given timeline across all entities.
    pub fn num_temporal_rows_on_timeline(&self, timeline: &TimelineName) -> u64 {
        self.data_meta_per_timeline.row_count_for_timeline(timeline)
    }

    /// Returns the next time with data on the given timeline, strictly after `after`.
    pub fn next_time_on_timeline(
        &self,
        timeline: &TimelineName,
        after: TimeInt,
    ) -> Option<TimeInt> {
        self.storage_engine()
            .store()
            .next_time_on_timeline(timeline, after)
    }

    /// Returns the previous time with data on the given timeline, strictly before `before`.
    pub fn prev_time_on_timeline(
        &self,
        timeline: &TimelineName,
        before: TimeInt,
    ) -> Option<TimeInt> {
        self.storage_engine()
            .store()
            .prev_time_on_timeline(timeline, before)
    }

    /// Return the current `ChunkStoreGeneration`. This can be used to determine whether the
    /// database has been modified since the last time it was queried.
    #[inline]
    pub fn generation(&self) -> re_chunk_store::ChunkStoreGeneration {
        self.storage_engine.read().store().generation()
    }

    #[inline]
    pub fn last_modified_at(&self) -> web_time::Instant {
        self.last_modified_at
    }

    /// The highest `RowId` in the store,
    /// which corresponds to the last edit time.
    /// Ignores deletions.
    #[inline]
    pub fn latest_row_id(&self) -> Option<RowId> {
        self.latest_row_id
    }

    /// A sorted list of all the entity paths in this database.
    pub fn sorted_entity_paths(&self) -> impl Iterator<Item = &EntityPath> {
        self.entity_paths.iter()
    }

    #[inline]
    pub fn ingestion_stats(&self) -> &IngestionStatistics {
        &self.stats
    }

    #[inline]
    pub fn entity_path_from_hash(&self, entity_path_hash: &EntityPathHash) -> Option<&EntityPath> {
        self.entity_path_from_hash.get(entity_path_hash)
    }

    /// Returns `true` also for entities higher up in the hierarchy.
    #[inline]
    pub fn is_known_entity(&self, entity_path: &EntityPath) -> bool {
        self.storage_engine
            .read()
            .store()
            .entity_tree()
            .subtree(entity_path)
            .is_some()
    }

    /// If you log `world/points`, then that is a logged entity, but `world` is not,
    /// unless you log something to `world` too.
    #[inline]
    pub fn is_logged_entity(&self, entity_path: &EntityPath) -> bool {
        self.entity_path_from_hash.contains_key(&entity_path.hash())
    }

    pub fn add_rrd_manifest_message(
        &mut self,
        rrd_manifest: Arc<RrdManifest>,
    ) -> Vec<ChunkStoreEvent> {
        re_tracing::profile_function!();

        let events = self
            .storage_engine
            .write()
            .store()
            .insert_rrd_manifest(rrd_manifest.clone());

        self.on_store_events(&events);

        let engine = self.storage_engine.read();
        let entity_tree = engine.store().entity_tree();
        if let Err(err) = self.rrd_manifest_index.append(rrd_manifest, entity_tree) {
            re_log::error!("Failed to append RRD manifest: {err}");
        }

        events
    }

    /// Mark the RRD manifest as complete (all parts have been received).
    pub fn mark_rrd_manifest_complete(&mut self) {
        self.rrd_manifest_index.set_manifest_complete();
    }

    /// Insert new data into the store.
    pub fn add_log_msg(&mut self, msg: &LogMsg) -> Result<Vec<ChunkStoreEvent>, Error> {
        re_tracing::profile_function!();

        debug_assert_eq!(msg.store_id(), self.store_id());

        match &msg {
            LogMsg::SetStoreInfo(msg) => {
                self.set_store_info(msg.clone());
                Ok(vec![]) // no events
            }

            LogMsg::ArrowMsg(_, arrow_msg) => self.add_chunk_batch(&arrow_msg.batch),

            LogMsg::BlueprintActivationCommand(_) => {
                // Not for us to handle
                Ok(vec![]) // no events
            }
        }
    }

    /// Insert a chunk (parsed as a chunk batch) into the store.
    pub fn add_chunk_batch(
        &mut self,
        chunk_batch: &re_sorbet::ChunkBatch,
    ) -> Result<Vec<ChunkStoreEvent>, Error> {
        re_tracing::profile_function!(format!(
            "{} rows",
            re_format::format_uint(chunk_batch.num_rows())
        ));

        self.last_modified_at = web_time::Instant::now();
        let mut chunk = re_chunk::Chunk::from_chunk_batch(chunk_batch)?;
        chunk.sort_by_row_ids_if_needed();
        self.add_chunk_with_latency_metadata(&Arc::new(chunk), chunk_batch.latency_metadata())
    }

    /// Insert new data into the store.
    pub fn add_chunk(&mut self, chunk: &Arc<Chunk>) -> Result<Vec<ChunkStoreEvent>, Error> {
        re_tracing::profile_function!();
        self.add_chunk_with_latency_metadata(chunk, &Default::default())
    }

    fn add_chunk_with_latency_metadata(
        &mut self,
        chunk: &Arc<Chunk>,
        latency_metadata: &re_sorbet::LatencyMetadata,
    ) -> Result<Vec<ChunkStoreEvent>, Error> {
        let store_events = self.storage_engine.write().store().insert_chunk(chunk)?;

        self.entity_paths.insert(chunk.entity_path().clone());

        self.entity_path_from_hash
            .entry(chunk.entity_path().hash())
            .or_insert_with(|| chunk.entity_path().clone());

        if self.latest_row_id < chunk.row_id_range().map(|(_, row_id_max)| row_id_max) {
            self.latest_row_id = chunk.row_id_range().map(|(_, row_id_max)| row_id_max);
        }

        self.on_store_events(&store_events);

        // We inform the stats last, since it measures e2e latency.
        // We only care about latency metrics during ingestion (adding a chunk)
        // which is why we only call it here, and not inside of `on_store_events`
        // (we need the `latency_metadata`).
        self.stats.on_events(latency_metadata, &store_events);

        Ok(store_events)
    }

    /// We call this on any changes, before returning the store events to the outsider caller.
    pub(crate) fn on_store_events(&mut self, store_events: &[ChunkStoreEvent]) {
        re_tracing::profile_function!();

        self.store_size_bytes.lock().take(); // invalidate

        let mut engine = self.storage_engine.write();

        // The query cache isn't specific to the viewer. Always update it.
        engine.cache().on_events(store_events);

        if !self.enable_viewer_indexes {
            return;
        }

        let engine = engine.downgrade();

        self.rrd_manifest_index
            .on_events(engine.store(), store_events);

        // Update our internal views by notifying them of resulting [`ChunkStoreEvent`]s.
        self.data_meta_per_timeline.on_events(
            &self.rrd_manifest_index,
            engine.store(),
            store_events,
        );
    }

    pub fn set_store_info(&mut self, store_info: SetStoreInfo) {
        self.set_store_info = Some(store_info);
    }

    /// Free up some RAM by forgetting the older parts of all timelines.
    ///
    /// The collection stops early once `time_budget` is spent, so it may evict less than
    /// `target` asks for.
    /// See [`GarbageCollectionOptions::time_budget`].
    pub fn gc_with_target(
        &mut self,
        target: GarbageCollectionTarget,
        time_cursor: Option<TimelinePoint>,
        time_budget: std::time::Duration,
    ) -> Vec<ChunkStoreEvent> {
        re_tracing::profile_function!();

        let protected_chunks = self
            .rrd_manifest_index
            .chunk_prioritizer()
            .protected_chunks()
            .physical
            .clone();

        let store_events = self.gc(&GarbageCollectionOptions {
            target,
            time_budget,

            #[expect(clippy::bool_to_int_with_if)]
            protect_latest: if self.can_fetch_chunks_from_redap() {
                // We can redownload data, so we are free to drop anything.
                // This makes the GC faster.
                // Also, if it is important, then chunk is already in the `protected_chunks` set,
                // which is based (in part) on the chunks used in the previous frame.
                0
            } else {
                1 // We can't redownload data, so always keep the latest data point of each component
            },

            // NOTE: This will only apply if the GC is forced to fall back to row ID based collection,
            // otherwise timestamp-based collection will ignore it.
            protected_time_ranges: Default::default(),

            protected_chunks,

            furthest_from: if self.can_fetch_chunks_from_redap() {
                // We can download chunks on-demand.
                // So it makes sense to GC the things furthest from the current time cursor:
                time_cursor.map(|tc| (tc.name, tc.time))
            } else {
                // If we don't have an RRD manifest, then we can't redownload data,
                // and we GC the oldest data instead.
                None
            },

            // There is no point in keeping old virtual indices for blueprint data.
            perform_deep_deletions: self.store_kind() == StoreKind::Blueprint,
        });

        if store_events.is_empty() {
            // If we weren't able to collect any data, then we need to GC the cache itself in order
            // to regain some space.
            // See <https://github.com/rerun-io/rerun/issues/7369#issuecomment-2335164098> for the
            // complete rationale.
            self.storage_engine.write().cache().gc(target);
        } else {
            self.on_store_events(&store_events);
        }

        store_events
    }

    /// The chunk store events are not handled within this function!
    #[must_use]
    pub fn gc(&self, gc_options: &GarbageCollectionOptions) -> Vec<ChunkStoreEvent> {
        re_tracing::profile_function!();

        let (store_events, stats_diff) = self.storage_engine.write().store().gc(gc_options);

        re_log::trace!(
            num_row_ids_dropped = store_events.len(),
            size_bytes_dropped = re_format::format_bytes(stats_diff.total().total_size_bytes as _),
            "purged datastore"
        );

        store_events
    }

    /// Drop all events in the given time range from the given timeline.
    ///
    /// Used to implement undo (erase the last event from the blueprint db).
    pub fn drop_time_range(
        &mut self,
        timeline: &TimelineName,
        drop_range: AbsoluteTimeRange,
        reason: re_chunk_store::ChunkDeletionReason,
    ) -> Vec<ChunkStoreEvent> {
        re_tracing::profile_function!();

        let store_events = self
            .storage_engine
            .write()
            .store()
            .drop_time_range_deep(timeline, drop_range, reason);

        self.on_store_events(&store_events);

        store_events
    }

    /// Unconditionally drops all the data for a given [`EntityPath`] .
    ///
    /// This is _not_ recursive. Children of this entity will not be affected.
    ///
    /// To drop the entire subtree below an entity, see: [`Self::drop_entity_path_recursive`].
    pub fn drop_entity_path(&mut self, entity_path: &EntityPath) {
        re_tracing::profile_function!();

        let store_events = self
            .storage_engine
            .write()
            .store()
            .drop_entity_path(entity_path);

        self.on_store_events(&store_events);
    }

    /// Unconditionally drops all the data for a given [`EntityPath`] and all its children.
    pub fn drop_entity_path_recursive(&mut self, entity_path: &EntityPath) {
        re_tracing::profile_function!();

        let mut to_drop = vec![entity_path.clone()];

        {
            let storage_engine = self.storage_engine();
            let tree = storage_engine.store().entity_tree();
            if let Some(subtree) = tree.subtree(entity_path) {
                subtree.visit_children_recursively(|path| {
                    to_drop.push(path.clone());
                });
            }
        }

        for entity_path in to_drop {
            self.drop_entity_path(&entity_path);
        }
    }

    /// Export the contents of the current database to a sequence of messages.
    ///
    /// If `time_selection` is specified, then only the data needed to view that specific time
    /// range on that specific timeline will be accounted for, see [`ChunkStore::split_by_time_ranges`].
    pub fn to_messages(
        &self,
        time_selection: Option<ExportTimeSelection>,
    ) -> impl Iterator<Item = ChunkResult<LogMsg>> + '_ {
        re_tracing::profile_function!();

        let engine = self.storage_engine.read();

        let set_store_info_msg = self
            .store_info_msg()
            .map(|msg| Ok(LogMsg::SetStoreInfo(msg.clone())));

        let data_messages = {
            let chunks = if let Some(time_selection) = time_selection {
                let ExportTimeSelection {
                    timeline,
                    range,
                    is_start_of_gop,
                } = time_selection;

                // Only what is loaded can be saved.
                let tracking = ChunkTrackingMode::Ignore;

                // The chunks come roughly in the order they were logged, like below.
                let split = engine
                    .store()
                    .split_by_time_ranges(
                        tracking,
                        timeline,
                        &[range.to_int()],
                        is_start_of_gop.as_ref(),
                    )
                    .next();

                itertools::Either::Left(split.into_iter().flatten().map(Arc::new))
            } else {
                let mut chunks: Vec<Arc<Chunk>> =
                    engine.store().iter_physical_chunks().cloned().collect();

                // Try to roughly preserve the order of the chunks
                // from how they were originally logged.
                // See https://github.com/rerun-io/rerun/issues/7175 for why.
                chunks.sort_by_key(|chunk| chunk.row_id_range().map(|(min, _)| min));

                itertools::Either::Right(chunks.into_iter())
            };

            chunks.map(|chunk| {
                chunk
                    .to_arrow_msg()
                    .map(|msg| LogMsg::ArrowMsg(self.store_id().clone(), msg))
            })
        };

        // If this is a blueprint, make sure to include the `BlueprintActivationCommand` message.
        // We generally use `to_messages` to export a blueprint via "save". In that
        // case, we want to make the blueprint active and default when it's reloaded.
        // TODO(jleibs): Coupling this with the stored file instead of injecting seems
        // architecturally weird. Would be great if we didn't need this in `.rbl` files
        // at all.
        let blueprint_ready = if self.store_kind() == StoreKind::Blueprint {
            let activate_cmd =
                re_log_msg::BlueprintActivationCommand::make_active(self.store_id().clone());

            itertools::Either::Left(std::iter::once(Ok(activate_cmd.into())))
        } else {
            itertools::Either::Right(std::iter::empty())
        };

        chain!(set_store_info_msg, data_messages, blueprint_ready)
    }

    /// Make a clone of this [`EntityDb`], assigning it a new [`StoreId`].
    pub fn clone_with_new_id(&self, new_id: StoreId) -> Result<Self, Error> {
        re_tracing::profile_function!();

        let mut new_db = Self::new(new_id.clone());

        new_db.enable_viewer_indexes = self.enable_viewer_indexes;
        new_db.last_modified_at = self.last_modified_at;
        new_db.latest_row_id = self.latest_row_id;

        // We do NOT clone the `data_sources`, because the reason we clone an entity db
        // is so that we can modify it, and then it would be wrong to say its from the same source.
        // Specifically: if we load a blueprint from an `.rdd`, then modify it heavily and save it,
        // it would be wrong to claim that this was the blueprint from that `.rrd`,
        // and it would confuse the user.
        // TODO(emilk): maybe we should use a special `Cloned` data source,
        // wrapping either the original source, the original StoreId, or both.

        if let Some(store_info) = self.store_info() {
            let mut new_info = store_info.clone();
            new_info.store_id = new_id;

            new_db.set_store_info(SetStoreInfo {
                row_id: *RowId::new(),
                info: new_info,
            });
        }

        new_db.cloned_from = Some(self.store_id().clone());

        let engine = self.storage_engine.read();
        for chunk in engine.store().iter_physical_chunks() {
            new_db.add_chunk(&Arc::clone(chunk))?;
        }

        Ok(new_db)
    }
}

/// ## Stats
impl EntityDb {
    /// Returns the stats for the static store of the entity and all its children, recursively.
    ///
    /// This excludes temporal data.
    pub fn subtree_stats_static(
        engine: &StorageEngineReadGuard<'_>,
        entity_path: &EntityPath,
    ) -> ChunkStoreChunkStats {
        re_tracing::profile_function!();

        let entity_tree = engine.store().entity_tree();
        let Some(subtree) = entity_tree.subtree(entity_path) else {
            return Default::default();
        };

        let mut stats = ChunkStoreChunkStats::default();
        subtree.visit_children_recursively(|path| {
            stats += engine.store().entity_stats_static(path);
        });

        stats
    }

    /// Returns the stats for the entity and all its children on the given timeline, recursively.
    ///
    /// This excludes static data.
    pub fn subtree_stats_on_timeline(
        engine: &StorageEngineReadGuard<'_>,
        entity_path: &EntityPath,
        timeline: &TimelineName,
    ) -> ChunkStoreChunkStats {
        re_tracing::profile_function!();

        let entity_tree = engine.store().entity_tree();
        let Some(subtree) = entity_tree.subtree(entity_path) else {
            return Default::default();
        };

        let mut stats = ChunkStoreChunkStats::default();
        subtree.visit_children_recursively(|path| {
            stats += engine.store().entity_stats_on_timeline(path, timeline);
        });

        stats
    }

    /// Returns true if an entity or any of its children have any data on the given timeline.
    ///
    /// This includes static data.
    pub fn subtree_has_data_on_timeline(
        &self,
        engine: &StorageEngineReadGuard<'_>,
        timeline: &TimelineName,
        entity_path: &EntityPath,
    ) -> bool {
        re_tracing::profile_function!();

        let entity_tree = engine.store().entity_tree();
        let Some(subtree) = entity_tree.subtree(entity_path) else {
            return false;
        };

        subtree
            .find_first_child_recursive(|path| {
                self.rrd_manifest_index
                    .entity_has_data_on_timeline(path, timeline)
                    || engine
                        .store()
                        .entity_has_physical_data_on_timeline(timeline, path)
            })
            .is_some()
    }

    /// Returns true if an entity or any of its children have any temporal data on the given timeline.
    ///
    /// This ignores static data.
    pub fn subtree_has_temporal_data_on_timeline(
        &self,
        engine: &StorageEngineReadGuard<'_>,
        timeline: &TimelineName,
        entity_path: &EntityPath,
    ) -> bool {
        re_tracing::profile_function!();

        let entity_tree = engine.store().entity_tree();
        let Some(subtree) = entity_tree.subtree(entity_path) else {
            return false;
        };

        subtree
            .find_first_child_recursive(|path| {
                self.rrd_manifest_index
                    .entity_has_temporal_data_on_timeline(path, timeline)
                    || engine
                        .store()
                        .entity_has_physical_temporal_data_on_timeline(path, timeline)
            })
            .is_some()
    }

    /// Returns true if an entity has any temporal data on the given timeline.
    ///
    /// This ignores static data.
    pub fn entity_has_temporal_data_on_timeline(
        &self,
        engine: &StorageEngineReadGuard<'_>,
        timeline: &TimelineName,
        entity_path: &EntityPath,
    ) -> bool {
        re_tracing::profile_function!();

        self.rrd_manifest_index
            .entity_has_temporal_data_on_timeline(entity_path, timeline)
            || engine
                .store()
                .entity_has_physical_temporal_data_on_timeline(entity_path, timeline)
    }

    /// Returns true if an entity has data for the given component on the given timeline at any point in time.
    ///
    /// This ignores static data.
    /// This is a more fine grained version of [`Self::entity_has_temporal_data_on_timeline`].
    pub fn entity_has_temporal_data_on_timeline_for_component(
        &self,
        engine: &StorageEngineReadGuard<'_>,
        timeline: &TimelineName,
        entity_path: &EntityPath,
        component: ComponentIdentifier,
    ) -> bool {
        re_tracing::profile_function!();

        self.rrd_manifest_index
            .entity_has_temporal_data_on_timeline_for_component(entity_path, timeline, component)
            || engine
                .store()
                .entity_has_physical_temporal_data_on_timeline_for_component(
                    entity_path,
                    timeline,
                    &component,
                )
    }
}

impl re_byte_size::SizeBytes for EntityDb {
    #[inline]
    fn heap_size_bytes(&self) -> u64 {
        // TODO(RR-3800): verify size estimation

        re_tracing::profile_function!();

        let Self {
            store_id,
            enable_viewer_indexes,
            data_sources: _,
            cloned_from,
            rrd_manifest_index,
            set_store_info,
            last_modified_at: _,
            latest_row_id: _,
            entity_paths,
            entity_path_from_hash,
            data_meta_per_timeline,
            storage_engine,
            store_size_bytes,
            stats: _,
        } = self;

        let storage_engine = storage_engine.read();

        let store_size_bytes = {
            // Calculate lazily
            *store_size_bytes
                .lock()
                .get_or_insert_with(|| storage_engine.store().heap_size_bytes())
        };

        let storage_engine_size = storage_engine.cache().heap_size_bytes() + store_size_bytes;

        store_id.heap_size_bytes()
            + enable_viewer_indexes.heap_size_bytes()
            + cloned_from.heap_size_bytes()
            + rrd_manifest_index.heap_size_bytes()
            + set_store_info.heap_size_bytes()
            + entity_paths.heap_size_bytes()
            + entity_path_from_hash.heap_size_bytes()
            + data_meta_per_timeline.heap_size_bytes()
            + storage_engine_size
    }
}

impl MemUsageTreeCapture for EntityDb {
    fn capture_mem_usage_tree(&self) -> MemUsageTree {
        re_tracing::profile_function!();

        let Self {
            rrd_manifest_index,
            data_meta_per_timeline,
            storage_engine,
            entity_paths,
            entity_path_from_hash,

            // Small:
            store_id: _,
            enable_viewer_indexes: _,
            data_sources: _,
            cloned_from: _,
            set_store_info: _,
            last_modified_at: _,
            latest_row_id: _,
            store_size_bytes: _,
            stats: _,
        } = self;

        let mut node = MemUsageNode::new();

        node.add(
            "chunk_store",
            storage_engine.read().capture_mem_usage_tree(),
        );

        node.add(
            "entity_paths",
            MemUsageTree::Bytes(entity_paths.total_size_bytes()),
        );

        node.add(
            "entity_path_from_hash",
            MemUsageTree::Bytes(entity_path_from_hash.total_size_bytes()),
        );

        node.add(
            "data_meta_per_timeline",
            data_meta_per_timeline.total_size_bytes(),
        );
        node.add(
            "rrd_manifest_index",
            rrd_manifest_index.capture_mem_usage_tree(),
        );

        node.into_tree()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use re_log_types::example_components::{MyPoint, MyPoints};

    use super::*;

    #[test]
    fn remembers_every_source_it_got_data_from() {
        let file = |path: &str| Arc::new(LogSource::File { path: path.into() });
        let mut db = EntityDb::new(StoreId::random(re_log_types::StoreKind::Recording, "test"));
        assert_eq!(db.primary_data_source(), None);

        for path in ["a.rrd", "a.rrd", "b.rrd", "b.rrd"] {
            db.add_data_source(&file(path));
        }

        assert_eq!(db.primary_data_source(), Some(&*file("a.rrd")));
        assert_eq!(db.data_sources, [file("a.rrd"), file("b.rrd")]);
        assert!(db.is_from_source(&file("b.rrd")));
        assert!(!db.is_from_source(&file("c.rrd")));
    }

    #[test]
    fn classify_recording_from_source() {
        let example = LogSource::HttpStream {
            url: "https://app.rerun.io/version/nightly/examples/dna.rrd"
                .parse()
                .unwrap(),
        };
        assert!(EntityDbClass::for_recording(Some(&example)).is_example());

        let imported = LogSource::HttpStream {
            url: "https://example.com/recording.rrd".parse().unwrap(),
        };
        assert!(!EntityDbClass::for_recording(Some(&imported)).is_example());
    }

    #[test]
    fn format_with_components() -> anyhow::Result<()> {
        re_log::setup_logging();

        let mut db = EntityDb::new(StoreId::random(
            re_log_types::StoreKind::Recording,
            "test_app",
        ));

        let timeline_frame = Timeline::new_sequence("frame");

        // Add some test data
        {
            let row_id = RowId::new();
            let timepoint = TimePoint::from_iter([(timeline_frame, 10)]);
            let point = MyPoint::new(1.0, 2.0);
            let chunk = Chunk::builder("parent/child1/grandchild")
                .with_component_batches(
                    row_id,
                    timepoint,
                    [(MyPoints::descriptor_points(), &[point] as _)],
                )
                .build()?;

            db.add_chunk(&Arc::new(chunk))?;
        }

        insta::assert_snapshot!(db.format_with_components(), @r###"
        /parent
          /parent/child1
            /parent/child1/grandchild
              example.MyPoint: Struct("x": non-null Float32, "y": non-null Float32)
        "###);

        Ok(())
    }

    #[test]
    fn to_messages_slices_chunks_to_time_selection() -> anyhow::Result<()> {
        re_log::setup_logging();

        let mut db = EntityDb::new(StoreId::random(
            re_log_types::StoreKind::Recording,
            "test_app",
        ));

        let timeline_frame = Timeline::new_sequence("frame");
        let timeline_tick = Timeline::new_sequence("tick");

        // One chunk per entity, with one row per timepoint.
        let mut add_chunk = |entity_path: &str, timepoints: &[TimePoint]| -> anyhow::Result<()> {
            let mut builder = Chunk::builder(entity_path);
            for timepoint in timepoints {
                builder = builder.with_component_batches(
                    RowId::new(),
                    timepoint.clone(),
                    [(
                        MyPoints::descriptor_points(),
                        &[MyPoint::new(1.0, 2.0)] as _,
                    )],
                );
            }
            db.add_chunk(&Arc::new(builder.build()?))?;
            Ok(())
        };
        let frames = |frames: &[i64]| -> Vec<TimePoint> {
            frames
                .iter()
                .map(|&frame| {
                    TimePoint::from_iter([(timeline_frame, frame), (timeline_tick, frame + 100)])
                })
                .collect()
        };

        add_chunk("partially_inside", &frames(&[2, 4, 6, 8, 10]))?;
        add_chunk("fully_inside", &frames(&[5, 6]))?;
        add_chunk("outside", &frames(&[20, 22]))?;
        add_chunk("no_rows_inside", &frames(&[2, 10]))?;
        add_chunk("unsorted", &frames(&[10, 4, 2, 6]))?;
        add_chunk(
            "other_timeline",
            &[TimePoint::from_iter([(timeline_tick, 5)])],
        )?;
        add_chunk("static", &[TimePoint::STATIC])?;

        let time_selection = ExportTimeSelection {
            timeline: *timeline_frame.name(),
            // Rounded outwards to [4, 8].
            range: AbsoluteTimeRangeF::new(4.5, 7.5),
            is_start_of_gop: None,
        };

        let mut frames_per_entity: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        let mut static_entities = Vec::new();
        for msg in db.to_messages(Some(time_selection)) {
            let LogMsg::ArrowMsg(_, msg) = msg? else {
                continue;
            };
            let chunk = Chunk::from_arrow_msg(&msg)?;
            if chunk.is_static() {
                static_entities.push(chunk.entity_path().to_string());
            } else {
                let times = &chunk.timelines()[timeline_frame.name()];
                // The other timeline must be sliced the same way.
                let ticks = chunk.timelines()[timeline_tick.name()].times_raw();
                let expected_ticks: Vec<i64> = times.times_raw().iter().map(|t| t + 100).collect();
                assert_eq!(ticks, expected_ticks);

                frames_per_entity
                    .entry(chunk.entity_path().to_string())
                    .or_default()
                    .extend(times.times_raw());
            }
        }

        assert_eq!(static_entities, vec!["/static".to_owned()]);
        assert_eq!(
            frames_per_entity,
            BTreeMap::from([
                ("/fully_inside".to_owned(), vec![5, 6]),
                // The latest value before the selection is kept, so that it can be viewed on its own.
                ("/no_rows_inside".to_owned(), vec![2]),
                ("/partially_inside".to_owned(), vec![4, 6, 8]),
                ("/unsorted".to_owned(), vec![4, 6]),
            ])
        );

        Ok(())
    }
}
