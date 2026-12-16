use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::time::Duration;

use web_time::Instant;

use ahash::{HashMap, HashSet};
use arrow::array::RecordBatch;
use itertools::chain;
use re_byte_size::SizeBytes as _;
use re_chunk::{Chunk, ChunkId, ComponentIdentifier, TimeInt, Timeline, TimelineName};
use re_chunk_index::RrdManifest;
use re_chunk_store::{ChunkStore, QueriedChunkIdTracker};
use re_int::SaturatingInto as _;
use re_log::debug_assert;
use re_log_types::{AbsoluteTimeRange, EntityPathHash, TimelinePoint};
use re_mutex::Mutex;

use crate::{
    chunk_requests::{ChunkRequests, RequestInfo},
    rrd_manifest_index::{LoadState, RootChunkInfo},
    sorted_range_map::{OverlapIterState, SortedRangeMap},
};

#[derive(Clone, Copy, Default, re_byte_size::SizeBytes)]
pub struct PrioritizationState {
    /// We're not allowed to have more things in-transit (on-wire)
    /// right now.
    pub transit_budget_filled: bool,

    /// We cannot fit the whole recording into memory.
    pub memory_budget_filled: bool,

    /// Some individual chunks exceed the total memory budget.
    pub some_chunks_too_big: bool,

    /// Are all required chunks fully loaded?
    ///
    /// `None` means we haven't run a fetch yet, so we don't know.
    /// `Some(true)` means no required chunk was found to be missing.
    /// `Some(false)` means at least one required chunk is missing or in transit.
    pub all_required_are_loaded: Option<bool>,
}

impl PrioritizationState {
    /// The whole recording fits in memory,
    /// and the full download of it has started.
    pub fn all_chunks_loaded_or_in_transit(&self) -> bool {
        !self.transit_budget_filled && !self.memory_budget_filled && !self.some_chunks_too_big
    }
}

/// Errors that can occur during prefetching.
#[derive(thiserror::Error, Debug)]
pub enum PrefetchError {
    #[error("No manifest available")]
    NoManifest,

    #[error("Unknown timeline: {0:?}")]
    UnknownTimeline(Timeline),

    #[error("Codec: {0}")]
    Codec(#[from] re_log_encoding::CodecError),

    #[error("Arrow: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
}

/// How to calculate which chunks to prefetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkPrefetchOptions {
    /// Only prefetch chunks up to (and including) this stage.
    ///
    /// Useful for debugging and for users who want to limit how aggressively
    /// we prefetch data ahead of what is strictly needed.
    pub max_fetch_stage: FetchStage,

    /// Batch together requests until we reach this size.
    pub max_on_wire_bytes_per_batch: u64,

    /// Maximum number of bytes in transit at once.
    pub max_bytes_on_wire_at_once: u64,
}

impl Default for ChunkPrefetchOptions {
    fn default() -> Self {
        Self {
            max_fetch_stage: FetchStage::default(),

            // Batch small chunks together.
            max_on_wire_bytes_per_batch: 256 * 1024,

            // A high value -> better theoretical bandwidth
            // Low value -> better responsiveness (e.g. when moving time cursor).
            // In practice, this is a limit on how many bytes we can download _every frame_.
            max_bytes_on_wire_at_once: 4 * 1024 * 1024,
        }
    }
}

/// Special chunks for which we need the entire history, not just the latest-at value.
///
/// Right now, this is only used for transform-related chunks.
#[derive(Clone, Default, re_byte_size::SizeBytes)]
struct HighPrioChunks {
    /// Sorted by time range min.
    temporal_chunks: BTreeMap<TimelineName, Vec<HighPrioChunk>>,
}

#[derive(Clone, re_byte_size::SizeBytes)]
struct HighPrioChunk {
    chunk_id: ChunkId,
    time_range: AbsoluteTimeRange,
}

#[derive(Default)]
struct CurrentBatch {
    row_indices: Vec<usize>,
    uncompressed_bytes: u64,
    on_wire_bytes: u64,
}

impl CurrentBatch {
    fn reset(&mut self) {
        let Self {
            row_indices,
            uncompressed_bytes,
            on_wire_bytes,
        } = self;
        row_indices.clear();
        *uncompressed_bytes = 0;
        *on_wire_bytes = 0;
    }
}

/// Helper struct responsible for batching requests and creating
/// promises for missing chunks.
pub(crate) struct ChunkRequestBatcher<'a> {
    manifest: &'a RrdManifest,
    chunk_byte_size_uncompressed: &'a [u64],
    chunk_byte_size: &'a [u64],
    max_on_wire_bytes_per_batch: u64,

    current_batch: CurrentBatch,

    // Output
    to_load: Vec<(RecordBatch, RequestInfo)>,
}

impl<'a> ChunkRequestBatcher<'a> {
    pub(crate) fn new(manifest: &'a RrdManifest, options: &ChunkPrefetchOptions) -> Self {
        Self {
            chunk_byte_size_uncompressed: manifest.col_chunk_byte_size_uncompressed(),
            chunk_byte_size: manifest.col_chunk_byte_size(),
            manifest,
            max_on_wire_bytes_per_batch: options.max_on_wire_bytes_per_batch,

            current_batch: Default::default(),

            to_load: Vec::new(),
        }
    }

    fn finish_batch(&mut self) -> Result<(), PrefetchError> {
        if self.current_batch.row_indices.is_empty() {
            return Ok(());
        }

        let row_indices: BTreeSet<usize> = self.current_batch.row_indices.iter().copied().collect();

        let col_chunk_ids: &[ChunkId] = self.manifest.col_chunk_ids();

        let mut root_chunk_ids = ahash::HashSet::default();
        for &row_idx in &row_indices {
            root_chunk_ids.insert(col_chunk_ids[row_idx]);
        }

        let rb = re_arrow_util::take_record_batch(
            self.manifest.chunk_fetcher_rb(),
            &std::mem::take(&mut self.current_batch.row_indices),
        )?;
        self.to_load.push((
            rb,
            RequestInfo {
                root_chunk_ids,
                row_indices,
                size_bytes_uncompressed: self.current_batch.uncompressed_bytes,
                size_bytes_on_wire: self.current_batch.on_wire_bytes,
            },
        ));
        self.current_batch.reset();
        Ok(())
    }

