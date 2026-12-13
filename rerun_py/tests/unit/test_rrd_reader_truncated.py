"""Tests for reading truncated RRD files with `RrdReader`."""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
import rerun as rr
from rerun.chunk import RrdReader
from rerun.error_utils import RerunWarning

if TYPE_CHECKING:
    import pathlib

APP_ID = "rerun_example_test_rrd_reader_truncated"


def test_truncated_rrd_reads_up_to_the_cut(tmp_path: pathlib.Path) -> None:
    """An RRD cut in the middle lists its recording, and streams the chunks before the cut."""
    whole = tmp_path / "whole.rrd"
    rec = rr.RecordingStream(APP_ID, recording_id="rec")
    rec.save(whole)
    for frame in range(10):
        rec.set_time("frame", sequence=frame)
        rec.log("points", rr.Points3D([[frame, 0, 0]]))
        rec.flush()
    rec.disconnect()
    num_chunks = len(list(RrdReader(whole).stream()))

    data = whole.read_bytes()
    truncated = tmp_path / "truncated.rrd"
    truncated.write_bytes(data[: len(data) // 2])

    with pytest.warns(RerunWarning, match="no footer"):
        reader = RrdReader(truncated)
    assert [recording.recording_id for recording in reader.recordings()] == ["rec"]
    assert 0 < len(list(reader.stream())) < num_chunks
