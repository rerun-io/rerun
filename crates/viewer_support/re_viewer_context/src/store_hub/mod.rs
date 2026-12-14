mod blueprint_persistence;
mod blueprints;
mod store_hub_blueprints;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use ahash::{HashMap, HashSet};
use re_byte_size::{MemUsageNode, MemUsageTree, MemUsageTreeCapture, SizeBytes as _};
use re_chunk_store::{ChunkStoreConfig, ChunkStoreStats, GarbageCollectionTarget};
use re_entity_db::entity_db::EntityDbClass;
use re_entity_db::{EntityDb, StoreBundle};
use re_log::debug_assert;
use re_log_channel::LogSource;
use re_log_types::TableId;
use re_log_types::{ApplicationId, StoreId, StoreKind, TimelinePoint};
use re_query::QueryCachesStats;
use re_sdk_types::archetypes;
use re_sdk_types::components::Timestamp;

use self::blueprint_persistence::DatasetBlueprintCopy;
pub use self::blueprint_persistence::{
    AppBlueprintClearer, BlueprintDeleter, BlueprintExistsCheck, BlueprintLoader,
    BlueprintPersistence, BlueprintPersistenceKey, BlueprintSaver, BlueprintValidator,
    CachedBlueprintSource, LegacyPathBlueprintDeleter, LegacyPathBlueprintLoader,
    TableBlueprintClearer,
};
use self::store_hub_blueprints::StoreHubBlueprints;
use crate::{
    ActiveStoreContext, RecordingOrLocalTable, Route, StorageContext, StoreCache, TableStore,
    TableStores, TimeControl, ViewClassRegistry,
};

// ---

/// Per-frame usage tracking for an [`EntityDb`].
///
/// Tracks a few states giving context to how it's used:
/// - `was_short_lived`: If the entity db was used last frame by a short-lived user, like a
///   preview cell or a table view, without being opened.
/// - `opened`: If the entity db was explicitly opened by the user and should be
///   shown in the recording list. This is not tracked per frame.
/// - `blueprint_pending`: If the recording was streamed without its server blueprint
///   (as previews are), and we still owe a blueprint fetch should it be opened for real.
pub struct EntityDbUsages {
    /// Whether this store was used short-lived in the previous frame.
    prev_short_lived: bool,

    /// Whether this store is used short-lived this frame.
    new_short_lived: std::sync::atomic::AtomicBool,

    /// True if the user has explicitly opened this store.
    ///
    /// Unlike the frame-based short-lived flag, this persists across frames
    /// and is not reset by [`Self::update`].
    pub opened: bool,

    /// True if this recording was streamed without its server blueprint, and we
    /// haven't fetched that blueprint since.
    ///
    /// Previews skip the blueprint download, so a recording that was only ever a
    /// preview carries this debt until it is opened for real.
    pub blueprint_pending: bool,
}

impl Clone for EntityDbUsages {
    fn clone(&self) -> Self {
        Self {
            prev_short_lived: self.prev_short_lived,
            new_short_lived: std::sync::atomic::AtomicBool::new(false),
            opened: self.opened,
            blueprint_pending: self.blueprint_pending,
        }
    }
}

impl EntityDbUsages {
    fn new() -> Self {
        Self {
            prev_short_lived: false,
            new_short_lived: std::sync::atomic::AtomicBool::new(false),
            opened: false,
            blueprint_pending: false,
        }
    }

    /// Returns whether this store was used short-lived in the previous frame.
    pub fn was_short_lived(&self) -> bool {
        self.prev_short_lived
    }

    /// Mark this store as used short-lived this frame, like by a preview cell or a table view.
    pub fn mark_short_lived(&self) {
        self.new_short_lived
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Call once per frame, before any rendering.
    pub fn update(&mut self) {
        self.prev_short_lived = self
            .new_short_lived
            .swap(false, std::sync::atomic::Ordering::Relaxed);
    }
}

// ---

/// Interface for accessing all blueprints and recordings.
///
/// The [`StoreHub`] provides access to the [`EntityDb`] instances that are used
/// to store both blueprints and recordings.
///
/// What is currently "active" (which recording, which app) is determined by [`Route`],
/// not by the [`StoreHub`] itself. See [`StoreHub::active_store_context`].
///
/// ## Blueprints
/// For each [`ApplicationId`], the [`StoreHub`] also keeps track of two blueprints:
/// * The active blueprint
/// * The default blueprint
///
/// Either one of these can be `None`.
///
/// The active blueprint is what the user would see and edit, if they were to select that app id.
/// If there is no active blueprint, the default will be cloned and made active.
///
/// The default blueprint is usually the blueprint set by the SDK.
/// This lets users reset the active blueprint to the one sent by the SDK.
pub struct StoreHub {
    /// The default and active blueprint of each app, and how we load and save blueprints.
    blueprints: StoreHubBlueprints,

    data_source_order: DataSourceOrder,
    store_bundle: StoreBundle,
    table_stores: HashMap<TableId, TableStore>,

    /// Viewer-specific state (caches, subscribers, etc.) per store.
    store_caches: HashMap<StoreId, StoreCache>,