    /// Add a chunk to be fetched, and subtract its size from the on-wire budget.
    ///
    /// A chunk to fetch `alone` gets a request of its own.
    fn fetch(
        &mut self,
        chunk_row_idx: usize,
        alone: bool,
        budget: &mut RemainingByteBudget,
    ) -> Result<(), PrefetchError> {
        if alone {
            self.finish_batch()?;
        }

        let on_wire_byte_size = self.chunk_byte_size[chunk_row_idx];

        budget.remaining_bytes_on_wire = budget
            .remaining_bytes_on_wire
            .saturating_sub_unsigned(on_wire_byte_size);

        let uncompressed_chunk_size = self.chunk_byte_size_uncompressed[chunk_row_idx];

        self.current_batch.row_indices.push(chunk_row_idx);
        self.current_batch.uncompressed_bytes += uncompressed_chunk_size;
        self.current_batch.on_wire_bytes += on_wire_byte_size;

        if alone || self.max_on_wire_bytes_per_batch <= self.current_batch.on_wire_bytes {
            self.finish_batch()?;
        }

        Ok(())
    }

    /// Returns all batches that should be loaded
    #[must_use = "Load the returned batches"]
    pub fn finish(mut self) -> Result<Vec<(RecordBatch, RequestInfo)>, PrefetchError> {
        self.finish_batch()?;
        Ok(self.to_load)
    }
}

fn warn_entity_exceeds_memory(entity_path: &re_log_types::EntityPath) {
    // TODO(RR-3344): improve this error message
    if cfg!(target_arch = "wasm32") {
        re_log::debug_once!(
            "Cannot load all of entity '{entity_path}', because its size exceeds the memory budget. Try the native viewer instead, or split up your large assets (e.g. prefer VideoStream over VideoAsset)."
        );
    } else {
        re_log::warn_once!(
            "Cannot load all of entity '{entity_path}', because its size exceeds the memory budget. You should increase the `--memory-limit` or try to split up your large assets (e.g. prefer VideoStream over VideoAsset)."
        );
    }
}

pub struct RemainingByteBudget {
    /// Fixed total — used to check if a single chunk is too large to ever fit.
    pub total_bytes_in_memory: u64,
    remaining_bytes_in_memory: u64,

    /// The amount of bytes left to download on wire.
    ///
    /// This is allowed to go in the negatives, since we allow downloading
    /// chunks larger than the budget. But if it's 0 or less, no more chunks
    /// will be requested.
    pub remaining_bytes_on_wire: i64,
}

impl RemainingByteBudget {
    /// If either the wire budget, or memory budget is filled.
    pub fn full(&self) -> bool {
        self.remaining_bytes_in_memory == 0 || self.on_wire_full()
    }

    /// If no more chunks can be requested.
    fn on_wire_full(&self) -> bool {
        self.remaining_bytes_on_wire <= 0
    }

    /// If no more chunks up to `stage` can be requested.
    ///
    /// `Required` chunks are requested even once the memory budget is used up.
    fn full_for_stage(&self, stage: FetchStage) -> bool {
        if stage.is_required() {
            self.on_wire_full()
        } else {
            self.full()
        }
    }

    /// Create a new budget with the given memory and on-wire limits.
    pub fn new(total_bytes_in_memory: u64, max_bytes_on_wire: u64) -> Self {
        Self {
            total_bytes_in_memory,
            remaining_bytes_in_memory: total_bytes_in_memory,
            remaining_bytes_on_wire: max_bytes_on_wire.saturating_into::<i64>(),
        }
    }

    /// Whether [`Self::try_fit_in_memory`] would return `true` for `bytes`.
    ///
    /// Leaves the remaining memory budget unchanged.
    fn fits_in_memory(&self, bytes: u64, required: bool) -> bool {
        required || bytes < self.remaining_bytes_in_memory
    }

    /// Try to fit `bytes` into the remaining memory budget.
    ///
    /// Returns `true` if it fits (even partially), `false` if the budget is exhausted.
    fn try_fit_in_memory(&mut self, bytes: u64, required: bool) -> bool {
        self.remaining_bytes_in_memory = self.remaining_bytes_in_memory.saturating_sub(bytes);

        if self.remaining_bytes_in_memory == 0 {
            if required {
                if cfg!(target_arch = "wasm32") {
                    re_log::warn_once!(
                        "This recording is very memory intense, and the Wasm32 build only has 4GiB of memory. Consider using the native viewer to use all of your RAM."
                    );
                } else {
                    re_log::warn_once!(
                        "The current recording may use more data than your current memory budget."
                    );
                }
                true // Risk it! We are conservative in our budgeting
            } else {
                false
            }
        } else {
            true
        }
    }
}

/// Chunk that we've prioritized in `chunks_in_priority`.
#[derive(Clone, Copy)]
pub struct PrioritizedRootChunk {
    /// If this chunk came from `used_physical` or `missing_virtual` it's required
    /// and we log a warning if we can't fit it.
    stage: FetchStage,

    root_chunk_id: ChunkId,
}

impl PrioritizedRootChunk {
    fn required(root_chunk_id: ChunkId) -> Self {
        Self {
            stage: FetchStage::Required,
            root_chunk_id,
        }
    }

    fn indicated(root_chunk_id: ChunkId) -> Self {
        Self {
            stage: FetchStage::Indicated,
            root_chunk_id,
        }
    }

    fn similar(chunk_id: ChunkId, time_cursor_offset: Option<Duration>) -> Self {
        Self {
            stage: FetchStage::Similar(time_cursor_offset),
            root_chunk_id: chunk_id,
        }
    }

