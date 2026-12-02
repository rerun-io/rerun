//! `FindChunks` tests for the redap test suite, run against Rerun DB Local and Rerun DB.
//!
//! Each test registers a small dataset, then checks the exact chunk ids `FindChunks` returns.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use arrow::array::RecordBatch;
use arrow::datatypes::Schema;
use futures::StreamExt as _;
use itertools::izip;
use re_chunk::{Chunk, RowId, TimePoint};
use re_chunk_store::{ChunkTrackingMode, LatestAtQuery};
use re_datafusion::DataframeQueryTableProvider;
use re_log_types::example_components::{MyLabel, MyPoint, MyPoints};
use re_log_types::{EntityPath, TimeInt, TimeType, build_frame_nr};
use re_protos::capabilities::{DATASET_FIND_CHUNKS, ServerCapabilities};
use re_protos::cloud::v1alpha1::ext::{
    ChunkCandidatesDataframe, ChunkMode, ComponentSelection, ContentSelection, DirectUrlMode,
    EntitySelection, FillMode, FindChunksRequest, RangeSelection, SampleTimes, SegmentSelection,
};
use re_protos::cloud::v1alpha1::rerun_cloud_service_server::RerunCloudService;
use re_protos::headers::RerunHeadersInjectorExt as _;
use re_redap_client::{Connection, ConnectionRegistry};
use re_types_core::archetypes::Clear;
use re_types_core::{ArrowDataType as _, ChunkId, LayerName, SegmentId};

use crate::tests::common::{
    DataSourcesDefinition, LayerDefinition, RerunCloudServiceExt as _, concat_record_batches,
    entry_name,
};
use crate::utils::rerun::next_chunk_id_generator;
use crate::utils::{
    assert_one_empty_batch, chunk_ids, point_chunk, query_cache, register_chunks_dataset,
    register_layered_dataset, register_mixed_timelines_dataset, register_per_segment_dataset,
    register_simple_dataset,
};

// --- Request builders ---

fn static_request(segments: SegmentSelection) -> FindChunksRequest {
    FindChunksRequest {
        contents: ContentSelection::All,
        mode: ChunkMode::Static { segments },
        direct_url_mode: DirectUrlMode::Signed,
        scope: re_protos::cloud::v1alpha1::DatasetQueryScope::Full,
    }
}

pub fn range_request(
    timeline: &'static str,
    start_inclusive: Option<TimeInt>,
    end_inclusive: Option<TimeInt>,
    fill_mode: FillMode,
    segments: SegmentSelection,
) -> FindChunksRequest {
    FindChunksRequest {
        contents: ContentSelection::All,
        mode: ChunkMode::Range {
            segments,
            range: RangeSelection {
                timeline: timeline.into(),
                start_inclusive,
                end_inclusive,
                fill_mode,
            },
        },
        direct_url_mode: DirectUrlMode::Signed,
        scope: re_protos::cloud::v1alpha1::DatasetQueryScope::Full,
    }
}

pub fn samples_request(
    timeline: &'static str,
    segments: BTreeMap<SegmentId, BTreeSet<TimeInt>>,
    fill_mode: FillMode,
) -> FindChunksRequest {
    FindChunksRequest {
        contents: ContentSelection::All,
        mode: ChunkMode::Samples {
            timeline: timeline.into(),
            segments: SampleTimes::new(segments).expect("valid sample times"),
            fill_mode,
        },
        direct_url_mode: DirectUrlMode::Signed,
        scope: re_protos::cloud::v1alpha1::DatasetQueryScope::Full,
    }
}

// --- Wire round-trip helpers ---

async fn find_chunks_batches_wire<T: RerunCloudService>(
    service: &T,
    dataset_name: &str,
    wire: re_protos::cloud::v1alpha1::FindChunksRequest,
) -> Vec<RecordBatch> {
    service
        .find_chunks(tonic::Request::new(wire).with_entry_name(entry_name(dataset_name)))
        .await
        .unwrap_or_else(|err| panic!("find_chunks must succeed: {err}"))
        .into_inner()
        .map(|resp| resp.unwrap_or_else(|err| panic!("find_chunks stream must not error: {err}")))
        .filter_map(|resp| futures::future::ready(resp.data))
        .map(|dfp| dfp.try_into().expect("valid record batch"))
        .collect()
        .await
}

pub async fn find_chunks_batches<T: RerunCloudService>(
    service: &T,
    dataset_name: &str,
    request: FindChunksRequest,
) -> Vec<RecordBatch> {
    find_chunks_batches_wire(service, dataset_name, request.into()).await
}

async fn find_chunks_error<T: RerunCloudService>(
    service: &T,
    dataset_name: &str,
    request: FindChunksRequest,
) -> tonic::Status {
    let wire: re_protos::cloud::v1alpha1::FindChunksRequest = request.into();
    find_chunks_wire_error(service, dataset_name, wire).await
}

async fn find_chunks_wire_error<T: RerunCloudService>(
    service: &T,
    dataset_name: &str,
    wire: re_protos::cloud::v1alpha1::FindChunksRequest,
) -> tonic::Status {
    match service
        .find_chunks(tonic::Request::new(wire).with_entry_name(entry_name(dataset_name)))
        .await
    {
        Ok(_) => panic!("expected find_chunks to fail with an error, got Ok"),
        Err(err) => err,
    }
}

