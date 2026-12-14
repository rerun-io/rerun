use std::collections::HashSet;
use std::sync::Arc;

use re_chunk::{EntityPath, RowId};
use re_log_types::example_components::{MyPoint, MyPoints};
use re_log_types::{StoreId, StoreKind, TimePoint};

use crate::rrd_manifest_index::{FIRST_RETRY_DELAY, MAX_RETRY_DELAY, RrdManifestIndex};
use crate::{ChunkLoadErrorKind, ChunkPromise};

use super::*;

fn setup_test_recording(chunks: &[Arc<Chunk>]) -> (ChunkStore, RrdManifestIndex) {
    let store_id = StoreId::random(StoreKind::Recording, "test");
    let manifest =
        RrdManifest::build_in_memory_from_chunks(store_id.clone(), chunks.iter().map(|c| &**c))
            .unwrap();

    let mut store = ChunkStore::new(store_id, Default::default());
    let _events = store.insert_rrd_manifest(manifest.clone());

    let mut manifest_index = RrdManifestIndex::default();
    manifest_index
        .append(manifest, store.entity_tree())
        .unwrap();

    (store, manifest_index)
}

fn build_temporal_chunk(entity: &str, timeline: Timeline, time: i64) -> Arc<Chunk> {
    let point = MyPoint::new(1.0, 1.0);
    Arc::new(
        Chunk::builder(EntityPath::from(entity))
            .with_component_batch(
                RowId::new(),
                TimePoint::from_iter([(timeline, time)]),
                (MyPoints::descriptor_points(), &[point] as _),
            )
            .build()
            .unwrap(),
    )
}

fn build_static_chunk(entity: &str) -> Arc<Chunk> {
    let point = MyPoint::new(1.0, 1.0);
    Arc::new(
        Chunk::builder(EntityPath::from(entity))
            .with_component_batch(
                RowId::new(),
                TimePoint::STATIC,
                (MyPoints::descriptor_points(), &[point] as _),
            )
            .build()
            .unwrap(),
    )
}

/// Chunk IDs in a batch passed to the load callback, in the order the manifest gave us.
fn chunk_ids_in_batch(rb: &RecordBatch) -> Vec<ChunkId> {
    RrdManifest::COLUMN_CHUNK_ID
        .extract(rb)
        .expect("chunk_id should decode")
        .to_vec()
}

/// Load callback that records every chunk ID the prioritizer asked to load.
///
/// Returns the callback together with the shared buffer it writes into, so the
/// caller can assert exactly which chunks were requested after running the fetch.
/// Each request resolves right away to `fetch_result`, and a successful request has no chunks.
fn recording_load_fn(
    fetch_result: Result<(), ChunkLoadErrorKind>,
) -> (
    impl Fn(RecordBatch) -> ChunkPromise,
    Arc<re_mutex::Mutex<Vec<ChunkId>>>,
) {
    let requested = Arc::new(re_mutex::Mutex::new(Vec::<ChunkId>::new()));
    let out = Arc::clone(&requested);
    let load = move |rb: RecordBatch| {
        out.lock().extend(chunk_ids_in_batch(&rb));
        poll_promise::Promise::from_ready(fetch_result.map(|()| vec![]))
    };
    (load, requested)
}

/// A time cursor at the start of `timeline` that moves 100 time units per second.
fn time_cursor_at_zero(timeline: Timeline) -> PrefetchTimeCursor {
    PrefetchTimeCursor {
        time_cursor: (timeline, TimeInt::new_temporal(0)).into(),
        speed_if_unpaused: 100.0,
        loop_range: None,
    }
}

/// Finishes `fetchers` in order and returns the chunk ids they requested.
fn finish_and_take_requested<const N: usize>(fetchers: [ChunkFetcher<'_>; N]) -> Vec<ChunkId> {
    let (load, requested) = recording_load_fn(Ok(()));
    for fetcher in fetchers {
        let _result = fetcher.finish(&load).unwrap();
    }
    std::mem::take(&mut *requested.lock())
}

struct FetchOutcome {
    requested: Vec<ChunkId>,
    result: ChunkFetchResult,
    state: PrioritizationState,
}

/// Run one full prioritizer pass at `now` and collect what happened: which chunks got asked
/// for, the end-of-fetch prioritization state, and the resulting [`ChunkFetchResult`].
///
/// Every request resolves right away to `fetch_result`.
fn run_fetch(
    manifest_index: &mut RrdManifestIndex,
    store: &ChunkStore,
    budget: &mut RemainingByteBudget,
    stage: FetchStage,
    now: Instant,
    fetch_result: Result<(), ChunkLoadErrorKind>,
) -> FetchOutcome {
    let options = ChunkPrefetchOptions::default();
    let mut fetcher = manifest_index
        .prepare_chunk_fetcher(store, &options, None, now, budget)
        .expect("should create fetcher");
    fetcher.fetch(budget, stage).unwrap();
    let state = fetcher.state;
    let (load, requested) = recording_load_fn(fetch_result);
    let result = fetcher.finish(&load).unwrap();
    let requested = std::mem::take(&mut *requested.lock());
    FetchOutcome {
        requested,
        result,
        state,
    }
}

/// When the memory budget cannot hold every `FullyLoaded` chunk, only the ones
/// that fit stay protected. This protects the rest from being pinned in memory
/// and lets garbage collection evict them.
#[test]
fn fully_loaded_chunks_drop_protection_when_memory_budget_is_exhausted() {
    let tl = Timeline::new_sequence("frame");
    // Different entity paths keep the chunks from getting merged.
    let chunks: Vec<Arc<Chunk>> = (0..5)
        .map(|i| build_temporal_chunk(&format!("/entity_{i}"), tl, (i as i64 + 1) * 100))
        .collect();

    let (mut store, mut manifest_index) = setup_test_recording(&chunks);

    for chunk in &chunks {
        let events = store.insert_chunk(chunk).unwrap();
        manifest_index.on_events(&store, &events);
    }

    let total_physical_bytes: u64 = store
        .iter_physical_chunks()
        .map(|c| Chunk::total_size_bytes(c.as_ref()))
        .sum();
    assert!(total_physical_bytes > 0);
    let budget_bytes = total_physical_bytes / 2;

    let mut budget = RemainingByteBudget::new(budget_bytes, u64::MAX);
    let outcome = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Everything,
        Instant::now(),
        Ok(()),
    );

    assert!(
        outcome.state.memory_budget_filled,
        "budget should be exhausted with budget {budget_bytes} for {total_physical_bytes} total bytes"
    );
    assert!(
        outcome.requested.is_empty(),
        "fully-loaded chunks should never go through the load callback"
    );
    assert!(
        outcome.result.new_in_transit_chunks.is_empty(),
        "fully-loaded chunks should not transition to InTransit"
    );

    let protected = manifest_index.chunk_prioritizer().protected_chunks();
    assert!(
        protected.roots.len() < chunks.len(),
        "budget fit {} out of {} root chunks; expected fewer than all",
        protected.roots.len(),
        chunks.len()
    );
    assert!(
        !protected.roots.is_empty(),
        "at least one chunk must fit in half the total budget"
    );

    for root_id in &protected.roots {
        assert!(
            chunks.iter().any(|c| c.id() == *root_id),
            "protected root {root_id:?} should be one of the chunks we inserted"
        );
    }
}

