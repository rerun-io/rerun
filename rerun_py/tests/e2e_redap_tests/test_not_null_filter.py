"""Tests that a not-null filter keeps exactly the rows on which the column is not null."""

from __future__ import annotations

from typing import TYPE_CHECKING

import numpy as np
import pyarrow.compute as pc
import pytest
import rerun as rr
from datafusion import col

if TYPE_CHECKING:
    import datafusion
    from rerun.catalog import DatasetEntry

    from e2e_redap_tests.conftest import EntryFactory

CAMERA = "/camera:Points2D:positions"
FIXED = "/fixed:Points2D:positions"
LOGGED_FRAMES = [5, 10, 20, 30, 40, 50]
SAMPLED_FRAMES = [5, 10, 20, 25, 30, 40, 50]


@pytest.fixture(scope="session")
def dataset(session_entry_factory: EntryFactory, tmp_path_factory: pytest.TempPathFactory) -> DatasetEntry:
    """
    Logs `/camera` at frames 10 and 30 and clears it at 40, `/imu` at 5, 20 and 50, and `/fixed` as static.

    `/camera` has no value yet at 5. With fill, it is filled at 20 and 25, and the clear makes it null at 40 and 50.
    """
    rrd_path = tmp_path_factory.mktemp("not_null_filter") / "recording.rrd"
    with rr.RecordingStream("rerun_example_not_null_filter") as rec:
        rec.save(rrd_path)
        rec.log("/fixed", rr.Points2D([[0, 0]]), static=True)
        for frame, entity, archetype in [
            (5, "/imu", rr.Scalars(0.0)),
            (10, "/camera", rr.Points2D([[1, 1]])),
            (20, "/imu", rr.Scalars(2.0)),
            (30, "/camera", rr.Points2D([[3, 3]])),
            (40, "/camera", rr.Clear()),
            (50, "/imu", rr.Scalars(5.0)),
        ]:
            rec.set_time("frame_nr", sequence=frame)
            rec.log(entity, archetype)
        rec.flush()

    ds = session_entry_factory.create_dataset("not_null_filter")
    ds.register([rrd_path.absolute().as_uri()]).wait(timeout_secs=50)
    return ds


def reader(ds: DatasetEntry, *, sampled: bool, fill_latest_at: bool) -> datafusion.DataFrame:
    using_index_values = np.array(SAMPLED_FRAMES, dtype=np.int64) if sampled else None
    return ds.reader(index="frame_nr", using_index_values=using_index_values, fill_latest_at=fill_latest_at)


@pytest.mark.local_only
@pytest.mark.parametrize(
    ("column", "sampled", "fill_latest_at", "expected_frames"),
    [
        (CAMERA, False, False, [10, 30]),
        (CAMERA, False, True, [10, 20, 30]),
        (CAMERA, True, False, [10, 30]),
        (CAMERA, True, True, [10, 20, 25, 30]),
        # A static value shows on every row.
        (FIXED, False, False, LOGGED_FRAMES),
        (FIXED, False, True, LOGGED_FRAMES),
        (FIXED, True, False, SAMPLED_FRAMES),
        (FIXED, True, True, SAMPLED_FRAMES),
    ],
)
def test_not_null_filter_keeps_the_rows_where_the_column_is_not_null(
    dataset: DatasetEntry,
    *,
    column: str,
    sampled: bool,
    fill_latest_at: bool,
    expected_frames: list[int],
) -> None:
    unfiltered = reader(dataset, sampled=sampled, fill_latest_at=fill_latest_at).to_arrow_table()
    not_null_in_unfiltered = sorted(unfiltered.filter(pc.is_valid(unfiltered[column]))["frame_nr"].to_pylist())
    filtered = (
        reader(dataset, sampled=sampled, fill_latest_at=fill_latest_at)
        .filter(col(column).is_not_null())
        .to_arrow_table()
    )

    assert not_null_in_unfiltered == expected_frames
    assert sorted(filtered["frame_nr"].to_pylist()) == expected_frames
