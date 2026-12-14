"""
Comparison tests for the new optimizer engine (`_optimized_stream`) against the legacy engine.

The fixture is shaped so that the first-fit sweep packs as well as the legacy election, and so that
the byte-metric gap between the file path (IPC payload size) and the in-memory path (heap size)
never moves a bin boundary.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

import pyarrow as pa
import pytest
import rerun as rr
from rerun.chunk import ChunkStore, LazyStore, OptimizationProfile, RrdReader

from .util import normalized_fields, row_multiset

if TYPE_CHECKING:
    from pathlib import Path

    import datafusion
    from syrupy.assertion import SnapshotAssertion

APP_ID = "rerun_example_optimized_stream"
RECORDING_ID = "optimized-stream-rec-id"

TARGET_BYTES = 2 * 1024 * 1024

# Every row is a fixed-size list of 128 float32: 512 bytes of payload, dominating both byte
# metrics (IPC payload size on the file path, heap size on the in-memory path).
FLOATS_PER_ROW = 128

# The uniform entity: 18 chunks of 600 rows (~315 KiB each) pack 6 per bin at the 2 MiB target,
# away from an exact divisor (a chunk in (~293 KiB, ~341 KiB] gives 6 per bin under either byte
# metric). 3 600 rows per bin stays well under even the legacy engine's stricter 8 192 unsorted-row guard,
# so packing depends on bytes alone.
UNIFORM_CHUNKS = 18
UNIFORM_ROWS = 600
UNIFORM_BINS = 3

# The out-of-order entity: six "big" (~1.18 MiB) and six "small" (~0.69 MiB) chunks, alternating
# in time but written to the file grouped by size. In time order, first-fit packs big+small pairs
# (~1.87 MiB) into 6 bins — the byte lower bound, unbeatable because no bin holds three chunks
# (3 smalls ≈ 2.07 MiB > 2 MiB with row overhead). In file order it packs
# `[big] * 5, [big, small], [small, small] * 2, [small]`: 9 bins.
BIG_ROWS = 2300
SMALL_ROWS = 1350

# The oversized entity: one chunk (~3.07 MiB) beyond the byte target, forcing a split.
OVERSIZED_ROWS = 6000


def _column(num_rows: int, seed: int) -> pa.FixedSizeListArray:
    """One component column: `num_rows` rows of 128 float32 each. Deterministic, NaN-free."""
    values = pa.array(
        [float((seed * 31 + i) % 100_000) for i in range(num_rows * FLOATS_PER_ROW)],
        type=pa.float32(),
    )
    return pa.FixedSizeListArray.from_arrays(values, FLOATS_PER_ROW)


def _send(rec: rr.RecordingStream, entity: str, ticks: range, seed: int) -> None:
    """One `send_columns` call — one intended chunk — on the `tick` timeline."""
    rec.send_columns(
        entity,
        indexes=[rr.TimeColumn("tick", sequence=list(ticks))],
        columns=rr.AnyValues.columns(data=_column(len(ticks), seed)),
    )


@pytest.fixture(scope="session")
def input_rrd_path(tmp_path_factory: pytest.TempPathFactory) -> Path:
    """Session-scoped RRD shaped to exercise the planner; one `send_columns` call per chunk."""
    rrd_path = tmp_path_factory.mktemp("optimizer") / "test.rrd"

    with rr.RecordingStream(APP_ID, recording_id=RECORDING_ID) as rec:
        rec.save(rrd_path)

        # Many mergeable chunks of one uniform size, written in time order.
        for i in range(UNIFORM_CHUNKS):
            _send(rec, "/uniform", range(i * 1000, i * 1000 + UNIFORM_ROWS), seed=i)

        # One static chunk: no index columns means static.
        rec.send_columns("/static", indexes=[], columns=rr.TextLog.columns(text=["v1"]))

        # One entity on two timelines, as three small chunks that merge into one output.
        for i in range(3):
            ticks = range(100_000 + i * 100, 100_000 + i * 100 + 50)
            rec.send_columns(
                "/two_timelines",
                indexes=[
                    rr.TimeColumn("tick", sequence=list(ticks)),
                    rr.TimeColumn("tock", sequence=list(range(i * 100, i * 100 + 50))),
                ],
                columns=rr.AnyValues.columns(data=_column(50, seed=100 + i)),
            )

        # One entity logged out of time order: bigs at even time slots, smalls at odd ones, but
        # written to the file grouped by size.
        def slot(j: int) -> int:
            return 200_000 + j * 10_000

        for j in range(0, 12, 2):
            _send(rec, "/out_of_order", range(slot(j), slot(j) + BIG_ROWS), seed=200 + j)
        for j in range(1, 12, 2):
            _send(rec, "/out_of_order", range(slot(j), slot(j) + SMALL_ROWS), seed=200 + j)

        # One oversized chunk beyond the byte target, forcing a split.
        _send(rec, "/oversized", range(500_000, 500_000 + OVERSIZED_ROWS), seed=999)

    return rrd_path


@pytest.fixture(scope="module")
def unoptimized(input_rrd_path: Path) -> ChunkStore:
    """The input chunks, layout preserved. Doubles as the data baseline, through `reader()`."""
    return ChunkStore.from_chunks(list(RrdReader(input_rrd_path).stream()))


@pytest.fixture(scope="module")
def legacy_optimized(input_rrd_path: Path) -> ChunkStore:
    """
    Legacy engine output.

    Object-store thresholds; video passes disabled to pair like with like (the fixture has no
    codec, so the new engine leaves its video untouched too).
    """
    return (
        RrdReader(input_rrd_path)
        .stream()
        .collect(
            optimize=OptimizationProfile(
                max_bytes=TARGET_BYTES,
                max_rows=65_536,
                max_rows_if_unsorted=8_192,
                extra_passes=50,
                gop_batching=False,
                split_size_ratio=None,
            )
        )
    )


@pytest.fixture(scope="module")
def optimized_timeline_order(input_rrd_path: Path) -> ChunkStore:
    """New engine output, time-ordered sweep — the legacy election is also time-adjacency driven."""
    return ChunkStore.from_chunks(list(RrdReader(input_rrd_path).store()._optimized_stream(target_timeline="tick")))


@pytest.fixture(scope="module")
def optimized_file_order(input_rrd_path: Path) -> ChunkStore:
    """New engine output with defaults: file-order sweep."""
    return ChunkStore.from_chunks(list(RrdReader(input_rrd_path).store()._optimized_stream()))


def _assert_reader_equality(actual: ChunkStore, baseline: ChunkStore) -> None:
    """Row-for-row data equality through `reader()`, on the fixture's three query shapes."""

    def compare(actual_df: datafusion.DataFrame, baseline_df: datafusion.DataFrame) -> None:
        assert normalized_fields(actual_df.schema()) == normalized_fields(baseline_df.schema())
        assert row_multiset(actual_df) == row_multiset(baseline_df)

    def drop_static(df: datafusion.DataFrame) -> datafusion.DataFrame:
        # On a temporal index, the reader repeats static values once per output batch, so their
        # placement depends on the chunk layout — the very thing the optimizer changes. Static
        # data is compared by the static-only shape below; temporal shapes compare without it.
        return df.drop(*[name for name in df.schema().names if name.startswith("/static:")])

    # Static-only, one-timeline, and two-timeline query shapes.
    compare(actual.reader(index=None), baseline.reader(index=None))
    compare(drop_static(actual.reader(index="tick")), drop_static(baseline.reader(index="tick")))
    compare(drop_static(actual.reader(index="tock")), drop_static(baseline.reader(index="tock")))