pub async fn find_chunks_ids<T: RerunCloudService>(
    service: &T,
    dataset_name: &str,
    request: FindChunksRequest,
) -> BTreeSet<ChunkId> {
    chunk_ids(&find_chunks_batches(service, dataset_name, request).await)
}

// --- Expected chunk ids ---
//
// The test recordings (`create_simple_recording` and `create_simple_recording_one_chunk_per_frame`
// in `utils/rerun.rs`) number their chunks in a fixed order, starting from a per-recording
// `tuid_prefix`. These helpers recompute the same ids.

/// Chunk ids `create_simple_recording` assigns for `entity_count` entities, in entity order:
/// one `(temporal, static)` pair per entity.
fn simple_recording_chunk_ids(tuid_prefix: u64, entity_count: usize) -> Vec<(ChunkId, ChunkId)> {
    let mut next_chunk_id = next_chunk_id_generator(tuid_prefix);
    (0..entity_count)
        .map(|_| (next_chunk_id(), next_chunk_id()))
        .collect()
}

/// Chunk ids `create_simple_recording_one_chunk_per_frame` assigns for its one entity: four
/// temporal chunks (frame offsets 10, 20, 30, 40, in that order) plus one static chunk.
pub fn one_chunk_per_frame_ids(tuid_prefix: u64) -> ([ChunkId; 4], ChunkId) {
    let mut next_chunk_id = next_chunk_id_generator(tuid_prefix);
    let temporal = [
        next_chunk_id(),
        next_chunk_id(),
        next_chunk_id(),
        next_chunk_id(),
    ];
    (temporal, next_chunk_id())
}

// --- Samples resolution fixtures ---

/// A chunk of one `MyPoints` point on `entity`, on `frame_nr` at `time`, or static for `None`.
///
/// `n` is the position in logging order: row ids grow with it.
fn single_point_chunk(n: u64, entity: &str, time: Option<i64>, value: f32) -> Chunk {
    point_chunk(
        sample_chunk_id(n),
        entity,
        &[(
            sample_row_id(n),
            time,
            &[(&MyPoints::descriptor_points(), value)],
        )],
    )
}

/// A static chunk on `entity` whose `MyPoints` points column holds a single null.
///
/// The chunk also holds a label: a chunk without any value is not a valid store insertion.
fn all_null_static_chunk(n: u64, entity: &str) -> Chunk {
    let points = MyPoints::descriptor_points();
    Chunk::builder_with_id(sample_chunk_id(n), entity)
        .with_sparse_component_batches(
            sample_row_id(n),
            TimePoint::STATIC,
            [
                (points.clone(), None),
                (
                    MyPoints::descriptor_labels(),
                    Some(&[MyLabel("label".to_owned())] as _),
                ),
            ],
        )
        .build_with_datatypes(&std::iter::once((points, MyPoint::arrow_data_type())).collect())
        .expect("a column of nulls keeps its descriptor")
}

/// A static chunk on `entity` that holds a `MyPoints` label and no points.
fn static_label_chunk(n: u64, entity: &str) -> Chunk {
    Chunk::builder_with_id(sample_chunk_id(n), entity)
        .with_sparse_component_batches(
            sample_row_id(n),
            TimePoint::STATIC,
            [(
                MyPoints::descriptor_labels(),
                Some(&[MyLabel("label".to_owned())] as _),
            )],
        )
        .build()
        .expect("valid label chunk")
}

/// A non-recursive clear of `entity` at `time` on `frame_nr`.
fn flat_clear_chunk(n: u64, entity: &str, time: i64) -> Chunk {
    Chunk::builder_with_id(sample_chunk_id(n), entity)
        .with_archetype(
            sample_row_id(n),
            [build_frame_nr(TimeInt::new_temporal(time))],
            &Clear::flat(),
        )
        .build()
        .expect("valid clear chunk")
}

fn sample_chunk_id(n: u64) -> ChunkId {
    ChunkId::from_tuid(re_tuid::Tuid::from_nanos_and_inc(1, n))
}

fn sample_row_id(n: u64) -> RowId {
    RowId::from_tuid(re_tuid::Tuid::from_nanos_and_inc(2, n))
}

/// Registers `chunks` as one segment, asks for the `MyPoints` points of `entity` with `Samples`
/// and latest-at fill at `sample_time`, and checks the contract: the SDK's latest-at over the
/// returned candidates gives the same result as over all `chunks`.
///
/// `expected_value` is the point's value that result must hold, or `None` if it must hold no
/// point.
async fn assert_samples_resolve_like_full_store(
    service: &impl RerunCloudService,
    dataset_name: &str,
    chunks: Vec<Chunk>,
    entity: &str,
    sample_time: i64,
    expected_value: Option<f32>,
) {
    let segment_id = "my_segment";
    let component = MyPoints::descriptor_points().component;
    let _data_sources =
        register_chunks_dataset(service, dataset_name, segment_id, chunks.clone()).await;

    let request = FindChunksRequest {
        contents: ContentSelection::Explicit(vec![EntitySelection {
            entity_path: EntityPath::from(entity),
            components: ComponentSelection::Explicit(BTreeSet::from([component.to_string()])),
        }]),
        ..samples_request(
            "frame_nr",
            BTreeMap::from([(
                SegmentId::from(segment_id),
                BTreeSet::from([TimeInt::new_temporal(sample_time)]),
            )]),
            FillMode::LatestAt,
        )
    };
    let candidate_ids = find_chunks_ids(service, dataset_name, request).await;

    assert_eq!(
        resolve_like_full_store(&chunks, &candidate_ids, entity, sample_time),
        expected_value,
        "resolved value at frame {sample_time}"
    );
}

