#!/usr/bin/env python3

"""
Exercise LeRobot's Rerun integration against the installed `rerun-sdk`, and check what it logged.

Runs inside an environment that has `lerobot[dataset,viz]` installed; `test_lerobot.py` sets one up.
LeRobot's own tests replace `rerun` with a mock, so they cannot tell whether a new `rerun-sdk` breaks it.

Nothing here opens a Viewer, so `rr.spawn`, `rr.connect_grpc`, `rr.serve_relay` and `rr.serve_web_viewer` are not covered.
"""

from __future__ import annotations

import argparse
import sys
import warnings
from collections import Counter
from pathlib import Path

import numpy as np
import torch
from lerobot.scripts import lerobot_dataset_viz
from lerobot.utils import rerun_visualization

import rerun as rr
from rerun.chunk import RrdReader

# Small, public, and has a camera, a state, actions and a task.
DATASET = "lerobot/pusht"


def rows_per_entity(rrd: Path) -> Counter[str]:
    rows: Counter[str] = Counter()
    for chunk in RrdReader(rrd).stream():
        rows[chunk.entity_path] += chunk.num_rows
    return rows


def expect_entities(what: str, rrd: Path, expected: set[str]) -> None:
    rows = rows_per_entity(rrd)
    print(f"{what}: {rrd} has {dict(sorted(rows.items()))}", flush=True)
    missing = sorted(entity for entity in expected if rows[entity] == 0)
    if missing:
        raise AssertionError(f"{what}: {rrd} has no rows for {missing}")


def dataset_viz(out_dir: Path) -> None:
    """`lerobot-dataset-viz --save 1`, the documented way to turn an episode into an `.rrd`."""
    argv = sys.argv
    sys.argv = [
        "lerobot-dataset-viz",
        f"--repo-id={DATASET}",
        "--episode-index=0",
        "--save=1",
        f"--output-dir={out_dir}",
        "--num-workers=0",
    ]
    try:
        lerobot_dataset_viz.main()
    finally:
        sys.argv = argv
    # LeRobot leaves the recording open, with the file sink still writing in the background.
    rr.disconnect()

    expect_entities(
        "lerobot-dataset-viz",
        out_dir / f"{DATASET.replace('/', '_')}_episode_0.rrd",
        {"/action", "/state", "/observation.image", "/task", "/next.reward", "/next.done", "/next.success"},
    )


def control_loop(out_dir: Path) -> None:
    """`log_rerun_data`, which `lerobot-record`, `lerobot-teleoperate` and `lerobot-eval` call every step."""
    rrd = out_dir / "control_loop.rrd"
    # `init_rerun` spawns a Viewer or connects to one, so set up the recording by hand.
    rr.init("rerun_example_lerobot_control_loop")
    rr.save(rrd)

    rng = np.random.default_rng(0)
    for step in range(3):
        rerun_visualization.log_rerun_data(
            observation={
                "temperature": 20.0 + step,
                "state": rng.random(6, dtype=np.float32),
                "front": rng.integers(0, 255, (48, 64, 3), dtype=np.uint8),
                "wrist": rng.integers(0, 255, (3, 48, 64), dtype=np.uint8),
                "depth": rng.integers(0, 2000, (48, 64, 1), dtype=np.uint16),
            },
            action={"gripper": 0.5, "joints": rng.random(6, dtype=np.float32)},
            compress_images=step % 2 == 1,
            prediction={
                "observation": {"observation.state": torch.rand(1, 6)},
                "language": {"subtask": ["pick up the cube"]},
                "boxes": {
                    "observation.images.front": [
                        # No detections on the last step, which logs a `Clear`.
                        {"detections": [{"bbox": [0.1, 0.1, 0.5, 0.5], "label": "cube"}] if step < 2 else []},
                    ],
                },
            },
        )
    rerun_visualization.shutdown_rerun()

    expect_entities(
        "log_rerun_data",
        rrd,
        {
            "/observation.temperature",
            "/observation.state",
            "/observation.front",
            "/observation.wrist",
            "/observation.depth",
            "/observation.front/prediction",
            "/action.gripper",
            "/action.joints",
            "/prediction.state",
            "/prediction.subtask",
        },
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    parser.add_argument("--out-dir", type=Path, required=True, help="Directory to write the `.rrd` files to")
    parser.add_argument("--deprecations", type=Path, help="Write the deprecated Rerun APIs LeRobot uses to this file")
    args = parser.parse_args()
    args.out_dir.mkdir(parents=True, exist_ok=True)

    print(f"rerun-sdk {rr.__version__}", flush=True)

    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        dataset_viz(args.out_dir)
        control_loop(args.out_dir)

    # A deprecation is attributed to its caller, so these are the ones LeRobot's Rerun code triggers.
    lerobot_files = {Path(module.__file__).resolve() for module in (lerobot_dataset_viz, rerun_visualization)}
    deprecations = sorted({
        f"{Path(w.filename).name}:{w.lineno}: {w.message}"
        for w in caught
        if issubclass(w.category, DeprecationWarning) and Path(w.filename).resolve() in lerobot_files
    })
    for deprecation in deprecations:
        print(f"deprecated: {deprecation}", flush=True)
    if args.deprecations is not None:
        args.deprecations.write_text("".join(f"{deprecation}\n" for deprecation in deprecations), encoding="utf-8")


if __name__ == "__main__":
    main()
