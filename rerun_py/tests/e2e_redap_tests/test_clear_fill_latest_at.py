"""Tests that a `Clear` ends latest-at fill."""

from __future__ import annotations

from typing import TYPE_CHECKING

import numpy as np
import pytest
import rerun as rr
from rerun.chunk import RrdReader

if TYPE_CHECKING:
    from pathlib import Path

    import datafusion

    from e2e_redap_tests.conftest import EntryFactory

POSITIONS = "/points:Points2D:positions"


def write_recording(tmp_path: Path) -> Path:
    """Logs a point at frame 1 and clears it at frame 2; frame 3 only has data on another entity."""
    rrd_path = tmp_path / "recording.rrd"
    with rr.RecordingStream("rerun_example_clear_fill_latest_at") as rec:
        rec.save(rrd_path)
        rec.set_time("frame_nr", sequence=1)
        rec.log("/points", rr.Points2D([[1, 1]]))
        rec.set_time("frame_nr", sequence=2)
        rec.log("/points", rr.Clear())
        rec.set_time("frame_nr", sequence=3)
        rec.log("/other", rr.Scalars(1.0))
        rec.flush()
    return rrd_path


def positions_by_frame(df: datafusion.DataFrame) -> dict[int, list[list[float]] | None]:
    table = df.to_arrow_table()
    return dict(zip(table["frame_nr"].to_pylist(), table[POSITIONS].to_pylist(), strict=True))


@pytest.mark.local_only
def test_dataset_reader_fill_stops_at_a_clear(entry_factory: EntryFactory, tmp_path: Path) -> None:
    ds = entry_factory.create_dataset("dataset")
    ds.register([write_recording(tmp_path).absolute().as_uri()]).wait(timeout_secs=50)

    assert positions_by_frame(ds.reader(index="frame_nr", fill_latest_at=True)) == {1: [[1.0, 1.0]], 2: None, 3: None}


@pytest.mark.local_only
def test_dataset_reader_fill_stops_at_a_clear_before_the_sampled_frames(
    entry_factory: EntryFactory, tmp_path: Path
) -> None:
    ds = entry_factory.create_dataset("dataset")
    ds.register([write_recording(tmp_path).absolute().as_uri()]).wait(timeout_secs=50)

    sampled_frames = np.array([3], dtype=np.int64)
    df = ds.reader(index="frame_nr", using_index_values=sampled_frames, fill_latest_at=True)
    assert positions_by_frame(df) == {3: None}


@pytest.mark.local_only
def test_chunk_store_reader_fill_stops_at_a_clear(tmp_path: Path) -> None:
    store = RrdReader(write_recording(tmp_path)).stream().collect()

    assert positions_by_frame(store.reader(index="frame_nr", fill_latest_at=True)) == {
        1: [[1.0, 1.0]],
        2: None,
        3: None,
    }