/// Checks that the SDK's latest-at of the `MyPoints` points of `entity` at `sample_time` is the
/// same over the chunks of `candidate_ids` as over all `chunks`, and returns the resolved point's
/// `x`.
fn resolve_like_full_store(
    chunks: &[Chunk],
    candidate_ids: &BTreeSet<ChunkId>,
    entity: &str,
    sample_time: i64,
) -> Option<f32> {
    let component = MyPoints::descriptor_points().component;
    let all_ids: BTreeSet<ChunkId> = chunks.iter().map(Chunk::id).collect();
    assert!(
        candidate_ids.is_subset(&all_ids),
        "candidates must be registered chunks, got {candidate_ids:?} of {all_ids:?}"
    );

    let query = LatestAtQuery::new("frame_nr".into(), sample_time);
    let entity_path = EntityPath::from(entity);
    let expected = query_cache(chunks).latest_at(
        ChunkTrackingMode::PanicOnMissing,
        &query,
        &entity_path,
        [component],
    );
    let actual = query_cache(
        chunks
            .iter()
            .filter(|chunk| candidate_ids.contains(&chunk.id())),
    )
    .latest_at(
        ChunkTrackingMode::PanicOnMissing,
        &query,
        &entity_path,
        [component],
    );
    assert_eq!(
        actual, expected,
        "latest-at of {entity} at frame {sample_time} over the candidates must match latest-at \
         over all chunks"
    );

    actual.get_if_loaded(component).map(|chunk| {
        chunk
            .component_mono::<MyPoint>(component)
            .expect("resolved chunk must hold one row")
            .expect("resolved value must decode")
            .x
    })
}

// --- Tests ---

/// Static, unbounded Range, and range bounds at the edges of a multi-frame chunk.
///
/// The dataset (`register_simple_dataset`) has three segments, with `tuid_prefix` 1, 2, and 3.
/// Each entity has one temporal chunk spanning frames 10 to 40, and one static chunk.
pub async fn find_chunks_simple_dataset(service: impl RerunCloudService) {
    let dataset_name = "dataset";
    let _data_sources_def = register_simple_dataset(&service, dataset_name).await;

    let seg1 = simple_recording_chunk_ids(1, 2); // my/entity, my/other/entity
    let seg2 = simple_recording_chunk_ids(2, 1); // my/entity
    let seg3 = simple_recording_chunk_ids(3, 3); // my/entity, another/one, yet/another/one

    let all_chunks = itertools::chain!(&seg1, &seg2, &seg3);
    let all_temporal: BTreeSet<ChunkId> = all_chunks.clone().map(|(t, _)| *t).collect();
    let all_static: BTreeSet<ChunkId> = all_chunks.map(|(_, s)| *s).collect();
    let temporal_and_static: BTreeSet<ChunkId> = all_temporal.union(&all_static).copied().collect();

    let static_ids = find_chunks_ids(
        &service,
        dataset_name,
        static_request(SegmentSelection::All),
    )
    .await;
    assert_eq!(
        static_ids, all_static,
        "Static must return exactly the static chunks"
    );

    let unbounded_ids = find_chunks_ids(
        &service,
        dataset_name,
        range_request(
            "frame_nr",
            None,
            None,
            FillMode::None,
            SegmentSelection::All,
        ),
    )
    .await;
    assert_eq!(
        unbounded_ids, temporal_and_static,
        "unbounded Range must return every temporal and static chunk"
    );

    // A range selects a chunk when the two overlap. Each temporal chunk spans frames 10 to 40, so
    // a range that starts at 40 or ends at 10 includes it, and one that starts at 41 or ends at 9
    // does not.
    for (name, start, end) in [
        ("from_span_end", Some(TimeInt::new_temporal(40)), None),
        ("to_span_start", None, Some(TimeInt::new_temporal(10))),
    ] {
        let ids = find_chunks_ids(
            &service,
            dataset_name,
            range_request(
                "frame_nr",
                start,
                end,
                FillMode::None,
                SegmentSelection::All,
            ),
        )
        .await;
        assert_eq!(
            ids, temporal_and_static,
            "{name}: a range touching the temporal span must include it"
        );
    }
    for (name, start, end) in [
        ("from_past_span_end", Some(TimeInt::new_temporal(41)), None),
        ("to_before_span_start", None, Some(TimeInt::new_temporal(9))),
    ] {
        let ids = find_chunks_ids(
            &service,
            dataset_name,
            range_request(
                "frame_nr",
                start,
                end,
                FillMode::None,
                SegmentSelection::All,
            ),
        )
        .await;
        assert_eq!(
            ids, all_static,
            "{name}: a range outside the temporal span must return only statics"
        );
    }

    // Range with fill, at a populated time within the span.
    let fill_ids = find_chunks_ids(
        &service,
        dataset_name,
        range_request(
            "frame_nr",
            Some(TimeInt::new_temporal(25)),
            Some(TimeInt::new_temporal(25)),
            FillMode::LatestAt,
            SegmentSelection::All,
        ),
    )
    .await;
    assert_eq!(
        fill_ids, temporal_and_static,
        "Range with fill at a populated time must resolve every entity's covering chunk, \
         statics included"
    );

    // Range with fill selecting only `labels`, which every entity logs statically and never on a
    // timeline, must return each segment's `my/entity` static chunk.
    let labels_only = FindChunksRequest {
        contents: ContentSelection::Explicit(vec![EntitySelection {
            entity_path: EntityPath::from("my/entity"),
            components: ComponentSelection::Explicit(BTreeSet::from([
                MyPoints::descriptor_labels().component.to_string(),
            ])),
        }]),
        ..range_request(
            "frame_nr",
            Some(TimeInt::new_temporal(25)),
            Some(TimeInt::new_temporal(25)),
            FillMode::LatestAt,
            SegmentSelection::All,
        )
    };
    let labels_ids = find_chunks_ids(&service, dataset_name, labels_only).await;
    let [(t1, s1), (t2, s2), (t3, s3)] = [seg1[0], seg2[0], seg3[0]];
    let my_entity_static = BTreeSet::from([s1, s2, s3]);
    let my_entity_all = BTreeSet::from([t1, s1, t2, s2, t3, s3]);
    // The check accepts a range on purpose: Rerun DB Local narrows by entity only, so it may also
    // return `my/entity`'s temporal chunks, while Rerun DB returns only the statics.
    assert!(
        labels_ids.is_superset(&my_entity_static) && labels_ids.is_subset(&my_entity_all),
        "Range with fill selecting only a static-only component must return its static chunks, \
         and nothing outside its entity, got {labels_ids:?}"
    );
}