    /// Per-frame usage tracking for each store, and whether the user opened it.
    store_usages: HashMap<StoreId, EntityDbUsages>,
}

#[derive(Default)]
struct DataSourceOrder {
    next: u64,
    ordering: HashMap<LogSource, u64>,
}

impl DataSourceOrder {
    fn order_of(&self, source: &LogSource) -> u64 {
        self.ordering.get(source).copied().unwrap_or(u64::MAX)
    }

    fn add(&mut self, source: &LogSource) {
        if !self.ordering.contains_key(source) {
            self.next += 1;
            self.ordering.insert(source.clone(), self.next);
        }
    }
}

/// Convenient information used for `DevPanel`.
///
/// This is per [`StoreId`], which could be either a recording or a blueprint.
pub struct StoreStats {
    pub store_source: Option<LogSource>,
    pub store_config: ChunkStoreConfig,
    pub store_stats: ChunkStoreStats,

    /// These are the query caches.
    pub query_cache_stats: QueryCachesStats,

    /// VRAM usage by different caches
    pub cache_vram_usage: MemUsageTree,
}

/// Convenient information used for `DevPanel`
#[derive(Default)]
pub struct StoreHubStats {
    pub store_stats: BTreeMap<StoreId, StoreStats>,

    /// Memory used by each [`TableStore`].
    pub table_stats: BTreeMap<TableId, u64>,
}

impl StoreHub {
    /// App ID used as a marker to display the welcome screen.
    pub fn welcome_screen_app_id() -> &'static ApplicationId {
        static APP_ID: LazyLock<ApplicationId> = LazyLock::new(|| "Welcome screen".into());
        &APP_ID
    }

    /// Blueprint ID used for the default welcome screen blueprint
    fn welcome_screen_blueprint_id() -> StoreId {
        StoreId::heuristic_blueprint(Self::welcome_screen_app_id().clone())
    }

    /// Used only for tests
    pub fn test_hub() -> Self {
        Self::new(BlueprintPersistence::default(), &|_| {})
    }

    /// Create a new [`StoreHub`].
    ///
    /// The [`StoreHub`] will contain a single empty blueprint associated with the app ID returned
    /// by `[StoreHub::welcome_screen_app_id]`. It should be used as a marker to display the welcome
    /// screen.
    pub fn new(
        persistence: BlueprintPersistence,
        setup_welcome_screen_blueprint: &dyn Fn(&mut EntityDb),
    ) -> Self {
        re_tracing::profile_function!();
        // Chunk subscribers do not receive events for chunks added before registration.
        crate::annotations::AnnotationContextStoreSubscriber::subscription_handle();
        let mut blueprints = StoreHubBlueprints::new(persistence);
        let mut store_bundle = StoreBundle::default();

        blueprints.set_default_blueprint(
            Self::welcome_screen_app_id().clone(),
            Self::welcome_screen_blueprint_id(),
        );

        let welcome_screen_blueprint =
            store_bundle.blueprint_entry(&Self::welcome_screen_blueprint_id());
        (setup_welcome_screen_blueprint)(welcome_screen_blueprint);

        Self {
            blueprints,
            store_bundle,

            data_source_order: Default::default(),
            store_caches: Default::default(),

            store_usages: Default::default(),

            table_stores: TableStores::default(),
        }
    }

    // ---------------------
    // Usage tracking

    /// Mark a store as used short-lived this frame, like by a preview cell or a table view.
    ///
    /// Safe to call with a shared reference — uses atomics internally.
    /// Has no effect if the store is not (yet) tracked.
    pub fn mark_short_lived(&self, store_id: &StoreId) {
        if let Some(usages) = self.store_usages.get(store_id) {
            usages.mark_short_lived();
        }
    }

    /// Whether a store was used short-lived in the previous frame.
    ///
    /// This is true regardless of whether the store is also opened.
    pub fn was_short_lived(&self, store_id: &StoreId) -> bool {
        self.store_usages
            .get(store_id)
            .is_some_and(|u| u.was_short_lived())
    }

    /// Returns the usage tracking for a store.
    pub fn usage(&self, store_id: &StoreId) -> EntityDbUsages {
        self.store_usages
            .get(store_id)
            .cloned()
            .unwrap_or_else(EntityDbUsages::new)
    }

    /// Set or clear the [`EntityDbUsages::opened`] flag for a store.
    pub fn set_opened(&mut self, store_id: &StoreId, opened: bool) {
        self.store_usages
            .entry(store_id.clone())
            .or_insert_with(EntityDbUsages::new)
            .opened = opened;
    }

    /// Whether the user has explicitly opened this store.
    pub fn is_opened(&self, store_id: &StoreId) -> bool {
        self.store_usages.get(store_id).is_some_and(|u| u.opened)
    }

    /// Set or clear the [`EntityDbUsages::blueprint_pending`] flag for a store.
    pub fn set_blueprint_pending(&mut self, store_id: &StoreId, pending: bool) {
        self.store_usages
            .entry(store_id.clone())
            .or_insert_with(EntityDbUsages::new)
            .blueprint_pending = pending;
    }