/// A used chunk is compacted into a new chunk before the next prefetch.
/// The new chunk is protected and counts against the memory budget.
/// When the protected chunk is compacted again, the protection moves to the new chunk.
#[test]
fn compacted_used_chunk_protects_its_descendant() {
    let tl = Timeline::new_sequence("frame");
    let chunks: Vec<Arc<Chunk>> = (0..3)
        .map(|i| build_temporal_chunk("/entity", tl, (i + 1) * 100))
        .collect();

    let (mut store, mut manifest_index) = setup_test_recording(&chunks);

    let events = store.insert_chunk(&chunks[0]).unwrap();
    manifest_index.on_events(&store, &events);
    store.report_used_physical_chunk_id(chunks[0].id());

    let events = store.insert_chunk(&chunks[1]).unwrap();
    manifest_index.on_events(&store, &events);

    assert!(
        store.physical_chunk(&chunks[0].id()).is_none(),
        "the used chunk should be compacted away"
    );
    let physical: Vec<ChunkId> = store.iter_physical_chunks().map(|c| c.id()).collect();
    assert_eq!(
        physical.len(),
        1,
        "both chunks should be compacted into one"
    );
    let compacted_id = physical[0];
    let compacted_bytes =
        Chunk::total_size_bytes(store.physical_chunk(&compacted_id).unwrap().as_ref());

    let total_bytes = 1_000_000;
    let mut budget = RemainingByteBudget::new(total_bytes, u64::MAX);
    let fetcher = manifest_index
        .prepare_chunk_fetcher(
            &store,
            &ChunkPrefetchOptions::default(),
            None,
            Instant::now(),
            &mut budget,
        )
        .expect("should create fetcher");
    drop(fetcher);

    assert_eq!(
        manifest_index
            .chunk_prioritizer()
            .protected_chunks()
            .physical,
        std::iter::once(compacted_id).collect::<ahash::HashSet<_>>(),
        "only the compacted chunk should be protected"
    );
    assert_eq!(
        budget.remaining_bytes_in_memory,
        total_bytes - compacted_bytes,
        "the compacted chunk should count against the memory budget"
    );

    let events = store.insert_chunk(&chunks[2]).unwrap();
    manifest_index.on_events(&store, &events);

    let physical: Vec<ChunkId> = store.iter_physical_chunks().map(|c| c.id()).collect();
    assert_eq!(physical.len(), 1, "all chunks should be compacted into one");
    assert_ne!(physical[0], compacted_id);
    assert_eq!(
        manifest_index
            .chunk_prioritizer()
            .protected_chunks()
            .physical,
        std::iter::once(physical[0]).collect::<ahash::HashSet<_>>(),
        "the protection should move to the new compacted chunk"
    );
}

/// The static chunk is fetched in the `Indicated` pass rather than the `Required` pass,
/// so it never blocks playback. The remaining temporal chunks stay untouched until an
/// `Everything` pass runs.
#[test]
fn indicated_pass_fetches_static_then_everything_fetches_the_rest() {
    let tl = Timeline::new_sequence("frame");
    let static_chunk = build_static_chunk("/static_entity");
    let temporal_chunks: Vec<Arc<Chunk>> = (0..3)
        .map(|i| build_temporal_chunk("/temporal_entity", tl, (i + 1) * 100))
        .collect();

    let mut all_chunks = vec![Arc::clone(&static_chunk)];
    all_chunks.extend(temporal_chunks.iter().cloned());

    let (store, mut manifest_index) = setup_test_recording(&all_chunks);

    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let required = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Required,
        Instant::now(),
        Ok(()),
    );
    assert!(
        required.requested.is_empty(),
        "Required pass should not load the static chunk"
    );

    let indicated = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Indicated,
        Instant::now(),
        Ok(()),
    );
    assert_eq!(
        indicated.requested,
        vec![static_chunk.id()],
        "Indicated pass should load the static chunk"
    );
    assert_eq!(
        indicated.result.new_in_transit_chunks,
        vec![static_chunk.id()],
        "only the static chunk should transition to InTransit"
    );

    manifest_index.handle_fetch_result(indicated.result);

    let everything = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Everything,
        Instant::now(),
        Ok(()),
    );

    let requested: HashSet<ChunkId> = everything.requested.iter().copied().collect();
    let expected: HashSet<ChunkId> = temporal_chunks.iter().map(|c| c.id()).collect();
    assert_eq!(
        requested, expected,
        "Everything pass should load exactly the remaining temporal chunks"
    );
    assert_eq!(
        everything
            .result
            .new_in_transit_chunks
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        expected,
    );
}

