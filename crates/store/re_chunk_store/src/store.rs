use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use ahash::{HashMap, HashSet};
use futures::{AsyncRead, StreamExt as _};
use itertools::Itertools as _;
use nohash_hasher::IntMap;
use parking_lot::RwLock;
use re_log::debug_assert;

use re_chunk::{Chunk, ChunkId, ComponentIdentifier, RowId, TimelineName};
use re_log_types::{EntityPath, StoreId, TimeInt};

use crate::lineage::TrackedDirectChunkLineage;
use crate::{ChunkStoreChunkStats, ChunkStoreError, ChunkStoreResult};

// ---

/// Configuration for the [`ChunkStore`].
///
/// The size thresholds (`chunk_max_bytes`, `chunk_max_rows`, `chunk_max_rows_if_unsorted`)
/// serve as target chunk sizes for both **compaction** (merging small chunks together) and
/// **splitting** (breaking large chunks apart on ingestion):
///
/// * During **compaction**, two chunks are only merged if their combined size stays within
///   these thresholds.
/// * During **splitting**, incoming chunks that exceed these thresholds are recursively split
///   into smaller ones.
///
/// In other words, these thresholds define the target chunk size window from both directions.
///
// TODO(emilk): we should be able to turn on/off merging and splitting independently.
#[derive(Debug, Clone, PartialEq, Eq, re_byte_size::SizeBytes)]
pub struct ChunkStoreConfig {
    /// If `true` (the default), the store will emit events when its contents are modified in
    /// any way (insertion, GC), that can be subscribed to.
    ///
    /// Leaving this disabled can lead to major performance improvements on the ingestion path
    /// in some workloads, provided that the subscribers aren't needed (e.g. headless mode).
    pub enable_changelog: bool,

    /// What is the threshold, in bytes, after which a [`Chunk`] cannot be compacted any further?
    ///
    /// This threshold is used both as a ceiling for compaction (don't merge beyond this)
    /// and as a trigger for splitting (split incoming chunks that exceed this).
    ///
    /// This is a multi-dimensional trade-off:
    /// * Larger chunks lead to less fixed overhead introduced by metadata, indices and such. Good.
    /// * Larger chunks lead to slower query execution on some unhappy paths. Bad.
    /// * Larger chunks lead to slower and slower compaction as chunks grow larger. Bad.
    /// * Larger chunks lead to coarser garbage collection. Good or bad depending on use case.
    /// * Larger chunks lead to less precision in e.g. the time panel. Bad.
    ///
    /// Empirical testing shows that the space overhead gains rapidly diminish beyond ~1000 rows,
    /// which is the default row threshold.
    /// The default byte threshold is set to 8MiB, which is a reasonable unit of work when e.g.
    /// sending chunks over the network.
    pub chunk_max_bytes: u64,

    /// What is the threshold, in rows, after which a [`Chunk`] cannot be compacted any further?
    ///
    /// This specifically applies to time-sorted chunks.
    /// See also [`ChunkStoreConfig::chunk_max_rows_if_unsorted`].
    ///
    /// Like `chunk_max_bytes`, this is used both as a ceiling for compaction and as a
    /// trigger for splitting.
    ///
    /// This is a multi-dimensional trade-off:
    /// * Larger chunks lead to less fixed overhead introduced by metadata, indices and such. Good.
    /// * Larger chunks lead to slower query execution on some unhappy paths. Bad.
    /// * Larger chunks lead to slower and slower compaction as chunks grow larger. Bad.
    /// * Larger chunks lead to coarser garbage collection. Good or bad depending on use case.
    /// * Larger chunks lead to less precision in e.g. the time panel. Bad.
    ///
    /// Empirical testing shows that the space overhead gains rapidly diminish beyond ~1000 rows,
    /// which is the default row threshold.
    /// The default byte threshold is set to 8MiB, which is a reasonable unit of work when e.g.
    /// sending chunks over the network.
    pub chunk_max_rows: u64,

    /// What is the threshold, in rows, after which a [`Chunk`] cannot be compacted any further?
    ///
    /// This specifically applies to _non_ time-sorted chunks.
    /// See also [`ChunkStoreConfig::chunk_max_rows`].
    ///
    /// Like `chunk_max_bytes`, this is used both as a ceiling for compaction and as a
    /// trigger for splitting.
    ///
    /// This is a multi-dimensional trade-off:
    /// * Larger chunks lead to less fixed overhead introduced by metadata, indices and such. Good.
    /// * Larger chunks lead to slower query execution on some unhappy paths. Bad.
    /// * Larger chunks lead to slower and slower compaction as chunks grow larger. Bad.
    /// * Larger chunks lead to coarser garbage collection. Good or bad depending on use case.
    /// * Larger chunks lead to less precision in e.g. the time panel. Bad.
    ///
    /// Empirical testing shows that the space overhead gains rapidly diminish beyond ~1000 rows,
    /// which is the default row threshold.
    /// The default byte threshold is set to 8MiB, which is a reasonable unit of work when e.g.
    /// sending chunks over the network.
    pub chunk_max_rows_if_unsorted: u64,
    //
    // TODO(cmc): It could make sense to have time-range-based thresholds in here, since the time
    // range covered by a chunk has direct effects on A) the complexity of backward walks and
    // B) in downstream subscribers (e.g. the precision of the time panel).
    //
    // In practice this is highly recording-dependent, and would require either to make it
    // user-configurable per-recording, or use heuristics to compute it on the fly.
    //
    // The added complexity just isn't worth it at the moment.
    // Maybe at some point.
}

impl Default for ChunkStoreConfig {
    #[inline]
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl std::fmt::Display for ChunkStoreConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            enable_changelog,
            chunk_max_bytes,
            chunk_max_rows,
            chunk_max_rows_if_unsorted,
        } = self;
        write!(
            f,
            "ChunkStoreConfig {{ enable_changelog: {enable_changelog}, chunk_max_bytes: {}, chunk_max_rows: {}, chunk_max_rows_if_unsorted: {} }}",
            re_format::format_bytes(*chunk_max_bytes as _),
            re_format::format_uint(*chunk_max_rows),
            re_format::format_uint(*chunk_max_rows_if_unsorted),
        )
    }
}