    /// Whether this recording was streamed without its server blueprint and still owes a fetch.
    pub fn is_blueprint_pending(&self, store_id: &StoreId) -> bool {
        self.store_usages
            .get(store_id)
            .is_some_and(|u| u.blueprint_pending)
    }

    // ---------------------
    // Accessors

    /// All the loaded recordings and blueprints.
    #[inline]
    pub fn store_bundle(&self) -> &StoreBundle {
        &self.store_bundle
    }

    /// All the loaded recordings and blueprints.
    #[inline]
    pub fn store_bundle_mut(&mut self) -> &mut StoreBundle {
        &mut self.store_bundle
    }

    pub fn ensure_active_blueprint_for_route(&mut self, route: &Route) {
        if let Some(app_id) = route
            .app_id()
            .filter(|id| *id != Self::welcome_screen_app_id())
        {
            self.ensure_active_blueprint_for_app(app_id);
        }
    }

    /// Read-only access to all stores, regardless of route.
    pub fn storage_context(&self) -> StorageContext<'_> {
        StorageContext {
            hub: self,
            bundle: &self.store_bundle,
            tables: &self.table_stores,
        }
    }

    /// Access the route's recording if its store, cache, and active blueprint are loaded.
    ///
    /// A route can have an app blueprint without displaying a recording; use
    /// [`Self::active_blueprint_for_route`] to access that blueprint.
    pub fn active_store_context<'a>(
        &'a self,
        route: &Route,
        time_ctrl: &'a TimeControl,
    ) -> Option<ActiveStoreContext<'a>> {
        let id = route.recording_id()?;
        if id.application_id() == Self::welcome_screen_app_id() {
            return None;
        }

        Some(ActiveStoreContext {
            recording: self.store_bundle.get(id)?,
            caches: self.store_caches.get(id)?,
            blueprint: self.active_blueprint_for_app(id.application_id())?,
            default_blueprint: self.default_blueprint_for_app(id.application_id()),
            time_ctrl,
        })
    }

    /// Mutable access to a [`EntityDb`] by id.
    ///
    /// Creates it if it does not already exist.
    // NOTE(grtlr): The sentence above should be read as a _warning_. If we call this
    // function with the expectance to create a new store, the call site has to make sure
    // to also do all of the required book-keeping.
    pub fn entity_db_entry(&mut self, store_id: &StoreId) -> &mut EntityDb {
        self.store_bundle.entry(store_id)
    }

    /// Mutable access to a [`EntityDb`] by id.
    pub fn entity_db_mut(&mut self, store_id: &StoreId) -> Option<&mut EntityDb> {
        self.store_bundle.get_mut(store_id)
    }

    /// Read-only access to a [`EntityDb`] by id
    pub fn entity_db(&self, store_id: &StoreId) -> Option<&EntityDb> {
        self.store_bundle.get(store_id)
    }

    /// Whether the blueprint `blueprint_id` is in the store bundle and has data that the
    /// heuristics didn't write and that the blueprint it was copied from doesn't have.
    pub fn is_blueprint_edited(&self, blueprint_id: &StoreId) -> bool {
        self.store_bundle
            .get(blueprint_id)
            .is_some_and(|blueprint| self.blueprints.is_edited(blueprint))
    }

    /// Records that the data the blueprint `blueprint_id` has now was written by the heuristics,
    /// so the blueprint isn't edited until it gets more data.
    pub fn record_heuristics_wrote_to_blueprint(&mut self, blueprint_id: &StoreId) {
        if let Some(blueprint) = self.store_bundle.get(blueprint_id) {
            self.blueprints.record_heuristics_wrote(blueprint);
        }
    }

    /// The segment id of the dataset blueprint that the blueprint `blueprint_id` is a copy of.
    ///
    /// Returns `None` if `blueprint_id` isn't a copy of a dataset blueprint.
    pub fn copied_dataset_blueprint(
        &self,
        blueprint_id: &StoreId,
    ) -> Option<re_types_core::SegmentId> {
        match self.blueprints.cached_blueprint_source(blueprint_id)? {
            CachedBlueprintSource::Dataset(segment) => Some(segment),
            CachedBlueprintSource::Local => None,
        }
    }

    /// Whether the dataset blueprint in segment `segment_id` of `app_id` has local edits.
    ///
    /// If a copy of it is in the store bundle, returns whether a copy is edited. Otherwise
    /// returns whether persisted storage has its cache entry.
    pub fn is_dataset_blueprint_edited(
        &self,
        app_id: &ApplicationId,
        segment_id: &re_types_core::SegmentId,
    ) -> bool {
        let mut copies = self
            .blueprints
            .dataset_blueprint_copies(app_id, segment_id)
            .filter(|copy_id| self.store_bundle.contains(copy_id))
            .peekable();
        if copies.peek().is_some() {
            copies.any(|copy_id| self.is_blueprint_edited(copy_id))
        } else {
            self.blueprints
                .is_persisted(&BlueprintPersistenceKey::recording(
                    app_id.clone(),
                    CachedBlueprintSource::Dataset(segment_id.clone()),
                ))
        }
    }

    /// Whether the heuristic blueprint of `app_id` has local edits.
    ///
    /// If the heuristic blueprint is in the store bundle, returns whether it is edited. If
    /// another blueprint in the store bundle has the [`CachedBlueprintSource::Local`] cache
    /// entry, returns false. Otherwise returns whether persisted storage has that cache entry.
    pub fn is_heuristic_blueprint_edited(&self, app_id: &ApplicationId) -> bool {
        let heuristic_id = StoreId::heuristic_blueprint(app_id.clone());
        if self.store_bundle.contains(&heuristic_id) {
            return self.is_blueprint_edited(&heuristic_id);
        }

        let other_has_cache_entry = self
            .blueprints
            .local_entry_blueprint(app_id)
            .is_some_and(|blueprint_id| self.store_bundle.contains(blueprint_id));
        !other_has_cache_entry
            && self
                .blueprints
                .is_persisted(&BlueprintPersistenceKey::recording(
                    app_id.clone(),
                    CachedBlueprintSource::Local,
                ))
    }

    pub fn data_source_order(&self, data_source: &LogSource) -> u64 {
        self.data_source_order.order_of(data_source)
    }

    /// Called once a frame to make sure the data source order is correct.
    pub fn update_data_source_order(&mut self, loading_sources: &[Arc<LogSource>]) {
        let keep: HashSet<&LogSource> = std::iter::chain(
            loading_sources.iter().map(|source| &**source),
            self.store_bundle
                .recordings()
                .flat_map(|db| db.data_sources().iter().map(|source| &**source)),
        )
        .collect();
        self.data_source_order
            .ordering
            .retain(|source, _| keep.contains(source));

        for source in std::iter::chain(
            self.store_bundle
                .recordings()
                .flat_map(|db| db.data_sources().iter().map(|source| &**source)),
            loading_sources.iter().map(|s| &**s),
        ) {
            self.data_source_order.add(source);
        }
    }

    // ---------------------
    // Add and remove stores

    /// Insert a new recording or blueprint into the [`StoreHub`].
    ///
    /// Note that the recording is not automatically made active. Use [`StoreHub::load_blueprint_and_caches`]
    /// if needed.
    pub fn insert_entity_db(&mut self, entity_db: EntityDb) {
        self.store_bundle.insert(entity_db);
    }

    /// Adds `chunk` to the store with `store_id`, adds the store if the hub lacks it, and forwards
    /// the events to the store's [`StoreCache`] if one exists.
    ///
    /// An [`EntityDbClass::TableRows`] recording always gets a [`StoreCache`]. It stays while
    /// [`Self::table_rows_store`] is called for it each frame, and is removed after a frame in
    /// which it was not.
    pub fn add_chunk(
        &mut self,
        store_id: &StoreId,
        chunk: &Arc<re_chunk::Chunk>,
        view_class_registry: &ViewClassRegistry,
    ) -> Result<Vec<re_chunk_store::ChunkStoreEvent>, re_entity_db::Error> {
        let Self {
            store_bundle,
            store_caches,
            store_usages,
            ..
        } = self;

        let entity_db = store_bundle.entry(store_id);
        let events = entity_db.add_chunk(chunk)?;
        let is_table_rows = entity_db.store_class() == EntityDbClass::TableRows;

        // Forward events to the cache so subscribers stay up to date.
        match store_caches.entry(store_id.clone()) {
            std::collections::hash_map::Entry::Occupied(mut cache) => {
                cache.get_mut().on_store_events(&events, entity_db);
            }
            std::collections::hash_map::Entry::Vacant(cache) => {
                if is_table_rows {
                    cache.insert(StoreCache::new(view_class_registry, entity_db));
                }
            }
        }

        if is_table_rows {
            store_usages
                .entry(store_id.clone())
                .or_insert_with(EntityDbUsages::new)
                .mark_short_lived();
        }

        Ok(events)
    }

    /// [`Self::add_chunk`] for a store that must already exist.
    pub fn add_chunk_for_tests(
        &mut self,
        store_id: &StoreId,
        chunk: &Arc<re_chunk::Chunk>,
    ) -> anyhow::Result<Vec<re_chunk_store::ChunkStoreEvent>> {
        anyhow::ensure!(self.store_bundle.contains(store_id), "missing store");
        Ok(self.add_chunk(store_id, chunk, &ViewClassRegistry::default())?)
    }

    /// Whether the viewer has the table with this id.
    pub fn has_table(&self, id: &TableId) -> bool {
        self.table_stores.contains_key(id)
    }

    /// Inserts a new table into the store (potentially overwriting an existing entry).
    pub fn insert_table_store(&mut self, id: TableId, store: TableStore) -> Option<TableStore> {
        self.table_stores.insert(id, store)
    }

    /// Removes a store and its `StoreHub`-owned references.
    ///
    /// The caller must first remove references owned outside `StoreHub`, such as table-blueprint associations.
    pub fn remove_store(&mut self, store_id: &StoreId) {
        if let Some(removed_store) = self.take_store(store_id) {
            drop_store_off_thread(removed_store);
        }
    }

    /// Removes a store and its `StoreHub`-owned references, and returns the store.
    fn take_store(&mut self, store_id: &StoreId) -> Option<EntityDb> {
        _ = self.store_caches.remove(store_id);
        let removed_store = self.store_bundle.remove(store_id)?;

        match removed_store.store_kind() {
            StoreKind::Recording => {
                let app_id = removed_store.application_id();

                let any_other_recordings_for_this_app = self
                    .store_bundle
                    .recordings()
                    .any(|rec| rec.application_id() == app_id);

                if !any_other_recordings_for_this_app {
                    re_log::trace!("Removed last recording of {app_id}. Closing app.");
                    self.close_app(app_id);
                }
            }
            StoreKind::Blueprint => {
                self.blueprints.remove_store(store_id);
            }
        }

        Some(removed_store)
    }

    /// Drops a store's data, keeping the store in the hub under the same store id.
    ///
    /// The store keeps its data source and its app keeps its blueprints, so it can be streamed
    /// again. See [`Self::remove`] to take a recording out of the hub for good.
    pub fn clear_store_data(&mut self, store_id: &StoreId) {
        let Some(slot) = self.store_bundle.get_mut(store_id) else {
            return;
        };

        let mut empty_store = EntityDb::new(store_id.clone());
        for source in slot.data_sources() {
            empty_store.add_data_source(source);
        }
        let cleared_store = std::mem::replace(slot, empty_store);

        // The caches hold data derived from the chunks we drop.
        _ = self.store_caches.remove(store_id);

        drop_store_off_thread(cleared_store);
    }

    pub fn remove(&mut self, entry: &RecordingOrLocalTable) {
        match entry {
            RecordingOrLocalTable::Recording { store_id } => {
                self.remove_store(store_id);
            }
            RecordingOrLocalTable::LocalTable { table_id } => {
                self.table_stores.remove(table_id);
            }
        }
    }

    pub fn retain_recordings(&mut self, mut should_retain: impl FnMut(&EntityDb) -> bool) {
        let stores_to_remove: Vec<StoreId> = self
            .store_bundle
            .entity_dbs()
            .filter_map(|store| {
                if should_retain(store) {
                    None
                } else {
                    Some(store.store_id().clone())
                }
            })
            .collect();
        for store in stores_to_remove {
            self.remove(&RecordingOrLocalTable::Recording { store_id: store });
        }
    }

    /// Tries to find a recording store by its data source.
    ///
    /// Ignores any blueprint stores.
    ///
    /// If the data source is a grpc or HTTP URI, it will ignore any fragments.
    pub fn find_recording_store_by_source(
        &self,
        data_source: &re_log_channel::LogSource,
    ) -> Option<&EntityDb> {
        self.store_bundle
            .entity_dbs()
            .find(|db| db.store_id().is_recording() && db.is_from_source(data_source))
    }

    /// The recordings that got data from any of `sources`, ignoring URI fragments.
    pub fn recordings_from_sources(&self, sources: &[re_log_channel::LogSource]) -> Vec<StoreId> {
        self.store_bundle
            .recordings()
            .filter(|db| sources.iter().any(|source| db.is_from_source(source)))
            .map(|db| db.store_id().clone())
            .collect()
    }

    /// Remove all open recordings and applications, and go to the welcome page.
    pub fn clear_entries(&mut self) {
        // Keep only the welcome screen:
        let mut store_ids_retained = HashSet::default();
        self.store_bundle.retain(|db| {
            if db.application_id() == Self::welcome_screen_app_id() {
                store_ids_retained.insert(db.store_id().clone());
                true
            } else {
                false
            }
        });
        self.store_caches
            .retain(|store_id, _| store_ids_retained.contains(store_id));
        self.blueprints
            .retain_stores(|store_id| store_ids_retained.contains(store_id));

        self.table_stores.clear();
    }

    // ---------------------
    // Table rows stores

    /// The [`EntityDbClass::TableRows`] recording with `store_id`, and its caches.
    ///
    /// Keeps the recording for the next frame.
    pub fn table_rows_store(&self, store_id: &StoreId) -> Option<(&EntityDb, &StoreCache)> {
        let entity_db = self.store_bundle.get(store_id)?;
        let caches = self.store_caches.get(store_id)?;
        self.mark_short_lived(store_id);
        Some((entity_db, caches))
    }

    // ---------------------
    // App management

    /// Find the earliest recording for the given [`ApplicationId`].
    pub fn earliest_recording_for_app(&self, app_id: &ApplicationId) -> Option<StoreId> {
        self.store_bundle
            .recordings()
            .filter(|rec| rec.application_id() == app_id)
            .min_by_key(|entity_db| {
                entity_db.recording_info_property::<Timestamp>(
                    archetypes::RecordingInfo::descriptor_start_time().component,
                )
            })
            .map(|rec| rec.store_id().clone())
    }

    /// Close this application and all its recordings.
    pub fn close_app(&mut self, app_id: &ApplicationId) {
        if let Err(err) = self.save_app_blueprints() {
            re_log::warn!("Failed to save blueprints: {err}");
        }

        let mut store_ids_removed = HashSet::default();
        self.store_bundle.retain(|db| {
            if db.application_id() == app_id {
                store_ids_removed.insert(db.store_id().clone());
                false
            } else {
                true
            }
        });
        self.store_caches
            .retain(|store_id, _| !store_ids_removed.contains(store_id));

        self.blueprints.remove_app(app_id);
    }

    // ---------------------
    // Recording management

    /// Get the [`StoreCache`] for a given store.
    ///
    /// Returns `None` if no state exists for this store.
    pub fn store_caches(&self, store_id: &StoreId) -> Option<&StoreCache> {
        self.store_caches.get(store_id)
    }

    /// Get both the [`EntityDb`] and [`StoreCache`] for a given store.
    ///
    /// Uses split borrows to allow simultaneous access.
    pub fn entity_db_and_cache(
        &mut self,
        store_id: &StoreId,
        view_class_registry: &ViewClassRegistry,
    ) -> Option<(&EntityDb, &mut StoreCache)> {
        let entity_db = self.store_bundle.get(store_id)?;
        let cache = self
            .store_caches
            .entry(store_id.clone())
            .or_insert_with(|| StoreCache::new(view_class_registry, entity_db));
        Some((entity_db, cache))
    }

    /// Ensure caches and blueprints are set up for the given recording.
    ///
    /// Call this when a recording becomes active (e.g. via [`Route::LocalRecording`]).
    pub fn load_blueprint_and_caches(
        &mut self,
        recording_id: &StoreId,
        view_class_registry: &ViewClassRegistry,
    ) {
        debug_assert!(recording_id.is_recording());

        // Load the blueprint at the legacy path of this recording's app, if there is one.
        if let Some(app_id) = self
            .store_bundle
            .get(recording_id)
            .map(|recording| recording.application_id().clone())
        {
            self.load_legacy_path_blueprint_for_app(&app_id);
        }

        let store_bundle = &self.store_bundle;
        let store_caches = &mut self.store_caches;
        if let Some(entity_db) = store_bundle.get(recording_id) {
            store_caches
                .entry(recording_id.clone())
                .or_insert_with(|| StoreCache::new(view_class_registry, entity_db));
        }
    }

    // ---------------------
    // Misc operations

    /// Call [`EntityDb::gc`] on every recording
    ///
    /// `time_cursor_for` can be used for more intelligent targeting of what is to be removed.
    ///
    /// Returns the number of bytes freed.
    //
    // NOTE: If you touch any of this, make sure to play around with our GC stress test scripts
    // available under `$WORKSPACE_ROOT/tests/python/gc_stress`.
    pub fn purge_fraction_of_ram(
        &mut self,
        fraction_to_purge: f32,
        active_recording_id: Option<&StoreId>,
        time_cursor_for: &dyn Fn(&StoreId) -> Option<TimelinePoint>,
    ) -> u64 {
        re_tracing::profile_function!();

        #[expect(clippy::iter_over_hash_type)]
        for cache in self.store_caches.values_mut() {
            cache.purge_memory();
        }

        // Currently active recording.
        let mut active_recordings = Vec::new();
        // Opened in the recording panel, but not currently active.
        let mut opened_inactive_recordings = Vec::new();
        // Used short-lived, like as a preview.
        let mut short_lived_recordings = Vec::new();
        // Not used anywhere.
        let mut background_recordings = Vec::new();

        for recording in self.store_bundle.recordings() {
            let id = recording.store_id().clone();
            let Some(usage) = self.store_usages.get(recording.store_id()) else {
                background_recordings.push(id);
                continue;
            };

            if active_recording_id == Some(recording.store_id()) {
                active_recordings.push(id);
            } else if usage.was_short_lived() {
                short_lived_recordings.push(id);
            } else if usage.opened {
                opened_inactive_recordings.push(id);
            } else {
                background_recordings.push(id);
            }
        }

        let mut num_bytes_freed = 0;

        // Just close unused recordings if we purge memory.
        for store_id in &background_recordings {
            let size = self
                .store_bundle
                .get(store_id)
                .map(|db| db.total_size_bytes())
                .unwrap_or(0);

            num_bytes_freed += size;
            self.remove_store(store_id);
        }

        let inactive_target = GarbageCollectionTarget::Everything;

        for store_id in &opened_inactive_recordings {
            let time_cursor = time_cursor_for(store_id);
            num_bytes_freed += self.gc_store(inactive_target, store_id, time_cursor);
        }

        let target = GarbageCollectionTarget::DropAtLeastFraction(fraction_to_purge as _);

        for store_id in std::iter::chain(&short_lived_recordings, &active_recordings) {
            let time_cursor = time_cursor_for(store_id);
            num_bytes_freed += self.gc_store(target, store_id, time_cursor);
        }

        // Didn't free memory from the active recording, or background recordings,
        // so resort to closing background recordings.
        if num_bytes_freed == 0 {
            let mut closed_count = 0_usize;
            for store_id in &opened_inactive_recordings {
                let Some(recording) = self.store_bundle.get(store_id) else {
                    continue;
                };

                // Don't close recordings with protected chunks — we'd just need to re-download them.
                if recording.has_protected_chunks() {
                    continue;
                }

                num_bytes_freed += recording.total_size_bytes();

                self.remove_store(store_id);

                closed_count += 1;
            }

            if closed_count > 0 {
                re_log::warn!(
                    "Closed {} to stay within memory limit",
                    re_format::format_plural_s(closed_count, "background recording")
                );
            }
        }

        num_bytes_freed
    }

    /// Call [`EntityDb::gc`] on every recording
    ///
    /// `time_cursor` can be used for more intelligent targeting of what is to be removed.
    //
    // NOTE: If you touch any of this, make sure to play around with our GC stress test scripts
    // available under `$WORKSPACE_ROOT/tests/python/gc_stress`.
    fn gc_store(
        &mut self,
        target: GarbageCollectionTarget,
        store_id: &StoreId,
        time_cursor: Option<TimelinePoint>,
    ) -> u64 {
        re_tracing::profile_function!();

        let store_bundle = &mut self.store_bundle;

        let Some(entity_db) = store_bundle.get_mut(store_id) else {
            if cfg!(debug_assertions) {
                unreachable!();
            }
            return 0; // unreachable
        };

        let store_size_before = entity_db.total_size_bytes();
        let store_events =
            entity_db.gc_with_target(target, time_cursor, re_entity_db::DEFAULT_GC_TIME_BUDGET);
        let store_size_after = entity_db.total_size_bytes();

        if let Some(cache) = self.store_caches.get_mut(store_id) {
            cache.on_store_events(&store_events, entity_db);
        }

        store_size_before.saturating_sub(store_size_after)
    }

    /// Find a recording whose redap URI matches the given `uri`, ignoring fragments.
    pub fn find_recording_by_uri(&self, uri: &re_uri::DatasetUri) -> Option<&EntityDb> {
        self.store_bundle.recordings().find(|db| {
            db.redap_uri().is_some_and(|redap_uri| {
                redap_uri.origin == uri.origin
                    && redap_uri.dataset_id == uri.dataset_id
                    && redap_uri.resource == uri.resource
                    && redap_uri.segment_id == uri.segment_id
            })
        })
    }

    /// See [`crate::StoreCache::begin_frame`].
    pub fn begin_frame_caches(&mut self, active_recording: Option<&StoreId>) {
        // Sync usage entries: remove entries for stores that no longer exist,
        // and ensure entries exist for all current stores.
        self.store_usages
            .retain(|id, _| self.store_bundle.contains(id));
        for db in self.store_bundle.entity_dbs() {
            self.store_usages
                .entry(db.store_id().clone())
                .or_insert_with(EntityDbUsages::new);
        }

        // Rotate: move new → prev for the previous frame's usage.
        // Order doesn't matter — each entry is independent.
        #[expect(clippy::iter_over_hash_type)]
        for usages in self.store_usages.values_mut() {
            usages.update();
        }

        let unused_table_rows_stores = self
            .store_bundle
            .recordings()
            .filter(|db| {
                db.store_class() == EntityDbClass::TableRows && !self.was_short_lived(db.store_id())
            })
            .map(|db| db.store_id().clone())
            .collect::<Vec<_>>();
        for store_id in unused_table_rows_stores {
            self.store_usages.remove(&store_id);
            self.store_caches.remove(&store_id);
            if let Some(store) = self.store_bundle.remove(&store_id) {
                drop_store_off_thread(store);
            }
        }

        // Pre-compute which stores were rendered last frame to avoid borrow conflicts in retain.
        // Always include the active recording so its cache is fresh on the first frame
        // after switching.
        let mut used_last_frame: HashSet<StoreId> = self
            .store_usages
            .iter()
            .filter(|(_, u)| u.was_short_lived())
            .map(|(id, _)| id.clone())
            .collect();
        if let Some(active) = active_recording {
            used_last_frame.insert(active.clone());
        }

        self.store_caches.retain(|store_id, cache| {
            if self.store_bundle.contains(store_id) {
                // Only refresh the cache for stores that were actually rendered last frame.
                if used_last_frame.contains(store_id) {
                    cache.begin_frame();
                }
                true // keep cache for existing recordings
            } else {
                false // remove cache for recordings that no longer exist
            }
        });
    }

    /// Populate a [`StoreHubStats`].
    pub fn stats(&self) -> StoreHubStats {
        re_tracing::profile_function!();

        let Self {
            blueprints: _,
            store_bundle,
            table_stores,
            data_source_order: _,

            store_caches,
            store_usages: _,
        } = self;

        let mut store_stats = BTreeMap::new();

        for store in store_bundle.entity_dbs() {
            let store_id = store.store_id();
            let engine = store.storage_engine();
            let cache_vram_usage = store_caches
                .get(store_id)
                .map(|cache| cache.vram_usage())
                .unwrap_or_default();

            store_stats.insert(
                store_id.clone(),
                StoreStats {
                    store_source: store.primary_data_source().cloned(),
                    store_config: engine.store().config().clone(),
                    store_stats: engine.store().stats(),
                    query_cache_stats: engine.cache().stats(),
                    cache_vram_usage,
                },
            );
        }

        let mut table_stats = BTreeMap::new();

        #[expect(clippy::iter_over_hash_type)]
        for (table_id, table_store) in table_stores {
            table_stats.insert(table_id.clone(), table_store.total_size_bytes());
        }

        StoreHubStats {
            store_stats,
            table_stats,
        }
    }
}