/// With a memory budget that only fits a couple of chunks, the fetcher stops
/// once the budget is full and the load callback sees only that subset, all drawn
/// from the input.
#[test]
fn memory_budget_caps_how_many_chunks_get_loaded() {
    let tl = Timeline::new_sequence("frame");
    let chunks: Vec<Arc<Chunk>> = (0..5)
        .map(|i| build_temporal_chunk("/e", tl, (i + 1) * 100))
        .collect();

    let (store, mut manifest_index) = setup_test_recording(&chunks);

    let manifest = manifest_index.manifest().unwrap();
    let one_chunk_size = manifest.col_chunk_byte_size_uncompressed()[0];
    assert!(
        one_chunk_size > 0,
        "manifest should report nonzero chunk size"
    );
    let budget_bytes = one_chunk_size * 2 + one_chunk_size / 2;

    let mut budget = RemainingByteBudget::new(budget_bytes, u64::MAX);
    let outcome = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Everything,
        Instant::now(),
        Ok(()),
    );

    assert!(
        outcome.state.memory_budget_filled,
        "memory budget should report as filled"
    );
    assert!(
        outcome.requested.len() < chunks.len(),
        "budget should cap the load: got {} out of {}",
        outcome.requested.len(),
        chunks.len()
    );
    assert!(
        !outcome.requested.is_empty(),
        "budget should allow at least one chunk"
    );

    assert_eq!(
        outcome
            .result
            .new_in_transit_chunks
            .iter()
            .copied()
            .collect::<HashSet<_>>(),
        outcome.requested.iter().copied().collect::<HashSet<_>>(),
        "new_in_transit_chunks should match the IDs passed to the load callback"
    );
}

/// A chunk is in transit when another chunk earlier in the priority order goes missing
/// and the on-wire budget has no room for it. The missing chunk isn't requested, but the
/// chunk in transit stays protected and its download isn't canceled.
#[test]
fn in_transit_chunk_stays_protected_when_on_wire_budget_is_full() {
    let tl = Timeline::new_sequence("frame");
    let chunks: Vec<Arc<Chunk>> = (0..3)
        .map(|i| build_temporal_chunk("/entity", tl, (i + 1) * 100))
        .collect();

    let (store, mut manifest_index) = setup_test_recording(&chunks);
    let time_cursor = time_cursor_at_zero(tl);
    let options = ChunkPrefetchOptions {
        max_fetch_stage: FetchStage::Similar(None),
        ..Default::default()
    };
    let (load, requested) = recording_load_fn(Ok(()));

    // Room for a single chunk on the wire.
    store.report_missing_virtual_chunk_id(chunks[0].id());
    manifest_index
        .prefetch_chunks(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut RemainingByteBudget::new(u64::MAX, 1),
            &load,
        )
        .unwrap();
    assert_eq!(*requested.lock(), vec![chunks[0].id()]);
    requested.lock().clear();

    // No room on the wire.
    store.report_missing_virtual_chunk_id(chunks[2].id());
    manifest_index
        .prefetch_chunks(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut RemainingByteBudget::new(u64::MAX, 0),
            &load,
        )
        .unwrap();
    assert!(
        requested.lock().is_empty(),
        "nothing should be requested without on-wire budget"
    );

    assert_eq!(
        manifest_index.chunk_prioritizer().protected_chunks().roots,
        [chunks[0].id(), chunks[2].id()]
            .into_iter()
            .collect::<ahash::HashSet<_>>(),
        "the chunk in transit and the missing chunk should be protected"
    );

    manifest_index.cancel_outdated_requests(0.0);
    assert_eq!(
        manifest_index
            .root_chunk_info(&chunks[0].id())
            .map(|info| info.state),
        Some(LoadState::InTransit { failed_fetches: 0 }),
        "the chunk in transit should not be canceled"
    );
}

/// A chunk is in transit, and a loaded chunk comes after it in the priority order. Once the
/// on-wire budget is used up, the pass stops after the chunk in transit, so the loaded
/// chunk isn't protected.
#[test]
fn protect_stops_after_last_chunk_in_transit() {
    let tl = Timeline::new_sequence("frame");
    let chunks: Vec<Arc<Chunk>> = (0..3)
        .map(|i| build_temporal_chunk("/entity", tl, (i + 1) * 100))
        .collect();

    let (mut store, mut manifest_index) = setup_test_recording(&chunks);
    let events = store.insert_chunk(&chunks[2]).unwrap();
    manifest_index.on_events(&store, &events);

    let time_cursor = time_cursor_at_zero(tl);
    let options = ChunkPrefetchOptions {
        max_fetch_stage: FetchStage::Everything,
        ..Default::default()
    };
    let (load, requested) = recording_load_fn(Ok(()));

    // Room for a single chunk on the wire.
    store.report_missing_virtual_chunk_id(chunks[0].id());
    manifest_index
        .prefetch_chunks(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut RemainingByteBudget::new(u64::MAX, 1),
            &load,
        )
        .unwrap();
    assert_eq!(*requested.lock(), vec![chunks[0].id()]);

    // No room on the wire.
    store.report_missing_virtual_chunk_id(chunks[0].id());
    manifest_index
        .prefetch_chunks(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut RemainingByteBudget::new(u64::MAX, 0),
            &load,
        )
        .unwrap();

    let protected = manifest_index.chunk_prioritizer().protected_chunks();
    assert_eq!(
        protected.roots,
        std::iter::once(chunks[0].id()).collect::<ahash::HashSet<_>>(),
        "only the chunk in transit should be protected"
    );
    assert!(
        !protected.physical.contains(&chunks[2].id()),
        "the loaded chunk after the chunk in transit should not be protected"
    );
}