impl ChunkStoreConfig {
    /// Default configuration for the embedded (in-memory) chunkstore in the viewer.
    pub const DEFAULT: Self = Self {
        enable_changelog: true,

        // This gives us 96 bytes per row (assuming a default limit of 4096 rows), which is enough to
        // fit a couple scalar columns, a RowId column, a handful of timeline columns, all the
        // necessary offsets, etc.
        //
        // A few megabytes turned out to be way too costly to concatenate in real-time in the
        // Viewer (see <https://github.com/rerun-io/rerun/issues/7222>).
        chunk_max_bytes: 12 * 8 * 4096,

        // Empirical testing shows that 4096 is the threshold after which we really start to get
        // dimishing returns space and compute wise.
        chunk_max_rows: 4096,

        chunk_max_rows_if_unsorted: 1024,
    };

    /// [`Self::DEFAULT`], but with compaction entirely disabled.
    pub const COMPACTION_DISABLED: Self = Self {
        chunk_max_bytes: 0,
        chunk_max_rows: 0,
        chunk_max_rows_if_unsorted: 0,
        ..Self::DEFAULT
    };

    /// [`Self::DEFAULT`], but with changelog disabled.
    pub const CHANGELOG_DISABLED: Self = Self {
        enable_changelog: false,
        ..Self::DEFAULT
    };

    /// All features disabled.
    pub const ALL_DISABLED: Self = Self {
        enable_changelog: false,
        chunk_max_bytes: 0,
        chunk_max_rows: 0,
        chunk_max_rows_if_unsorted: 0,
    };

    /// Environment variable to configure [`Self::enable_changelog`].
    pub const ENV_STORE_ENABLE_CHANGELOG: &'static str = "RERUN_STORE_ENABLE_CHANGELOG";

    /// Environment variable to configure [`Self::chunk_max_bytes`].
    pub const ENV_CHUNK_MAX_BYTES: &'static str = "RERUN_CHUNK_MAX_BYTES";

    /// Environment variable to configure [`Self::chunk_max_rows`].
    pub const ENV_CHUNK_MAX_ROWS: &'static str = "RERUN_CHUNK_MAX_ROWS";

    /// Environment variable to configure [`Self::chunk_max_rows_if_unsorted`].
    //
    // NOTE: Shared with the same env-var on the batcher side, for consistency.
    pub const ENV_CHUNK_MAX_ROWS_IF_UNSORTED: &'static str = "RERUN_CHUNK_MAX_ROWS_IF_UNSORTED";

    /// Creates a new `ChunkStoreConfig` using the default values, optionally overridden
    /// through the environment.
    ///
    /// See [`Self::apply_env`].
    #[inline]
    pub fn from_env() -> ChunkStoreResult<Self> {
        Self::default().apply_env()
    }

    /// Returns a copy of `self`, overriding existing fields with values from the environment if
    /// they are present.
    ///
    /// See [`Self::ENV_STORE_ENABLE_CHANGELOG`], [`Self::ENV_CHUNK_MAX_BYTES`], [`Self::ENV_CHUNK_MAX_ROWS`]
    /// and [`Self::ENV_CHUNK_MAX_ROWS_IF_UNSORTED`].
    pub fn apply_env(&self) -> ChunkStoreResult<Self> {
        let mut new = self.clone();

        if let Ok(s) = std::env::var(Self::ENV_STORE_ENABLE_CHANGELOG) {
            new.enable_changelog = s.parse().map_err(|err| ChunkStoreError::ParseConfig {
                name: Self::ENV_STORE_ENABLE_CHANGELOG,
                value: s.clone(),
                err: Box::new(err),
            })?;
        }

        if let Ok(s) = std::env::var(Self::ENV_CHUNK_MAX_BYTES) {
            new.chunk_max_bytes = s.parse().map_err(|err| ChunkStoreError::ParseConfig {
                name: Self::ENV_CHUNK_MAX_BYTES,
                value: s.clone(),
                err: Box::new(err),
            })?;
        }

        if let Ok(s) = std::env::var(Self::ENV_CHUNK_MAX_ROWS) {
            new.chunk_max_rows = s.parse().map_err(|err| ChunkStoreError::ParseConfig {
                name: Self::ENV_CHUNK_MAX_ROWS,
                value: s.clone(),
                err: Box::new(err),
            })?;
        }

        if let Ok(s) = std::env::var(Self::ENV_CHUNK_MAX_ROWS_IF_UNSORTED) {
            new.chunk_max_rows_if_unsorted =
                s.parse().map_err(|err| ChunkStoreError::ParseConfig {
                    name: Self::ENV_CHUNK_MAX_ROWS_IF_UNSORTED,
                    value: s.clone(),
                    err: Box::new(err),
                })?;
        }

        Ok(new)
    }
}

#[test]
fn chunk_store_config() {
    // Detect breaking changes in our environment variables.

    // SAFETY: it's a test
    #[expect(unsafe_code)]
    unsafe {
        std::env::set_var("RERUN_STORE_ENABLE_CHANGELOG", "false");
        std::env::set_var("RERUN_CHUNK_MAX_BYTES", "42");
        std::env::set_var("RERUN_CHUNK_MAX_ROWS", "666");
        std::env::set_var("RERUN_CHUNK_MAX_ROWS_IF_UNSORTED", "999");
    };

    let config = ChunkStoreConfig::from_env().unwrap();

    let expected = ChunkStoreConfig {
        enable_changelog: false,
        chunk_max_bytes: 42,
        chunk_max_rows: 666,
        chunk_max_rows_if_unsorted: 999,
    };

    assert_eq!(expected, config);
}

// ---

pub type ChunkIdSet = BTreeSet<ChunkId>;

#[derive(Debug, Default, Clone, re_byte_size::SizeBytes)]
pub struct ChunkIdSetPerTime {
    /// Keeps track of the longest interval being currently stored in the two maps below.
    ///
    /// This bounds the linear walk for overlapping chunks: backwards through [`Self::per_start_time`]
    /// for latest-at queries, forwards through [`Self::per_end_time`] for earliest-at queries.
    ///
    /// This is purely additive: this value is never decremented for any reason, whether it's GC,
    /// chunk splitting, or whatever else.
    ///
    /// See the `PointQuery` implementations in `query.rs` for more details.
    pub(crate) max_interval_length: u64,

    /// *Both physical & virtual* [`ChunkId`]s organized by their _most specific_ start time.
    ///
    /// What "most specific" means depends on the context in which the [`ChunkIdSetPerTime`]
    /// was instantiated, e.g.:
    /// * For an `(entity, timeline, component)` index, that would be the first timestamp at which this
    ///   [`Chunk`] contains data for this particular component on this particular timeline (see
    ///   [`Chunk::time_range_per_component`]).
    /// * For an `(entity, timeline)` index, that would be the first timestamp at which this [`Chunk`]
    ///   contains data for any component on this particular timeline (see [`re_chunk::TimeColumn::time_range`]).
    ///
    /// This index includes virtual/offloaded chunks, so [shallow garbage collection](ChunkStore::remove_chunks_shallow) may retain such ids.
    /// [Deep removal](ChunkStore::remove_chunks_deep), however, does remove ids from this map and drops empty entries.
    pub(crate) per_start_time: BTreeMap<TimeInt, ChunkIdSet>,

