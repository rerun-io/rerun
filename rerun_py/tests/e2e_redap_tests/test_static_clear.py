"""Tests for how a dataset reader on Rerun DB Local applies a `Clear` logged as static."""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
import rerun as rr

if TYPE_CHECKING:
    from pathlib import Path

    import datafusion
    from rerun.catalog import DatasetEntry

    from e2e_redap_tests.conftest import EntryFactory

CLEARED = "/cleared:Points2D:positions"
OTHER = "/other:Points2D:positions"


def create_dataset(entry_factory: EntryFactory, tmp_path: Path) -> DatasetEntry:
    rrd_path = tmp_path / "recording.rrd"
    with rr.RecordingStream("rerun_example_static_clear") as rec:
        rec.save(rrd_path)
        for frame in (1, 2, 3):
            rec.set_time("frame_nr", sequence=frame)
            rec.log("/cleared", rr.Points2D([[1, 1]]))
            if frame != 3:
                rec.log("/other", rr.Points2D([[2, 2]]))
        rec.log("/cleared", rr.Clear(recursive=False), static=True)
        rec.flush()

    ds = entry_factory.create_dataset("dataset")
    ds.register([rrd_path.absolute().as_uri()]).wait(timeout_secs=50)
    return ds


def by_frame(df: datafusion.DataFrame, column: str) -> dict[int, list[list[float]] | None]:
    table = df.to_arrow_table()
    return dict(zip(table["frame_nr"].to_pylist(), table[column].to_pylist(), strict=True))


@pytest.mark.local_only
@pytest.mark.parametrize("fill_latest_at", [False, True])
def test_static_clear_hides_the_temporal_data_of_its_entity(
    entry_factory: EntryFactory, tmp_path: Path, fill_latest_at: bool
) -> None:
    """The cleared entity is null on every row and adds none: frame 3, which only it logged at, is gone."""
    df = create_dataset(entry_factory, tmp_path).reader(index="frame_nr", fill_latest_at=fill_latest_at)

    assert by_frame(df, CLEARED) == {1: None, 2: None}
    assert by_frame(df, OTHER) == {1: [[2.0, 2.0]], 2: [[2.0, 2.0]]}


@pytest.mark.local_only
def test_static_clear_applies_when_only_the_cleared_column_is_selected(
    entry_factory: EntryFactory, tmp_path: Path
) -> None:
    """Narrowing the query to the cleared column still fetches the `Clear`, which leaves no rows."""
    df = create_dataset(entry_factory, tmp_path).reader(index="frame_nr").select("frame_nr", CLEARED)

    assert by_frame(df, CLEARED) == {}