/// A preview recording misses several chunks and comes before a preview recording that
/// is fully loaded. The on-wire budget fits all missing chunks, but an even share of it
/// doesn't. The loaded preview's unused share goes to the other preview, which then
/// requests all its missing chunks.
#[test]
fn unused_on_wire_share_goes_to_preview_with_missing_chunks() {
    let tl = Timeline::new_sequence("frame");
    let build_chunks = || -> Vec<Arc<Chunk>> {
        (0..3)
            .map(|i| build_temporal_chunk("/entity", tl, (i + 1) * 100))
            .collect()
    };
    let missing_chunks = build_chunks();
    let loaded_chunks = build_chunks();

    let (missing_store, mut missing_index) = setup_test_recording(&missing_chunks);
    let (mut loaded_store, mut loaded_index) = setup_test_recording(&loaded_chunks);

    for chunk in &missing_chunks {
        missing_store.report_missing_virtual_chunk_id(chunk.id());
    }
    for chunk in &loaded_chunks {
        let events = loaded_store.insert_chunk(chunk).unwrap();
        loaded_index.on_events(&loaded_store, &events);
    }

    let chunk_byte_sizes = missing_index.manifest().unwrap().col_chunk_byte_size();
    let on_wire_bytes: u64 = chunk_byte_sizes.iter().sum();
    let largest_chunk_bytes = chunk_byte_sizes.iter().copied().max().unwrap();
    assert!(
        on_wire_bytes / 2 <= on_wire_bytes - largest_chunk_bytes,
        "an even share of the on-wire budget should not fit every missing chunk"
    );
    let mut budget = RemainingByteBudget::new(u64::MAX, on_wire_bytes);
    let options = ChunkPrefetchOptions::default();

    let mut missing = missing_index
        .prepare_chunk_fetcher(&missing_store, &options, None, Instant::now(), &mut budget)
        .unwrap();
    let mut loaded = loaded_index
        .prepare_chunk_fetcher(&loaded_store, &options, None, Instant::now(), &mut budget)
        .unwrap();

    ChunkFetcher::fetch_for_recordings(
        &mut [],
        &mut [&mut missing, &mut loaded],
        &mut [],
        &mut budget,
        options.max_fetch_stage,
    );

    let mut requested = finish_and_take_requested([missing, loaded]);
    requested.sort();
    let mut expected: Vec<ChunkId> = missing_chunks.iter().map(|c| c.id()).collect();
    expected.sort();
    assert_eq!(
        requested, expected,
        "every missing chunk should be requested exactly once"
    );
}

/// Two preview recordings each miss one chunk. The on-wire budget is smaller than a chunk,
/// so an even share of it is smaller than a chunk too. Each preview still requests its
/// missing chunk.
#[test]
fn each_preview_requests_a_chunk_when_its_share_is_smaller_than_a_chunk() {
    let tl = Timeline::new_sequence("frame");
    let first_chunk = build_temporal_chunk("/entity", tl, 100);
    let second_chunk = build_temporal_chunk("/entity", tl, 100);

    let (first_store, mut first_index) = setup_test_recording(std::slice::from_ref(&first_chunk));
    let (second_store, mut second_index) =
        setup_test_recording(std::slice::from_ref(&second_chunk));
    first_store.report_missing_virtual_chunk_id(first_chunk.id());
    second_store.report_missing_virtual_chunk_id(second_chunk.id());

    let mut budget = RemainingByteBudget::new(u64::MAX, 2);
    let options = ChunkPrefetchOptions::default();

    let mut first = first_index
        .prepare_chunk_fetcher(&first_store, &options, None, Instant::now(), &mut budget)
        .unwrap();
    let mut second = second_index
        .prepare_chunk_fetcher(&second_store, &options, None, Instant::now(), &mut budget)
        .unwrap();

    ChunkFetcher::fetch_for_recordings(
        &mut [],
        &mut [&mut first, &mut second],
        &mut [],
        &mut budget,
        options.max_fetch_stage,
    );

    assert_eq!(
        finish_and_take_requested([first, second]),
        vec![first_chunk.id(), second_chunk.id()],
        "each preview should request its missing chunk"
    );
}

/// An active recording and a preview recording each miss a required chunk. The active
/// recording's chunk uses up the memory budget. The preview's required chunk is still
/// requested. The preview's unloaded chunk above the `Required` stage isn't requested,
/// and the preview's state says the memory budget is filled.
#[test]
fn preview_requests_required_chunks_once_memory_budget_is_used_up() {
    let tl = Timeline::new_sequence("frame");
    let active_chunk = build_temporal_chunk("/entity", tl, 100);
    let preview_chunk = build_temporal_chunk("/entity", tl, 100);

    // Static chunks are in the `Indicated` stage, above `Required`.
    let preview_static_chunk = build_static_chunk("/static");

    let (active_store, mut active_index) =
        setup_test_recording(std::slice::from_ref(&active_chunk));
    let (preview_store, mut preview_index) = setup_test_recording(&[
        Arc::clone(&preview_chunk),
        Arc::clone(&preview_static_chunk),
    ]);
    active_store.report_missing_virtual_chunk_id(active_chunk.id());
    preview_store.report_missing_virtual_chunk_id(preview_chunk.id());

    let active_chunk_bytes = active_index
        .manifest()
        .unwrap()
        .col_chunk_byte_size_uncompressed()
        .iter()
        .sum();
    let mut budget = RemainingByteBudget::new(active_chunk_bytes, u64::MAX);
    let options = ChunkPrefetchOptions::default();

    let mut active = active_index
        .prepare_chunk_fetcher(&active_store, &options, None, Instant::now(), &mut budget)
        .unwrap();
    let mut preview = preview_index
        .prepare_chunk_fetcher(&preview_store, &options, None, Instant::now(), &mut budget)
        .unwrap();

    ChunkFetcher::fetch_for_recordings(
        &mut [&mut active],
        &mut [&mut preview],
        &mut [],
        &mut budget,
        options.max_fetch_stage,
    );

    let preview_state = preview.state;

    assert_eq!(
        finish_and_take_requested([active, preview]),
        vec![active_chunk.id(), preview_chunk.id()],
        "only the two required chunks should be requested"
    );
    assert!(
        preview_state.memory_budget_filled,
        "the preview's state should say the memory budget is filled"
    );
}

/// A recording has an unloaded chunk that is bigger than the whole memory budget, and the
/// on-wire budget has no room. The chunk isn't requested, and the state says some chunks
/// are too big.
#[test]
fn some_chunks_too_big_is_set_when_on_wire_budget_is_full() {
    let chunk = build_static_chunk("/entity");
    let (store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));

    let mut budget = RemainingByteBudget::new(1, 0);
    let outcome = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Everything,
        Instant::now(),
        Ok(()),
    );

    assert!(
        outcome.requested.is_empty(),
        "a chunk bigger than the memory budget should not be requested"
    );
    assert!(
        outcome.state.some_chunks_too_big,
        "the state should say some chunks are too big"
    );
}