    /// *Both physical & virtual* [`ChunkId`]s organized by their _most specific_ end time.
    ///
    /// What "most specific" means depends on the context in which the [`ChunkIdSetPerTime`]
    /// was instantiated, e.g.:
    /// * For an `(entity, timeline, component)` index, that would be the last timestamp at which this
    ///   [`Chunk`] contains data for this particular component on this particular timeline (see
    ///   [`Chunk::time_range_per_component`]).
    /// * For an `(entity, timeline)` index, that would be the last timestamp at which this [`Chunk`]
    ///   contains data for any component on this particular timeline (see [`re_chunk::TimeColumn::time_range`]).
    ///
    /// This index includes virtual/offloaded chunks, so [shallow garbage collection](ChunkStore::remove_chunks_shallow) may retain such ids.
    /// [Deep removal](ChunkStore::remove_chunks_deep), however, does remove ids from this map and drops empty entries.
    pub(crate) per_end_time: BTreeMap<TimeInt, ChunkIdSet>,
}

pub type ChunkIdSetPerTimePerComponent = IntMap<ComponentIdentifier, ChunkIdSetPerTime>;

pub type ChunkIdSetPerTimePerComponentPerTimeline =
    IntMap<TimelineName, ChunkIdSetPerTimePerComponent>;

pub type ChunkIdSetPerTimePerComponentPerTimelinePerEntity =
    IntMap<EntityPath, ChunkIdSetPerTimePerComponentPerTimeline>;

pub type ChunkIdPerComponent = IntMap<ComponentIdentifier, ChunkId>;

pub type ChunkIdPerComponentPerEntity = IntMap<EntityPath, ChunkIdPerComponent>;

pub type ChunkIdSetPerTimePerTimeline = IntMap<TimelineName, ChunkIdSetPerTime>;

pub type ChunkIdSetPerTimePerTimelinePerEntity = IntMap<EntityPath, ChunkIdSetPerTimePerTimeline>;

// ---

#[derive(Debug, Clone)]
pub struct ColumnMetadata {
    /// Whether this column represents static data.
    pub is_static: bool,

    /// Whether this column represents a `Clear`-related component.
    ///
    /// `Clear`: [`re_types_core::archetypes::Clear`]
    pub is_tombstone: bool,

    /// Whether this column contains either no data or only contains null and/or empty values (`[]`).
    pub is_semantically_empty: bool,
}

/// Internal state that needs to be maintained in order to compute [`ColumnMetadata`].
#[derive(Debug, Clone, re_byte_size::SizeBytes)]
pub struct ColumnMetadataState {
    /// Whether this column contains either no data or only contains null and/or empty values (`[]`).
    ///
    /// This is purely additive: once false, it will always be false. Even in case of garbage
    /// collection.
    pub is_semantically_empty: bool,

    /// Whether this column has ever been written as static data.
    ///
    /// Starts as `false` and flips to `true` once static data is observed. Never goes back.
    pub is_static: bool,
}

/// Incremented on each edit.
///
/// Both counters only ever increase, so comparing two generations of the same store
/// tells you which one was taken first.
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, re_byte_size::SizeBytes,
)]
pub struct ChunkStoreGeneration {
    /// Monotonically increasing ID for insertions.
    pub(crate) insert_id: u64,

    /// Monotonically increasing ID for GCs.
    pub(crate) gc_id: u64,
}

/// A ref-counted, inner-mutable handle to a [`ChunkStore`].
///
/// Cheap to clone.
///
/// It is possible to grab the lock behind this handle while _maintaining a static lifetime_, see:
/// * [`ChunkStoreHandle::read_arc`]
/// * [`ChunkStoreHandle::write_arc`]
#[derive(Clone)]
pub struct ChunkStoreHandle(Arc<parking_lot::RwLock<ChunkStore>>);

/// Weak reference to a [`ChunkStore`]. Call [`upgrade`](Self::upgrade) to obtain a
/// [`ChunkStoreHandle`]; returns `None` if all strong references have been dropped.
pub struct ChunkStoreHandleWeak(std::sync::Weak<parking_lot::RwLock<ChunkStore>>);

impl ChunkStoreHandleWeak {
    pub fn upgrade(&self) -> Option<ChunkStoreHandle> {
        self.0.upgrade().map(ChunkStoreHandle)
    }
}

impl std::fmt::Display for ChunkStoreHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{}", self.0.read()))
    }
}

impl ChunkStoreHandle {
    #[inline]
    pub fn new(store: ChunkStore) -> Self {
        Self(Arc::new(parking_lot::RwLock::new(store)))
    }

    #[inline]
    pub fn into_inner(self) -> Arc<parking_lot::RwLock<ChunkStore>> {
        self.0
    }

    pub fn downgrade(&self) -> ChunkStoreHandleWeak {
        ChunkStoreHandleWeak(Arc::downgrade(&self.0))
    }
}

impl ChunkStoreHandle {
    #[inline]
    pub fn read(&self) -> parking_lot::RwLockReadGuard<'_, ChunkStore> {
        self.0.read_recursive()
    }

    #[inline]
    pub fn try_read(&self) -> Option<parking_lot::RwLockReadGuard<'_, ChunkStore>> {
        self.0.try_read_recursive()
    }

    #[inline]
    pub fn write(&self) -> parking_lot::RwLockWriteGuard<'_, ChunkStore> {
        self.0.write()
    }

    #[inline]
    pub fn try_write(&self) -> Option<parking_lot::RwLockWriteGuard<'_, ChunkStore>> {
        self.0.try_write()
    }

    #[inline]
    pub fn read_arc(&self) -> parking_lot::ArcRwLockReadGuard<parking_lot::RawRwLock, ChunkStore> {
        parking_lot::RwLock::read_arc_recursive(&self.0)
    }

    #[inline]
    pub fn try_read_arc(
        &self,
    ) -> Option<parking_lot::ArcRwLockReadGuard<parking_lot::RawRwLock, ChunkStore>> {
        parking_lot::RwLock::try_read_recursive_arc(&self.0)
    }

    #[inline]
    pub fn write_arc(
        &self,
    ) -> parking_lot::ArcRwLockWriteGuard<parking_lot::RawRwLock, ChunkStore> {
        parking_lot::RwLock::write_arc(&self.0)
    }

    #[inline]
    pub fn try_write_arc(
        &self,
    ) -> Option<parking_lot::ArcRwLockWriteGuard<parking_lot::RawRwLock, ChunkStore>> {
        parking_lot::RwLock::try_write_arc(&self.0)
    }
}