    fn everything(chunk_id: ChunkId) -> Self {
        Self {
            stage: FetchStage::Everything,
            root_chunk_id: chunk_id,
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct ComponentPathKey {
    entity_path: EntityPathHash,
    component: ComponentIdentifier,
}

#[cfg(test)]
impl ComponentPathKey {
    /// Creates a dummy key for use in tests where the specific entity/component doesn't matter.
    pub fn dummy() -> Self {
        Self {
            entity_path: EntityPathHash::NONE,
            component: ComponentIdentifier::from("test"),
        }
    }
}

#[derive(Clone, Default, re_byte_size::SizeBytes)]
pub struct ProtectedChunks {
    /// All root chunks that we have an interest in having loaded,
    /// (or at least a part of them).
    ///
    /// These chunks are protected from _canceling_,
    /// i.e. we won't cancel the download of these chunks.
    pub roots: HashSet<ChunkId>,

    /// All physical chunks that are 'in' the memory limit.
    ///
    /// These chunks are protected from being gc'd.
    pub physical: HashSet<ChunkId>,
}

#[derive(Default, re_byte_size::SizeBytes)]
#[cfg_attr(feature = "testing", derive(Clone))]
pub struct ChunkPrioritizer {
    protected_chunks: ProtectedChunks,

    /// Result of the latest fetch pass (set by [`ChunkFetcher::finish`]).
    latest_result: Option<PrioritizationState>,

    /// Chunks that are in the progress of being downloaded.
    chunk_requests: ChunkRequests,

    /// Intervals of all root chunks in the rrd manifest per timeline.
    root_chunk_intervals: BTreeMap<Timeline, SortedRangeMap<TimeInt, ChunkId>>,

    /// All static root chunks in the rrd manifest.
    static_chunk_ids: Vec<ChunkId>,

    /// Chunks that should be downloaded before any else.
    high_priority_chunks: HighPrioChunks,

    pub component_paths_from_root_id: HashMap<ChunkId, Vec<ComponentPathKey>>,

    /// Component paths that were reported either as being used or missing.
    pub components_of_interest: HashSet<ComponentPathKey>,

    /// Root chunks visited during the required pass of the current frame.
    ///
    /// Carried into the optional pass so those chunks are skipped (not double-counted).
    /// Reset at the start of each required pass.
    frame_visited: HashSet<ChunkId>,
}

#[derive(Clone, Copy)]
pub struct PrefetchTimeCursor {
    pub time_cursor: TimelinePoint,

    /// How fast the time cursor would move in `TimeInt / real second` if
    /// not paused.
    pub speed_if_unpaused: f64,

    /// If the time playing is looped this defines what range is looped.
    pub loop_range: Option<AbsoluteTimeRange>,
}

impl std::ops::Deref for PrefetchTimeCursor {
    type Target = TimelinePoint;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.time_cursor
    }
}

impl ChunkPrioritizer {
    pub fn on_rrd_manifest(&mut self, delta: &RrdManifest) {
        self.update_static_chunks(delta);
        self.update_chunk_intervals(delta);
        self.update_high_priority_chunks(delta);

        for (entity, per_component) in delta.static_map() {
            for (component, chunk) in per_component {
                self.component_paths_from_root_id
                    .entry(*chunk)
                    .or_default()
                    .push(ComponentPathKey {
                        entity_path: entity.hash(),
                        component: *component,
                    });
            }
        }

        for (entity, per_timeline) in delta.temporal_map() {
            for per_component in per_timeline.values() {
                for (component, chunks) in per_component {
                    for chunk in chunks.keys() {
                        self.component_paths_from_root_id
                            .entry(*chunk)
                            .or_default()
                            .push(ComponentPathKey {
                                entity_path: entity.hash(),
                                component: *component,
                            });
                    }
                }
            }
        }
    }

    /// Result of the latest fetch pass (set by [`ChunkFetcher::finish`]).
    pub fn latest_result(&self) -> Option<PrioritizationState> {
        self.latest_result
    }

    /// Find all chunk IDs that contain components of one of the given archetypes.
    fn find_chunks_with_archetypes(manifest: &RrdManifest, prefixes: &[&str]) -> HighPrioChunks {
        let mut temporal_chunks: BTreeMap<TimelineName, Vec<HighPrioChunk>> = Default::default();

        // We intentionally ignore static chunks, because we already prioritize ALL static chunks.

        for timelines in manifest.temporal_map().values() {
            for (timeline, components) in timelines {
                for (component, chunks) in components {
                    if prefixes
                        .iter()
                        .any(|prefix| component.as_str().starts_with(prefix))
                    {
                        for (chunk_id, entry) in chunks {
                            temporal_chunks.entry(*timeline.name()).or_default().push(
                                HighPrioChunk {
                                    chunk_id: *chunk_id,
                                    time_range: entry.time_range,
                                },
                            );
                        }
                    }
                }
            }
        }

        for chunks in temporal_chunks.values_mut() {
            chunks.sort_by_key(|chunk| chunk.time_range.min);
        }

        HighPrioChunks { temporal_chunks }
    }

    fn update_high_priority_chunks(&mut self, manifest: &RrdManifest) {
        // Find chunks containing transform-related components.
        // We need to download _all_ of them because any one of them could
        // contain a crucial part of the transform hierarchy.
        // Latest-at fails, because a single entity can define the transform of multiple
        // parts of a hierarchy, and not all of the transform are required to be
        // available at each time point.
        // More here: https://linear.app/rerun/issue/RR-3441/required-transform-frames-arent-always-loaded
        let new_chunks = Self::find_chunks_with_archetypes(
            manifest,
            // TODO(RR-5745): Don't hardcode this.
            &["Transform3D:", "Pinhole:"],
        );
        for (timeline, mut chunks) in new_chunks.temporal_chunks {
            let existing = self
                .high_priority_chunks
                .temporal_chunks
                .entry(timeline)
                .or_default();
            existing.append(&mut chunks);
            existing.sort_by_key(|chunk| chunk.time_range.min);
        }
    }

    fn update_static_chunks(&mut self, manifest: &RrdManifest) {
        for entity_chunks in manifest.static_map().values() {
            self.static_chunk_ids.extend(entity_chunks.values());
        }
        self.static_chunk_ids.sort();
        self.static_chunk_ids.dedup();
    }

    fn update_chunk_intervals(&mut self, manifest: &RrdManifest) {
        let mut per_timeline_chunks: BTreeMap<Timeline, Vec<(RangeInclusive<TimeInt>, ChunkId)>> =
            BTreeMap::default();

        for timelines in manifest.temporal_map().values() {
            for (timeline, components) in timelines {
                let timeline_chunks = per_timeline_chunks.entry(*timeline).or_default();
                for chunks in components.values() {
                    for (chunk_id, entry) in chunks {
                        timeline_chunks.push((entry.time_range.into(), *chunk_id));
                    }
                }
            }
        }

        for (timeline, chunks) in per_timeline_chunks {
            self.root_chunk_intervals
                .entry(timeline)
                .or_default()
                .extend(chunks);
        }
    }

    pub fn chunk_requests(&self) -> &ChunkRequests {
        &self.chunk_requests
    }

    pub fn chunk_requests_mut(&mut self) -> &mut ChunkRequests {
        &mut self.chunk_requests
    }

    pub fn protected_chunks(&self) -> &ProtectedChunks {
        &self.protected_chunks
    }

    /// Protects `compacted` if any of the chunks it was compacted from were protected.
    pub fn on_compaction<'a>(
        &mut self,
        sources: impl IntoIterator<Item = &'a ChunkId>,
        compacted: ChunkId,
    ) {
        let mut any_protected = false;
        for source in sources {
            any_protected |= self.protected_chunks.physical.remove(source);
        }
        if any_protected {
            self.protected_chunks.physical.insert(compacted);
        }
    }

    /// Handle initial chunk prioritization and build a [`ChunkFetcher`].
    ///
    /// This should be called once per frame per recording, because it
    /// clears tracked missing & used chunks from the chunk store, so that can be populated again next frame.
    ///
    /// Subtracts already loaded physical chunks from the memory budget.
    pub fn prepare_chunk_fetcher<'a>(
        &'a mut self,
        store: &'a ChunkStore,
        manifest: &'a RrdManifest,
        options: &ChunkPrefetchOptions,
        time_cursor: Option<PrefetchTimeCursor>,
        now: Instant,
        root_chunks: &'a HashMap<ChunkId, RootChunkInfo>,
        budget: &mut RemainingByteBudget,
    ) -> ChunkFetcher<'a> {
        let chunk_usage_tracker = store.take_tracked_chunk_ids();

