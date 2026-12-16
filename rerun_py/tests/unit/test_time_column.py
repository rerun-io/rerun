from __future__ import annotations

from datetime import datetime, timedelta
from typing import TYPE_CHECKING

import numpy as np
import pyarrow as pa
import pytest
import rerun as rr
from rerun._send_columns import build_column_args

if TYPE_CHECKING:
    from collections.abc import Iterable

VALID_SEQUENCE_CASES = [
    ([0, 1, 2, 3], pa.array([0, 1, 2, 3], type=pa.int64())),
    ([-1, 0, 1], pa.array([-1, 0, 1], type=pa.int64())),
    (np.array([10, 20, 30]), pa.array([10, 20, 30], type=pa.int64())),
]


@pytest.mark.parametrize("sequence,expected", VALID_SEQUENCE_CASES)
def test_sequence_column(sequence: Iterable[int], expected: pa.Array) -> None:
    column = rr.TimeColumn("sequence", sequence=sequence)
    assert column.as_arrow_array() == expected


VALID_DURATION_CASES = [
    ([0, 1, 2, 3], pa.array([0, 1_000_000_000, 2_000_000_000, 3_000_000_000], type=pa.duration("ns"))),
    (
        np.arange(10, 15, 1.0),
        pa.array(
            [10_000_000_000, 11_000_000_000, 12_000_000_000, 13_000_000_000, 14_000_000_000],
            type=pa.duration("ns"),
        ),
    ),
    ([0.0, 1.5, 2.25, 3.0], pa.array([0, 1_500_000_000, 2_250_000_000, 3_000_000_000], type=pa.duration("ns"))),
    (
        [
            timedelta(seconds=0),
            timedelta(seconds=1),
            timedelta(seconds=1, microseconds=500000),
            timedelta(seconds=2, microseconds=250000),
        ],
        pa.array([0, 1_000_000_000, 1_500_000_000, 2_250_000_000], type=pa.duration("ns")),
    ),
    (
        [np.timedelta64(0, "s"), np.timedelta64(1, "s"), np.timedelta64(1500, "ms"), np.timedelta64(2250, "ms")],
        pa.array([0, 1_000_000_000, 1_500_000_000, 2_250_000_000], type=pa.duration("ns")),
    ),
    ([-1, 0, 1], pa.array([-1_000_000_000, 0, 1_000_000_000], type=pa.duration("ns"))),
    (
        np.array([np.timedelta64(0, "s"), np.timedelta64(1, "s"), np.timedelta64(1500, "ms")]),
        pa.array([0, 1_000_000_000, 1_500_000_000], type=pa.duration("ns")),
    ),
]


@pytest.mark.parametrize("duration,expected", VALID_DURATION_CASES)
def test_duration_column(
    duration: Iterable[int] | Iterable[float] | Iterable[timedelta] | Iterable[np.timedelta64], expected: pa.Array
) -> None:
    column = rr.TimeColumn("duration", duration=duration)

    assert column.as_arrow_array() == expected


VALID_TIMESTAMP_CASES = [
    (
        [0, 1, 2, 3],
        pa.array(
            [
                np.datetime64("1970-01-01T00:00:00", "ns"),
                np.datetime64("1970-01-01T00:00:01", "ns"),
                np.datetime64("1970-01-01T00:00:02", "ns"),
                np.datetime64("1970-01-01T00:00:03", "ns"),
            ],
            type=pa.timestamp("ns"),
        ),
    ),
    (
        [0.0, 1.5, 2.25, 3.0],
        pa.array(
            [
                np.datetime64("1970-01-01T00:00:00", "ns"),
                np.datetime64("1970-01-01T00:00:01.50", "ns"),
                np.datetime64("1970-01-01T00:00:02.25", "ns"),
                np.datetime64("1970-01-01T00:00:03", "ns"),
            ],
            type=pa.timestamp("ns"),
        ),
    ),
    (
        np.array([0, 1, 2, 3]),
        pa.array(
            [
                np.datetime64("1970-01-01T00:00:00", "ns"),
                np.datetime64("1970-01-01T00:00:01", "ns"),
                np.datetime64("1970-01-01T00:00:02", "ns"),
                np.datetime64("1970-01-01T00:00:03", "ns"),
            ],
            type=pa.timestamp("ns"),
        ),
    ),
    (
        np.array([0.0, 1.5, 2.25, 3.0]),
        pa.array(
            [
                np.datetime64("1970-01-01T00:00:00", "ns"),
                np.datetime64("1970-01-01T00:00:01.50", "ns"),
                np.datetime64("1970-01-01T00:00:02.25", "ns"),
                np.datetime64("1970-01-01T00:00:03", "ns"),
            ],
            type=pa.timestamp("ns"),
        ),
    ),
    (
        [datetime(2020, 1, 1, 0, 0, 0), datetime(2020, 1, 1, 0, 0, 1)],
        pa.array(
            [
                np.datetime64("2020-01-01T00:00:00", "ns"),
                np.datetime64("2020-01-01T00:00:01", "ns"),
            ],
            type=pa.timestamp("ns"),
        ),
    ),
    (
        np.array([np.datetime64("2020-01-01T00:00:00"), np.datetime64("2020-01-01T00:00:01")]),
        pa.array(
            [np.datetime64("2020-01-01T00:00:00", "ns"), np.datetime64("2020-01-01T00:00:01", "ns")],
            type=pa.timestamp("ns"),
        ),
    ),
]