/// This keeps track of all missing virtual [`ChunkId`]s and all
/// used physical [`ChunkId`]s.
#[derive(Clone, Debug, Default, re_byte_size::SizeBytes)]
pub struct QueriedChunkIdTracker {
    /// Used physical chunks.
    pub used_physical: HashSet<ChunkId>,

    /// Used physical chunks, but we shouldn't indicate their entity/components as used.
    pub transient_used_physical: HashSet<ChunkId>,

    /// Missing virtual chunks.
    ///
    /// Chunks are considered missing when they are required to compute the results of a query, but cannot be
    /// found in local memory. This set is automatically populated anytime that happens.
    ///
    /// Note, these are NOT necessarily _root_ chunks.
    /// Use [`ChunkStore::find_root_chunks`] to get those.
    ///
    /// Chunks could've become loaded since the tracker was last cleared, so we track the `ChunkStoreGeneration`
    /// it was reported missing at.
    //
    // TODO(cmc): Once lineage tracking is in place, make sure that this only reports missing
    // chunks using their root-level IDs, so downstream consumers don't have to redundantly build
    // their own tracking. And document it so.
    pub missing_virtual: HashMap<ChunkId, ChunkStoreGeneration>,

    /// Chunks that are reported as missing, but we shouldn't indicate their entity/componetns as used.
    pub transient_missing_virtual: HashSet<ChunkId>,

    /// Chunks that aren't necessarily missing, but are expected to be needed soon.
    pub indicated_virtual: HashSet<ChunkId>,
}

impl QueriedChunkIdTracker {
    pub fn shrink_to_fit(&mut self) {
        let Self {
            used_physical,
            transient_used_physical,
            missing_virtual,
            transient_missing_virtual,
            indicated_virtual,
        } = self;

        used_physical.shrink_to_fit();
        transient_used_physical.shrink_to_fit();
        missing_virtual.shrink_to_fit();
        transient_missing_virtual.shrink_to_fit();
        indicated_virtual.shrink_to_fit();
    }
}

/// A complete chunk store: covers all timelines, all entities, everything.
///
/// The chunk store _always_ works at the chunk level, whether it is for write & read queries or
/// garbage collection. It is completely oblivious to individual rows.
///
/// Use the `Display` implementation for a detailed view of the internals.
#[derive(Debug)]
pub struct ChunkStore {
    pub(crate) id: StoreId,

    /// The configuration of the chunk store (e.g. compaction settings).
    pub(crate) config: ChunkStoreConfig,

    /// Incrementally maintained store schema.
    ///
    /// Contains all column descriptors and per-entity component sets.
    /// Purely additive: never affected by garbage collection.
    pub(crate) schema: crate::StoreSchema,

    /// All the *physical* chunks currently loaded in the store, mapped by their respective IDs.
    ///
    /// Physical chunks are chunks that are actively loaded into the store's volatile memory.
    ///
    /// During garbage collection, physical chunks are offloaded from memory and become virtual
    /// chunks instead. At the same time, their IDs are removed from this set, which is how we
    /// distinguish virtual from physical chunks.
    ///
    /// Virtual chunks are still indexed by the store, but querying for them will not yield any data,
    /// just hints that some data is missing and must first be re-inserted by the caller.
    pub(crate) physical_chunks_per_chunk_id: BTreeMap<ChunkId, Arc<Chunk>>,

    /// All *physical* [`ChunkId`]s currently in the store, ordered by the smallest [`RowId`] in
    /// each of them.
    ///
    /// This is effectively all chunks in global data order. Used for garbage collection.
    ///
    /// During garbage collection, physical chunks are offloaded from memory and become virtual
    /// chunks instead. At the same time, their IDs are removed from this set, which is how we
    /// distinguish virtual from physical chunks.
    ///
    /// Keyed on `(min RowId, ChunkId)` so that multiple chunks can share a min `RowId`.
    pub(crate) physical_chunk_ids_per_min_row_id: BTreeSet<(RowId, ChunkId)>,

    /// Keeps track of where each individual chunks, both virtual & physical, came from.
    ///
    /// Due to compaction, a chunk's lineage often forms a tree rather than a straight line.
    /// The lineage tree always ends in one of two ways:
    /// * A reference to volatile memory, from which the chunk came from, and that cannot ever be
    ///   reached again.
    /// * A reference to an RRD manifest, from which the chunk was virtually loaded from, and where
    ///   it can still be reached, provided that the associated Redap server still exists.
    ///
    /// For non-manifest chunk lineages this is internally ref counted, and lineages are dropped
    /// when no physical chunk, or other lineage is referencing it.
    pub(crate) chunks_lineage: HashMap<ChunkId, TrackedDirectChunkLineage>,

    /// Anytime a chunk gets split during insertion, this is recorded here.
    ///
    /// The key is the ID of the source chunk, before splitting, which never made it into the store.
    /// The values are the IDs of the resulting split chunks, which were actually inserted.
    ///
    /// Splitting cannot be recursive, and therefore there is never any requirement to traverse
    /// this datastructure recursively.
    ///
    /// So why is this useful? We use this data on the write path in order to detect when a chunk that
    /// was previously inserted, and split into smaller chunks, is being inserted *again*, e.g. because
    /// it had been offloaded due to memory pressure and is now making a comeback.
    /// What might happen in these sort of scenarios, is that some of the resulting splits were
    /// garbage collected away, but not all of them, and now we end up with tiny overlaps all over
    /// the store which, while they don't impact semantics in any way, are annoying for at least 2 reasons:
    /// * performance of the query engine
    /// * hard to reason about for downstream consumers building secondary datastructures (e.g. video cache)
    ///
    /// `HashMap<OriginalChunkId, SplitChunkIds>`
    pub(crate) dangling_splits: HashMap<ChunkId, Vec<ChunkId>>,

    /// All chunks that were split on-ingestion.
    ///
    /// This is like [`Self::dangling_splits`], but is only ever added to.
    ///
    /// This is only used for sanity checks.
    pub(crate) split_on_ingest: HashSet<ChunkId>,

