from __future__ import annotations

from typing import TYPE_CHECKING, Protocol, TypeVar, overload

import numpy as np
import pyarrow as pa

import rerun_bindings as bindings

from ._baseclasses import Archetype, ComponentColumn, ComponentDescriptor
from .error_utils import catch_and_log_exceptions
from .time import to_nanos, to_nanos_since_epoch

if TYPE_CHECKING:
    from collections.abc import Iterable
    from datetime import datetime, timedelta

    from .recording_stream import RecordingStream


def _seconds_to_nanos(seconds: np.ndarray) -> np.ndarray:
    error = "Time column values must be finite and fit in signed 64-bit nanoseconds."
    if np.issubdtype(seconds.dtype, np.integer):
        limit = np.iinfo(np.int64).max // 1_000_000_000
        if seconds.size and (int(seconds.min()) < -limit or int(seconds.max()) > limit):
            raise ValueError(error)
        return seconds.astype(np.int64) * 1_000_000_000

    if not np.issubdtype(seconds.dtype, np.floating):
        raise TypeError(f"Unsupported NumPy time column dtype: {seconds.dtype}")
    with np.errstate(over="ignore", invalid="ignore"):
        nanos = np.round(seconds.astype(np.float64) * 1e9)
    # NumPy reserves the lowest int64 value as NaT for timestamps and durations.
    if np.any(~np.isfinite(nanos) | (nanos <= -(2.0**63)) | (nanos >= 2.0**63)):
        raise ValueError(error)
    return nanos.astype(np.int64)


def _temporal_array_to_nanos(values: np.ndarray, dtype: str) -> np.ndarray:
    nanos = values.astype(dtype)
    # Coarser time units should round-trip exactly. Finer units intentionally
    # lose sub-nanosecond precision when converted.
    if np.datetime_data(values.dtype)[0] not in ("ps", "fs", "as"):
        if np.any(~np.isnat(values) & (nanos.astype(values.dtype) != values)):
            raise ValueError("Time column values must fit in signed 64-bit nanoseconds.")
    return nanos


class TimeColumnLike(Protocol):
    """Describes interface for objects that can be converted to a column of rerun time values."""

    def timeline_name(self) -> str:
        """Returns the name of the timeline."""
        ...

    def as_arrow_array(self) -> pa.Array:
        """Returns the name of the component."""
        ...


class TimeColumn(TimeColumnLike):
    """
    A column of index (time) values.

    Columnar equivalent to [`rerun.set_time`][].
    """

    # These overloads ensures that mypy can catch errors that would otherwise not be caught until runtime.
    @overload
    def __init__(self, timeline: str, *, sequence: Iterable[int]) -> None: ...

    @overload
    def __init__(
        self,
        timeline: str,
        *,
        duration: Iterable[int] | Iterable[float] | Iterable[timedelta] | Iterable[np.timedelta64],
    ) -> None: ...

    @overload
    def __init__(
        self,
        timeline: str,
        *,
        timestamp: Iterable[int] | Iterable[float] | Iterable[datetime] | Iterable[np.datetime64],
    ) -> None: ...

    def __init__(
        self,
        timeline: str,
        *,
        sequence: Iterable[int] | None = None,
        duration: Iterable[int] | Iterable[float] | Iterable[timedelta] | Iterable[np.timedelta64] | None = None,
        timestamp: Iterable[int] | Iterable[float] | Iterable[datetime] | Iterable[np.datetime64] | None = None,
    ):
        """
        Create a column of index values.

        There is no requirement of monotonicity. You can move the time backwards if you like.

        You are expected to set exactly ONE of the arguments `sequence`, `duration`, or `timestamp`.
        You may NOT change the type of a timeline, so if you use `duration` for a specific timeline,
        you must only use `duration` for that timeline going forward.

        Parameters
        ----------
        timeline:
            The name of the timeline.
        sequence:
            Used for sequential indices, like `frame_nr`.
            Must be integers.
        duration:
            Used for relative times, like `time_since_start`.
            Must either be in seconds, [`datetime.timedelta`][], or [`numpy.timedelta64`][].
        timestamp:
            Used for absolute time indices, like `capture_time`.
            Must either be in seconds since Unix epoch, [`datetime.datetime`][], or [`numpy.datetime64`][].

        """
        if sum(x is not None for x in (sequence, duration, timestamp)) != 1:
            raise ValueError(
                f"TimeColumn: Exactly one of `sequence`, `duration`, and `timestamp` must be set (timeline='{timeline}')",
            )

        self.timeline = timeline

        if sequence is not None:
            self.times = pa.array(sequence, pa.int64())
        elif duration is not None:
            if isinstance(duration, np.ndarray):
                if np.issubdtype(duration.dtype, np.timedelta64):
                    # Already a timedelta array, just ensure it's in nanoseconds
                    self.times = pa.array(_temporal_array_to_nanos(duration, "timedelta64[ns]"), pa.duration("ns"))
                elif np.issubdtype(duration.dtype, np.number):
                    # Numeric array that needs conversion to nanoseconds
                    self.times = pa.array(_seconds_to_nanos(duration).astype("timedelta64[ns]"), pa.duration("ns"))
                else:
                    raise TypeError(f"Unsupported numpy array dtype: {duration.dtype}")
            else:
                self.times = pa.array(
                    [np.int64(to_nanos(duration)).astype("timedelta64[ns]") for duration in duration], pa.duration("ns")
                )
        elif timestamp is not None:
            # TODO(zehiko) add back timezone support (#9310)
            if isinstance(timestamp, np.ndarray):
                if np.issubdtype(timestamp.dtype, np.datetime64):
                    # Already a datetime array, just ensure it's in nanoseconds
                    self.times = pa.array(_temporal_array_to_nanos(timestamp, "datetime64[ns]"), pa.timestamp("ns"))
                elif np.issubdtype(timestamp.dtype, np.number):
                    # Numeric array that needs conversion to nanoseconds
                    self.times = pa.array(_seconds_to_nanos(timestamp).astype("datetime64[ns]"), pa.timestamp("ns"))
                else:
                    raise TypeError(f"Unsupported numpy array dtype: {timestamp.dtype}")
            else:
                self.times = pa.array(
                    [np.int64(to_nanos_since_epoch(timestamp)).astype("datetime64[ns]") for timestamp in timestamp],
                    pa.timestamp("ns"),
                )

    def timeline_name(self) -> str:
        """Returns the name of the timeline."""
        return self.timeline

    def as_arrow_array(self) -> pa.Array:
        return self.times