        self.frame_visited.clear();
        self.update_components_of_interest(store, &chunk_usage_tracker);
        self.protected_chunks.roots.clear();
        self.protected_chunks.physical.clear();
        self.protect_used_and_missing(store, &chunk_usage_tracker);

        for &physical_chunk_id in &chunk_usage_tracker.used_physical {
            debug_assert!(
                self.protected_chunks.physical.contains(&physical_chunk_id),
                "We added it earlier"
            );
            if let Some(chunk) = store.physical_chunk(&physical_chunk_id) {
                budget.try_fit_in_memory(Chunk::total_size_bytes(chunk.as_ref()), true);
            } else {
                re_log::debug_warn_once!("Couldn't get physical chunk from chunk store");
            }
        }

        let unvisited_in_transit_roots = self.chunk_requests.pending_root_chunk_ids().collect();

        ChunkFetcher {
            unvisited_in_transit_roots,
            visited_root_chunks: std::mem::take(&mut self.frame_visited),
            chunk_id_scratch: Vec::new(),
            state: PrioritizationState::default(),
            prioritizer: self,
            root_chunks,
            time_cursor,
            now,
            next_retry_time: None,
            store,
            next_chunk: None,
            fetch_stage: ChunkPriorityStage::Start,
            tracker: chunk_usage_tracker,
            protect_skipped_unloaded: false,

            request_batcher: Some(ChunkRequestBatcher::new(manifest, options)),
        }
    }

    fn update_components_of_interest(
        &mut self,
        store: &ChunkStore,
        used_and_missing: &QueriedChunkIdTracker,
    ) {
        re_tracing::profile_function!();

        // Basically: what components of which entities are currently being viewed by the user?
        self.components_of_interest.clear();

        let QueriedChunkIdTracker {
            used_physical,
            transient_used_physical: _,
            missing_virtual,
            transient_missing_virtual: _,
            indicated_virtual,
        } = used_and_missing;

        for physical_chunk_id in used_physical {
            if let Some(chunk) = store.physical_chunk(physical_chunk_id) {
                for component in chunk.components_identifiers() {
                    self.components_of_interest.insert(ComponentPathKey {
                        entity_path: chunk.entity_path().hash(),
                        component,
                    });
                }
            }
        }
        for missing_virtual_chunk_id in chain!(missing_virtual.keys(), indicated_virtual) {
            for root_id in store.find_root_chunks(missing_virtual_chunk_id) {
                if let Some(components) = self.component_paths_from_root_id.get(&root_id) {
                    self.components_of_interest
                        .extend(components.iter().copied());
                }
            }
        }
    }

    /// Prevent these chunks from being canceled or GC:ed.
    fn protect_used_and_missing(
        &mut self,
        store: &ChunkStore,
        used_and_missing: &QueriedChunkIdTracker,
    ) {
        let QueriedChunkIdTracker {
            used_physical,
            transient_used_physical,
            missing_virtual,
            transient_missing_virtual,
            indicated_virtual,
        } = used_and_missing;

        for physical_chunk_id in std::iter::chain(used_physical.iter(), transient_used_physical) {
            // We don't need to add the root(s) of this to the `protected_root_chunks`.
            // It is fine to cancel the download of the root(s),
            // as long as we don't GC this particular physical chunk.
            self.protected_chunks.physical.insert(*physical_chunk_id);
        }

        for chunk_id in chain!(
            missing_virtual.keys(),
            transient_missing_virtual,
            indicated_virtual,
        ) {
            // Do not cancel any downloads of any roots of this missing chunk:
            for root_id in store.find_root_chunks(chunk_id) {
                self.protected_chunks.roots.insert(root_id);
            }
        }
    }

    /// Cancel all fetches of things that are not currently needed.
    #[must_use = "Returns root chunks whose download got cancelled. Mark them as unloaded!"]
    pub fn cancel_outdated_requests(&mut self, egui_now_time: f64) -> Vec<ChunkId> {
        self.chunk_requests
            .cancel_outdated_requests(egui_now_time, &self.protected_chunks.roots)
    }
}

/// How much we should prefetch. A higher stage also includes all lower stages.
#[derive(PartialEq, Eq, Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
#[repr(u32)]
pub enum FetchStage {
    /// Fetch all required chunks, which includes:
    /// - Missing chunks.
    /// - High-prio chunks before the time cursor (e.g Transform ones).
    Required = 0,

    /// Includes chunks that were indicated as required soon, which includes:
    /// - Chunks indicated intentionally as indicated in various visualizers like video.
    /// - Some future high prio chunks.
    /// - Static chunks.
    Indicated = 1,

    /// Fetches all chunks on the component paths of chunks that were reported
    /// as used or missing within the given time range.
    ///
    /// This is in number of seconds ahead if the timeline were to be played.
    Similar(Option<Duration>) = 2,

    /// Fetches everything. Starting at the time cursor.
    Everything = 3,
}

impl PartialOrd for FetchStage {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FetchStage {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, other) {
            (Self::Required, Self::Required)
            | (Self::Indicated, Self::Indicated)
            | (Self::Everything, Self::Everything) => Ordering::Equal,

            (Self::Similar(a), Self::Similar(b)) => match (a, b) {
                (Some(a), Some(b)) => a.cmp(b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },

            (Self::Required, _) | (_, Self::Everything) => Ordering::Less,
            (_, Self::Required) | (Self::Everything, _) => Ordering::Greater,

            (Self::Indicated, _) => Ordering::Less,
            (_, Self::Indicated) => Ordering::Greater,
        }
    }
}

impl Default for FetchStage {
    fn default() -> Self {
        Self::Similar(Some(Duration::from_secs(30)))
    }
}

impl FetchStage {
    /// The highest stage preview recordings fetch.
    pub const MAX_PREVIEW: Self = Self::Similar(Some(Duration::from_secs(10)));

    pub fn is_required(&self) -> bool {
        match self {
            Self::Required => true,
            Self::Indicated | Self::Similar(_) | Self::Everything => false,
        }
    }

    pub fn is_everything(&self) -> bool {
        match self {
            Self::Required | Self::Indicated | Self::Similar(_) => false,
            Self::Everything => true,
        }
    }
}

enum IterState {
    Uninited,
    Idx(usize),
    Done,
}

#[derive(Clone, Copy)]
enum TimeRangeStage {
    AfterCursor,
    BeforeCursor,
    AfterCursorOutsideLoop,
    BeforeCursorOutsideLoop,
}

