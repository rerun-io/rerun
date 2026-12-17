use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use arrow::array::ArrayRef as ArrowArrayRef;
use nohash_hasher::{IntMap, IntSet};
use parking_lot::RwLock;
use re_byte_size::SizeBytes;
use re_chunk::{Chunk, ChunkId, ComponentIdentifier, RowId, UnitChunkShared};
use re_chunk_store::{ChunkStore, ChunkTrackingMode, LatestAtQuery, TimeInt};
use re_log::debug_assert;
use re_log_types::EntityPath;
use re_types_core::components::ClearIsRecursive;
use re_types_core::external::arrow::array::ArrayRef;
use re_types_core::{Component, archetypes};

use crate::{QueryCache, QueryCacheKey, QueryError};

// --- Public API ---

/// Compute the ordering of two data indices, making sure to deal with `STATIC` data appropriately.
//
// TODO(cmc): Maybe at some point we'll want to introduce a dedicated `DataIndex` type with
// proper ordering operators etc.
// It's harder than it sounds though -- depending on the context, you don't necessarily want index
// ordering to behave the same way.
fn compare_indices(lhs: (TimeInt, RowId), rhs: (TimeInt, RowId)) -> std::cmp::Ordering {
    match (lhs, rhs) {
        ((TimeInt::STATIC, lhs_row_id), (TimeInt::STATIC, rhs_row_id)) => {
            lhs_row_id.cmp(&rhs_row_id)
        }
        ((_, _), (TimeInt::STATIC, _)) => std::cmp::Ordering::Less,
        ((TimeInt::STATIC, _), (_, _)) => std::cmp::Ordering::Greater,
        _ => lhs.cmp(&rhs),
    }
}

impl QueryCache {
    /// Queries for the given [`ComponentIdentifier`]s using latest-at semantics.
    ///
    /// See [`LatestAtResults`] for more information about how to handle the results.
    ///
    /// This is a cached API -- data will be lazily cached upon access.
    pub fn latest_at(
        &self,
        report_mode: ChunkTrackingMode,
        query: &LatestAtQuery,
        entity_path: &EntityPath,
        components: impl IntoIterator<Item = ComponentIdentifier>,
    ) -> LatestAtResults {
        // This is called very frequently, don't put a profile scope here.

        let store = self.store.read();

        let mut results = LatestAtResults::empty(entity_path.clone(), query.clone());

        // NOTE: This pre-filtering is extremely important: going through all these query layers
        // has non-negligible overhead even if the final result ends up being nothing, and our
        // number of queries for a frame grows linearly with the number of entity paths.
        let components = components.into_iter().filter(|component| {
            store.entity_has_component_on_timeline(
                query.timeline().as_ref(),
                entity_path,
                *component,
            )
        });

        let mut components = itertools::multipeek(components);

        // Query-time clears
        // -----------------
        //
        // We need to find, at query time, whether there exist a `Clear` component that should
        // shadow part or all of the results that we are about to return.
        //
        // This is a two-step process.
        //
        // First, we need to find all `Clear` components that could potentially affect the returned
        // results, i.e. any `Clear` component on the entity itself, or any recursive `Clear`
        // component on any of its recursive parents.
        //
        // Then, we need to compare the index of each component result with the index of the most
        // recent relevant `Clear` component that was found: if there exists a `Clear` component with
        // both a _data time_ lesser or equal to the _query time_ and an index greater or equal
        // than the indexed of the returned data, then we know for sure that the `Clear` shadows
        // the data.
        let mut max_clear_index = (TimeInt::MIN, RowId::ZERO);

        // Set if a `Clear` that could apply is in a chunk that is not loaded.
        // We then know neither its index nor whether it is recursive, so it may shadow
        // temporal data that `max_clear_index` does not.
        let mut has_virtual_clear = false;
        // Do not advance the caller's component iterator under the clear-index lock.
        let clear_paths = {
            let potential_clears = self.might_require_clearing.read();
            if potential_clears.is_empty() {
                Vec::new()
            } else {
                std::iter::successors(Some(entity_path.clone()), EntityPath::parent)
                    .filter(|path| potential_clears.contains(path))
                    .collect()
            }
        };

        if !clear_paths.is_empty() {
            let static_query = LatestAtQuery::new_static();
            let mut clear_query = None;
            let component = archetypes::Clear::descriptor_is_recursive().component;
            while let Some(&requested) = components.peek() {
                if requested == component {
                    continue; // An explicit Clear is queried below and cannot shadow itself.
                }
                // Static values take precedence and can only be shadowed by static clears.
                if store.entity_has_static_component(entity_path, requested) {
                    clear_query = Some(&static_query);
                } else {
                    clear_query = Some(query);
                    break;
                }
            }

            if let Some(query) = clear_query {
                for clear_entity_path in clear_paths {
                    let key =
                        QueryCacheKey::new(clear_entity_path.clone(), query.timeline(), component);

                    let cache = Arc::clone(
                        self.latest_at_per_cache_key
                            .write()
                            .entry(key.clone())
                            .or_insert_with(|| Arc::new(RwLock::new(LatestAtCache::new(key)))),
                    );

                    let mut cache = cache.write();
                    cache.handle_pending_invalidation();

                    let (cached, missing) =
                        cache.latest_at(report_mode, &store, query, &clear_entity_path, component);
                    if cfg!(debug_assertions) && !missing.is_empty() {
                        debug_assert!(
                            cached.is_none(),
                            "should never receive partial latest-at results"
                        );
                    }

                    if let Some(cached) = cached {
                        // TODO(andreas): Should clear also work if the component is not fully tagged?
                        let found_recursive_clear = cached
                            .component_mono::<ClearIsRecursive>(component)
                            .and_then(Result::ok)
                            == Some(ClearIsRecursive(true.into()));
                        // When checking the entity itself, any kind of `Clear` component
                        // (i.e. recursive or not) will do.
                        //
                        // For (recursive) parents, we need to deserialize the data to make sure the
                        // recursive flag is set.
                        if (clear_entity_path == *entity_path || found_recursive_clear)
                            && let Some(index) = cached.index(query.timeline().as_ref())
                            && compare_indices(index, max_clear_index)
                                == std::cmp::Ordering::Greater
                        {
                            max_clear_index = index;
                        }
                    } else if !missing.is_empty() {
                        // The query engine did find a relevant chunk that contains some kind of tombstone.
                        //
                        // We don't know anything else about this tombstone, since we don't have access to its data.
                        // In particular, we don't know whether its index shadows the one of the data we're looking for,
                        // nor if it is recursive or not.
                        //
                        // Because we don't know, we must assume the worst: it's both recursive and shadowing.
                        // Indicate that we're missing this tombstone, and treat the data as incomplete until we know more.

                        has_virtual_clear = true;
                        results.missing_virtual.extend(missing);
                    }
                }
            }
        }

        for component in components {
            let key = QueryCacheKey::new(entity_path.clone(), query.timeline(), component);

            let cache = Arc::clone(
                self.latest_at_per_cache_key
                    .write()
                    .entry(key.clone())
                    .or_insert_with(|| Arc::new(RwLock::new(LatestAtCache::new(key)))),
            );

            let mut cache = cache.write();
            cache.handle_pending_invalidation();

            let (cached, missing) =
                cache.latest_at(report_mode, &store, query, entity_path, component);
            if cfg!(debug_assertions) && !missing.is_empty() {
                debug_assert!(
                    cached.is_none(),
                    "should never have partial latest-at results"
                );
            }
            if !missing.is_empty() {
                results.not_loaded.insert(component);
            }
            results.missing_virtual.extend(missing);

            if let Some(cached) = cached
                && let Some(index) = cached.index(query.timeline().as_ref())
            {
                let is_cleared =
                    compare_indices(index, max_clear_index) != std::cmp::Ordering::Greater;
                // We take a `Clear` that is not loaded to be temporal, so that it leaves static
                // data alone.
                let may_be_cleared = has_virtual_clear && !index.0.is_static();

                // 1. A `Clear` component doesn't shadow its own self.
                // 2. If a `Clear` component was found with an index greater than or equal to the
                //    component data, then we know for sure that it should shadow it.
                if component == archetypes::Clear::descriptor_is_recursive().component
                    || (!is_cleared && !may_be_cleared)
                {
                    results.add(component, index, cached);
                } else if !is_cleared {
                    results.not_loaded.insert(component);
                }
            }
        }

        results
    }