/// Range bounds: equal bounds, the smallest valid time, and a shared endpoint.
///
/// The dataset (`register_per_segment_dataset`) has one entity per segment. It has a
/// single-frame temporal chunk at 10, 20, 30, and 40 frames past the segment's start (1000 for
/// `seg1`), and one static chunk.
pub async fn find_chunks_range_bounds(service: impl RerunCloudService) {
    let dataset_name = "range_bounds_dataset";
    let tuid_prefix = 500;
    let _data_sources =
        register_per_segment_dataset(&service, dataset_name, tuid_prefix, TimeType::Sequence).await;

    let (t, s) = one_chunk_per_frame_ids(tuid_prefix);
    let seg1 = SegmentSelection::Explicit(BTreeSet::from([SegmentId::from("seg1")]));

    // (case name, start_inclusive, end_inclusive, expected chunk ids).
    type RangeCase = (
        &'static str,
        Option<TimeInt>,
        Option<TimeInt>,
        BTreeSet<ChunkId>,
    );

    let cases: Vec<RangeCase> = vec![
        (
            "equal_bound_populated",
            Some(TimeInt::new_temporal(1010)),
            Some(TimeInt::new_temporal(1010)),
            BTreeSet::from([t[0], s]),
        ),
        (
            "equal_bound_unpopulated",
            Some(TimeInt::new_temporal(1015)),
            Some(TimeInt::new_temporal(1015)),
            BTreeSet::from([s]),
        ),
        (
            "upper_only_min",
            None,
            Some(TimeInt::MIN),
            BTreeSet::from([s]),
        ),
        (
            "shared_endpoint_a",
            Some(TimeInt::new_temporal(1010)),
            Some(TimeInt::new_temporal(1020)),
            BTreeSet::from([t[0], t[1], s]),
        ),
    ];

    for (name, start, end, expected) in cases {
        let ids = find_chunks_ids(
            &service,
            dataset_name,
            range_request("frame_nr", start, end, FillMode::None, seg1.clone()),
        )
        .await;
        assert_eq!(ids, expected, "case `{name}`");
    }

    // Fill only on `seg1`: Rerun DB aligns latest-at once across all selected segments, so a fill
    // over several segments would test that limit instead of the bounds.
    // TODO(RR-5866): fill over every segment once Rerun DB resolves fill per segment.
    let fill_cases: Vec<(&str, Option<TimeInt>, Option<TimeInt>, ChunkId)> = vec![
        (
            "equal_bound_populated_fill",
            Some(TimeInt::new_temporal(1010)),
            Some(TimeInt::new_temporal(1010)),
            t[0],
        ),
        (
            "equal_bound_unpopulated_fill",
            Some(TimeInt::new_temporal(1015)),
            Some(TimeInt::new_temporal(1015)),
            t[0],
        ),
        ("max_max_fill", Some(TimeInt::MAX), Some(TimeInt::MAX), t[3]),
    ];

    for (name, start, end, expected_temporal) in fill_cases {
        let ids = find_chunks_ids(
            &service,
            dataset_name,
            range_request("frame_nr", start, end, FillMode::LatestAt, seg1.clone()),
        )
        .await;
        assert_eq!(
            ids,
            BTreeSet::from([expected_temporal, s]),
            "case `{name}`: filling must resolve exactly the one covering chunk plus the static \
             chunk"
        );
    }
}