def test_data_equality(optimized_timeline_order: ChunkStore, unoptimized: ChunkStore) -> None:
    """The optimizer changes layout, never data."""
    _assert_reader_equality(optimized_timeline_order, unoptimized)


def test_merge_quality(
    optimized_timeline_order: ChunkStore, legacy_optimized: ChunkStore, unoptimized: ChunkStore
) -> None:
    """
    The new engine merges at least as well as the legacy engine — on this fixture.

    By construction per entity: first-fit packs optimally on uniform sizes, and the out-of-order
    entity's time-ordered sweep reaches its byte lower bound. Not a general claim; the general
    case is measured at cutover.
    """
    assert len(optimized_timeline_order) <= len(legacy_optimized)
    assert len(optimized_timeline_order) < len(unoptimized)


def test_layout_snapshot(optimized_timeline_order: ChunkStore, snapshot: SnapshotAssertion) -> None:
    """Snapshot the optimized layout so it changes consciously."""
    assert optimized_timeline_order.summary() == snapshot


def test_laziness(input_rrd_path: Path) -> None:
    """No chunk loads until the stream is consumed — the optimizer plans from the index alone."""
    store: LazyStore = RrdReader(input_rrd_path).store()
    stream = store._optimized_stream(target_timeline="tick")
    assert store._chunks_loaded == 0

    chunks = list(stream)
    assert chunks
    assert store._chunks_loaded > 0


def test_chunk_store_path(unoptimized: ChunkStore) -> None:
    """
    `ChunkStore._optimized_stream` also merges, and preserves data.

    Count parity with the `LazyStore` path is not asserted: the two paths bin on different byte
    metrics and order chunks differently.
    """
    optimized = ChunkStore.from_chunks(list(unoptimized._optimized_stream(target_timeline="tick")))
    assert len(optimized) < len(unoptimized)
    _assert_reader_equality(optimized, unoptimized)