/// Drops a store on a separate thread, so that recursing through it and freeing the memory doesn’t
/// block the UI thread.
fn drop_store_off_thread(store: EntityDb) {
    #[allow(
        clippy::allow_attributes,
        clippy::disallowed_types,
        reason = "If this thread spawn fails due to running on Wasm (or for any other reason),
                  the error will be ignored and the store will be dropped on this thread."
    )]
    let (Ok(_) | Err(_)) = std::thread::Builder::new()
        .name("drop-removed-store".into())
        .spawn(|| {
            re_tracing::profile_scope!("drop store");
            drop(store);
        });
}

impl MemUsageTreeCapture for StoreHub {
    #[expect(clippy::iter_over_hash_type)]
    fn capture_mem_usage_tree(&self) -> MemUsageTree {
        re_tracing::profile_function!();

        let Self {
            store_bundle,
            table_stores,
            store_caches,

            // Small stuff:
            blueprints: _,
            data_source_order: _,

            store_usages: _,
        } = self;

        let mut node = MemUsageNode::new();

        // Collect all store IDs from both store_bundle and store_caches
        let mut all_store_ids = std::collections::BTreeSet::new();
        for entity_db in store_bundle.entity_dbs() {
            all_store_ids.insert(entity_db.store_id().clone());
        }
        for store_id in store_caches.keys() {
            all_store_ids.insert(store_id.clone());
        }

        // Group stores by recording ID, combining EntityDb and StoreCache
        let mut stores_node = MemUsageNode::new();
        for store_id in all_store_ids {
            let recording_id = format!("{store_id:?}");
            let mut recording_node = MemUsageNode::new();

            // Add EntityDb if it exists
            if let Some(entity_db) = store_bundle.get(&store_id) {
                recording_node.add("EntityDb", entity_db.capture_mem_usage_tree());
            }

            // Add StoreCache if it exists for this store
            if let Some(cache) = store_caches.get(&store_id) {
                recording_node.add("StoreCache", cache.capture_mem_usage_tree());
            }

            stores_node.add(recording_id, recording_node.into_tree());
        }
        node.add("stores", stores_node.into_tree());

        // table_stores
        let mut table_stores_node = MemUsageNode::new();
        for (table_id, table_store) in table_stores {
            let name = format!("{table_id:?}");
            table_stores_node.add(name, MemUsageTree::Bytes(table_store.total_size_bytes()));
        }
        node.add("TableStores", table_stores_node.into_tree());

        node.into_tree()
    }
}