    /// Free up some RAM by forgetting the older parts of all timelines.
    pub fn gc(&self, target: re_chunk_store::GarbageCollectionTarget) {
        re_tracing::profile_function!();

        let fraction_to_purge = target.target_fraction_from_size(self.total_size_bytes());

        let mut caches = self.latest_at_per_cache_key.write();
        for cache in caches.values_mut() {
            let mut cache = cache.write();

            let split_point =
                (cache.per_query_time.len().saturating_sub(1) as f32 * fraction_to_purge) as usize;

            if let Some(split_time) = cache.per_query_time.keys().nth(split_point).copied() {
                // NOTE: By not clearing the pending invalidations set, we risk invalidating a
                // future result that need not be invalidated.
                // That is a much better outcome that the opposite though: not invalidating a
                // future result that in fact should have been.
                // See `handle_pending_invalidation` for more information.
                cache.per_query_time = cache.per_query_time.split_off(&split_time);
            }
        }
    }
}

// --- Results ---

/// What a query knows about one component of an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, re_byte_size::SizeBytes)]
pub enum ComponentState<T> {
    /// The latest value at the query time.
    Loaded(T),

    /// There is no value at the query time: nothing was logged this early, or it was cleared.
    Absent,

    /// Unknown until more chunks are loaded: one that may hold the value, or a `Clear` that may
    /// shadow it.
    ///
    /// A query with [`ChunkTrackingMode::Ignore`] never reports this, since it does not look for
    /// missing chunks. It reports [`Self::Absent`] instead.
    NotLoaded,
}

/// Results for a latest-at query.
///
/// Use [`LatestAtResults::get`] and/or [`LatestAtResults::get_required`] in order to access
/// the results for each individual component.
///
/// Since the introduction of virtual/offloaded chunks, it is possible for a query to detect that
/// it is missing some data in order to compute accurate results.
/// [`LatestAtResults::get`] tells which components that affects, and
/// [`LatestAtResults::missing_chunks`] which chunks to load.
#[derive(Debug, Clone, PartialEq)]
pub struct LatestAtResults {
    /// The associated [`EntityPath`].
    pub entity_path: EntityPath,

    /// The query that yielded these results.
    pub query: LatestAtQuery,

    /// See [`Self::missing_chunks`].
    //
    // TODO(cmc): Once lineage tracking is in place, make sure that this only reports missing
    // chunks using their root-level IDs, so downstream consumers don't have to redundantly build
    // their own tracking. And document it so.
    pub(crate) missing_virtual: Vec<ChunkId>,

    /// The components whose value is unknown until [`Self::missing_virtual`] is loaded.
    pub(crate) not_loaded: IntSet<ComponentIdentifier>,

    /// The first index of all the results.
    pub min_index: (TimeInt, RowId),

    /// The compound index of this query result.
    ///
    /// A latest-at query is a compound operation that gathers data from many different rows.
    /// The index of that compound result corresponds to the index of most the recent row in all the
    /// sub-results, as defined by time and row-id order.
    pub max_index: (TimeInt, RowId),

    /// Results for each individual component.
    ///
    /// Each [`UnitChunkShared`] MUST always contain the corresponding component.
    ///
    /// Each [`UnitChunkShared`] will either contain the queried timeline, or be static.
    /// Regardless, calling [`UnitChunkShared::index`] with the
    /// [`LatestAtQuery::timeline`] will always return `Some`thing.
    pub components: IntMap<ComponentIdentifier, UnitChunkShared>,
}

impl LatestAtResults {
    #[inline]
    pub fn empty(entity_path: EntityPath, query: LatestAtQuery) -> Self {
        Self {
            entity_path,
            query,
            missing_virtual: Default::default(),
            not_loaded: Default::default(),
            min_index: (TimeInt::MAX, RowId::MAX),
            max_index: (TimeInt::STATIC, RowId::ZERO),
            components: Default::default(),
        }
    }
}

impl LatestAtResults {
    /// Returns true if the query found chunks that are relevant to it, but not loaded.
    ///
    /// This is about the whole query. Use [`Self::get`] to learn about one component.
    ///
    /// It is the responsibility of the caller to look into the [missing chunk IDs], fetch
    /// them, load them, and then try the query again.
    ///
    /// [missing chunk IDs]: `Self::missing_chunks`
    pub fn any_missing_chunks(&self) -> bool {
        !self.missing_virtual.is_empty()
    }

    /// The relevant *virtual* chunks that were found for this query.
    ///
    /// Until these chunks have been fetched and inserted into the appropriate [`ChunkStore`], the
    /// results of this query cannot accurately be computed.
    ///
    /// Note, these are NOT necessarily _root_ chunks.
    /// Use [`ChunkStore::find_root_chunks`] to get those.
    pub fn missing_chunks(&self) -> &[ChunkId] {
        &self.missing_virtual
    }

    /// Returns true if the results are *completely* empty.
    ///
    /// I.e. neither physical/loaded nor virtual/offloaded chunks could be found.
    pub fn is_empty(&self) -> bool {
        let Self {
            entity_path: _,
            query: _,
            missing_virtual,
            not_loaded: _,
            min_index: _,
            max_index: _,
            components,
        } = self;
        missing_virtual.is_empty() && components.values().all(|chunks| chunks.is_empty())
    }

    /// What the query knows about the specified [`Component`].
    pub fn get(&self, component: ComponentIdentifier) -> ComponentState<&UnitChunkShared> {
        if let Some(unit) = self.components.get(&component) {
            ComponentState::Loaded(unit)
        } else if self.not_loaded.contains(&component) {
            ComponentState::NotLoaded
        } else {
            ComponentState::Absent
        }
    }

    /// Returns the [`UnitChunkShared`] for the specified [`Component`], if it is loaded.
    ///
    /// `None` does not tell a component that is not loaded from one that is absent.
    /// Use [`Self::get`] where that matters.
    pub fn get_if_loaded(&self, component: ComponentIdentifier) -> Option<&UnitChunkShared> {
        self.components.get(&component)
    }

    /// Returns the [`UnitChunkShared`] for the specified [`Component`].
    ///
    /// Returns an error if the component is not present.
    #[inline]
    pub fn get_required(&self, component: ComponentIdentifier) -> crate::Result<&UnitChunkShared> {
        if let Some(component) = self.components.get(&component) {
            Ok(component)
        } else {
            Err(QueryError::PrimaryNotFound(component))
        }
    }