@pytest.mark.parametrize("timestamp,expected", VALID_TIMESTAMP_CASES)
def test_timestamp_column(
    timestamp: Iterable[int] | Iterable[float] | Iterable[datetime] | Iterable[np.datetime64], expected: pa.Array
) -> None:
    column = rr.TimeColumn("timestamp", timestamp=timestamp)
    assert column.as_arrow_array() == expected


def test_float_array_columns_round_to_nearest_nano() -> None:
    # `1.001 * 1e9` is `1000999999.9999999`: truncating it would drop a nanosecond.
    seconds = np.array([1.001, -1.001])
    expected = [1_001_000_000, -1_001_000_000]
    assert rr.TimeColumn("t", duration=seconds).as_arrow_array().cast(pa.int64()).to_pylist() == expected
    assert rr.TimeColumn("t", timestamp=seconds).as_arrow_array().cast(pa.int64()).to_pylist() == expected


@pytest.mark.parametrize("kind", ["duration", "timestamp"])
@pytest.mark.parametrize(
    "seconds",
    [
        np.array([10_000_000_000], dtype=np.int64),
        np.array([10_000_000_000], dtype=np.uint64),
        np.array([-10_000_000_000.0]),
        np.array([np.inf]),
        np.array([np.nan]),
    ],
)
def test_numeric_time_columns_reject_invalid_nanosecond_values(kind: str, seconds: np.ndarray) -> None:
    with pytest.raises(ValueError, match="finite and fit in signed 64-bit nanoseconds"):
        if kind == "timestamp":
            rr.TimeColumn("t", timestamp=seconds)
        else:
            rr.TimeColumn("t", duration=seconds)


def test_duplicate_timeline_columns_are_rejected_before_logging() -> None:
    columns = [rr.TimeColumn("t", sequence=[0]), rr.TimeColumn("t", sequence=[1])]
    with pytest.raises(ValueError, match="Repeated timeline column 't'"):
        build_column_args(columns, [])


def test_complex_time_columns_reject_imaginary_values() -> None:
    seconds = np.array([1.0 + 2.0j])
    with pytest.raises(TypeError, match="Unsupported NumPy time column dtype"):
        rr.TimeColumn("t", duration=seconds)
    with pytest.raises(TypeError, match="Unsupported NumPy time column dtype"):
        rr.TimeColumn("t", timestamp=seconds)


def test_temporal_arrays_reject_overflow_before_it_wraps() -> None:
    with pytest.raises(ValueError, match="fit in signed 64-bit nanoseconds"):
        rr.TimeColumn("t", timestamp=np.array(["2500-01-01"], dtype="datetime64[D]"))
    with pytest.raises(ValueError, match="fit in signed 64-bit nanoseconds"):
        rr.TimeColumn("t", duration=np.array([200_000], dtype="timedelta64[D]"))


def test_subnanosecond_arrays_keep_truncation() -> None:
    column = rr.TimeColumn("t", duration=np.array([1500, -1500], dtype="timedelta64[ps]"))
    assert column.as_arrow_array().cast(pa.int64()).to_pylist() == [1, -2]


def test_duplicate_component_columns_are_rejected_before_logging() -> None:
    columns = list(rr.Scalars.columns(scalars=[1.0]))
    with pytest.raises(ValueError, match="Repeated component column"):
        build_column_args([], columns + columns)


def test_float32_array_columns_convert_exactly() -> None:
    # `np.float32(1.001)` is exactly 1.00100004673… s; scaling it in float32 lands on 1001000064.
    seconds = np.array([1.001], dtype=np.float32)
    expected = [1_001_000_047]
    assert rr.TimeColumn("t", duration=seconds).as_arrow_array().cast(pa.int64()).to_pylist() == expected
    assert rr.TimeColumn("t", timestamp=seconds).as_arrow_array().cast(pa.int64()).to_pylist() == expected