/// With a duration cap on `Similar`, only chunks the time cursor would reach
/// within that duration get fetched. Chunks further ahead on the timeline
/// stay untouched until a later pass asks for them.
#[test]
fn similar_stage_skips_chunks_beyond_reach_time() {
    let tl = Timeline::new_sequence("frame");
    // Same entity on every chunk so reporting one missing seeds interest for
    // all of them. The time query only classifies interesting chunks as
    // `Similar`.
    let chunks: Vec<Arc<Chunk>> = (0..5)
        .map(|i| build_temporal_chunk("/entity", tl, (i + 1) * 100))
        .collect();

    let (store, mut manifest_index) = setup_test_recording(&chunks);
    store.report_missing_virtual_chunk_id(chunks[0].id());

    // Chunks are spaced so that reach time equals `speed * frame`, i.e.
    // cap of 3s keeps chunks 0..=2 and drops chunks 3..=4.
    let time_cursor = PrefetchTimeCursor {
        time_cursor: (tl, TimeInt::new_temporal(0)).into(),
        speed_if_unpaused: 100.0,
        loop_range: None,
    };

    let options = ChunkPrefetchOptions::default();
    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let mut fetcher = manifest_index
        .prepare_chunk_fetcher(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut budget,
        )
        .expect("should create fetcher");

    fetcher
        .fetch(
            &mut budget,
            FetchStage::Similar(Some(Duration::from_secs(3))),
        )
        .unwrap();
    let (load, requested) = recording_load_fn(Ok(()));
    let _result = fetcher.finish(&load).unwrap();
    let requested: HashSet<ChunkId> = requested.lock().iter().copied().collect();

    let within_cap: HashSet<ChunkId> = chunks[..=2].iter().map(|c| c.id()).collect();
    let beyond_cap: HashSet<ChunkId> = chunks[3..].iter().map(|c| c.id()).collect();
    assert!(within_cap.is_subset(&requested));
    assert!(beyond_cap.is_disjoint(&requested));
}

/// Without a duration cap, `Similar(None)` fetches every chunk the time
/// query classifies as similar, regardless of where they sit on the timeline.
#[test]
fn similar_stage_without_time_cap_fetches_all_reachable_chunks() {
    let tl = Timeline::new_sequence("frame");
    let chunks: Vec<Arc<Chunk>> = (0..5)
        .map(|i| build_temporal_chunk("/entity", tl, (i + 1) * 100))
        .collect();

    let (store, mut manifest_index) = setup_test_recording(&chunks);
    store.report_missing_virtual_chunk_id(chunks[0].id());

    let time_cursor = PrefetchTimeCursor {
        time_cursor: (tl, TimeInt::new_temporal(0)).into(),
        speed_if_unpaused: 100.0,
        loop_range: None,
    };

    let options = ChunkPrefetchOptions::default();
    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let mut fetcher = manifest_index
        .prepare_chunk_fetcher(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut budget,
        )
        .expect("should create fetcher");

    fetcher
        .fetch(&mut budget, FetchStage::Similar(None))
        .unwrap();
    let (load, requested) = recording_load_fn(Ok(()));
    let _result = fetcher.finish(&load).unwrap();
    let requested: HashSet<ChunkId> = requested.lock().iter().copied().collect();

    let expected: HashSet<ChunkId> = chunks.iter().map(|c| c.id()).collect();
    assert_eq!(requested, expected);
}

/// During loop playback, reach time for a chunk before the cursor is the
/// wrap-around time through the loop. Chunks outside the loop are
/// considered unreachable and are skipped whenever the cap is finite.
#[test]
fn similar_stage_honours_loop_wrap_around_and_excludes_chunks_outside_loop() {
    let tl = Timeline::new_sequence("frame");
    // The chunks span every `TimeRangeStage` relative to the cursor and the
    // loop. First a chunk in `BeforeCursorOutsideLoop`, then one in
    // `BeforeCursor` whose reach time wraps around through the loop, then
    // three in `AfterCursor` covering the cursor, mid-loop, and the loop
    // end, then a final one in `AfterCursorOutsideLoop`.
    let chunks: Vec<Arc<Chunk>> = [100, 450, 500, 600, 700, 900]
        .into_iter()
        .map(|t| build_temporal_chunk("/entity", tl, t))
        .collect();

    let (store, mut manifest_index) = setup_test_recording(&chunks);
    // Report a chunk that sits in `BeforeCursorOutsideLoop` as missing so
    // the `Required` pass picks it up and also seeds interest for the rest.
    store.report_missing_virtual_chunk_id(chunks[0].id());

    let time_cursor = PrefetchTimeCursor {
        time_cursor: (tl, TimeInt::new_temporal(500)).into(),
        speed_if_unpaused: 100.0,
        loop_range: Some(AbsoluteTimeRange::new(
            TimeInt::new_temporal(400),
            TimeInt::new_temporal(700),
        )),
    };

    let options = ChunkPrefetchOptions::default();
    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let mut fetcher = manifest_index
        .prepare_chunk_fetcher(
            &store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut budget,
        )
        .expect("should create fetcher");

    // Cap picked so the wrap-around chunk fits but chunks outside the loop
    // do not. Their reach time is unreachable under loop playback.
    fetcher
        .fetch(
            &mut budget,
            FetchStage::Similar(Some(Duration::from_secs(3))),
        )
        .unwrap();
    let (load, requested) = recording_load_fn(Ok(()));
    let _result = fetcher.finish(&load).unwrap();
    let requested: HashSet<ChunkId> = requested.lock().iter().copied().collect();

    // The `Required` chunk and every chunk inside the loop should be
    // fetched. The chunk past the loop end in `AfterCursorOutsideLoop`
    // should not.
    let inside_loop_and_required: HashSet<ChunkId> = chunks[..5].iter().map(|c| c.id()).collect();
    assert!(inside_loop_and_required.is_subset(&requested));
    assert!(!requested.contains(&chunks[5].id()));
}

struct FetchEverythingOutcome {
    requested: Vec<ChunkId>,
    next_retry_time: Option<Instant>,
}

/// Fetches everything at `now` with an unlimited budget, and marks the requested
/// chunks as in transit.
///
/// Every request resolves right away to `fetch_result`, and is received before returning.
fn fetch_everything_at(
    manifest_index: &mut RrdManifestIndex,
    store: &ChunkStore,
    now: Instant,
    fetch_result: Result<(), ChunkLoadErrorKind>,
) -> FetchEverythingOutcome {
    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let outcome = run_fetch(
        manifest_index,
        store,
        &mut budget,
        FetchStage::Everything,
        now,
        fetch_result,
    );
    let next_retry_time = outcome.result.next_retry_time;
    manifest_index.handle_fetch_result(outcome.result);
    assert!(
        manifest_index
            .receive_finished_requests(0.0, now)
            .chunks
            .is_empty()
    );

    FetchEverythingOutcome {
        requested: outcome.requested,
        next_retry_time,
    }
}