/// Samples: per segment, the chunk that holds the latest value at each sample time with latest-at,
/// or only a chunk with data at that time without. Static chunks either way.
///
/// The dataset is the one `find_chunks_range_bounds` describes.
pub async fn find_chunks_samples(service: impl RerunCloudService) {
    let dataset_name = "samples_dataset";
    let tuid_prefix = 600;
    let _data_sources =
        register_per_segment_dataset(&service, dataset_name, tuid_prefix, TimeType::Sequence).await;

    let (t1, s1) = one_chunk_per_frame_ids(tuid_prefix);
    let (t2, s2) = one_chunk_per_frame_ids(tuid_prefix + 1);
    let (t3, s3) = one_chunk_per_frame_ids(tuid_prefix + 2);

    // Frames 1010 and 3010 hold a chunk. Frame 2015 falls between seg2's chunks at 2010 and 2020,
    // so latest-at picks the one at 2010.
    let samples = BTreeMap::from([
        (
            SegmentId::from("seg1"),
            BTreeSet::from([TimeInt::new_temporal(1010)]),
        ),
        (
            SegmentId::from("seg2"),
            BTreeSet::from([TimeInt::new_temporal(2015)]),
        ),
        (
            SegmentId::from("seg3"),
            BTreeSet::from([TimeInt::new_temporal(3010)]),
        ),
    ]);

    let ids = find_chunks_ids(
        &service,
        dataset_name,
        samples_request("frame_nr", samples.clone(), FillMode::LatestAt),
    )
    .await;
    assert_eq!(
        ids,
        BTreeSet::from([t1[0], t2[0], t3[0], s1, s2, s3]),
        "Samples with latest-at must select each segment's latest chunk at its sample time, plus \
         statics"
    );

    let ids = find_chunks_ids(
        &service,
        dataset_name,
        samples_request("frame_nr", samples, FillMode::None),
    )
    .await;
    assert_eq!(
        ids,
        BTreeSet::from([t1[0], t3[0], s1, s2, s3]),
        "Samples without latest-at must select only the chunks with data at the sample times, \
         plus statics"
    );
}

/// Samples keeps each segment's chunks apart when two segments hold the same chunk ids, in both
/// fill modes.
///
/// Two recordings with different recording ids are built from the same `tuid_prefix`, so their
/// chunk ids are identical, as for copies of one recording registered under other recording ids.
/// The segments have one chunk per frame, at 1010, 1020, 1030 and 1040. `seg_a` samples between
/// two frames, so only latest-at selects a temporal chunk there, and the latest-at winner of
/// `seg_b` must not leak into `seg_a`.
pub async fn find_chunks_samples_shared_chunk_ids(service: impl RerunCloudService) {
    let dataset_name = "samples_shared_chunk_ids";
    let tuid_prefix = 650;
    let recording = |segment_id| {
        DataSourcesDefinition::new_with_tuid_prefix(
            tuid_prefix,
            [LayerDefinition::simple_one_chunk_per_frame_with_time(
                segment_id,
                &["my/entity"],
                1000,
                TimeType::Sequence,
            )],
        )
    };
    let seg_a = recording("seg_a");
    let seg_b = recording("seg_b");

    service.create_dataset_entry_with_name(dataset_name).await;
    service
        .register_with_dataset_name_blocking(
            dataset_name,
            itertools::chain!(seg_a.to_data_sources(), seg_b.to_data_sources()).collect(),
        )
        .await;

    let (temporal, static_id) = one_chunk_per_frame_ids(tuid_prefix);
    let samples = BTreeMap::from([
        (
            SegmentId::from("seg_a"),
            BTreeSet::from([TimeInt::new_temporal(1015)]),
        ),
        (
            SegmentId::from("seg_b"),
            BTreeSet::from([TimeInt::new_temporal(1030)]),
        ),
    ]);

    for (fill_mode, seg_a_temporal) in [(FillMode::None, None), (FillMode::LatestAt, Some(0))] {
        let batches = find_chunks_batches(
            &service,
            dataset_name,
            samples_request("frame_nr", samples.clone(), fill_mode),
        )
        .await;

        let mut actual: BTreeMap<SegmentId, BTreeSet<ChunkId>> = BTreeMap::new();
        for batch in &batches {
            let ids = ChunkCandidatesDataframe::COLUMN_CHUNK_ID
                .extract(batch)
                .expect("bad chunk_id column");
            let segments = ChunkCandidatesDataframe::COLUMN_CHUNK_SEGMENT_ID
                .extract(batch)
                .expect("bad chunk_segment_id column");
            for (id, segment) in std::iter::zip(ids.iter_owned(), segments.iter_owned()) {
                actual.entry(segment).or_default().insert(id);
            }
        }

        let seg_a = itertools::chain!(
            seg_a_temporal.map(|frame: usize| temporal[frame]),
            [static_id]
        )
        .collect();
        let expected = BTreeMap::from([
            (SegmentId::from("seg_a"), seg_a),
            (
                SegmentId::from("seg_b"),
                BTreeSet::from([temporal[2], static_id]),
            ),
        ]);
        assert_eq!(
            actual, expected,
            "with fill mode {fill_mode:?}, each segment must get only the chunks sampled for it"
        );
    }
}