    /// Anytime a chunk gets compacted with another during insertion, this is recorded here.
    ///
    /// The key can be either one of two things:
    /// * The ID of an already stored physical chunk, that was elected for compaction.
    /// * The ID of the chunk being inserted, before compaction, which never made it into the store.
    ///
    /// The value is the ID of the resulting compacted chunk, which was actually inserted.
    ///
    /// Compaction is a recursive process: you should probably traverse this datastructure *recursively*.
    ///
    /// So why is this useful? We use this data on the write path in order to detect when a chunk that
    /// was previously inserted, and (potentially recursively) compacted with another chunk, is being
    /// inserted *again*, e.g. because it had been offloaded due to memory pressure and is now making a comeback.
    /// When that happens, the data for that chunk would effectively be duplicated across the chunk and
    /// the pre-existing compacted data.
    /// While that doesn't impact semantics in any way, it's still annoying for at least 2 reasons:
    /// * performance of the query engine
    /// * hard to reason about for downstream consumers building secondary datastructures (e.g. video cache)
    ///
    /// This is garbage collected together with `chunks_lineage`.
    ///
    /// `HashMap<OriginalChunkId, CompactedChunkId>`
    pub(crate) leaky_compactions: HashMap<ChunkId, ChunkId>,

    /// All *physical & virtual* temporal [`ChunkId`]s for all entities on all timelines, further
    /// indexed by [`ComponentIdentifier`].
    ///
    /// This index is purely additive: it is never affected by garbage collection in any way.
    /// This implies that the chunk IDs present in this set might be either physical/loaded or
    /// virtual/offloaded.
    /// When leveraging this index, make sure you understand whether you expect loaded chunks,
    /// unloaded chunks, or both. Leverage [`Self::physical_chunks_per_chunk_id`] to know which is which.
    ///
    /// See also:
    /// * [`Self::temporal_chunk_ids_per_entity`].
    /// * [`Self::static_chunk_ids_per_entity`].
    pub(crate) temporal_chunk_ids_per_entity_per_component:
        ChunkIdSetPerTimePerComponentPerTimelinePerEntity,

    /// All *physical & virtual* temporal [`ChunkId`]s for all entities on all timelines, without the
    /// [`re_types_core::ComponentType`] index.
    ///
    /// This index is purely additive: it is never affected by garbage collection in any way.
    /// This implies that the chunk IDs present in this set might be either physical/loaded or
    /// virtual/offloaded.
    /// When leveraging this index, make sure you understand whether you expect loaded chunks,
    /// unloaded chunks, or both. Leverage [`Self::physical_chunks_per_chunk_id`] to know which is which.
    ///
    /// See also:
    /// * [`Self::temporal_chunk_ids_per_entity_per_component`].
    /// * [`Self::static_chunk_ids_per_entity`].
    pub(crate) temporal_chunk_ids_per_entity: ChunkIdSetPerTimePerTimelinePerEntity,

    /// Accumulated size statitistics for all *physical* temporal [`Chunk`]s currently present in the store.
    ///
    /// This is too costly to be computed from scratch every frame, and therefore materialized here.
    ///
    /// *This exclusively covers physical/loaded chunks*. During GC, these statistics are decremented
    /// as you'd expect.
    pub(crate) temporal_physical_chunks_stats: ChunkStoreChunkStats,

    /// Static data. Never garbage collected.
    ///
    /// Static data unconditionally shadows temporal data at query time.
    ///
    /// Existing temporal will not be removed. Events won't be fired.
    pub(crate) static_chunk_ids_per_entity: ChunkIdPerComponentPerEntity,

    /// How many static events are not in the most recent static chunk of their component anymore.
    ///
    /// Except for transforms, that data is dropped from the store (see `preserves_static_transforms`).
    pub(crate) num_superseded_static_events_per_entity:
        IntMap<EntityPath, IntMap<ComponentIdentifier, u64>>,

    /// Accumulated size statitistics for all *physical* static [`Chunk`]s currently present in the store.
    ///
    /// This is too costly to be computed from scratch every frame, and is therefore materialized here.
    pub(crate) static_chunks_stats: ChunkStoreChunkStats,

    /// Calling [`ChunkStore::take_tracked_chunk_ids`] will atomically return the contents of this
    /// struct as well as clearing it.
    pub(crate) queried_chunk_id_tracker: RwLock<QueriedChunkIdTracker>,

    /// Incremented on each insertion and each GC.
    pub(crate) generation: ChunkStoreGeneration,

    /// Monotonically increasing ID for store events.
    pub(crate) event_id: AtomicU64,
}

impl Drop for ChunkStore {
    fn drop(&mut self) {
        // First and foremost, notify per-store subscribers that an entire store was just dropped,
        // and therefore they can just drop entire chunks of their own state.
        Self::drop_per_store_subscribers(&self.id());

        if self.config.enable_changelog {
            // Then, if the changelog is enabled, trigger a full GC: this will notify all remaining
            // subscribers of all the chunks that were dropped by dropping the store itself.
            _ = self.gc(&crate::GarbageCollectionOptions::gc_everything());
        }
    }
}

impl Clone for ChunkStore {
    #[inline]
    fn clone(&self) -> Self {
        re_tracing::profile_function!();
        Self {
            id: self.id.clone(),
            config: self.config.clone(),
            schema: self.schema.clone(),
            physical_chunks_per_chunk_id: self.physical_chunks_per_chunk_id.clone(),
            chunks_lineage: self.chunks_lineage.clone(),
            dangling_splits: self.dangling_splits.clone(),
            split_on_ingest: self.split_on_ingest.clone(),
            leaky_compactions: self.leaky_compactions.clone(),
            physical_chunk_ids_per_min_row_id: self.physical_chunk_ids_per_min_row_id.clone(),
            temporal_chunk_ids_per_entity_per_component: self
                .temporal_chunk_ids_per_entity_per_component
                .clone(),
            temporal_chunk_ids_per_entity: self.temporal_chunk_ids_per_entity.clone(),
            temporal_physical_chunks_stats: self.temporal_physical_chunks_stats,
            static_chunk_ids_per_entity: self.static_chunk_ids_per_entity.clone(),
            num_superseded_static_events_per_entity: self
                .num_superseded_static_events_per_entity
                .clone(),
            static_chunks_stats: self.static_chunks_stats,
            queried_chunk_id_tracker: Default::default(),
            generation: Default::default(),
            event_id: Default::default(),
        }
    }
}

