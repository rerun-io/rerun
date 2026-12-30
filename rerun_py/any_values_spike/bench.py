# ruff: noqa: ANN401
"""Time one `rr.log` call. Run through `run.py --bench`, with nothing else heavy running."""

from __future__ import annotations

import timeit
from typing import Any

import numpy as np
import pyarrow as pa
import rerun as rr

VALUES: dict[str, Any] = {
    "float": 0.5,
    "list of 3": [0.1, 0.2, 0.3],
    "list of 1000": [0.1] * 1000,
    "numpy 1000": np.ones(1000),
    "Arrow": pa.array([0.5]),
    "str": "abc",
}


def main() -> None:
    recording = rr.RecordingStream("rerun_example_any_values_bench")
    recording.save("/dev/null")

    def best_us(make: Any) -> float:
        recording.log("e", make())  # Register the type before timing
        return min(timeit.repeat(lambda: recording.log("e", make()), number=1000, repeat=5)) * 1000

    results = []
    for i, (name, value) in enumerate(VALUES.items()):
        kwargs = {f"x{i}": value}
        results.append(f"{name}: {best_us(lambda kwargs=kwargs: rr.AnyValues(**kwargs)):.0f}")
    dynamic = best_us(lambda: rr.DynamicArchetype(archetype="A", components={"x": 0.5}))
    results.append(f"Dynamic float: {dynamic:.0f}")
    print("us per rr.log |", " | ".join(results))


if __name__ == "__main__":
    main()