/// Samples with latest-at: a non-recursive clear of the entity, logged after its last value,
/// leaves no value.
///
/// Samples candidates do not include clears logged on ancestor entities.
pub async fn find_chunks_samples_resolve_clear_after_last_value(service: impl RerunCloudService) {
    let chunks = vec![
        single_point_chunk(1, "my/entity", Some(5), 1.0),
        flat_clear_chunk(2, "my/entity", 7),
    ];

    assert_samples_resolve_like_full_store(
        &service,
        "samples_clear_after_value",
        chunks,
        "my/entity",
        10,
        None,
    )
    .await;
}

/// Samples, with and without latest-at: every static chunk with data is a candidate, and with
/// latest-at the candidates resolve like the full store.
///
/// A server may return the temporal chunks of a component that also has static data, or leave them
/// out: the SDK resolves the static value either way. A static column that holds only nulls is not
/// static data, so the temporal points of `static_null` are candidates.
pub async fn find_chunks_samples_return_statics_and_resolve_like_full_store(
    service: impl RerunCloudService,
) {
    let dataset_name = "samples_statics_resolve";
    let segment_id = "my_segment";
    let chunks = vec![
        single_point_chunk(1, "static_value", None, 1.0),
        single_point_chunk(2, "static_value", Some(5), 2.0),
        all_null_static_chunk(3, "static_null"),
        single_point_chunk(4, "static_null", Some(5), 4.0),
        static_label_chunk(5, "other_component"),
        single_point_chunk(6, "other_component", Some(5), 6.0),
    ];
    let _data_sources =
        register_chunks_dataset(&service, dataset_name, segment_id, chunks.clone()).await;

    let statics: BTreeSet<ChunkId> = [1, 3, 5].into_iter().map(sample_chunk_id).collect();
    let temporal_without_static: BTreeSet<ChunkId> =
        [4, 6].into_iter().map(sample_chunk_id).collect();
    let sample_times = [5, 10];
    for fill_mode in [FillMode::LatestAt, FillMode::None] {
        let request = samples_request(
            "frame_nr",
            BTreeMap::from([(
                SegmentId::from(segment_id),
                sample_times
                    .into_iter()
                    .map(TimeInt::new_temporal)
                    .collect(),
            )]),
            fill_mode,
        );
        let candidate_ids = find_chunks_ids(&service, dataset_name, request).await;
        assert!(
            candidate_ids.is_superset(&statics),
            "with fill mode {fill_mode:?}, every static chunk with data must be a candidate, got \
             {candidate_ids:?}"
        );
        assert!(
            candidate_ids.is_superset(&temporal_without_static),
            "with fill mode {fill_mode:?}, the temporal points at frame 5 of components without \
             static data must be candidates, got {candidate_ids:?}"
        );
        if fill_mode == FillMode::LatestAt {
            for sample_time in sample_times {
                for (entity, expected_value) in
                    [("static_value", Some(1.0)), ("other_component", Some(6.0))]
                {
                    assert_eq!(
                        resolve_like_full_store(&chunks, &candidate_ids, entity, sample_time),
                        expected_value,
                        "{entity} at frame {sample_time}"
                    );
                }
                resolve_like_full_store(&chunks, &candidate_ids, "static_null", sample_time);
            }
        }
    }
}