fn load_state(manifest_index: &RrdManifestIndex, chunk_id: ChunkId) -> LoadState {
    manifest_index.root_chunks[&chunk_id].state
}

/// The retry time of a chunk whose last fetch failed.
fn retry_time(manifest_index: &RrdManifestIndex, chunk_id: ChunkId) -> Instant {
    match load_state(manifest_index, chunk_id) {
        LoadState::Failed { retry_time, .. } => retry_time,
        state => panic!("Expected a failed chunk, got {state:?}"),
    }
}

/// A fetch fails. A fetch before the retry time does not request the chunk and gives the
/// retry time. A fetch at the retry time requests the chunk again.
#[test]
fn failed_fetch_is_requested_again_at_retry_time() {
    let chunk = build_temporal_chunk("/e", Timeline::new_sequence("frame"), 100);
    let (store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));

    let failed_time = Instant::now();
    let failed = fetch_everything_at(
        &mut manifest_index,
        &store,
        failed_time,
        Err(ChunkLoadErrorKind::Retryable),
    );
    assert_eq!(failed.requested, vec![chunk.id()]);

    let retry_time = retry_time(&manifest_index, chunk.id());
    assert!(failed_time < retry_time);

    let before_retry = failed_time + (retry_time - failed_time) / 2;
    let early = fetch_everything_at(&mut manifest_index, &store, before_retry, Ok(()));
    assert!(early.requested.is_empty());
    assert_eq!(early.next_retry_time, Some(retry_time));

    let retry = fetch_everything_at(&mut manifest_index, &store, retry_time, Ok(()));
    assert_eq!(retry.requested, vec![chunk.id()]);
    assert_eq!(retry.next_retry_time, None);
}

/// A fetch fails, and the chunk gets loaded some other way before its retry time.
/// A fetch at the retry time then does not request the chunk.
#[test]
fn loaded_chunk_is_not_requested_again_at_retry_time() {
    let chunk = build_temporal_chunk("/e", Timeline::new_sequence("frame"), 100);
    let (mut store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));

    fetch_everything_at(
        &mut manifest_index,
        &store,
        Instant::now(),
        Err(ChunkLoadErrorKind::Retryable),
    );
    let retry_time = retry_time(&manifest_index, chunk.id());

    let events = store.insert_chunk(&chunk).unwrap();
    manifest_index.on_events(&store, &events);
    assert_eq!(
        load_state(&manifest_index, chunk.id()),
        LoadState::FullyLoaded
    );

    let retry = fetch_everything_at(&mut manifest_index, &store, retry_time, Ok(()));
    assert!(retry.requested.is_empty());
    assert_eq!(retry.next_retry_time, None);
}

/// A chunk fails to fetch twice in a row, then gets loaded and garbage collected.
/// The next failed fetch of the chunk waits the first retry delay again.
#[test]
fn loaded_chunk_starts_over_at_the_first_retry_delay() {
    let chunk = build_temporal_chunk("/e", Timeline::new_sequence("frame"), 100);
    let (mut store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));

    fetch_everything_at(
        &mut manifest_index,
        &store,
        Instant::now(),
        Err(ChunkLoadErrorKind::Retryable),
    );
    let first_retry_time = retry_time(&manifest_index, chunk.id());
    fetch_everything_at(
        &mut manifest_index,
        &store,
        first_retry_time,
        Err(ChunkLoadErrorKind::Retryable),
    );
    let second_retry_time = retry_time(&manifest_index, chunk.id());
    assert!(FIRST_RETRY_DELAY < second_retry_time - first_retry_time);

    let events = store.insert_chunk(&chunk).unwrap();
    manifest_index.on_events(&store, &events);
    let (events, _) = store.gc(&re_chunk_store::GarbageCollectionOptions::gc_everything());
    manifest_index.on_events(&store, &events);
    assert_eq!(load_state(&manifest_index, chunk.id()), LoadState::Unloaded);

    let failed_time = second_retry_time + Duration::from_secs(100);
    fetch_everything_at(
        &mut manifest_index,
        &store,
        failed_time,
        Err(ChunkLoadErrorKind::Retryable),
    );
    assert_eq!(
        retry_time(&manifest_index, chunk.id()),
        failed_time + FIRST_RETRY_DELAY
    );
}

/// A fetch fails permanently. The chunk is never requested again, and no retry is scheduled.
#[test]
fn permanently_failed_chunk_is_never_requested_again() {
    let chunk = build_temporal_chunk("/e", Timeline::new_sequence("frame"), 100);
    let (store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));

    let failed_time = Instant::now();
    let failed = fetch_everything_at(
        &mut manifest_index,
        &store,
        failed_time,
        Err(ChunkLoadErrorKind::Permanent),
    );
    assert_eq!(failed.requested, vec![chunk.id()]);
    assert_eq!(
        load_state(&manifest_index, chunk.id()),
        LoadState::Abandoned
    );

    let later = failed_time + MAX_RETRY_DELAY * 2;
    let retry = fetch_everything_at(&mut manifest_index, &store, later, Ok(()));
    assert!(retry.requested.is_empty());
    assert_eq!(retry.next_retry_time, None);
}

/// A required chunk fails permanently. Prefetching no longer reports missing required
/// chunks, so the recording stops buffering.
#[test]
fn permanently_failed_required_chunk_does_not_keep_the_recording_buffering() {
    let tl = Timeline::new_sequence("frame");
    let chunk = build_temporal_chunk("/entity", tl, 0);
    let (store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));
    let now = Instant::now();

    store.report_missing_virtual_chunk_id(chunk.id());
    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let outcome = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Required,
        now,
        Err(ChunkLoadErrorKind::Permanent),
    );
    assert_eq!(outcome.requested, [chunk.id()]);
    assert_eq!(outcome.state.all_required_are_loaded, Some(false));
    manifest_index.handle_fetch_result(outcome.result);
    let received = manifest_index.receive_finished_requests(0.0, now);
    assert!(received.chunks.is_empty());

    store.report_missing_virtual_chunk_id(chunk.id());
    let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
    let outcome = run_fetch(
        &mut manifest_index,
        &store,
        &mut budget,
        FetchStage::Required,
        now,
        Ok(()),
    );
    assert!(outcome.requested.is_empty());
    assert_ne!(outcome.state.all_required_are_loaded, Some(false));
}