#[cfg(test)]
fn dummy_chunk() -> Arc<re_chunk::Chunk> {
    Arc::new(
        re_chunk::Chunk::builder("foo")
            .with_archetype(
                re_chunk::RowId::new(),
                re_log_types::TimePoint::STATIC,
                &re_sdk_types::archetypes::Points2D::new([(0.0_f32, 0.0_f32)]),
            )
            .build()
            .expect("chunk should build"),
    )
}

#[cfg(test)]
fn catalog_origin() -> re_uri::Origin {
    re_uri::Origin::http_local_host(re_uri::DEFAULT_RELAY_PORT)
}

/// A data source that streams a segment of a dataset from [`catalog_origin`].
#[cfg(test)]
fn catalog_source() -> Arc<LogSource> {
    Arc::new(LogSource::RedapGrpcStream {
        uri: re_uri::DatasetUri {
            origin: catalog_origin(),
            dataset_id: re_log_types::EntryId::new().id,
            resource: re_uri::DatasetResource::Segments,
            segment_id: Some(re_types_core::SegmentId::from("recording")),
            fragment: Default::default(),
        },
        open_behavior: re_log_channel::RecordingOpenBehavior::Background,
    })
}

/// Adds the blueprint in `segment` of a dataset's blueprint dataset with one chunk, the way
/// the viewer gets it from a Rerun DB server, and makes it the default of `app_id`.
#[cfg(test)]
fn add_dataset_blueprint(hub: &mut StoreHub, app_id: &ApplicationId, segment: &str) -> StoreId {
    let segment = re_types_core::SegmentId::from(segment);
    let blueprint_id = re_redap_client::blueprint_store_id_for_segment(app_id.clone(), &segment);

    hub.store_bundle
        .blueprint_entry(&blueprint_id)
        .add_data_source(&catalog_source());
    hub.add_chunk_for_tests(&blueprint_id, &dummy_chunk())
        .unwrap();
    hub.set_default_blueprint_for_app(&blueprint_id).unwrap();
    blueprint_id
}
