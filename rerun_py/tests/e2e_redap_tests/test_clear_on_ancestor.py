"""Tests for how a dataset reader on Rerun DB Local applies a recursive `Clear` logged on an ancestor."""

from __future__ import annotations

from typing import TYPE_CHECKING

import numpy as np
import pytest
import rerun as rr

if TYPE_CHECKING:
    from pathlib import Path

    from rerun.catalog import DatasetEntry, DatasetSelection

    from e2e_redap_tests.conftest import EntryFactory

POSITIONS = "/parent/child:Points2D:positions"


def create_dataset(entry_factory: EntryFactory, tmp_path: Path) -> DatasetEntry:
    rrd_path = tmp_path / "recording.rrd"
    with rr.RecordingStream("rerun_example_clear_on_ancestor") as rec:
        rec.save(rrd_path)
        rec.set_time("frame_nr", sequence=1)
        rec.log("/parent/child", rr.Points2D([[1, 1]]))
        rec.set_time("frame_nr", sequence=2)
        with pytest.warns(DeprecationWarning, match="Recursive clears are deprecated"):
            rec.log("/parent", rr.Clear(recursive=True))
        rec.flush()

    ds = entry_factory.create_dataset("dataset")
    ds.register([rrd_path.absolute().as_uri()]).wait(timeout_secs=50)
    return ds


def filled_positions_by_frame(
    ds: DatasetEntry | DatasetSelection, *, sampled_frames: list[int] | None = None
) -> dict[int, list[list[float]] | None]:
    """
    Returns the latest-at filled positions of the child, by frame.

    Without `sampled_frames`, the rows are the ones the contents of `ds` produce.
    """
    using_index_values = None if sampled_frames is None else np.array(sampled_frames, dtype=np.int64)
    table = ds.reader(index="frame_nr", using_index_values=using_index_values, fill_latest_at=True).to_arrow_table()
    return dict(zip(table["frame_nr"].to_pylist(), table[POSITIONS].to_pylist(), strict=True))


@pytest.mark.local_only
def test_ancestor_clear_adds_a_row_only_when_the_ancestor_is_in_the_contents(
    entry_factory: EntryFactory, tmp_path: Path
) -> None:
    """The clear on the ancestor adds a row at its frame only when the ancestor is in the contents."""
    ds = create_dataset(entry_factory, tmp_path)

    assert filled_positions_by_frame(ds) == {1: [[1.0, 1.0]], 2: None}
    assert filled_positions_by_frame(ds.filter_contents("/parent/child")) == {1: [[1.0, 1.0]]}


@pytest.mark.local_only
def test_ancestor_clear_hides_the_child_only_when_the_ancestor_is_in_the_contents(
    entry_factory: EntryFactory, tmp_path: Path
) -> None:
    """
    Sampled at the frame of the clear, the child is null only when the ancestor is in the contents.

    TODO(RR-6226): this is wrong. The value at frame 2 should not depend on the contents.
    """
    ds = create_dataset(entry_factory, tmp_path)

    assert filled_positions_by_frame(ds, sampled_frames=[1, 2]) == {1: [[1.0, 1.0]], 2: None}
    assert filled_positions_by_frame(ds.filter_contents("/parent/child"), sampled_frames=[1, 2]) == {
        1: [[1.0, 1.0]],
        2: [[1.0, 1.0]],
    }