def test_sweep_order_observable(
    optimized_timeline_order: ChunkStore, optimized_file_order: ChunkStore, unoptimized: ChunkStore
) -> None:
    """
    The sweep order is observable in the chunk count.

    The out-of-order entity packs to 6 bins under the time-ordered sweep and 9 under file order —
    and the sweep order changes layout, never data.
    """
    assert len(optimized_timeline_order) < len(optimized_file_order)
    _assert_reader_equality(optimized_file_order, unoptimized)


def _component_columns(chunk: rr.chunk.Chunk) -> set[str]:
    """The component columns of a chunk, by their `rerun:component` identifier."""
    return {
        field.metadata[b"rerun:component"].decode()
        for field in chunk.to_record_batch().schema
        if field.metadata is not None and b"rerun:component" in field.metadata
    }


def test_own_chunk_default(tmp_path: Path) -> None:
    """
    The IDL `own_chunk` set is the default, and an empty list disables the split.

    `IsKeyframe` is the one tagged type: by default it comes out in chunks of its own. The data is
    unchanged either way.
    """
    rrd_path = tmp_path / "video.rrd"
    frames_per_chunk = 8
    with rr.RecordingStream(APP_ID, recording_id=RECORDING_ID) as rec:
        rec.save(rrd_path)
        for i in range(4):
            frames = range(i * frames_per_chunk, (i + 1) * frames_per_chunk)
            rec.send_columns(
                "/video",
                indexes=[rr.TimeColumn("frame", sequence=list(frames))],
                columns=rr.VideoStream.columns(
                    sample=[bytes([f % 256]) * 64 for f in frames],
                    is_keyframe=[f % 4 == 0 for f in frames],
                ),
            )

    # The recording also holds a `/__properties` chunk; only the video chunks are of interest.
    def video_columns(chunks: list[rr.chunk.Chunk]) -> list[set[str]]:
        return [_component_columns(c) for c in chunks if str(c.entity_path) == "/video"]

    both = {"VideoStream:sample", "VideoStream:is_keyframe"}
    inputs = list(RrdReader(rrd_path).stream())
    assert all(columns == both for columns in video_columns(inputs))
    unoptimized = ChunkStore.from_chunks(inputs)

    # Default: the keyframe column never shares a chunk.
    split = list(RrdReader(rrd_path).store()._optimized_stream())
    assert sorted(video_columns(split), key=sorted) == [{"VideoStream:is_keyframe"}, {"VideoStream:sample"}]

    # The data survives the split.
    optimized = ChunkStore.from_chunks(split)
    assert row_multiset(optimized.reader(index="frame")) == row_multiset(unoptimized.reader(index="frame"))

    # An empty list disables the split: the merged output holds both columns.
    mixed = list(RrdReader(rrd_path).store()._optimized_stream(own_chunk=[]))
    assert video_columns(mixed) == [both]


def test_own_chunk_rules(tmp_path: Path) -> None:
    """Rules select by identifier, apply to the entities their filter names, and rechunk per rule."""
    from rerun.experimental import _MergeSplitSettings, _OwnChunkRule

    rrd_path = tmp_path / "two_videos.rrd"
    frames_per_chunk = 8
    with rr.RecordingStream(APP_ID, recording_id=RECORDING_ID) as rec:
        rec.save(rrd_path)
        for entity in ("/cams/a", "/cams/b"):
            for i in range(3):
                frames = range(i * frames_per_chunk, (i + 1) * frames_per_chunk)
                rec.send_columns(
                    entity,
                    indexes=[rr.TimeColumn("frame", sequence=list(frames))],
                    columns=rr.VideoStream.columns(
                        sample=[bytes([f % 256]) * 64 for f in frames],
                        is_keyframe=[f % 4 == 0 for f in frames],
                    ),
                )

    def columns_by_entity(chunks: list[rr.chunk.Chunk], entity: str) -> list[set[str]]:
        return [_component_columns(c) for c in chunks if str(c.entity_path) == entity]

    sample, keyframe = {"VideoStream:sample"}, {"VideoStream:is_keyframe"}

    # The sample column of `/cams/a` alone gets its own chunks and is never merged; the rest of
    # `/cams/a` (the keyframes) merges into one chunk; `/cams/b` stays mixed and merges into one.
    rules = [_OwnChunkRule.for_column("VideoStream:sample", entity_filter="+ /cams/a", merge_split="passthrough")]
    outputs = list(RrdReader(rrd_path).store()._optimized_stream(own_chunk=rules))
    assert sorted(columns_by_entity(outputs, "/cams/a"), key=sorted) == [keyframe, sample, sample, sample]
    assert columns_by_entity(outputs, "/cams/b") == [sample | keyframe]

    # A per-rule target, on every entity: a one-byte target splits the keyframe column down to one
    # row per chunk, while the samples still merge toward the stream's target.
    rules = [
        _OwnChunkRule.for_type("rerun.components.IsKeyframe", merge_split=_MergeSplitSettings(max_bytes=1)),
    ]
    outputs = list(RrdReader(rrd_path).store()._optimized_stream(own_chunk=rules))
    for entity in ("/cams/a", "/cams/b"):
        chunks = [c for c in outputs if str(c.entity_path) == entity]
        keyframe_chunks = [c for c in chunks if _component_columns(c) == keyframe]
        assert len(keyframe_chunks) == 3 * frames_per_chunk
        assert all(c.num_rows == 1 for c in keyframe_chunks)
        assert [_component_columns(c) for c in chunks if c not in keyframe_chunks] == [sample]

    # Malformed rules are rejected up front.
    with pytest.raises(ValueError):
        _OwnChunkRule(component_type="rerun.components.IsKeyframe", component="VideoStream:is_keyframe")
    with pytest.raises(ValueError):
        _OwnChunkRule()
    with pytest.raises(ValueError):
        RrdReader(rrd_path).store()._optimized_stream(
            own_chunk=[_OwnChunkRule.for_column("x", entity_filter="+ /cams/$origin")]
        )
    with pytest.raises(ValueError):
        RrdReader(rrd_path).store()._optimized_stream(own_chunk=[_OwnChunkRule.for_column("")])