    /// Returns the minimum index (`(TimeInt, RowId)` pair) of all the results.
    #[inline]
    pub fn min_index(&self) -> (TimeInt, RowId) {
        self.min_index
    }

    /// Returns the maximum index (`(TimeInt, RowId)` pair) of all the results.
    #[inline]
    pub fn max_index(&self) -> (TimeInt, RowId) {
        self.max_index
    }
}

impl LatestAtResults {
    #[doc(hidden)] // used by the visualizer overrides sub-system
    #[inline]
    pub fn add(
        &mut self,
        component: ComponentIdentifier,
        index: (TimeInt, RowId),
        chunk: UnitChunkShared,
    ) {
        re_log::debug_assert_eq!(chunk.num_rows(), 1);

        self.min_index = self.min_index.min(index);
        self.max_index = self.max_index.max(index);

        self.components.insert(component, chunk);
    }
}

// --- Helpers ---
//
// Helpers for UI and other high-level/user-facing code.
//
// In particular, these replace all error handling with logs instead.

impl LatestAtResults {
    // --- Batch ---

    /// Returns the `RowId` for the specified component.
    #[inline]
    pub fn component_row_id(&self, component: ComponentIdentifier) -> Option<RowId> {
        self.components.get(&component)?.row_id()
    }

    /// Returns the raw data for the specified component.
    #[inline]
    pub fn component_batch_raw(&self, component: ComponentIdentifier) -> Option<ArrayRef> {
        self.components
            .get(&component)?
            .component_batch_raw(component)
    }

    /// Returns the deserialized data for the specified component.
    ///
    /// Logs at the specified `log_level` if the data cannot be deserialized.
    #[inline]
    pub fn component_batch_with_log_level<C: Component>(
        &self,
        log_level: re_log::Level,
        component: ComponentIdentifier,
    ) -> Option<Vec<C>> {
        let unit = self.components.get(&component)?;
        self.ok_or_log_err(log_level, component, unit.component_batch(component)?)
    }

    /// Returns the deserialized data for the specified component.
    ///
    /// Logs an error if the data cannot be deserialized.
    #[inline]
    pub fn component_batch<C: Component>(&self, component: ComponentIdentifier) -> Option<Vec<C>> {
        self.component_batch_with_log_level(re_log::Level::ERROR, component)
    }

    /// Returns the deserialized data for the specified component.
    #[inline]
    pub fn component_batch_quiet<C: Component>(
        &self,
        component: ComponentIdentifier,
    ) -> Option<Vec<C>> {
        let unit = self.components.get(&component)?;
        unit.component_batch(component)?.ok()
    }

    // --- Instance ---

    /// Returns the raw data for the specified component at the given instance index.
    ///
    /// Logs at the specified `log_level` if the instance index is out of bounds.
    #[inline]
    pub fn component_instance_raw_with_log_level(
        &self,
        log_level: re_log::Level,
        component: ComponentIdentifier,
        instance_index: usize,
    ) -> Option<ArrowArrayRef> {
        let unit = self.components.get(&component)?;
        self.ok_or_log_err(
            log_level,
            component,
            unit.component_instance_raw(component, instance_index)?,
        )
    }

    /// Returns the raw data for the specified component at the given instance index.
    ///
    /// Logs an error if the instance index is out of bounds.
    #[inline]
    pub fn component_instance_raw(
        &self,
        component: ComponentIdentifier,
        instance_index: usize,
    ) -> Option<ArrowArrayRef> {
        self.component_instance_raw_with_log_level(re_log::Level::ERROR, component, instance_index)
    }

    /// Returns the raw data for the specified component at the given instance index.
    #[inline]
    pub fn component_instance_raw_quiet(
        &self,
        component: ComponentIdentifier,
        instance_index: usize,
    ) -> Option<ArrowArrayRef> {
        let unit = self.components.get(&component)?;
        unit.component_instance_raw(component, instance_index)?.ok()
    }

    /// Returns the deserialized data for the specified component at the given instance index.
    ///
    /// Logs at the specified `log_level` if the data cannot be deserialized, or if the instance index
    /// is out of bounds.
    #[inline]
    pub fn component_instance_with_log_level<C: Component>(
        &self,
        log_level: re_log::Level,
        instance_index: usize,
        component: ComponentIdentifier,
    ) -> Option<C> {
        let unit = self.components.get(&component)?;
        self.ok_or_log_err(
            log_level,
            component,
            unit.component_instance(component, instance_index)?,
        )
    }

    /// Returns the deserialized data for the specified component at the given instance index.
    ///
    /// Logs an error if the data cannot be deserialized, or if the instance index is out of bounds.
    #[inline]
    pub fn component_instance<C: Component>(
        &self,
        instance_index: usize,
        component: ComponentIdentifier,
    ) -> Option<C> {
        self.component_instance_with_log_level(re_log::Level::ERROR, instance_index, component)
    }

    /// Returns the deserialized data for the specified component at the given instance index.
    ///
    /// Returns an error if the data cannot be deserialized, or if the instance index is out of bounds.
    #[inline]
    pub fn component_instance_quiet<C: Component>(
        &self,
        component: ComponentIdentifier,
        instance_index: usize,
    ) -> Option<C> {
        let unit = self.components.get(&component)?;
        unit.component_instance(component, instance_index)?.ok()
    }

    // --- Mono ---

    /// Returns the raw data for the specified component, assuming a mono-batch.
    ///
    /// Logs at the specified `log_level` if the underlying batch is not of unit length.
    #[inline]
    pub fn component_mono_raw_with_log_level(
        &self,
        log_level: re_log::Level,
        component: ComponentIdentifier,
    ) -> Option<ArrowArrayRef> {
        let unit = self.components.get(&component)?;
        self.ok_or_log_err(log_level, component, unit.component_mono_raw(component)?)
    }

    /// Returns the raw data for the specified component, assuming a mono-batch.
    ///
    /// Returns an error if the underlying batch is not of unit length.
    #[inline]
    pub fn component_mono_raw(&self, component: ComponentIdentifier) -> Option<ArrowArrayRef> {
        self.component_mono_raw_with_log_level(re_log::Level::ERROR, component)
    }

    /// Returns the raw data for the specified component, assuming a mono-batch.
    ///
    /// Returns an error if the underlying batch is not of unit length.
    #[inline]
    pub fn component_mono_raw_quiet(
        &self,
        component: ComponentIdentifier,
    ) -> Option<ArrowArrayRef> {
        let unit = self.components.get(&component)?;
        unit.component_mono_raw(component)?.ok()
    }

    /// Returns the deserialized data for the specified component, assuming a mono-batch.
    ///
    /// Logs at the specified `log_level` if the data cannot be deserialized, or if the underlying batch
    /// is not of unit length.
    #[inline]
    pub fn component_mono_with_log_level<C: Component>(
        &self,
        component: ComponentIdentifier,
        log_level: re_log::Level,
    ) -> Option<C> {
        let unit = self.components.get(&component)?;
        self.ok_or_log_err(log_level, component, unit.component_mono(component)?)
    }

