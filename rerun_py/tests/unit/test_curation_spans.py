from __future__ import annotations

import itertools
from datetime import timedelta
from typing import TYPE_CHECKING, cast

import numpy as np
import pyarrow as pa
import pytest
import rerun as rr
from datafusion import col
from rerun.experimental.dataloader import DataSource, Field, NoShuffle, NumericDecoder, RerunIterableDataset
from rerun.experimental.spans import Curation, SpanTable, _intersect, _subtract, _union

if TYPE_CHECKING:
    from collections.abc import Generator
    from pathlib import Path

    import datafusion
    import torch
    from rerun.catalog import DatasetEntry

pytestmark = pytest.mark.filterwarnings("ignore:The default multiprocessing start method is 'fork':RuntimeWarning")


def _points(intervals: dict[str, list[tuple[int, int]]]) -> set[tuple[str, int]]:
    return {(segment, t) for segment, spans in intervals.items() for start, end in spans for t in range(start, end + 1)}


def _random_rows(rng: np.random.Generator) -> list[tuple[str, int, int]]:
    rows = []
    for _ in range(int(rng.integers(0, 7))):
        start = int(rng.integers(0, 21))
        rows.append((str(rng.choice(["a", "b"])), start, start + int(rng.integers(0, 7))))
    return rows


def test_interval_algebra_matches_set_semantics() -> None:
    rng = np.random.default_rng(0)
    for _ in range(500):
        left_rows, right_rows = _random_rows(rng), _random_rows(rng)
        left, right = _union(left_rows), _union(right_rows)
        for intervals in (left, right, _intersect(left, right), _subtract(left, right)):
            for spans in intervals.values():
                assert spans, "Segments without intervals are dropped"
                assert all(start <= end for start, end in spans)
                assert all(previous[1] + 1 < current[0] for previous, current in itertools.pairwise(spans))
        left_points = {(s, t) for s, start, end in left_rows for t in range(start, end + 1)}
        right_points = {(s, t) for s, start, end in right_rows for t in range(start, end + 1)}
        assert _points(left) == left_points
        assert _points(_intersect(left, right)) == left_points & right_points
        assert _points(_subtract(left, right)) == left_points - right_points


def test_subtract_splits_and_keeps_extreme_bounds() -> None:
    lowest, highest = -(1 << 63) + 1, (1 << 63) - 1
    assert _subtract({"a": [(0, 10)]}, {"a": [(3, 4), (6, 6)]}) == {"a": [(0, 2), (5, 5), (7, 10)]}
    assert _subtract({"a": [(0, 2), (5, 9)]}, {"a": [(1, 6)]}) == {"a": [(0, 0), (7, 9)]}
    assert _subtract({"a": [(lowest, highest)]}, {"a": [(0, highest)]}) == {"a": [(lowest, -1)]}
    assert _subtract({"a": [(0, 3)]}, {"a": [(0, 3)]}) == {}


@pytest.fixture
def dataset(tmp_path: Path) -> Generator[DatasetEntry, None, None]:
    paths = []
    for segment, base in (("a", 0), ("b", 100)):
        path = tmp_path / f"{segment}.rrd"
        with rr.RecordingStream("rerun_example_curation_spans", recording_id=segment) as recording:
            recording.save(path)
            # `SpanTable.reader()` joins this as `property:episode:start` / `:end`, which must not be read as boundaries.
            recording.send_property("episode", rr.AnyValues(start="never", end="matched"))
            recording.send_columns(
                "value",
                indexes=[
                    rr.TimeColumn("frame", sequence=range(10)),
                    rr.TimeColumn("time", duration=[float(index) for index in range(10)]),
                ],
                columns=rr.Scalars.columns(scalars=[base + index for index in range(10)]),
            )
        paths.append(path)
    with rr.server.Server(temporary=True, host="127.0.0.1", datasets={"spans": paths}) as server:
        yield server.client().get_dataset("spans")


@pytest.fixture
def span_table(dataset: DatasetEntry) -> SpanTable:
    table = SpanTable.create(dataset, index="frame", schema=pa.schema([("label", pa.string())]))
    for segment_id, start, end, label in [
        ("a", 0, 7, "task"),
        ("a", 3, 4, "idle"),
        ("a", 6, 9, "grasp"),
        ("b", 2, 9, "task"),
        ("b", 0, 9, "idle"),
    ]:
        table.append(segment_id=segment_id, start=start, end=end, data={"label": label})
    return table


def _labeled(span_table: SpanTable, label: str) -> datafusion.DataFrame:
    return span_table.reader().filter(col("label") == label)