/// Layers: each (segment, layer) pair returns exactly its own chunks.
///
/// The dataset (`register_layered_dataset`) has three segments, and two of them have a second
/// layer. Each layer is one recording of one entity, with `tuid_prefix` 1 to 5 in registration
/// order.
pub async fn find_chunks_with_layers(service: impl RerunCloudService) {
    let dataset_name = "dataset_with_layers";
    let _data_sources_def = register_layered_dataset(&service, dataset_name).await;

    // (temporal, static) chunk ids, per layer.
    let one_entity = |tuid_prefix: u64| -> BTreeSet<ChunkId> {
        let pair: [ChunkId; 2] = simple_recording_chunk_ids(tuid_prefix, 1)[0].into();
        pair.into_iter().collect()
    };

    let expected: BTreeMap<(SegmentId, LayerName), BTreeSet<ChunkId>> = [
        (
            (SegmentId::from("partition1"), LayerName::base()),
            one_entity(1),
        ),
        (
            (
                SegmentId::from("partition1"),
                LayerName::try_new("extra").expect("valid layer name"),
            ),
            one_entity(2),
        ),
        (
            (
                SegmentId::from("partition2"),
                LayerName::try_new("base").expect("valid layer name"),
            ),
            one_entity(3),
        ),
        (
            (
                SegmentId::from("partition2"),
                LayerName::try_new("extra").expect("valid layer name"),
            ),
            one_entity(4),
        ),
        (
            (SegmentId::from("partition3"), LayerName::base()),
            one_entity(5),
        ),
    ]
    .into_iter()
    .collect();

    let batches = find_chunks_batches(
        &service,
        dataset_name,
        range_request(
            "frame_nr",
            None,
            None,
            FillMode::None,
            SegmentSelection::All,
        ),
    )
    .await;

    let mut actual: BTreeMap<(SegmentId, LayerName), BTreeSet<ChunkId>> = BTreeMap::new();
    for batch in &batches {
        let ids = ChunkCandidatesDataframe::COLUMN_CHUNK_ID
            .extract(batch)
            .expect("bad chunk_id column");
        let segments = ChunkCandidatesDataframe::COLUMN_CHUNK_SEGMENT_ID
            .extract(batch)
            .expect("bad chunk_segment_id column");
        let layers = ChunkCandidatesDataframe::COLUMN_RERUN_SEGMENT_LAYER
            .extract(batch)
            .expect("bad rerun_segment_layer column");

        for (id, segment, layer) in
            izip!(ids.iter_owned(), segments.iter_owned(), layers.iter_owned())
        {
            actual.entry((segment, layer)).or_default().insert(id);
        }
    }

    assert_eq!(
        actual, expected,
        "membership per (segment, layer) must survive FindChunks"
    );
}

/// The fixed response schema, and `chunk_timeline_start` when only some chunks have the request's
/// timeline.
///
/// The dataset (`register_mixed_timelines_dataset`) has two segments of one entity, with
/// `tuid_prefix` 1 and 2: `segment_sequence` on `frame_nr`, and `segment_timestamp` on
/// `timestamp`.
pub async fn find_chunks_fixed_schema(service: impl RerunCloudService) {
    let dataset_name = "dataset_mixed_timelines";
    let _data_sources_def = register_mixed_timelines_dataset(&service, dataset_name).await;

    // The request uses `frame_nr`, which `segment_timestamp` does not have.
    let (t_seq, s_seq) = simple_recording_chunk_ids(1, 1)[0];
    let (t_foreign, s_foreign) = simple_recording_chunk_ids(2, 1)[0];

    let batches = find_chunks_batches(
        &service,
        dataset_name,
        range_request(
            "frame_nr",
            None,
            None,
            FillMode::None,
            SegmentSelection::All,
        ),
    )
    .await;
    assert!(!batches.is_empty(), "expected at least one response batch");

    for batch in &batches {
        assert_eq!(
            batch.schema().as_ref(),
            &ChunkCandidatesDataframe::max_schema(),
            "every FindChunks batch must have the fixed max schema",
        );
    }

    let merged = concat_record_batches(&batches);
    let ids = ChunkCandidatesDataframe::COLUMN_CHUNK_ID
        .extract(&merged)
        .expect("bad chunk_id column");
    let is_static = ChunkCandidatesDataframe::COLUMN_CHUNK_IS_STATIC
        .extract(&merged)
        .expect("bad chunk_is_static column");
    let starts = ChunkCandidatesDataframe::COLUMN_CHUNK_TIMELINE_START
        .extract(&merged)
        .expect("bad chunk_timeline_start column");

    let mut by_id: BTreeMap<ChunkId, (bool, Option<i64>)> = BTreeMap::new();
    for (id, is_static, start) in izip!(ids.iter_owned(), is_static.iter_owned(), starts.iter()) {
        by_id.insert(id, (is_static, start));
    }

    assert_eq!(
        by_id.get(&t_seq),
        Some(&(false, Some(10))),
        "a temporal chunk's start must be its minimum on the request timeline"
    );
    assert_eq!(
        by_id.get(&s_seq),
        Some(&(true, None)),
        "static chunks must have a null timeline start"
    );

    // An unbounded Range selects every chunk, whatever its timelines, so `segment_timestamp`'s
    // chunks are candidates too, with a null start because they have no `frame_nr` values.
    assert_eq!(
        by_id.get(&t_foreign),
        Some(&(false, None)),
        "a temporal chunk without the request timeline must be a candidate with a null start"
    );
    assert_eq!(
        by_id.get(&s_foreign),
        Some(&(true, None)),
        "static chunks must have a null timeline start"
    );
}