    /// Returns the deserialized data for the specified component, assuming a mono-batch.
    ///
    /// Logs an error if the data cannot be deserialized, or if the underlying batch is not of unit length.
    #[inline]
    pub fn component_mono<C: Component>(&self, component: ComponentIdentifier) -> Option<C> {
        self.component_mono_with_log_level(component, re_log::Level::ERROR)
    }

    /// Returns the deserialized data for the specified component, assuming a mono-batch.
    ///
    /// Returns none if the data cannot be deserialized, or if the underlying batch is not of unit length.
    #[inline]
    pub fn component_mono_quiet<C: Component>(&self, component: ComponentIdentifier) -> Option<C> {
        let unit = self.components.get(&component)?;
        unit.component_mono(component)?.ok()
    }

    // ---

    fn ok_or_log_err<T>(
        &self,
        log_level: re_log::Level,
        component: ComponentIdentifier,
        res: re_chunk::ChunkResult<T>,
    ) -> Option<T> {
        match res {
            Ok(data) => Some(data),

            // NOTE: It is expected for UI code to look for OOB instance indices on purpose.
            // E.g. it is very common to look at index 0 in blueprint data that has been cleared.
            Err(re_chunk::ChunkError::IndexOutOfBounds { len: 0, .. }) => None,

            Err(err) => {
                let entity_path = &self.entity_path;
                let index = self.max_index;
                let err = re_error::format_ref(&err);
                re_log::log_once!(
                    log_level,
                    "Couldn't read {entity_path}:{component} @ ({index:?}): {err}",
                );
                None
            }
        }
    }
}

// --- Cached implementation ---

/// Caches the results of `LatestAt` queries for a given [`QueryCacheKey`].
#[derive(re_byte_size::SizeBytes)]
pub struct LatestAtCache {
    /// For debugging purposes.
    pub cache_key: QueryCacheKey,

    /// Organized by _query_ time.
    ///
    /// If the key is present but has a `None` value associated with it, it means we cached the
    /// lack of result.
    /// This is important to do performance-wise: we run _a lot_ of queries each frame to figure
    /// out what to render, and this scales linearly with the number of entity.
    pub per_query_time: BTreeMap<TimeInt, LatestAtCachedChunk>,

    /// These timestamps have been invalidated asynchronously.
    ///
    /// The next time this cache gets queried, it must remove any invalidated entries accordingly.
    ///
    /// Invalidation is deferred to query time because it is far more efficient that way: the frame
    /// time effectively behaves as a natural micro-batching mechanism.
    pub pending_invalidations: BTreeSet<TimeInt>,
}

impl LatestAtCache {
    #[inline]
    pub fn new(cache_key: QueryCacheKey) -> Self {
        Self {
            cache_key,
            per_query_time: Default::default(),
            pending_invalidations: Default::default(),
        }
    }
}

impl std::fmt::Debug for LatestAtCache {
    #[inline]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            cache_key: _,
            per_query_time,
            pending_invalidations: _,
        } = self;

        let mut strings = Vec::new();

        for (query_time, unit) in per_query_time {
            strings.push(format!(
                "query_time={query_time:?} ({})",
                re_format::format_bytes(unit.total_size_bytes() as _)
            ));
        }

        if strings.is_empty() {
            return f.write_str("<empty>");
        }

        f.write_str(&strings.join("\n").replace("\n\n", "\n"))
    }
}

#[derive(Clone)]
pub struct LatestAtCachedChunk {
    pub unit: UnitChunkShared,

    /// Is this just a reference to another entry in the cache?
    pub is_reference: bool,
}

impl SizeBytes for LatestAtCachedChunk {
    #[inline]
    fn heap_size_bytes(&self) -> u64 {
        let Self {
            unit: chunk,
            is_reference,
        } = self;

        if *is_reference {
            // This chunk is just a reference to another one in the cache.
            // Consider it amortized.
            0
        } else {
            Chunk::heap_size_bytes(chunk)
        }
    }
}

impl LatestAtCache {
    /// Queries cached latest-at data for a single component.
    ///
    /// Returns `(cached_unit_chunk, missing_chunk_ids)`.
    fn latest_at(
        &mut self,
        report_mode: ChunkTrackingMode,
        store: &ChunkStore,
        query: &LatestAtQuery,
        entity_path: &EntityPath,
        component: ComponentIdentifier,
    ) -> (Option<UnitChunkShared>, Vec<ChunkId>) {
        // Don't do a profile scope here, this can have a lot of overhead when executing many small queries.
        //re_tracing::profile_scope!("latest_at", format!("{component_type} @ {query:?}"));

        re_log::debug_assert_eq!(query.timeline(), self.cache_key.timeline_name);

        let Self {
            cache_key: _,
            per_query_time,
            pending_invalidations: _,
        } = self;

        if let Some(cached) = per_query_time.get(&query.at()) {
            // Report to the store that we used this chunk to signal that
            // it should stay in memory.
            match report_mode {
                ChunkTrackingMode::Report => {
                    store.report_used_physical_chunk_id(cached.unit.original_chunk_id());
                }
                ChunkTrackingMode::ReportTransient => {
                    store.report_transient_used_physical_chunk_id(cached.unit.original_chunk_id());
                }
                ChunkTrackingMode::Ignore | ChunkTrackingMode::PanicOnMissing => {}
            }
            return (Some(cached.unit.clone()), vec![]);
        }

        let results = store.latest_at_relevant_chunks(report_mode, query, entity_path, component);
        if results.any_missing_chunks() {
            // Contrary to range results, partial latest-at results cannot ever be correct on their own,
            // therefore we must give up the current query entirely.
            // TODO(RR-3762): return latest physical chunk, while still reporting missing virtual chunks
            return (None, results.missing_virtual);
        }

        let Some(((data_time, _row_id), unit)) = results
            .chunks
            .into_iter()
            .filter_map(|chunk| {
                let unit = chunk.latest_at(query, component)?;
                unit.index(query.timeline().as_ref())
                    .map(|index| (index, unit))
            })
            .max_by_key(|(index, _chunk)| *index)
        else {
            return (None, vec![]);
        };

        let cached = per_query_time
            .entry(data_time)
            .or_insert_with(|| LatestAtCachedChunk {
                unit,
                is_reference: false,
            })
            .clone();

        // NOTE: Queries that return static data are much cheaper to run, and polluting the query-time cache
        // just to point to the static tables again and again is very wasteful.
        if query.at() != data_time && !data_time.is_static() {
            per_query_time
                .entry(query.at())
                .or_insert_with(|| LatestAtCachedChunk {
                    unit: cached.unit.clone(),
                    is_reference: true,
                });
        }

        (Some(cached.unit), vec![])
    }