impl std::fmt::Display for ChunkStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            id,
            config,
            schema: _,
            physical_chunks_per_chunk_id,
            physical_chunk_ids_per_min_row_id: chunk_ids_per_min_row_id,
            chunks_lineage,
            dangling_splits: _,
            split_on_ingest: _,
            leaky_compactions: _,
            temporal_chunk_ids_per_entity_per_component: _,
            temporal_chunk_ids_per_entity: _,
            temporal_physical_chunks_stats,
            static_chunk_ids_per_entity: _,
            num_superseded_static_events_per_entity: _,
            static_chunks_stats,
            queried_chunk_id_tracker: _,
            generation: _,
            event_id: _,
        } = self;

        f.write_str("ChunkStore {\n")?;

        f.write_str(&indent::indent_all_by(4, format!("id: {id:?}\n")))?;
        f.write_str(&indent::indent_all_by(4, format!("config: {config:?}\n")))?;

        f.write_str(&indent::indent_all_by(4, "stats: {\n"))?;
        f.write_str(&indent::indent_all_by(
            8,
            format!("{}", *static_chunks_stats + *temporal_physical_chunks_stats),
        ))?;
        f.write_str(&indent::indent_all_by(4, "}\n"))?;

        f.write_str(&indent::indent_all_by(4, "physical chunks: [\n"))?;
        for (_, chunk_id) in chunk_ids_per_min_row_id {
            if let Some(chunk) = physical_chunks_per_chunk_id.get(chunk_id) {
                f.write_str(&indent::indent_all_by(
                    8,
                    format!("{}\n", self.format_lineage(chunk_id)),
                ))?;

                if let Some(width) = f.width() {
                    let chunk_width = width.saturating_sub(8);
                    f.write_str(&indent::indent_all_by(8, format!("{chunk:chunk_width$}\n")))?;
                } else {
                    f.write_str(&indent::indent_all_by(8, format!("{chunk}\n")))?;
                }
            } else {
                f.write_str(&indent::indent_all_by(8, "<not_found>\n"))?;
            }
        }
        f.write_str(&indent::indent_all_by(4, "]\n"))?;

        f.write_str(&indent::indent_all_by(4, "virtual chunks: [\n"))?;
        for chunk_id in chunks_lineage.keys().sorted() {
            if physical_chunks_per_chunk_id.contains_key(chunk_id) {
                continue;
            }

            f.write_str(&indent::indent_all_by(
                8,
                format!("{}\n", self.format_lineage(chunk_id)),
            ))?;
        }
        f.write_str(&indent::indent_all_by(4, "]\n"))?;

        f.write_str("}")?;

        Ok(())
    }
}

// ---

impl ChunkStore {
    /// Instantiate a new empty `ChunkStore` with the given [`ChunkStoreConfig`].
    ///
    /// See also:
    /// * [`ChunkStore::new`]
    /// * [`ChunkStore::from_rrd_reader`]
    #[inline]
    pub fn new(id: StoreId, config: ChunkStoreConfig) -> Self {
        Self {
            id,
            config,
            schema: Default::default(),
            physical_chunk_ids_per_min_row_id: Default::default(),
            chunks_lineage: Default::default(),
            dangling_splits: Default::default(),
            split_on_ingest: Default::default(),
            leaky_compactions: Default::default(),
            physical_chunks_per_chunk_id: Default::default(),
            temporal_chunk_ids_per_entity_per_component: Default::default(),
            temporal_chunk_ids_per_entity: Default::default(),
            temporal_physical_chunks_stats: Default::default(),
            static_chunk_ids_per_entity: Default::default(),
            num_superseded_static_events_per_entity: Default::default(),
            static_chunks_stats: Default::default(),
            queried_chunk_id_tracker: Default::default(),
            generation: Default::default(),
            event_id: AtomicU64::new(0),
        }
    }

    /// Instantiate a new empty `ChunkStore` with the given [`ChunkStoreConfig`].
    ///
    /// Pre-wraps the result in a [`ChunkStoreHandle`].
    ///
    /// See also:
    /// * [`ChunkStore::new`]
    #[inline]
    pub fn new_handle(id: StoreId, config: ChunkStoreConfig) -> ChunkStoreHandle {
        ChunkStoreHandle::new(Self::new(id, config))
    }

    #[inline]
    pub fn id(&self) -> StoreId {
        self.id.clone()
    }

    /// Return the current [`ChunkStoreGeneration`]. This can be used to determine whether the
    /// database has been modified since the last time it was queried.
    #[inline]
    pub fn generation(&self) -> ChunkStoreGeneration {
        self.generation
    }

    /// See [`ChunkStoreConfig`] for more information about configuration.
    #[inline]
    pub fn config(&self) -> &ChunkStoreConfig {
        &self.config
    }

    /// The hierarchical tree of all entities registered in the store.
    #[inline]
    pub fn entity_tree(&self) -> &crate::EntityTree {
        self.schema.entity_tree()
    }

    /// Prunes leaf entities from the entity tree that have no indexed data.
    ///
    /// Called after store deletions to keep the tree in sync with actual data.
    fn prune_entity_tree(&mut self) {
        let static_ids = &self.static_chunk_ids_per_entity;
        let temporal_ids = &self.temporal_chunk_ids_per_entity;
        self.schema.prune_entity_tree(&|path| {
            static_ids.contains_key(path) || temporal_ids.contains_key(path)
        });
    }

    /// Converts diffs into store events, prunes the entity tree if there are deletions,
    /// and notifies subscribers.
    pub(crate) fn finalize_events(
        &mut self,
        diffs: impl IntoIterator<Item = crate::ChunkStoreDiff>,
    ) -> Vec<crate::ChunkStoreEvent> {
        let mut events: Vec<_> = diffs
            .into_iter()
            .map(|diff| crate::ChunkStoreEvent {
                store_id: self.id.clone(),
                store_generation: self.generation(),
                event_id: self
                    .event_id
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                diff,
            })
            .collect();

        let new_columns = self.schema.on_events(&events);

        if !new_columns.is_empty() {
            events.push(crate::ChunkStoreEvent {
                store_id: self.id.clone(),
                store_generation: self.generation(),
                event_id: self
                    .event_id
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                diff: crate::ChunkStoreDiff::SchemaAddition(crate::ChunkStoreDiffSchemaAddition {
                    new_columns,
                }),
            });
        }

        if events.iter().any(|e| e.is_deletion()) {
            self.prune_entity_tree();
        }

        if self.config.enable_changelog {
            Self::on_events(&events);
        }

        events
    }