impl TimeRangeStage {
    fn next(&self) -> Option<Self> {
        match self {
            Self::AfterCursor => Some(Self::BeforeCursor),
            Self::BeforeCursor => Some(Self::AfterCursorOutsideLoop),
            Self::AfterCursorOutsideLoop => Some(Self::BeforeCursorOutsideLoop),
            Self::BeforeCursorOutsideLoop => None,
        }
    }
}

/// Chunk fetching stages, defined in the order they're done.
enum ChunkPriorityStage<'a> {
    /// Initial state.
    Start,

    /// Fetches all missing chunks.
    Missing(std::vec::IntoIter<ChunkId>),

    /// Fetches high prio chunks before the time cursor in reverse order.
    HighPrioBefore(IterState),

    /// Fetches all chunks indicated as needed soon.
    Indicated(std::vec::IntoIter<ChunkId>),

    HighPrioAfter {
        idx: IterState,
        buffer_time: f64,
    },

    /// Fetches all static chunks.
    Static(usize),

    /// Fetches chunks in temporal order within a specific range.
    ///
    /// If `interesting` is true, this only fetches chunks if they contain a component path
    /// that has been marked as used/missing.
    TimeQuery {
        stage: TimeRangeStage,
        iter_state: Option<OverlapIterState>,
        interesting: bool,
    },

    /// All chunks in no particular order.
    ///
    /// This will make sure we fetch chunks that aren't on the current timeline.
    Everything(std::collections::hash_map::Keys<'a, ChunkId, RootChunkInfo>),

    /// No more chunks to check.
    Done,
}

/// Per-recording state for a pre-fetch pass.
///
/// Constructed by calling `ChunkPrioritizer::prepare_chunk_fetcher`, and
/// [`Self::finish`] must be called when completed.
#[must_use]
pub struct ChunkFetcher<'a> {
    time_cursor: Option<PrefetchTimeCursor>,
    now: Instant,

    /// The earliest retry time of the failed chunks that this fetch did not request again.
    next_retry_time: Option<Instant>,

    visited_root_chunks: HashSet<ChunkId>,

    /// Root chunks of the downloads in progress that no pass has visited yet.
    unvisited_in_transit_roots: HashSet<ChunkId>,

    chunk_id_scratch: Vec<ChunkId>,
    pub state: PrioritizationState,

    store: &'a ChunkStore,
    prioritizer: &'a mut ChunkPrioritizer,
    root_chunks: &'a HashMap<ChunkId, RootChunkInfo>,

    next_chunk: Option<PrioritizedRootChunk>,
    fetch_stage: ChunkPriorityStage<'a>,
    tracker: QueriedChunkIdTracker,

    /// A protect pass skipped an unloaded chunk. That chunk counts as visited, so a later
    /// [`Self::fetch`] doesn't request it.
    protect_skipped_unloaded: bool,

    request_batcher: Option<ChunkRequestBatcher<'a>>,
}

impl Drop for ChunkFetcher<'_> {
    fn drop(&mut self) {
        if self.request_batcher.is_some() {
            re_log::debug_warn_once!("`ChunkFetcher::finish` not called for `ChunkFetcher`");
        }
    }
}