def _intervals(curation: Curation) -> list[tuple[str, int, int]]:
    table = curation.to_arrow()
    return list(
        zip(
            table["segment_id"].to_pylist(),
            table["start"].cast(pa.int64()).to_pylist(),
            table["end"].cast(pa.int64()).to_pylist(),
            strict=True,
        )
    )


def test_kept_and_excluded_spans_narrow_a_curation(dataset: DatasetEntry, span_table: SpanTable) -> None:
    whole = Curation.from_source(dataset, index="frame")
    curation = whole.filter_spans(_labeled(span_table, "task")).exclude_spans(_labeled(span_table, "idle"))

    assert _intervals(curation) == [("a", 0, 2), ("a", 5, 7)]
    assert curation.tag is None
    assert curation.dataset_id == whole.dataset_id
    assert curation.index_name == "frame"
    assert curation.index_type == pa.int64()
    assert _intervals(curation.filter_spans(_labeled(span_table, "grasp"))) == [("a", 6, 7)]
    assert _intervals(whole.exclude_spans(_labeled(span_table, "idle"))) == [("a", 0, 2), ("a", 5, 9)]
    assert _intervals(whole.exclude_spans(span_table)) == []
    view = Curation.from_source(dataset.filter_segments("b"), index="frame")
    assert _intervals(view.filter_spans(_labeled(span_table, "task"))) == [("b", 2, 9)]


def test_span_inputs_match_the_curation_timeline_and_type(dataset: DatasetEntry, span_table: SpanTable) -> None:
    frames = Curation.from_source(dataset, index="frame")
    grasps = frames.filter_spans(_labeled(span_table, "grasp"))
    batch = pa.record_batch({
        "rerun_segment_id": ["b"],
        "frame:start": pa.array([8], pa.int64()),
        "frame:end": pa.array([12], pa.int64()),
    })

    assert _intervals(frames.filter_spans(grasps)) == [("a", 6, 9)]
    assert _intervals(frames.filter_spans(batch)) == [("b", 8, 9)]

    seconds = Curation.from_source(dataset, index="time")
    timed = pa.table({
        "rerun_segment_id": ["a"],
        "time:start": pa.array([timedelta(seconds=1)], pa.duration("ns")),
        "time:end": pa.array([timedelta(seconds=2)], pa.duration("ns")),
    })
    narrowed = seconds.filter_spans(timed)
    assert _intervals(narrowed) == [("a", 1_000_000_000, 2_000_000_000)]
    assert narrowed.index_type == pa.duration("ns")

    microseconds = pa.table({
        "rerun_segment_id": pa.array(["a"], pa.string_view()),
        "time:start": pa.array([timedelta(seconds=1)], pa.duration("us")),
        "time:end": pa.array([timedelta(seconds=2)], pa.duration("us")),
    })
    assert _intervals(seconds.filter_spans(microseconds)) == _intervals(narrowed)

    with pytest.raises(ValueError, match="on timeline 'frame', not 'time'"):
        seconds.filter_spans(grasps)
    with pytest.raises(ValueError, match="span table is on timeline 'frame', not 'time'"):
        seconds.filter_spans(span_table)
    with pytest.raises(ValueError, match=r"require the columns \['time:start', 'time:end'\]"):
        seconds.filter_spans(batch)
    with pytest.raises(ValueError, match="'time:start' is timestamp"):
        seconds.filter_spans(timed.set_column(1, "time:start", pa.array([0], pa.timestamp("ns"))))
    with pytest.raises(ValueError, match="frame:start <= frame:end"):
        frames.exclude_spans(pa.table({"rerun_segment_id": ["a"], "frame:start": [3], "frame:end": [2]}))
    with pytest.raises(TypeError, match="got list"):
        frames.filter_spans(cast("pa.Table", [("a", 0, 1)]))


def test_dataloader_samples_curated_spans(dataset: DatasetEntry, span_table: SpanTable) -> None:
    curation = (
        Curation
        .from_source(dataset, index="frame")
        .filter_spans(_labeled(span_table, "task"))
        .exclude_spans(_labeled(span_table, "idle"))
    )
    fields = {"value": Field("/value:Scalars:scalars", decode=NumericDecoder())}

    def values(source: DataSource) -> list[float]:
        loader = RerunIterableDataset(source, "frame", fields, shuffle_strategy=NoShuffle())
        return [float(cast("torch.Tensor", sample["value"]).item()) for sample in loader]

    assert values(DataSource(dataset, curation=curation)) == [0, 1, 2, 5, 6, 7]
    assert values(DataSource(dataset.filter_segments(["b"]), curation=curation)) == []
