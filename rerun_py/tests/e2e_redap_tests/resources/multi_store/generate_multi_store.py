#!/usr/bin/env python3
"""Regenerate the multi-store resource for E2E redap tests."""

from __future__ import annotations

import subprocess
import tempfile
from pathlib import Path

import rerun as rr

# Named by the `store` tests in `test_registration.py` and `test_write_segment.py`, so these must stay stable.
APPLICATION_ID = "rerun_example_e2e_multi_store"
RECORDING_IDS = ["e2e_multi_store_a", "e2e_multi_store_b"]


def main() -> None:
    here = Path(__file__).parent

    with tempfile.TemporaryDirectory() as tmp_dir:
        paths = []
        for i, recording_id in enumerate(RECORDING_IDS):
            path = Path(tmp_dir) / f"{recording_id}.rrd"
            with rr.RecordingStream(APPLICATION_ID, recording_id=recording_id) as rec:
                rec.save(path)
                rec.log("/points", rr.Points2D(positions=[[i, i]]))
                rec.flush()
            paths.append(str(path))

        subprocess.run(["rerun", "rrd", "merge", *paths, "-o", str(here / "multi_store.rrd")], check=True)


if __name__ == "__main__":
    main()