/// A delivered chunk that the store did not add is abandoned, so it does not stay in transit.
#[test]
fn delivered_chunk_the_store_did_not_add_is_abandoned() {
    let chunk = build_temporal_chunk("/e", Timeline::new_sequence("frame"), 100);
    let (_store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));
    manifest_index
        .root_chunks
        .get_mut(&chunk.id())
        .expect("chunk is in the index")
        .state = LoadState::InTransit { failed_fetches: 0 };

    manifest_index.abandon_roots_not_added(&[chunk.id()]);

    assert_eq!(
        load_state(&manifest_index, chunk.id()),
        LoadState::Abandoned
    );
}

/// A request for a healthy chunk and a chunk that cannot load fails permanently. At the
/// retry time each chunk is requested alone: the healthy one loads, and only the other one
/// is abandoned.
#[test]
fn permanent_failure_of_a_batch_abandons_only_the_chunk_that_fails_alone() {
    let tl = Timeline::new_sequence("frame");
    let healthy = build_temporal_chunk("/healthy", tl, 100);
    let broken = build_temporal_chunk("/broken", tl, 100);
    let (store, mut manifest_index) =
        setup_test_recording(&[Arc::clone(&healthy), Arc::clone(&broken)]);

    let requests = Arc::new(re_mutex::Mutex::new(Vec::<Vec<ChunkId>>::new()));
    let load = {
        let requests = Arc::clone(&requests);
        let healthy = Arc::clone(&healthy);
        let broken_id = broken.id();
        move |rb: RecordBatch| {
            let ids = chunk_ids_in_batch(&rb);
            let result = if ids.contains(&broken_id) {
                Err(ChunkLoadErrorKind::Permanent)
            } else {
                Ok(vec![(*healthy).clone()])
            };
            requests.lock().push(ids);
            ChunkPromise::from_ready(result)
        }
    };
    let options = ChunkPrefetchOptions::default();
    let mut fetch_at = |now: Instant| {
        let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
        let mut fetcher = manifest_index
            .prepare_chunk_fetcher(&store, &options, None, now, &mut budget)
            .expect("should create fetcher");
        fetcher.fetch(&mut budget, FetchStage::Everything).unwrap();
        let result = fetcher.finish(&load).unwrap();
        manifest_index.handle_fetch_result(result);
        let received = manifest_index.receive_finished_requests(0.0, now);
        (
            std::mem::take(&mut *requests.lock()),
            received.loaded_root_chunks,
        )
    };

    let now = Instant::now();
    let (first_requests, loaded) = fetch_at(now);
    assert_eq!(first_requests.len(), 1);
    assert_eq!(first_requests[0].len(), 2);
    assert!(loaded.is_empty());

    let (retry_requests, loaded) = fetch_at(now + MAX_RETRY_DELAY);
    assert_eq!(retry_requests.len(), 2);
    assert!(retry_requests.iter().all(|ids| ids.len() == 1));
    assert_eq!(loaded, [healthy.id()]);
    assert_eq!(
        load_state(&manifest_index, broken.id()),
        LoadState::Abandoned
    );
}

/// Two healthy chunks are requested alone after a batch with a chunk that cannot load failed.
/// Once they load and are evicted, they are requested together again.
#[test]
fn chunk_that_loaded_alone_is_batched_again_after_eviction() {
    let tl = Timeline::new_sequence("frame");
    let healthy_a = build_temporal_chunk("/healthy_a", tl, 100);
    let healthy_b = build_temporal_chunk("/healthy_b", tl, 100);
    let broken = build_temporal_chunk("/broken", tl, 100);
    let (mut store, mut manifest_index) = setup_test_recording(&[
        Arc::clone(&healthy_a),
        Arc::clone(&healthy_b),
        Arc::clone(&broken),
    ]);

    let requests = Arc::new(re_mutex::Mutex::new(Vec::<Vec<ChunkId>>::new()));
    let load = {
        let requests = Arc::clone(&requests);
        let healthy: Vec<Arc<Chunk>> = vec![Arc::clone(&healthy_a), Arc::clone(&healthy_b)];
        let broken_id = broken.id();
        move |rb: RecordBatch| {
            let ids = chunk_ids_in_batch(&rb);
            let result = if ids.contains(&broken_id) {
                Err(ChunkLoadErrorKind::Permanent)
            } else {
                Ok(healthy
                    .iter()
                    .filter(|chunk| ids.contains(&chunk.id()))
                    .map(|chunk| (**chunk).clone())
                    .collect())
            };
            requests.lock().push(ids);
            ChunkPromise::from_ready(result)
        }
    };
    let options = ChunkPrefetchOptions::default();
    let fetch_at = |store: &mut ChunkStore, manifest_index: &mut RrdManifestIndex, now| {
        let mut budget = RemainingByteBudget::new(u64::MAX, u64::MAX);
        let mut fetcher = manifest_index
            .prepare_chunk_fetcher(store, &options, None, now, &mut budget)
            .expect("should create fetcher");
        fetcher.fetch(&mut budget, FetchStage::Everything).unwrap();
        let result = fetcher.finish(&load).unwrap();
        manifest_index.handle_fetch_result(result);
        let received = manifest_index.receive_finished_requests(0.0, now);
        for chunk in received.chunks {
            let events = store.insert_chunk(&Arc::new(chunk)).unwrap();
            manifest_index.on_events(store, &events);
        }
        manifest_index.abandon_roots_not_added(&received.loaded_root_chunks);
        std::mem::take(&mut *requests.lock())
    };

    let now = Instant::now();
    let first_requests = fetch_at(&mut store, &mut manifest_index, now);
    assert_eq!(first_requests.len(), 1);

    let retry_requests = fetch_at(&mut store, &mut manifest_index, now + MAX_RETRY_DELAY);
    assert_eq!(retry_requests.len(), 3);
    assert_eq!(
        load_state(&manifest_index, healthy_a.id()),
        LoadState::FullyLoaded
    );
    assert_eq!(
        load_state(&manifest_index, healthy_b.id()),
        LoadState::FullyLoaded
    );

    let (events, _) = store.gc(&re_chunk_store::GarbageCollectionOptions::gc_everything());
    manifest_index.on_events(&store, &events);

    let reload_requests = fetch_at(&mut store, &mut manifest_index, now + MAX_RETRY_DELAY * 2);
    assert_eq!(reload_requests.len(), 1);
    let reloaded: HashSet<ChunkId> = reload_requests[0].iter().copied().collect();
    assert_eq!(reloaded, HashSet::from([healthy_a.id(), healthy_b.id()]));
}