    /// Iterate over all *physical* chunks in the store, in ascending [`ChunkId`] order.
    #[inline]
    pub fn iter_physical_chunks(&self) -> impl Iterator<Item = &Arc<Chunk>> + '_ {
        self.physical_chunks_per_chunk_id.values()
    }

    /// Get a *physical* chunk based on its ID.
    #[inline]
    pub fn physical_chunk(&self, physical_chunk_id: &ChunkId) -> Option<&Arc<Chunk>> {
        self.physical_chunks_per_chunk_id.get(physical_chunk_id)
    }

    /// Get a *physical* chunk based on its ID and track the chunk as either
    /// used or missing, to signal that it should be kept or fetched.
    ///
    /// If the given chunk isn't physical `None` is returned and the ID is reported
    /// missing.
    #[track_caller]
    pub fn use_chunk_or_report_missing(&self, id: &ChunkId) -> Option<&Arc<Chunk>> {
        let chunk = self.physical_chunk(id);

        if chunk.is_some() {
            self.report_used_physical_chunk_id(*id);
        } else {
            self.report_missing_virtual_chunk_id(*id);
        }

        chunk
    }

    /// Get a *physical* chunk based on its ID and track the chunk as either
    /// used or missing, to signal that it should be kept or fetched.
    ///
    /// If the given chunk isn't physical `None` is returned and the ID is reported
    /// missing.
    ///
    /// Unlike [`ChunkStore::use_chunk_or_report_missing`], this does not signal
    /// that similar chunks should also be downloaded.
    #[track_caller]
    pub fn use_transient_chunk_or_report_missing(&self, id: &ChunkId) -> Option<&Arc<Chunk>> {
        let chunk = self.physical_chunk(id);

        if chunk.is_some() {
            self.report_transient_used_physical_chunk_id(*id);
        } else {
            self.report_transient_missing_virtual_chunk_id(*id);
        }

        chunk
    }

    /// Get a *physical* chunk based on its ID and track the chunk as either
    /// used or indicated, to signal that it should be kept or fetched.
    ///
    /// If the given chunk isn't physical `None` is returned and the ID is reported
    /// as possibly needed in the future.
    ///
    /// Unlike [`ChunkStore::use_chunk_or_report_missing`], this does make missing chunks
    /// required.
    #[track_caller]
    pub fn use_chunk_or_indicate(&self, id: &ChunkId) -> Option<&Arc<Chunk>> {
        let chunk = self.physical_chunk(id);

        if chunk.is_some() {
            self.report_used_physical_chunk_id(*id);
        } else {
            self.indicate_virtual_chunk_id(*id);
        }

        chunk
    }

    /// Get the number of *physical* chunks in the store.
    #[inline]
    pub fn num_physical_chunks(&self) -> usize {
        self.physical_chunks_per_chunk_id.len()
    }

    /// The incrementally maintained store schema.
    ///
    /// Contains all column descriptors, per-entity component sets,
    /// timeline types, and per-column metadata.
    #[inline]
    pub fn schema(&self) -> &crate::StoreSchema {
        &self.schema
    }

    /// All the currently loaded chunks
    pub fn physical_chunks(&self) -> impl Iterator<Item = &Arc<Chunk>> + '_ {
        self.physical_chunks_per_chunk_id.values()
    }

    /// Lookup the [`ColumnMetadata`] for a specific [`EntityPath`] and [`re_types_core::Component`].
    pub fn lookup_column_metadata(
        &self,
        entity_path: &EntityPath,
        component: ComponentIdentifier,
    ) -> Option<ColumnMetadata> {
        let ColumnMetadataState {
            is_semantically_empty,
            is_static: _,
        } = self
            .schema
            .lookup_column_metadata_state(entity_path, component)?;

        let is_static = self
            .static_chunk_ids_per_entity
            .get(entity_path)
            .is_some_and(|per_component| per_component.get(&component).is_some());

        use re_types_core::Archetype as _;
        let is_tombstone = re_types_core::archetypes::Clear::all_components()
            .iter()
            .any(|descr| descr.component == component);

        Some(ColumnMetadata {
            is_static,
            is_tombstone,
            is_semantically_empty: *is_semantically_empty,
        })
    }

    /// Returns and iterator over [`ChunkId`]s that were detected as
    /// used or missing since the last time since method was called.
    ///
    /// Chunks are considered missing when they are required to compute the results of a query, but cannot be
    /// found in local memory.
    ///
    /// Calling this method is destructive: the internal set is cleared on every call, and will grow back as
    /// new queries are run.
    /// Callers are expected to call this once per frame in order to know which chunks were missing during
    /// the previous frame.
    ///
    /// The returned [`ChunkId`]s can live anywhere within the lineage tree, and therefore might
    /// not be usable for downstream consumers that did not track even compaction/split-off events.
    /// Use [`Self::find_root_chunks`] to find the original chunks that those IDs descended from.
    pub fn take_tracked_chunk_ids(&self) -> QueriedChunkIdTracker {
        std::mem::take(&mut self.queried_chunk_id_tracker.write())
    }

    /// See [`Self::take_tracked_chunk_ids`] for more details.
    pub fn tracked_chunk_ids(&self) -> QueriedChunkIdTracker {
        self.queried_chunk_id_tracker.read().clone()
    }

    /// Signal that the chunk was used and should not be evicted by gc.
    pub fn report_used_physical_chunk_id(&self, chunk_id: ChunkId) {
        debug_assert!(self.physical_chunk(&chunk_id).is_some());

        self.queried_chunk_id_tracker
            .write()
            .used_physical
            .insert(chunk_id);
    }

    /// Signal that a chunk is missing and should be fetched when possible.
    #[track_caller]
    pub fn report_missing_virtual_chunk_id(&self, chunk_id: ChunkId) {
        debug_assert!(
            self.chunks_lineage.contains_key(&chunk_id),
            "A chunk was reported missing, with no known lineage: {chunk_id}"
        );

        let generation = self.generation();

        self.queried_chunk_id_tracker
            .write()
            .missing_virtual
            .insert(chunk_id, generation);
    }

    /// Signal that the chunk was used and should not be evicted by gc.
    ///
    /// Unlike [`ChunkStore::report_used_physical_chunk_id`], this does not signal
    /// that similar chunks should also be downloaded.
    pub fn report_transient_used_physical_chunk_id(&self, chunk_id: ChunkId) {
        debug_assert!(self.physical_chunk(&chunk_id).is_some());

        self.queried_chunk_id_tracker
            .write()
            .transient_used_physical
            .insert(chunk_id);
    }

    /// Signal that a chunk is missing and should be fetched when possible.
    ///
    /// Unlike [`ChunkStore::report_missing_virtual_chunk_id`], this does not signal
    /// that similar chunks should also be downloaded.
    #[track_caller]
    pub fn report_transient_missing_virtual_chunk_id(&self, chunk_id: ChunkId) {
        debug_assert!(
            self.chunks_lineage.contains_key(&chunk_id),
            "A chunk was reported missing, with no known lineage: {chunk_id}"
        );

        self.queried_chunk_id_tracker
            .write()
            .transient_missing_virtual
            .insert(chunk_id);
    }

    /// Signal that a chunk should be fetched when possible.
    ///
    /// Unlike [`ChunkStore::report_missing_virtual_chunk_id`], this does not
    /// make the missing chunk required.
    #[track_caller]
    pub fn indicate_virtual_chunk_id(&self, chunk_id: ChunkId) {
        debug_assert!(
            self.chunks_lineage.contains_key(&chunk_id),
            "A chunk was reported missing, with no known lineage: {chunk_id}"
        );

        self.queried_chunk_id_tracker
            .write()
            .indicated_virtual
            .insert(chunk_id);
    }

    /// How many missing chunk IDs are currently registered?
    ///
    /// See also [`ChunkStore::take_tracked_chunk_ids`].
    pub fn num_missing_chunk_ids(&self) -> usize {
        self.queried_chunk_id_tracker.read().missing_virtual.len()
    }
}

