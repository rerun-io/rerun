"""
Reproduce the query panic on a column whose type changes. Separate from the Python fix.

    uv run --isolated --no-project --with 'rerun-sdk[catalog]==0.47.0' python rerun_py/any_values_spike/mixed_types_panic.py
"""

from __future__ import annotations

import tempfile

import pyarrow as pa
import rerun as rr


def main() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        path = f"{tmp}/mixed.rrd"
        recording = rr.RecordingStream("rerun_example_mixed_types", recording_id="mixed")
        recording.save(path)
        for i, array in enumerate([pa.array([0], pa.int64()), pa.array([0.42], pa.float64())]):
            recording.set_time("i", sequence=i)
            recording.log("e", rr.AnyValues(cost=array))
        recording.disconnect()

        with rr.server.Server(datasets={"runs": [path]}) as server:
            client = server.client()
            print(client.get_dataset("runs").reader(index="i").to_arrow_table())


if __name__ == "__main__":
    main()