/// Evicting part of an abandoned chunk keeps it abandoned, so it is not fetched again.
#[test]
fn evicting_an_abandoned_chunk_keeps_it_abandoned() {
    let chunk = build_temporal_chunk("/e", Timeline::new_sequence("frame"), 100);
    let (mut store, mut manifest_index) = setup_test_recording(std::slice::from_ref(&chunk));
    store.insert_chunk(&chunk).unwrap();
    manifest_index
        .root_chunks
        .get_mut(&chunk.id())
        .expect("chunk is in the index")
        .state = LoadState::Abandoned;

    let (events, _) = store.gc(&re_chunk_store::GarbageCollectionOptions::gc_everything());
    assert!(!events.is_empty());
    manifest_index.on_events(&store, &events);

    assert_eq!(
        load_state(&manifest_index, chunk.id()),
        LoadState::Abandoned
    );
}

/// An active recording misses a required chunk that uses up the on-wire budget. In a stage
/// above the preview stage it has a loaded chunk ahead of the time cursor, and a chunk in
/// transit after that. A preview recording has loaded chunks within the preview stage. The
/// memory budget doesn't fit all loaded chunks, so the preview's chunks stay protected and
/// the active recording's chunk ahead of the time cursor doesn't.
#[test]
fn preview_stage_is_protected_before_later_active_stages() {
    let tl = Timeline::new_sequence("frame");

    // All three chunks are on the same entity, so a missing chunk makes the other two part
    // of a `Similar` stage. The loaded chunk and the chunk in transit are above
    // `FetchStage::MAX_PREVIEW`, and the loaded chunk comes first in the priority order.
    let missing_chunk = build_temporal_chunk("/entity", tl, 100);
    let ahead_chunk = build_temporal_chunk("/entity", tl, 2000);
    let in_transit_chunk = build_temporal_chunk("/entity", tl, 2500);
    let (mut active_store, mut active_index) = setup_test_recording(&[
        Arc::clone(&missing_chunk),
        Arc::clone(&ahead_chunk),
        Arc::clone(&in_transit_chunk),
    ]);
    let events = active_store.insert_chunk(&ahead_chunk).unwrap();
    active_index.on_events(&active_store, &events);

    let options = ChunkPrefetchOptions::default();
    let time_cursor = time_cursor_at_zero(tl);
    let (load, requested) = recording_load_fn(Ok(()));

    // Room for a single chunk on the wire.
    active_store.report_missing_virtual_chunk_id(in_transit_chunk.id());
    active_index
        .prefetch_chunks(
            &active_store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut RemainingByteBudget::new(u64::MAX, 1),
            &load,
        )
        .unwrap();
    assert_eq!(*requested.lock(), vec![in_transit_chunk.id()]);
    requested.lock().clear();

    active_store.report_missing_virtual_chunk_id(missing_chunk.id());

    // Static chunks are in the `Indicated` stage, below `FetchStage::MAX_PREVIEW`.
    // Different entity paths keep the chunks from getting merged.
    let preview_chunks: Vec<Arc<Chunk>> = (0..2)
        .map(|i| build_static_chunk(&format!("/static_{i}")))
        .collect();
    let (mut preview_store, mut preview_index) = setup_test_recording(&preview_chunks);
    for chunk in &preview_chunks {
        let events = preview_store.insert_chunk(chunk).unwrap();
        preview_index.on_events(&preview_store, &events);
    }

    let manifest = active_index.manifest().unwrap();
    let missing_row = manifest
        .col_chunk_ids()
        .iter()
        .position(|id| *id == missing_chunk.id())
        .expect("missing chunk should be in the manifest");
    let missing_chunk_bytes = manifest.col_chunk_byte_size_uncompressed()[missing_row];
    let ahead_chunk_bytes: u64 = active_store
        .iter_physical_chunks()
        .map(|c| Chunk::total_size_bytes(c.as_ref()))
        .sum();
    let preview_bytes: u64 = preview_store
        .iter_physical_chunks()
        .map(|c| Chunk::total_size_bytes(c.as_ref()))
        .sum();
    assert!(
        ahead_chunk_bytes <= preview_bytes,
        "the memory budget should fit the missing chunk and the chunk ahead of the time cursor"
    );

    // Room for a single chunk on the wire. The memory budget fits the missing chunk and
    // the preview's chunks with one byte to spare.
    let mut budget = RemainingByteBudget::new(missing_chunk_bytes + preview_bytes + 1, 1);

    let mut active = active_index
        .prepare_chunk_fetcher(
            &active_store,
            &options,
            Some(time_cursor),
            Instant::now(),
            &mut budget,
        )
        .unwrap();
    let mut preview = preview_index
        .prepare_chunk_fetcher(&preview_store, &options, None, Instant::now(), &mut budget)
        .unwrap();

    ChunkFetcher::fetch_for_recordings(
        &mut [&mut active],
        &mut [&mut preview],
        &mut [],
        &mut budget,
        options.max_fetch_stage,
    );

    assert_eq!(
        finish_and_take_requested([active, preview]),
        vec![missing_chunk.id()],
        "only the missing chunk should be requested"
    );

    let expected_preview: ahash::HashSet<ChunkId> = preview_chunks.iter().map(|c| c.id()).collect();
    assert_eq!(
        preview_index
            .chunk_prioritizer()
            .protected_chunks()
            .physical,
        expected_preview,
        "every preview chunk should be protected"
    );
    assert_eq!(
        active_index.chunk_prioritizer().protected_chunks().physical,
        ahash::HashSet::default(),
        "the active recording's chunk ahead of the time cursor should not be protected"
    );
}