/// Segment scope: every segment, one explicit segment, and the two kinds of empty scope.
///
/// The dataset is the one `find_chunks_range_bounds` describes.
pub async fn find_chunks_segment_scope(service: impl RerunCloudService) {
    let dataset_name = "segment_scope_dataset";
    let tuid_prefix = 800;
    let _data_sources =
        register_per_segment_dataset(&service, dataset_name, tuid_prefix, TimeType::Sequence).await;

    let all_segment_ids: BTreeSet<SegmentId> = ["seg1", "seg2", "seg3"]
        .into_iter()
        .map(SegmentId::from)
        .collect();

    let static_all = find_chunks_ids(
        &service,
        dataset_name,
        static_request(SegmentSelection::All),
    )
    .await;
    let static_explicit_all = find_chunks_ids(
        &service,
        dataset_name,
        static_request(SegmentSelection::Explicit(all_segment_ids)),
    )
    .await;
    assert_eq!(
        static_all, static_explicit_all,
        "All and Explicit(every segment) must select the same chunks"
    );

    let (_, seg1_static) = one_chunk_per_frame_ids(tuid_prefix);
    let seg1_only = find_chunks_ids(
        &service,
        dataset_name,
        static_request(SegmentSelection::Explicit(BTreeSet::from([
            SegmentId::from("seg1"),
        ]))),
    )
    .await;
    assert_eq!(
        seg1_only,
        BTreeSet::from([seg1_static]),
        "Explicit(seg1) must select only seg1's chunks"
    );

    // Both select nothing, by different routes: the scope lists no segment, or it lists only a
    // segment that is not registered.
    for (name, segments) in [
        ("Explicit(empty)", BTreeSet::new()),
        (
            "Explicit(unknown id)",
            BTreeSet::from([SegmentId::from("doesnt_exist")]),
        ),
    ] {
        let batches = find_chunks_batches(
            &service,
            dataset_name,
            static_request(SegmentSelection::Explicit(segments)),
        )
        .await;
        assert_one_empty_batch(&batches, name);
    }
}

/// The errors each server reports itself, and requests on a dataset without data.
///
/// Request validation that both servers share is tested in `re_protos`.
pub async fn find_chunks_invalid_requests(service: impl RerunCloudService) {
    let dataset_name = "dataset";
    let _data_sources_def = register_simple_dataset(&service, dataset_name).await;

    let empty_dataset_name = "empty_dataset";
    service
        .create_dataset_entry_with_name(empty_dataset_name)
        .await;

    // An unsupported fill mode fails before any shortcut for an empty selection or a dataset
    // without data.
    for (name, dataset, segments) in [
        ("all segments", dataset_name, SegmentSelection::All),
        (
            "no segments",
            dataset_name,
            SegmentSelection::Explicit(BTreeSet::new()),
        ),
        (
            "dataset without data",
            empty_dataset_name,
            SegmentSelection::All,
        ),
    ] {
        let earliest_at = range_request(
            "frame_nr",
            Some(TimeInt::new_temporal(0)),
            Some(TimeInt::new_temporal(10)),
            FillMode::EarliestAt,
            segments,
        );
        let err = find_chunks_error(&service, dataset, earliest_at).await;
        assert_eq!(err.code(), tonic::Code::Unimplemented, "{name}: got {err}");
    }

    let unknown_timeline = range_request(
        "no_such_timeline",
        Some(TimeInt::new_temporal(0)),
        Some(TimeInt::new_temporal(10)),
        FillMode::None,
        SegmentSelection::All,
    );
    let err = find_chunks_error(&service, dataset_name, unknown_timeline).await;
    assert_eq!(err.code(), tonic::Code::InvalidArgument, "got {err}");

    // A dataset without data has no timelines to check against, so every mode answers one empty
    // batch.
    for (name, request) in [
        ("Static", static_request(SegmentSelection::All)),
        (
            "Range",
            range_request(
                "frame_nr",
                None,
                None,
                FillMode::None,
                SegmentSelection::All,
            ),
        ),
    ] {
        let batches = find_chunks_batches(&service, empty_dataset_name, request).await;
        assert_one_empty_batch(&batches, &format!("{name} on an empty dataset"));
    }
}

// ---

/// `DataframeQueryTableProvider::new` sends `find_chunks` only when the connection advertises
/// `DATASET_FIND_CHUNKS`, and the legacy `query_dataset` otherwise.
///
/// Rerun DB Local only: the test sets the capabilities on the connection, so the server under test does not
/// matter.
pub async fn find_chunks_dispatch_follows_advertised_capabilities<T: RerunCloudService>(
    service: T,
) -> anyhow::Result<()> {
    let dataset_entry = service
        .create_dataset_entry_with_name("find_chunks_capability_dataset")
        .await;
    let service = Arc::new(service);
    let tempdir = tempfile::tempdir().expect("create temp dir");

    for (capabilities, expected) in [
        (ServerCapabilities::unknown(), false),
        (
            ServerCapabilities::from_advertised([DATASET_FIND_CHUNKS.to_owned()]),
            true,
        ),
    ] {
        let connection = ConnectionRegistry::new_without_stored_credentials()
            .with_internal(
                Connection::from_service(
                    re_uri::Origin::test(),
                    Arc::clone(&service),
                    capabilities,
                    re_protos::protocol_level::ProtocolLevel::BASELINE,
                ),
                tempdir.path().to_path_buf(),
            )
            .internal_connection_handle()
            .expect("internal connection registered");

        let provider = DataframeQueryTableProvider::new(
            connection,
            dataset_entry.details.id,
            &re_chunk_store::QueryExpression::default(),
            &[] as &[&str],
            None,
            Some(Schema::empty()),
            None,
            Vec::new(),
            Arc::new(re_datafusion::NoOpObjectStoreAuthenticator::default()),
        )
        .await
        .expect("provider construction succeeds against the in-process server");

        assert_eq!(provider.supports_find_chunks(), expected);
    }

    Ok(())
}
