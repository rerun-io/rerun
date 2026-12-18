"""Test for `Color.from_string`."""

from __future__ import annotations

import os
import subprocess
import sys

_SCRIPT = "import rerun as rr; print(rr.components.Color.from_string('/world/camera').rgba)"


def test_color_from_string_is_stable_across_processes() -> None:
    # `str.__hash__` is salted per process unless PYTHONHASHSEED is set.
    outputs = {
        subprocess.run(
            [sys.executable, "-c", _SCRIPT],
            check=True,
            capture_output=True,
            text=True,
            env={**os.environ, "PYTHONHASHSEED": seed},
        ).stdout
        for seed in ("1", "2")
    }
    assert len(outputs) == 1, outputs