impl ChunkFetcher<'_> {
    fn peek_chunk(&mut self) -> Option<PrioritizedRootChunk> {
        if self.next_chunk.is_none() {
            self.next_chunk = self.next_chunk();
        }

        self.next_chunk
    }

    /// Get the next root chunk in priority order.
    ///
    /// This may return duplicates!
    fn next_chunk(&mut self) -> Option<PrioritizedRootChunk> {
        if let Some(chunk) = self.next_chunk.take() {
            return Some(chunk);
        }

        loop {
            match &mut self.fetch_stage {
                ChunkPriorityStage::Start => {
                    let mut missing_roots = Vec::new();
                    for missing_virtual_chunk_id in self.tracker.missing_virtual.keys() {
                        self.store
                            .collect_root_ids(missing_virtual_chunk_id, &mut missing_roots);
                    }
                    missing_roots.sort();
                    missing_roots.dedup();

                    self.fetch_stage = ChunkPriorityStage::Missing(missing_roots.into_iter());
                }
                ChunkPriorityStage::Missing(missing) => {
                    if let Some(missing) = missing.next() {
                        return Some(PrioritizedRootChunk::required(missing));
                    }
                    self.fetch_stage = ChunkPriorityStage::HighPrioBefore(IterState::Uninited);
                }
                ChunkPriorityStage::HighPrioBefore(_) => {
                    if let Some(prioritized) = self.high_prio_chunk_stage() {
                        return Some(prioritized);
                    }

                    let mut indicated_roots = Vec::new();
                    for missing_virtual_chunk_id in std::iter::chain(
                        self.tracker.transient_missing_virtual.iter(),
                        &self.tracker.indicated_virtual,
                    ) {
                        self.store
                            .collect_root_ids(missing_virtual_chunk_id, &mut indicated_roots);
                    }
                    indicated_roots.sort();
                    indicated_roots.dedup();

                    self.fetch_stage = ChunkPriorityStage::Indicated(indicated_roots.into_iter());
                }

                ChunkPriorityStage::Indicated(indicated) => {
                    if let Some(indicated) = indicated.next() {
                        return Some(PrioritizedRootChunk::indicated(indicated));
                    }
                    self.fetch_stage = ChunkPriorityStage::HighPrioAfter {
                        idx: IterState::Uninited,
                        // Load 5 wall-clock seconds ahead of high prio chunks.
                        buffer_time: 5.0,
                    };
                }
                ChunkPriorityStage::HighPrioAfter { .. } => {
                    if let Some(prioritized) = self.high_prio_chunk_stage() {
                        return Some(prioritized);
                    }
                    self.fetch_stage = ChunkPriorityStage::Static(0);
                }
                ChunkPriorityStage::Static(idx) => {
                    if let Some(c) = self.prioritizer.static_chunk_ids.get(*idx) {
                        *idx += 1;

                        return Some(PrioritizedRootChunk::indicated(*c));
                    }
                    self.fetch_stage = ChunkPriorityStage::TimeQuery {
                        stage: TimeRangeStage::AfterCursor,
                        iter_state: None,
                        interesting: true,
                    };
                }

                ChunkPriorityStage::TimeQuery {
                    stage,
                    iter_state,
                    interesting,
                } => {
                    let stage = *stage;
                    let interesting = *interesting;
                    let mut iter_state = *iter_state;
                    if let Some(chunk) =
                        self.next_in_time_query(stage, &mut iter_state, interesting)
                    {
                        self.fetch_stage = ChunkPriorityStage::TimeQuery {
                            stage,
                            iter_state,
                            interesting,
                        };

                        return Some(chunk);
                    } else if let Some(stage) = stage.next() {
                        self.fetch_stage = ChunkPriorityStage::TimeQuery {
                            stage,
                            iter_state: None,
                            interesting,
                        };
                    } else if interesting {
                        self.fetch_stage = ChunkPriorityStage::TimeQuery {
                            stage: TimeRangeStage::AfterCursor,
                            iter_state: None,
                            interesting: false,
                        };
                    } else {
                        self.fetch_stage = ChunkPriorityStage::Everything(self.root_chunks.keys());
                    }
                }
                ChunkPriorityStage::Everything(chunks) => {
                    if let Some(chunk_id) = chunks.next() {
                        return Some(PrioritizedRootChunk::everything(*chunk_id));
                    }
                    self.fetch_stage = ChunkPriorityStage::Done;
                }
                ChunkPriorityStage::Done => return None,
            }
        }
    }

    fn high_prio_chunk_stage(&mut self) -> Option<PrioritizedRootChunk> {
        let (idx, before, buffer_time) = match &mut self.fetch_stage {
            ChunkPriorityStage::HighPrioBefore(idx) => (idx, true, 0.0),
            ChunkPriorityStage::HighPrioAfter {
                idx,
                buffer_time: time,
            } => (idx, false, *time),
            _ => return None,
        };

        if let Some(time_cursor) = self.time_cursor
            && let Some(chunks_on_timeline) = self
                .prioritizer
                .high_priority_chunks
                .temporal_chunks
                .get(time_cursor.timeline().name())
            && let Some(current_idx) = match idx {
                IterState::Uninited => {
                    let partition_point = chunks_on_timeline
                        .partition_point(|c| c.time_range.min <= time_cursor.time);
                    let start_idx = if before {
                        partition_point.checked_sub(1)
                    } else {
                        Some(partition_point)
                    };
                    let (new_idx, res) = if let Some(idx) = start_idx {
                        (IterState::Idx(idx), Some(idx))
                    } else {
                        (IterState::Done, None)
                    };

                    *idx = new_idx;

                    res
                }
                IterState::Idx(idx) => Some(*idx),
                IterState::Done => None,
            }
            && let Some(c) = chunks_on_timeline.get(current_idx)
            && if before {
                true
            } else {
                // After load `buffer_time` wall-clock seconds into the future
                (c.time_range.min - time_cursor.time_cursor.time).as_f64()
                    / time_cursor.speed_if_unpaused
                    < buffer_time
            }
        {
            *idx = if let Some(idx) = if before {
                current_idx.checked_sub(1)
            } else {
                current_idx.checked_add(1)
            } {
                IterState::Idx(idx)
            } else {
                IterState::Done
            };

            return Some(if before {
                PrioritizedRootChunk::required(c.chunk_id)
            } else {
                PrioritizedRootChunk::indicated(c.chunk_id)
            });
        }

        None
    }

    fn next_in_time_query(
        &self,
        stage: TimeRangeStage,
        cursor: &mut Option<OverlapIterState>,
        interesting: bool,
    ) -> Option<PrioritizedRootChunk> {
        let time_cursor = self.time_cursor?;
        let query = match stage {
            TimeRangeStage::AfterCursor => {
                let loop_range = time_cursor.loop_range?;
                AbsoluteTimeRange::new(loop_range.min.max(time_cursor.time), loop_range.max)
            }
            TimeRangeStage::BeforeCursor => {
                let loop_range = time_cursor.loop_range?;
                AbsoluteTimeRange::new(
                    loop_range.min,
                    loop_range.max.min(time_cursor.time.saturating_sub(1)),
                )
            }
            TimeRangeStage::AfterCursorOutsideLoop => AbsoluteTimeRange::new(
                time_cursor
                    .loop_range
                    .map(|r| r.max + TimeInt::new_temporal(1))
                    .unwrap_or(time_cursor.time),
                TimeInt::MAX,
            ),
            TimeRangeStage::BeforeCursorOutsideLoop => AbsoluteTimeRange::new(
                TimeInt::MIN,
                time_cursor
                    .loop_range
                    .map(|r| r.min.saturating_sub(1))
                    .unwrap_or_else(|| time_cursor.time.saturating_sub(1)),
            ),
        };

        if query.is_empty() {
            return None;
        }

        let map = self
            .prioritizer
            .root_chunk_intervals
            .get(&time_cursor.timeline())?;

        let mut iter = match *cursor {
            Some(c) => map.resume_query(query.min..=query.max, c),
            None => map.query(query.min..=query.max),
        };

        // Skip chunks that don't match the current interest filter.
        let chunk = iter.find(|(_, c)| {
            let is_interesting = self
                .prioritizer
                .component_paths_from_root_id
                .get(c)
                .is_some_and(|k| {
                    k.iter()
                        .any(|k| self.prioritizer.components_of_interest.contains(k))
                });

            is_interesting == interesting
        });

        *cursor = Some(iter.cursor());

        let (range, chunk_id) = chunk?;
        let range = AbsoluteTimeRange::new(*range.start(), *range.end());

        let chunk = if interesting {
            let after = Duration::try_from_secs_f64(
                (range.min - time_cursor.time).max(TimeInt::ZERO).as_f64()
                    / time_cursor.speed_if_unpaused,
            )
            .ok();

            // The time it would take (in real time), for the time cursor to get to this chunk.
            //
            // `None` if it would never reach, if for example outside of the current loop section.
            let real_time_offset = match stage {
                TimeRangeStage::AfterCursor => after,
                TimeRangeStage::BeforeCursor => time_cursor.loop_range.and_then(|loop_range| {
                    Duration::try_from_secs_f64(
                        ((loop_range.max - time_cursor.time).max(TimeInt::ZERO)
                            + (range.min - loop_range.min).max(TimeInt::ZERO))
                        .as_f64()
                            / time_cursor.speed_if_unpaused,
                    )
                    .ok()
                }),
                TimeRangeStage::AfterCursorOutsideLoop => {
                    if time_cursor.loop_range.is_some() {
                        None
                    } else {
                        after
                    }
                }
                TimeRangeStage::BeforeCursorOutsideLoop => None,
            };

            PrioritizedRootChunk::similar(*chunk_id, real_time_offset)
        } else {
            PrioritizedRootChunk::everything(*chunk_id)
        };

        Some(chunk)
    }

    /// Iterate through prioritized chunks, consuming budget.
    ///
    /// `to_state` determines how many chunks we process before stopping (within budget).
    ///
    /// Stops at the first unloaded chunk once the on-wire budget is used up.
    /// The next call starts at that chunk.
    pub fn fetch(
        &mut self,
        budget: &mut RemainingByteBudget,
        to_state: FetchStage,
    ) -> Result<(), PrefetchError> {
        self.run_pass(budget, to_state, PassMode::Request)
    }

    /// Continue iterating through prioritized chunks up to `to_state`, without requesting any,
    /// until every chunk in transit has been visited.
    ///
    /// Chunks in transit and the loaded chunks before them stay protected as long as the
    /// memory budget allows.
    /// A later [`Self::fetch`] doesn't request the unloaded chunks this skips, so call this
    /// once the on-wire budget is used up or after the last [`Self::fetch`] up to `to_state`.
    pub(super) fn protect_in_transit(
        &mut self,
        budget: &mut RemainingByteBudget,
        to_state: FetchStage,
    ) -> Result<(), PrefetchError> {
        self.run_pass(budget, to_state, PassMode::ProtectInTransit)
    }

    fn run_pass(
        &mut self,
        budget: &mut RemainingByteBudget,
        to_state: FetchStage,
        mode: PassMode,
    ) -> Result<(), PrefetchError> {
        if mode == PassMode::Request {
            debug_assert!(
                !self.protect_skipped_unloaded,
                "`ChunkFetcher::fetch` called after a protect pass skipped an unloaded chunk"
            );
        }

        let Some(mut batcher) = self.request_batcher.take() else {
            return Ok(());
        };

        let res = self.run_pass_inner(&mut batcher, budget, to_state, mode);

        self.request_batcher = Some(batcher);

        res
    }

    fn run_pass_inner(
        &mut self,
        batcher: &mut ChunkRequestBatcher<'_>,
        budget: &mut RemainingByteBudget,
        to_state: FetchStage,
        mode: PassMode,
    ) -> Result<(), PrefetchError> {
        if self.state.all_required_are_loaded.is_none() {
            self.state.all_required_are_loaded = Some(true);
        }

        let entity_paths = batcher.manifest.col_chunk_entity_path();

        loop {
            if mode == PassMode::ProtectInTransit && self.unvisited_in_transit_roots.is_empty() {
                break;
            }

            // Peek before consuming so we can stop without eating the first optional
            // chunk when doing the required-only pass.
            if self.peek_chunk().is_some_and(|next| next.stage > to_state) {
                break;
            }

            let Some(PrioritizedRootChunk {
                stage,
                root_chunk_id,
            }) = self.next_chunk()
            else {
                break;
            };

            if !self.visited_root_chunks.insert(root_chunk_id) {
                continue; // Already handled earlier in the priority order.
            }
            self.unvisited_in_transit_roots.remove(&root_chunk_id);

            let Some(root_chunk) = self.root_chunks.get(&root_chunk_id) else {
                re_log::debug_warn_once!("Missing root chunk");
                continue;
            };

            self.store
                .collect_physical_descendents_of(&root_chunk_id, &mut self.chunk_id_scratch);

            match root_chunk.state {
                LoadState::Unloaded | LoadState::InTransit { .. } | LoadState::Failed { .. } => {
                    if stage.is_required() {
                        self.state.all_required_are_loaded = Some(false);
                    }

                    let row_idx = root_chunk.row_idx;

                    // We count only the chunks we are interested in as being part of the memory budget.
                    // The others can/will be evicted as needed.
                    let uncompressed_chunk_size = batcher.chunk_byte_size_uncompressed[row_idx];

                    if budget.total_bytes_in_memory < uncompressed_chunk_size {
                        warn_entity_exceeds_memory(&entity_paths.value_owned(row_idx));
                        self.state.some_chunks_too_big = true;
                        self.chunk_id_scratch.clear();
                        continue;
                    }

                    let should_fetch = match root_chunk.state {
                        LoadState::Unloaded => true,
                        LoadState::Failed { retry_time, .. } => {
                            let retry_now = retry_time <= self.now;
                            if !retry_now {
                                self.next_retry_time = Some(
                                    self.next_retry_time
                                        .map_or(retry_time, |next| next.min(retry_time)),
                                );
                            }
                            retry_now
                        }
                        LoadState::InTransit { .. }
                        | LoadState::FullyLoaded
                        | LoadState::Abandoned => false,
                    };

                    if should_fetch && (mode != PassMode::Request || budget.on_wire_full()) {
                        self.state.transit_budget_filled |= budget.on_wire_full();
                        self.chunk_id_scratch.clear();

                        match mode {
                            PassMode::Request => {
                                // The next `fetch` starts at this chunk.
                                self.visited_root_chunks.remove(&root_chunk_id);
                                self.next_chunk = Some(PrioritizedRootChunk {
                                    stage,
                                    root_chunk_id,
                                });
                                break;
                            }
                            PassMode::ProtectOnly | PassMode::ProtectInTransit => {
                                // The skipped chunk uses none of the memory budget.
                                if !budget
                                    .fits_in_memory(uncompressed_chunk_size, stage.is_required())
                                {
                                    self.state.memory_budget_filled = true;
                                }
                                self.protect_skipped_unloaded = true;
                                continue;
                            }
                        }
                    }

                    if !budget.try_fit_in_memory(uncompressed_chunk_size, stage.is_required()) {
                        self.state.memory_budget_filled = true;
                        self.chunk_id_scratch.clear();
                        break;
                    }

                    if should_fetch {
                        batcher.fetch(row_idx, root_chunk.fetch_alone, budget)?;
                    }

                    self.prioritizer
                        .protected_chunks
                        .roots
                        .insert(root_chunk_id);
                    self.prioritizer
                        .protected_chunks
                        .physical
                        .extend(self.chunk_id_scratch.drain(..));
                }

                LoadState::Abandoned => {
                    self.chunk_id_scratch.clear();
                }

                LoadState::FullyLoaded => {
                    self.prioritizer
                        .protected_chunks
                        .roots
                        .insert(root_chunk_id);

                    for chunk_id in self.chunk_id_scratch.drain(..) {
                        if self
                            .prioritizer
                            .protected_chunks
                            .physical
                            .contains(&chunk_id)
                        {
                            continue; // Already counted as part of our byte budget.
                        }

                        let Some(chunk) = self.store.physical_chunk(&chunk_id) else {
                            re_log::debug_warn_once!(
                                "Couldn't get physical chunk from chunk store"
                            );
                            continue;
                        };

                        let bytes = Chunk::total_size_bytes(chunk.as_ref());
                        if !budget.try_fit_in_memory(bytes, stage.is_required()) {
                            self.state.memory_budget_filled = true;
                            break;
                        }

                        self.prioritizer.protected_chunks.physical.insert(chunk_id);
                    }
                    // `drain` drops remaining elements on break, but clear to be explicit.
                    self.chunk_id_scratch.clear();

                    // Don't continue if we already hit the limit with this.
                    if self.state.memory_budget_filled {
                        break;
                    }
                }
            }
        }

        // If budget ran out before all required chunks were seen, flag it.
        if self
            .peek_chunk()
            .is_some_and(|next| next.stage.is_required())
        {
            self.state.all_required_are_loaded = Some(false);
        }

        Ok(())
    }

    /// Handle the result of a [`ChunkFetcher`].
    pub fn finish(
        mut self,
        load_chunks: &dyn Fn(RecordBatch) -> super::ChunkPromise,
    ) -> Result<ChunkFetchResult, PrefetchError> {
        let prioritizer = &mut *self.prioritizer;

        prioritizer.frame_visited = std::mem::take(&mut self.visited_root_chunks);
        let mut state = self.state;
        if state.all_required_are_loaded.is_none() {
            // `fetch` was never called, preserve the previous value.
            state.all_required_are_loaded = prioritizer
                .latest_result
                .as_ref()
                .and_then(|prev| prev.all_required_are_loaded);
        }
        prioritizer.latest_result = Some(state);

        let mut res = ChunkFetchResult {
            new_in_transit_chunks: Vec::new(),
            time_cursor: self.time_cursor.as_deref().copied(),
            next_retry_time: self.next_retry_time,
        };

        if let Some(batcher) = self.request_batcher.take() {
            let to_load = batcher.finish()?;
            for (rb, batch_info) in to_load {
                res.new_in_transit_chunks
                    .extend(batch_info.root_chunk_ids.iter().copied());
                let promise = load_chunks(rb);
                let batch = crate::chunk_requests::ChunkBatchRequest {
                    promise: Mutex::new(Some(promise)),
                    info: batch_info.into(),
                };
                self.prioritizer.chunk_requests_mut().add(batch);
            }
        }

        Ok(res)
    }
}