    pub fn handle_pending_invalidation(&mut self) {
        let Self {
            cache_key: _,
            per_query_time,
            pending_invalidations,
        } = self;

        if let Some(oldest_data_time) = pending_invalidations.first() {
            // Remove any data indexed by a _query time_ that's more recent than the oldest
            // _data time_ that's been invalidated.
            //
            // Note that this data time might very well be `TimeInt::STATIC`, in which case the entire
            // query-time-based index will be dropped.
            let discarded = per_query_time.split_off(oldest_data_time);

            // TODO(#5974): Because of non-deterministic ordering, parallelism, and most importantly lack
            // of centralized query layer, it can happen that we try to handle pending invalidations
            // before we even cached the associated data.
            //
            // If that happens, the data will be cached after we've invalidated *nothing*, and will stay
            // there indefinitely since the cache doesn't have a dedicated GC yet.
            //
            // TL;DR: make sure to keep track of pending invalidations indefinitely as long as we
            // haven't had the opportunity to actually invalidate the associated data.
            pending_invalidations.retain(|data_time| {
                let is_reference = discarded
                    .get(data_time)
                    .is_none_or(|chunk| chunk.is_reference);
                !is_reference
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use itertools::Itertools as _;
    use re_chunk_index::RrdManifest;
    use re_chunk_store::{
        ChunkDeletionReason, ChunkStoreConfig, ChunkStoreEvent, ChunkStoreHandle,
        ChunkStoreSubscriber as _,
    };
    use re_log_types::example_components::{MyColor, MyLabel, MyPoint, MyPoints};
    use re_log_types::external::re_tuid::Tuid;
    use re_log_types::{StoreId, TimePoint, Timeline};
    use re_sdk_types::archetypes::Clear;

    use super::*;

    // Make sure queries yield partial results when we expect them to.
    #[test]
    #[expect(clippy::bool_assert_comparison)] // I like it that way, sue me
    fn partial_data_basics() {
        let store_id =
            re_log_types::StoreId::random(re_log_types::StoreKind::Recording, "test_app");
        let store = ChunkStore::new(store_id.clone(), ChunkStoreConfig::ALL_DISABLED);
        let store = ChunkStoreHandle::new(store);

        let entity_path: EntityPath = "some_entity".into();

        let timeline_frame = Timeline::new_sequence("frame");
        let timepoint1 = TimePoint::from_iter([(timeline_frame, 1)]);
        let point1 = MyPoint::new(1.0, 1.0);

        let row_id1 = RowId::new();
        let row_id2 = RowId::new();
        let row_id3 = RowId::new();

        let mut next_chunk_id = next_chunk_id_generator(0x1337);

        // Overlapped chunks!
        let chunk1 = create_chunk_with_point(
            next_chunk_id(),
            row_id1,
            entity_path.clone(),
            timepoint1.clone(),
            point1,
        );
        let chunk2 = chunk1.clone_as(next_chunk_id(), row_id2);
        let chunk3 = chunk2.clone_as(next_chunk_id(), row_id3);

        let mut cache = QueryCache::new(store.clone());

        let component = MyPoints::descriptor_points().component;
        let query = LatestAtQuery::new(*timeline_frame.name(), 3);

        // We haven't inserted anything yet, so we just expect empty results across the board.
        {
            let results = cache.latest_at(
                ChunkTrackingMode::PanicOnMissing,
                &LatestAtQuery::new(*timeline_frame.name(), 3),
                &entity_path,
                [MyPoints::descriptor_points().component],
            );
            assert!(results.is_empty());
        }

        // Back the chunks with an RRD manifest so they stay recoverable after removal, and keep
        // being reported as missing (partial results) rather than vanishing from the virtual indices.
        let rrd_manifest = RrdManifest::build_in_memory_from_chunks(
            store_id,
            [&chunk1, &chunk2, &chunk3].into_iter(),
        )
        .unwrap();
        _ = store.write().insert_rrd_manifest(rrd_manifest);

        // We don't care about events yet, since the cache is empty anyways.
        store
            .write()
            .insert_chunk(&Arc::new(chunk1.clone()))
            .unwrap();
        store
            .write()
            .insert_chunk(&Arc::new(chunk2.clone()))
            .unwrap();
        store
            .write()
            .insert_chunk(&Arc::new(chunk3.clone()))
            .unwrap();

        // Now we've inserted everything, so we expect complete results across the board.
        {
            let results = cache.latest_at(
                ChunkTrackingMode::PanicOnMissing,
                &query,
                &entity_path,
                [component],
            );
            let expected = {
                let mut results = LatestAtResults::empty(entity_path.clone(), query.clone());
                results.add(
                    component,
                    (TimeInt::new_temporal(1), row_id3),
                    chunk3.clone().into_unit().unwrap(),
                );
                results
            };
            assert_eq!(false, results.any_missing_chunks());
            assert_eq!(expected, results);
        }

        let dels = store.write().remove_chunks_shallow(
            vec![Arc::new(chunk1.clone()), Arc::new(chunk3.clone())],
            None,
            ChunkDeletionReason::ExplicitDrop,
        );
        cache.on_events(
            &dels
                .into_iter()
                .map(|del| ChunkStoreEvent {
                    store_id: store.read().id(),
                    store_generation: store.read().generation(),
                    event_id: 0, // don't care
                    diff: del.into(),
                })
                .collect_vec(),
        );

        // We've removed the first and last chunks from the store: because the chunks overlap, both
        // of them are relevant to this query, and therefore the results are now partial.
        // Because partial latest-at results don't make any semantic sense, the end result is just empty.
        {
            let results =
                cache.latest_at(ChunkTrackingMode::Report, &query, &entity_path, [component]);
            let expected = {
                let mut results = LatestAtResults::empty(entity_path.clone(), query.clone());
                results.missing_virtual = vec![chunk1.id(), chunk3.id()];
                results.not_loaded = std::iter::once(component).collect();
                results
            };
            assert_eq!(true, results.any_missing_chunks());
            assert_eq!(expected, results);
        }

        let dels = store.write().remove_chunks_shallow(
            vec![Arc::new(chunk2.clone())],
            None,
            ChunkDeletionReason::ExplicitDrop,
        );
        cache.on_events(
            &dels
                .into_iter()
                .map(|del| ChunkStoreEvent {
                    store_id: store.read().id(),
                    store_generation: store.read().generation(),
                    event_id: 0, // don't care
                    diff: del.into(),
                })
                .collect_vec(),
        );

        // Now we've removed absolutely everything: we should only get partial results.
        // Because partial latest-at results don't make any semantic sense, the end result is just empty.
        {
            let results =
                cache.latest_at(ChunkTrackingMode::Report, &query, &entity_path, [component]);
            let expected = {
                let mut results = LatestAtResults::empty(entity_path.clone(), query.clone());
                results.missing_virtual = vec![chunk1.id(), chunk2.id(), chunk3.id()];
                results.not_loaded = std::iter::once(component).collect();
                results
            };
            assert_eq!(true, results.any_missing_chunks());
            assert_eq!(expected, results);
        }

        let events = {
            let mut store = store.write();
            [
                store.insert_chunk(&Arc::new(chunk1.clone())).unwrap(),
                store.insert_chunk(&Arc::new(chunk2.clone())).unwrap(),
                store.insert_chunk(&Arc::new(chunk3.clone())).unwrap(),
            ]
        };
        cache.on_events(&events.into_iter().flatten().collect_vec());

        // We've inserted everything back: all results should be complete once again.
        {
            let results = cache.latest_at(
                ChunkTrackingMode::PanicOnMissing,
                &query,
                &entity_path,
                [component],
            );
            let expected = {
                let mut results = LatestAtResults::empty(entity_path.clone(), query.clone());
                results.add(
                    component,
                    (TimeInt::new_temporal(1), row_id3),
                    chunk3.clone().into_unit().unwrap(),
                );
                results
            };
            assert_eq!(false, results.any_missing_chunks());
            assert_eq!(expected, results);
        }
    }

    // Make sure virtual clears, recursive or not, affect the cache appropriately.
    #[test]
    #[expect(clippy::bool_assert_comparison)] // I like it that way, sue me
    #[expect(deprecated)]
    fn partial_data_clears() {
        let store_id =
            re_log_types::StoreId::random(re_log_types::StoreKind::Recording, "test_app");
        let store = ChunkStore::new(store_id.clone(), ChunkStoreConfig::COMPACTION_DISABLED);
        let store = ChunkStoreHandle::new(store);

        let entity_parent: EntityPath = "/parent".into();
        let entity_child: EntityPath = "/parent/child".into();

        let timeline_frame = Timeline::new_sequence("frame");
        let timepoint1 = TimePoint::from_iter([(timeline_frame, 1)]);
        let point1 = MyPoint::new(1.0, 1.0);

        let row_id1 = RowId::new();
        let row_id2 = RowId::new();
        let row_id3 = RowId::new();

        let mut next_chunk_id = next_chunk_id_generator(0x1337);

        // Overlapped chunks!
        let chunk1 = create_chunk_with_point(
            next_chunk_id(),
            row_id1,
            entity_child.clone(),
            timepoint1.clone(),
            point1,
        );
        let chunk2 = chunk1.clone_as(next_chunk_id(), row_id2);
        let chunk3 = chunk2.clone_as(next_chunk_id(), row_id3);

        let chunk_child_clear = Chunk::builder_with_id(next_chunk_id(), entity_child.clone())
            .with_archetype_auto_row(timepoint1.clone(), &Clear::flat())
            .build()
            .unwrap();
        let chunk_parent_clear_flat =
            Chunk::builder_with_id(next_chunk_id(), entity_parent.clone())
                .with_archetype_auto_row(timepoint1.clone(), &Clear::flat())
                .build()
                .unwrap();
        let chunk_parent_clear_recursive =
            Chunk::builder_with_id(next_chunk_id(), entity_parent.clone())
                .with_archetype_auto_row(timepoint1.clone(), &Clear::recursive())
                .build()
                .unwrap();

        let mut cache = QueryCache::new(store.clone());

        let component = MyPoints::descriptor_points().component;
        let query = LatestAtQuery::new(*timeline_frame.name(), 3);

        // We don't care about events yet, since the cache is empty anyways.
        for chunk in [chunk1.clone(), chunk2.clone(), chunk3.clone()] {
            store.write().insert_chunk(&Arc::new(chunk)).unwrap();
        }

        // Now we've inserted everything, so we expect complete results across the board.
        {
            let results = cache.latest_at(
                ChunkTrackingMode::PanicOnMissing,
                &query,
                &entity_child,
                [component],
            );
            let expected = {
                let mut results = LatestAtResults::empty(entity_child.clone(), query.clone());
                results.add(
                    component,
                    (TimeInt::new_temporal(1), row_id3),
                    chunk3.clone().into_unit().unwrap(),
                );
                results
            };
            assert_eq!(false, results.any_missing_chunks());
            assert_eq!(expected, results);
        }

        let tombstones = [
            (chunk_child_clear, true),
            (chunk_parent_clear_flat, false),
            (chunk_parent_clear_recursive, true),
        ];
        for (tombstone, should_actually_clear) in tombstones {
            // Back the tombstone with an RRD manifest so that, once shallowly removed, it stays
            // recoverable and keeps being reported as missing (partial) instead of vanishing.
            let rrd_manifest = RrdManifest::build_in_memory_from_chunks(
                store_id.clone(),
                [&tombstone].into_iter(),
            )
            .unwrap();
            cache.on_events(&store.write().insert_rrd_manifest(rrd_manifest));

            cache.on_events(
                &store
                    .write()
                    .insert_chunk(&Arc::new(tombstone.clone()))
                    .unwrap(),
            );

            if should_actually_clear {
                // There is a physical tombstone affecting `/parent/child`, and therefore all 3 chunks should be shadowed.
                let results = cache.latest_at(
                    ChunkTrackingMode::PanicOnMissing,
                    &query,
                    &entity_child,
                    [component],
                );
                let expected = LatestAtResults::empty(entity_child.clone(), query.clone());
                assert_eq!(false, results.any_missing_chunks());
                assert_eq!(expected, results);
            } else {
                // There is a physical tombstone present, but it doesn't affect `/parent/child`.
                let results = cache.latest_at(
                    ChunkTrackingMode::PanicOnMissing,
                    &query,
                    &entity_child,
                    [component],
                );
                let expected = {
                    let mut results = LatestAtResults::empty(entity_child.clone(), query.clone());
                    results.add(
                        component,
                        (TimeInt::new_temporal(1), row_id3),
                        chunk3.clone().into_unit().unwrap(),
                    );
                    results
                };
                assert_eq!(false, results.any_missing_chunks());
                assert_eq!(expected, results);
            }

            let dels = store.write().remove_chunks_shallow(
                vec![Arc::new(tombstone.clone())],
                None,
                ChunkDeletionReason::ExplicitDrop,
            );
            cache.on_events(
                &dels
                    .into_iter()
                    .map(|del| ChunkStoreEvent {
                        store_id: store.read().id(),
                        store_generation: store.read().generation(),
                        event_id: 0, // don't care
                        diff: del.into(),
                    })
                    .collect_vec(),
            );

            // We have virtually removed the tombstone.
            // Because we're now unable to determine whether the tombstone should affect `/parent/child` (we need the data
            // to know the tombstone's index, as well as its recursivity settings), we must always assume so.
            // Therefore, we expect no results from this.
            {
                let results = cache.latest_at(
                    ChunkTrackingMode::Report,
                    &query,
                    &entity_child,
                    [component],
                );
                let expected = {
                    let mut results = LatestAtResults::empty(entity_child.clone(), query.clone());
                    results.missing_virtual = vec![tombstone.id()];
                    results.not_loaded = std::iter::once(component).collect();
                    results
                };
                assert_eq!(true, results.any_missing_chunks());
                assert_eq!(expected, results);
            }

            let dels = store.write().remove_chunks_deep(
                vec![Arc::new(tombstone.clone())],
                None,
                ChunkDeletionReason::GarbageCollection,
            );
            cache.on_events(
                &dels
                    .into_iter()
                    .map(|del| ChunkStoreEvent {
                        store_id: store.read().id(),
                        store_generation: store.read().generation(),
                        event_id: 0, // don't care
                        diff: del.into(),
                    })
                    .collect_vec(),
            );

            // We now have physically removed the tombstone on `/parent/child`.
            // At this point, it's as if the tombstone never existed: we expect our results back.
            {
                let results = cache.latest_at(
                    ChunkTrackingMode::PanicOnMissing,
                    &query,
                    &entity_child,
                    [component],
                );
                let expected = {
                    let mut results = LatestAtResults::empty(entity_child.clone(), query.clone());
                    results.add(
                        component,
                        (TimeInt::new_temporal(1), row_id3),
                        chunk3.clone().into_unit().unwrap(),
                    );
                    results
                };
                assert_eq!(false, results.any_missing_chunks());
                assert_eq!(expected, results);
            }
        }
    }

    // Make sure we're not blind to virtual tombstones coming from RRD manifests.
    #[test]
    #[expect(clippy::bool_assert_comparison)] // I like it that way, sue me
    fn partial_data_manifest_bootstrap() {
        let entity_parent: EntityPath = "/parent".into();
        let entity_child: EntityPath = "/parent/child".into();

        let timeline_frame = Timeline::new_sequence("frame");
        let timepoint1 = TimePoint::from_iter([(timeline_frame, 1)]);
        let point1 = MyPoint::new(1.0, 1.0);
        let row_id1 = RowId::new();

        let mut next_chunk_id = next_chunk_id_generator(0x1337);

        let chunk1 = create_chunk_with_point(
            next_chunk_id(),
            row_id1,
            entity_child.clone(),
            timepoint1.clone(),
            point1,
        );

        let chunk_parent_clear_flat =
            Chunk::builder_with_id(next_chunk_id(), entity_parent.clone())
                .with_archetype_auto_row(timepoint1.clone(), &Clear::flat())
                .build()
                .unwrap();

        let store_id = StoreId::random(re_log_types::StoreKind::Recording, "test_app");

        let rrd_manifest = RrdManifest::build_in_memory_from_chunks(
            store_id.clone(),
            [&chunk1, &chunk_parent_clear_flat].into_iter(),
        )
        .unwrap();

        let store = ChunkStore::new(store_id, ChunkStoreConfig::COMPACTION_DISABLED);
        let store = ChunkStoreHandle::new(store);

        let mut cache = QueryCache::new(store.clone());

        // The store is now aware that there is a virtual tombstone pending somewhere, and so should be the cache.
        cache.on_events(&store.write().insert_rrd_manifest(rrd_manifest));

        // Load the physical data into the store, but not the tombstone.
        cache.on_events(
            &store
                .write()
                .insert_chunk(&Arc::new(chunk1.clone()))
                .unwrap(),
        );

        let component = MyPoints::descriptor_points().component;
        let query = LatestAtQuery::new(*timeline_frame.name(), 3);

        // Even though the data is physically loaded and the tombstone isn't, the cache should know from
        // the RRD manifest that it exists somewhere out there.
        // Note that the tombstone isn't even recursive, but we cannot possibly know that yet.
        {
            let results = cache.latest_at(
                ChunkTrackingMode::Report,
                &query,
                &entity_child,
                [component],
            );
            let expected = {
                let mut results = LatestAtResults::empty(entity_child.clone(), query.clone());
                results.missing_virtual = vec![chunk_parent_clear_flat.id()];
                results.not_loaded = std::iter::once(component).collect();
                results
            };
            assert_eq!(true, results.any_missing_chunks());
            assert_eq!(expected, results);
        }

        // Physically load the tombstone itself.
        cache.on_events(
            &store
                .write()
                .insert_chunk(&Arc::new(chunk_parent_clear_flat.clone()))
                .unwrap(),
        );

        // Turns out the tombstone was never recursive to begin with: we expect our results back.
        {
            let results = cache.latest_at(
                ChunkTrackingMode::PanicOnMissing,
                &query,
                &entity_child,
                [component],
            );
            let expected = {
                let mut results = LatestAtResults::empty(entity_child.clone(), query.clone());
                results.add(
                    component,
                    (TimeInt::new_temporal(1), row_id1),
                    chunk1.clone().into_unit().unwrap(),
                );
                results
            };
            assert_eq!(false, results.any_missing_chunks());
            assert_eq!(expected, results);
        }
    }

    /// A chunk that is not loaded only affects the components it holds.
    #[test]
    fn partial_data_is_per_component() {
        let store_id = StoreId::random(re_log_types::StoreKind::Recording, "test_app");
        let store = ChunkStoreHandle::new(ChunkStore::new(
            store_id.clone(),
            ChunkStoreConfig::ALL_DISABLED,
        ));

        let entity_path: EntityPath = "some_entity".into();
        let timepoint = TimePoint::from_iter([(Timeline::new_sequence("frame"), 1)]);
        let points = MyPoints::descriptor_points();
        let colors = MyPoints::descriptor_colors();
        let labels = MyPoints::descriptor_labels();

        let mut next_chunk_id = next_chunk_id_generator(0x1337);
        let points_chunk = create_chunk_with_point(
            next_chunk_id(),
            RowId::new(),
            entity_path.clone(),
            timepoint.clone(),
            MyPoint::new(1.0, 1.0),
        );
        let colors_chunk = Chunk::builder_with_id(next_chunk_id(), entity_path.clone())
            .with_component_batch(
                RowId::new(),
                timepoint,
                (colors.clone(), &[MyColor::from_rgb(1, 2, 3)]),
            )
            .build()
            .unwrap();

        let rrd_manifest = RrdManifest::build_in_memory_from_chunks(
            store_id,
            [&points_chunk, &colors_chunk].into_iter(),
        )
        .unwrap();
        _ = store.write().insert_rrd_manifest(rrd_manifest);
        store.write().insert_chunk(&Arc::new(colors_chunk)).unwrap();

        let cache = QueryCache::new(store);
        let query = LatestAtQuery::new("frame".into(), 3);
        let components = [points.component, colors.component, labels.component];

        let results = cache.latest_at(ChunkTrackingMode::Report, &query, &entity_path, components);
        assert_eq!(results.missing_chunks(), [points_chunk.id()]);
        assert_eq!(results.get(points.component), ComponentState::NotLoaded);
        assert!(matches!(
            results.get(colors.component),
            ComponentState::Loaded(_)
        ));
        assert_eq!(results.get(labels.component), ComponentState::Absent);

        let results = cache.latest_all(ChunkTrackingMode::Report, &query, &entity_path, components);
        assert_eq!(results.missing_chunks(), [points_chunk.id()]);
        assert!(matches!(
            results.get(points.component),
            ComponentState::NotLoaded
        ));
        assert!(matches!(
            results.get(colors.component),
            ComponentState::Loaded(_)
        ));
        assert!(matches!(
            results.get(labels.component),
            ComponentState::Absent
        ));
    }

    struct ParentClearFixture {
        cache: QueryCache,
        query: LatestAtQuery,
        child: EntityPath,
        parent_clear_id: ChunkId,
    }

    /// Sets up a latest-at query on `/parent/child` at frame 5 with these chunks:
    ///
    /// - Static: the child has a loaded color that temporal clears cannot hide.
    /// - Frame 1: the child has a loaded label.
    /// - Frame 2: a loaded flat clear on the child hides the label.
    /// - Frame 3: the child has a loaded point after the flat clear.
    /// - Frame 4: the manifest lists a clear on `/parent`, but its chunk is not loaded.
    ///   The manifest does not say whether the clear is recursive, so the query cannot tell
    ///   whether it hides the child's point.
    #[expect(deprecated)]
    fn cache_with_unloaded_parent_clear() -> ParentClearFixture {
        let entity_parent: EntityPath = "/parent".into();
        let entity_child: EntityPath = "/parent/child".into();
        let timeline = Timeline::new_sequence("frame");
        let at = |frame| TimePoint::from_iter([(timeline, frame)]);
        let colors = MyPoints::descriptor_colors();
        let labels = MyPoints::descriptor_labels();

        let mut next_chunk_id = next_chunk_id_generator(0x1337);
        let loaded = [
            Chunk::builder_with_id(next_chunk_id(), entity_child.clone())
                .with_component_batch(
                    RowId::new(),
                    TimePoint::STATIC,
                    (colors.clone(), &[MyColor::from_rgb(1, 2, 3)]),
                )
                .build()
                .unwrap(),
            Chunk::builder_with_id(next_chunk_id(), entity_child.clone())
                .with_component_batch(
                    RowId::new(),
                    at(1),
                    (labels.clone(), &[MyLabel("cleared".to_owned())]),
                )
                .build()
                .unwrap(),
            Chunk::builder_with_id(next_chunk_id(), entity_child.clone())
                .with_archetype_auto_row(at(2), &Clear::flat())
                .build()
                .unwrap(),
            create_chunk_with_point(
                next_chunk_id(),
                RowId::new(),
                entity_child.clone(),
                at(3),
                MyPoint::new(1.0, 1.0),
            ),
        ];
        let clear_not_loaded = Chunk::builder_with_id(next_chunk_id(), entity_parent)
            .with_archetype_auto_row(at(4), &Clear::recursive())
            .build()
            .unwrap();

        let store_id = StoreId::random(re_log_types::StoreKind::Recording, "test_app");
        let rrd_manifest = RrdManifest::build_in_memory_from_chunks(
            store_id.clone(),
            std::iter::chain(&loaded, [&clear_not_loaded]),
        )
        .unwrap();
        let store = ChunkStoreHandle::new(ChunkStore::new(
            store_id,
            ChunkStoreConfig::COMPACTION_DISABLED,
        ));
        let mut cache = QueryCache::new(store.clone());
        cache.on_events(&store.write().insert_rrd_manifest(rrd_manifest));
        for chunk in loaded {
            cache.on_events(&store.write().insert_chunk(&Arc::new(chunk)).unwrap());
        }

        ParentClearFixture {
            cache,
            query: LatestAtQuery::new(*timeline.name(), 5),
            child: entity_child,
            parent_clear_id: clear_not_loaded.id(),
        }
    }

    /// The caller's iterator may take the clear-index write lock without deadlocking the query.
    #[test]
    fn component_iterator_runs_outside_clear_index_lock() {
        let fixture = cache_with_unloaded_parent_clear();
        let components = std::iter::once_with(|| {
            assert!(
                fixture.cache.might_require_clearing.try_write().is_some(),
                "clear-index lock held while advancing caller's iterator"
            );
            MyPoints::descriptor_colors().component
        });
        fixture.cache.latest_at(
            ChunkTrackingMode::Report,
            &fixture.query,
            &fixture.child,
            components,
        );
    }

    /// A static color stays visible without loading the temporal parent clear, whether or not it is recursive.
    #[test]
    fn static_value_does_not_depend_on_temporal_clears() {
        let fixture = cache_with_unloaded_parent_clear();
        let color = MyPoints::descriptor_colors().component;

        let at = fixture.cache.latest_at(
            ChunkTrackingMode::Report,
            &fixture.query,
            &fixture.child,
            [color],
        );
        assert!(matches!(at.get(color), ComponentState::Loaded(_)));
        assert!(at.missing_chunks().is_empty());
        let tracked = fixture.cache.store.read().take_tracked_chunk_ids();
        assert!(tracked.missing_virtual.is_empty());
    }

    /// Recordings can still contain deprecated recursive clears. A recursive static parent clear
    /// must hide the child's color even if the query cached an earlier flat clear.
    #[test]
    #[expect(deprecated)]
    fn recursive_static_parent_clear_invalidates_cached_flat_clear() {
        let mut fixture = cache_with_unloaded_parent_clear();
        let color = MyPoints::descriptor_colors().component;

        let mut query_after_parent_clear = |clear| {
            let chunk = Chunk::builder(fixture.child.parent().unwrap())
                .with_archetype_auto_row(TimePoint::STATIC, &clear)
                .build()
                .unwrap();
            let events = fixture
                .cache
                .store
                .write()
                .insert_chunk(&Arc::new(chunk))
                .unwrap();
            fixture.cache.on_events(&events);
            fixture.cache.latest_at(
                ChunkTrackingMode::PanicOnMissing,
                &fixture.query,
                &fixture.child,
                [color],
            )
        };

        let flat = query_after_parent_clear(Clear::flat());
        assert!(matches!(flat.get(color), ComponentState::Loaded(_)));

        let recursive = query_after_parent_clear(Clear::recursive());
        assert_eq!(recursive.get(color), ComponentState::Absent);
    }

    /// Requesting the child's clear alongside its static color makes only the child's clear chunk necessary.
    #[test]
    fn explicit_temporal_clear_is_required_alongside_static_data() {
        let mut fixture = cache_with_unloaded_parent_clear();
        let clear = Clear::descriptor_is_recursive().component;
        let color = MyPoints::descriptor_colors().component;
        let child_clear = Chunk::builder(fixture.child.clone())
            .with_archetype_auto_row(
                TimePoint::from_iter([(Timeline::new_sequence("frame"), 5)]),
                &Clear::flat(),
            )
            .build()
            .unwrap();
        let manifest = RrdManifest::build_in_memory_from_chunks(
            fixture.cache.store.read().id(),
            std::iter::once(&child_clear),
        )
        .unwrap();
        let events = fixture.cache.store.write().insert_rrd_manifest(manifest);
        fixture.cache.on_events(&events);

        let at = fixture.cache.latest_at(
            ChunkTrackingMode::Report,
            &fixture.query,
            &fixture.child,
            [clear, color],
        );
        assert_eq!(at.get(clear), ComponentState::NotLoaded);
        assert!(matches!(at.get(color), ComponentState::Loaded(_)));
        assert_eq!(at.missing_chunks(), [child_clear.id()]);
        let tracked = fixture.cache.store.read().take_tracked_chunk_ids();
        assert_eq!(
            tracked.missing_virtual.into_keys().collect_vec(),
            [child_clear.id()]
        );
    }

    /// The child clear hides the label. Only the later point depends on the unloaded parent clear.
    #[test]
    fn partial_clear_is_per_component() {
        let fixture = cache_with_unloaded_parent_clear();
        let points = MyPoints::descriptor_points();
        let colors = MyPoints::descriptor_colors();
        let labels = MyPoints::descriptor_labels();

        let results = fixture.cache.latest_at(
            ChunkTrackingMode::Report,
            &fixture.query,
            &fixture.child,
            [points.component, colors.component, labels.component],
        );
        assert_eq!(results.missing_chunks(), [fixture.parent_clear_id]);
        let tracked = fixture.cache.store.read().take_tracked_chunk_ids();
        assert_eq!(
            tracked.missing_virtual.into_keys().collect_vec(),
            [fixture.parent_clear_id]
        );
        assert_eq!(results.get(points.component), ComponentState::NotLoaded);
        assert!(matches!(
            results.get(colors.component),
            ComponentState::Loaded(_)
        ));
        assert_eq!(results.get(labels.component), ComponentState::Absent);
    }

    fn next_chunk_id_generator(prefix: u64) -> impl FnMut() -> re_chunk::ChunkId {
        let mut chunk_id = re_chunk::ChunkId::from_tuid(Tuid::from_nanos_and_inc(prefix, 0));
        move || {
            chunk_id = chunk_id.next();
            chunk_id
        }
    }

    fn create_chunk_with_point(
        chunk_id: ChunkId,
        row_id: RowId,
        entity_path: EntityPath,
        timepoint: TimePoint,
        point: MyPoint,
    ) -> Chunk {
        Chunk::builder_with_id(chunk_id, entity_path)
            .with_component_batch(row_id, timepoint, (MyPoints::descriptor_points(), &[point]))
            .build()
            .unwrap()
    }
}
