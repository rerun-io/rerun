"""
LeRobot storage backend that reads a dataset from a Rerun catalog.

Load it with `--dataset.discover_packages_path=lerobot_rerun`.
"""

from __future__ import annotations

from lerobot.datasets.storage import register_dataset_reader

from . import backend

register_dataset_reader(backend.STORAGE_FORMAT, backend.__name__)