def _vp8_sample(*, keyframe: bool) -> bytes:
    """A VP8 frame the detector reads as a keyframe or an interframe: ten header bytes and padding."""
    return bytes([0x00 if keyframe else 0x01, 0, 0, 0x9D, 0x01, 0x2A, 16, 0, 16, 0]) + b"\0" * 54


def test_gop_batching(tmp_path: Path) -> None:
    """The `gop_batching` rules reach the optimizer: video with a codec is GoP-batched by default."""
    from rerun.experimental import _GopBatchingRule

    rrd_path = tmp_path / "gop.rrd"
    num_frames, keyframe_period = 24, 4
    with rr.RecordingStream(APP_ID, recording_id=RECORDING_ID) as rec:
        rec.save(rrd_path)
        rec.log("/video", rr.VideoStream(codec=rr.VideoCodec.VP8), static=True)
        for chunk_start in range(0, num_frames, 6):
            frames = range(chunk_start, chunk_start + 6)
            rec.send_columns(
                "/video",
                indexes=[rr.TimeColumn("frame", sequence=list(frames))],
                columns=rr.VideoStream.columns(
                    sample=[_vp8_sample(keyframe=f % keyframe_period == 0) for f in frames],
                    # Wrong on purpose: the detector is the only source of truth.
                    is_keyframe=[f % keyframe_period != 0 for f in frames],
                ),
            )

    def optimized(**kwargs: Any) -> list[rr.chunk.Chunk]:
        return list(RrdReader(rrd_path).store()._optimized_stream(**kwargs))

    def video_chunks(chunks: list[rr.chunk.Chunk], columns: set[str]) -> list[rr.chunk.Chunk]:
        return [c for c in chunks if str(c.entity_path) == "/video" and _component_columns(c) == columns]

    def keyframe_rows(chunks: list[rr.chunk.Chunk]) -> int:
        return sum(c.num_rows for c in video_chunks(chunks, {"VideoStream:is_keyframe"}))

    # Default: the markers are regenerated, one per keyframe, and every other cell survives.
    default = optimized()
    assert keyframe_rows(default) == num_frames // keyframe_period
    dropped = ["/video:VideoStream:is_keyframe", "/video:VideoStream:codec"]
    actual = ChunkStore.from_chunks(default).reader(index="frame").drop(*dropped)
    expected = ChunkStore.from_chunks(list(RrdReader(rrd_path).stream())).reader(index="frame").drop(*dropped)
    assert row_multiset(actual) == row_multiset(expected)

    # An empty list disables GoP batching: the logged labels survive.
    assert keyframe_rows(optimized(gop_batching=[])) == num_frames

    inline = optimized(gop_batching=[_GopBatchingRule(keyframes="inline")])
    assert video_chunks(inline, {"VideoStream:sample", "VideoStream:is_keyframe"})
    assert not video_chunks(inline, {"VideoStream:is_keyframe"})

    # Without a global target, the stream's markers form a single chunk.
    assert len(video_chunks(optimized(chunk_max_bytes=0), {"VideoStream:is_keyframe"})) == 1

    with pytest.raises(ValueError):
        optimized(gop_batching=[_GopBatchingRule(entity_filter="+ /cams/$origin")])
    with pytest.raises(ValueError):
        optimized(gop_batching=[_GopBatchingRule(keyframes="passthrough")])  # type: ignore[arg-type]