#[must_use]
pub struct ChunkFetchResult {
    pub(super) new_in_transit_chunks: Vec<ChunkId>,
    pub(super) time_cursor: Option<TimelinePoint>,

    /// The earliest retry time of the failed chunks that this fetch did not request again.
    pub next_retry_time: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PassMode {
    /// Request unloaded chunks until the on-wire budget is used up.
    Request,

    /// Skip unloaded chunks, and protect chunks in transit and loaded chunks.
    ProtectOnly,

    /// Like `ProtectOnly`, but stop once every chunk in transit has been visited.
    ProtectInTransit,
}

impl ChunkFetcher<'_> {
    /// Fetch chunks for several recordings that share one budget.
    ///
    /// Fetches all stages in a specific order:
    /// 1. `Required` for active recordings.
    /// 2. `Required` for preview recordings.
    /// 3. [`FetchStage::MAX_PREVIEW`] for active recordings.
    /// 4. [`FetchStage::MAX_PREVIEW`] for preview recordings.
    /// 5. `max_fetch_stage` for active recordings.
    /// 6. If `max_fetch_stage == Everything`, `Everything` for background recordings.
    ///
    /// Preview recordings never fetch above [`FetchStage::MAX_PREVIEW`].
    ///
    /// Stages above `max_fetch_stage` are skipped entirely.
    ///
    /// Once the on-wire budget is used up, no more chunks are requested.
    /// Chunks in transit and loaded chunks stay protected in the same stage order as fetching,
    /// up to [`FetchStage::MAX_PREVIEW`].
    /// Above it, only chunks in transit and the loaded chunks before them stay protected.
    /// Once the memory budget is used up, only `Required` chunks are requested or protected.
    pub fn fetch_for_recordings(
        active: &mut [&mut ChunkFetcher<'_>],
        previews: &mut [&mut ChunkFetcher<'_>],
        background: &mut [&mut ChunkFetcher<'_>],
        budget: &mut RemainingByteBudget,
        max_fetch_stage: FetchStage,
    ) {
        re_tracing::profile_function!();

        let preview_stage = FetchStage::MAX_PREVIEW.min(max_fetch_stage);

        for stage in [FetchStage::Required, preview_stage] {
            Self::fetch_up_to_stage(active, budget, stage, PassMode::ProtectOnly);
            Self::fetch_up_to_stage(previews, budget, stage, PassMode::ProtectOnly);
        }

        Self::fetch_up_to_stage(active, budget, max_fetch_stage, PassMode::ProtectInTransit);

        if max_fetch_stage == FetchStage::Everything {
            Self::fetch_up_to_stage(
                background,
                budget,
                FetchStage::Everything,
                PassMode::ProtectInTransit,
            );
        }
    }

    /// Requests chunks up to `stage` for every fetcher.
    ///
    /// Splits the on-wire budget evenly between the fetchers, and each fetcher requests chunks
    /// until its own share is used up. A fetcher that used up its share gets a share of what is
    /// left in the next round, until the budget is used up or every fetcher has reached the end
    /// of `stage`.
    ///
    /// Then runs another pass up to `stage` with `protect_mode` for every fetcher. That pass
    /// protects chunks in transit and loaded chunks, and requests none.
    fn fetch_up_to_stage(
        fetchers: &mut [&mut ChunkFetcher<'_>],
        budget: &mut RemainingByteBudget,
        stage: FetchStage,
        protect_mode: PassMode,
    ) {
        if fetchers.is_empty() {
            return;
        }

        let mut requesting: Vec<_> = fetchers.iter_mut().collect();

        while !requesting.is_empty() && !budget.full_for_stage(stage) {
            // Evenly distribute bytes on wire between the fetchers.
            // Every fetcher gets at least one byte, so it can request a chunk.
            let on_wire_bytes_per_fetcher =
                (budget.remaining_bytes_on_wire / requesting.len().cast_signed() as i64).max(1);

            requesting.retain_mut(|fetcher| {
                // The fetcher sees only its own share as the on-wire budget.
                // What it used is subtracted from the total afterwards.
                let on_wire_bytes_of_others = budget
                    .remaining_bytes_on_wire
                    .saturating_sub(on_wire_bytes_per_fetcher);
                budget.remaining_bytes_on_wire = on_wire_bytes_per_fetcher;

                let has_more_to_request = if budget.full_for_stage(stage) {
                    true
                } else {
                    if let Err(err) = fetcher.fetch(budget, stage) {
                        re_log::warn_once!("prefetch_chunks failed: {err}");
                    }

                    // If we've used the on wire budget, there are possibly more
                    // chunks to fetch in this fetch stage, so keep it for the
                    // next iteration.
                    budget.on_wire_full()
                };

                budget.remaining_bytes_on_wire = budget
                    .remaining_bytes_on_wire
                    .saturating_add(on_wire_bytes_of_others);

                has_more_to_request
            });
        }

        for fetcher in fetchers {
            if let Err(err) = fetcher.run_pass(budget, stage, protect_mode) {
                re_log::warn_once!("prefetch_chunks failed: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests;