// ---

impl ChunkStore {
    /// Instantiate a new `ChunkStore` with the given [`ChunkStoreConfig`].
    ///
    /// The stores will be prefilled with the data from the given RRD reader.
    ///
    /// See also:
    /// * [`ChunkStore::new`]
    pub fn from_rrd_reader(
        store_config: &ChunkStoreConfig,
        reader: &mut dyn std::io::Read,
    ) -> anyhow::Result<BTreeMap<StoreId, Self>> {
        use anyhow::Context as _;

        let decoder = re_log_encoding::Decoder::decode_eager(std::io::BufReader::new(reader))
            .with_context(|| "couldn't decode RRD stream".to_owned())?;

        let mut stores = BTreeMap::new();
        for res in decoder {
            let msg = res.with_context(|| "couldn't decode message from RRD stream".to_owned())?;
            Self::insert_log_msg(store_config, &mut stores, msg)?;
        }

        Ok(stores)
    }

    /// Instantiate a new `ChunkStore` with the given [`ChunkStoreConfig`].
    ///
    /// The stores will be prefilled with the data from the given RRD reader.
    ///
    /// See also:
    /// * [`ChunkStore::new`]
    pub async fn from_rrd_reader_async(
        store_config: &ChunkStoreConfig,
        reader: &mut (dyn AsyncRead + Unpin + Send),
    ) -> anyhow::Result<BTreeMap<StoreId, Self>> {
        use anyhow::Context as _;

        let mut decoder =
            re_log_encoding::Decoder::decode_eager_async(futures::io::BufReader::new(reader))
                .await
                .with_context(|| "couldn't decode RRD stream".to_owned())?;

        let mut stores = BTreeMap::new();
        while let Some(res) = decoder.next().await {
            let msg = res.with_context(|| "couldn't decode message from RRD stream".to_owned())?;
            Self::insert_log_msg(store_config, &mut stores, msg)?;
        }

        Ok(stores)
    }

    /// Instantiate a new `ChunkStore` with the given [`ChunkStoreConfig`].
    ///
    /// The stores will be prefilled with the data in the given `log_msgs`.
    ///
    /// See also:
    /// * [`ChunkStore::new`]
    pub fn from_log_msgs(
        store_config: &ChunkStoreConfig,
        log_msgs: impl IntoIterator<Item = re_log_msg::LogMsg>,
    ) -> anyhow::Result<BTreeMap<StoreId, Self>> {
        re_tracing::profile_function!();

        let mut stores = BTreeMap::new();

        // TODO(cmc): offload the decoding to a background thread.
        for msg in log_msgs {
            Self::insert_log_msg(store_config, &mut stores, msg)?;
        }

        Ok(stores)
    }

    fn insert_log_msg(
        store_config: &ChunkStoreConfig,
        stores: &mut BTreeMap<StoreId, Self>,
        msg: re_log_msg::LogMsg,
    ) -> anyhow::Result<()> {
        use anyhow::Context as _;

        match msg {
            re_log_msg::LogMsg::SetStoreInfo(info) => {
                stores
                    .entry(info.info.store_id.clone())
                    .or_insert_with(|| Self::new(info.info.store_id.clone(), store_config.clone()));
            }

            re_log_msg::LogMsg::ArrowMsg(store_id, msg) => {
                let Some(store) = stores.get_mut(&store_id) else {
                    anyhow::bail!("unknown store ID: {store_id:?}");
                };

                let chunk = Chunk::from_arrow_msg(&msg)
                    .with_context(|| "couldn't decode chunk".to_owned())?;

                store
                    .insert_chunk(&Arc::new(chunk))
                    .with_context(|| "couldn't insert chunk".to_owned())?;
            }

            re_log_msg::LogMsg::BlueprintActivationCommand(_) => {}
        }

        Ok(())
    }

    /// Instantiate a new `ChunkStore` with the given [`ChunkStoreConfig`].
    ///
    /// Wraps the results in [`ChunkStoreHandle`]s.
    ///
    ///
    /// The stores will be prefilled with the data from the given RRD reader.
    ///
    /// See also:
    /// * [`ChunkStore::new_handle`]
    pub fn handle_from_rrd_reader(
        store_config: &ChunkStoreConfig,
        mut reader: impl std::io::Read,
    ) -> anyhow::Result<BTreeMap<StoreId, ChunkStoreHandle>> {
        Ok(Self::from_rrd_reader(store_config, &mut reader)?
            .into_iter()
            .map(|(store_id, store)| (store_id, ChunkStoreHandle::new(store)))
            .collect())
    }

    /// Instantiate new [`ChunkStoreHandle`]s with the given [`ChunkStoreConfig`].
    ///
    /// The stores will be prefilled with the data from the given RRD reader.
    ///
    /// See also:
    /// * [`ChunkStore::new_handle`]
    pub async fn handle_from_rrd_reader_async<R: AsyncRead + Unpin + Send>(
        store_config: &ChunkStoreConfig,
        mut reader: R,
    ) -> anyhow::Result<BTreeMap<StoreId, ChunkStoreHandle>> {
        Ok(Self::from_rrd_reader_async(store_config, &mut reader)
            .await?
            .into_iter()
            .map(|(store_id, store)| (store_id, ChunkStoreHandle::new(store)))
            .collect())
    }
}