TArchetype = TypeVar("TArchetype", bound=Archetype)


def build_column_args(
    indexes: Iterable[TimeColumnLike],
    columns: Iterable[ComponentColumn],
) -> tuple[dict[str, pa.Array], dict[ComponentDescriptor, pa.Array]]:
    """
    Validate and extract timeline and component column data.

    Ensures all columns have the same length, then returns a `(timelines_args, columns_args)` tuple
    ready to be forwarded to the native layer.

    Parameters
    ----------
    indexes:
        The time columns, one per timeline.
    columns:
        The component columns.

    Raises
    ------
    ValueError
        If column lengths don't match or a timeline or component appears more than once.

    """
    expected_length = None

    timelines_args: dict[str, pa.Array] = {}
    for t in indexes:
        timeline_name = t.timeline_name()
        if timeline_name in timelines_args:
            raise ValueError(f"Repeated timeline column '{timeline_name}'.")
        time_column = t.as_arrow_array()
        if expected_length is None:
            expected_length = len(time_column)
        elif len(time_column) != expected_length:
            raise ValueError(
                f"All columns must have the same length. Expected {expected_length} "
                f"but timeline '{timeline_name}' has {len(time_column)}.",
            )
        timelines_args[timeline_name] = time_column

    columns_args: dict[ComponentDescriptor, pa.Array] = {}
    for c in columns:
        descriptor = c.component_descriptor()
        if descriptor in columns_args:
            raise ValueError(f"Repeated component column '{descriptor}'.")
        arrow_array = c.as_arrow_array()
        if expected_length is None:
            expected_length = len(arrow_array)
        elif len(arrow_array) != expected_length:
            raise ValueError(
                f"All columns must have the same length. Expected {expected_length} "
                f"but component '{descriptor}' has {len(arrow_array)}.",
            )
        columns_args[descriptor] = arrow_array

    return timelines_args, columns_args


@catch_and_log_exceptions()
def send_columns(
    entity_path: str,
    indexes: Iterable[TimeColumnLike],
    columns: Iterable[ComponentColumn],
    *,
    recording: RecordingStream | None = None,
    strict: bool | None = None,  # noqa: ARG001 - `strict` handled by `@catch_and_log_exceptions`
) -> None:
    r"""
    Send columnar data to Rerun.

    Unlike the regular `log` API, which is row-oriented, this API lets you submit the data
    in a columnar form. Each `TimeColumnLike` and `ComponentColumn` object represents a column
    of data that will be sent to Rerun. The lengths of all these columns must match, and all
    data that shares the same index across the different columns will act as a single logical row,
    equivalent to a single call to `rr.log()`.

    Note that this API ignores any stateful time set on the log stream via [`rerun.set_time`][].
    Furthermore, this will _not_ inject the default timelines `log_tick` and `log_time` timeline columns.

    Parameters
    ----------
    entity_path:
        Path to the entity in the space hierarchy.

        See <https://www.rerun.io/docs/data-model/entities> for more on entity paths.
    indexes:
        The time values of this batch of data. Each `TimeColumnLike` object represents a single column
        of timestamps. You usually want to use [`rerun.TimeColumn`][] for this.
    columns:
        The columns of components to log. Each object represents a single column of data.

        In order to send multiple components per time value, explicitly create a [`ComponentColumn`][rerun.ComponentColumn]
        either by constructing it directly, or by calling the `.columns()` method on an `Archetype` type.
    recording:
        Specifies the [`rerun.RecordingStream`][] to use.
        If left unspecified, defaults to the current active data recording, if there is one.
        See also: [`rerun.init`][], [`rerun.set_global_data_recording`][].
    strict:
        If True, raise exceptions on non-loggable data.
        If False, warn on non-loggable data.
        If None, use the global default from `rerun.strict_mode()`

    """
    timelines_args, columns_args = build_column_args(indexes, columns)

    bindings.send_arrow_chunk(
        entity_path,
        timelines=timelines_args,
        components=columns_args,
        recording=recording.to_native() if recording is not None else None,
    )
