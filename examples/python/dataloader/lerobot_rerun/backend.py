"""
Serve a Rerun catalog dataset through LeRobot's dataset reader interface.

The dataset's `lerobot_metadata` asset says which of its columns are the LeRobot features, see `metadata.py`.
Each segment is one episode: the frames that the curation it names keeps of the segment, or all of them without one.
"""

from __future__ import annotations

import hashlib
import os
import re
import shutil
from collections import defaultdict
from pathlib import Path
from typing import TYPE_CHECKING, Any

import datasets
import numpy as np
import pandas as pd
import torch
from datafusion import col
from lerobot.datasets.dataset_reader import BaseDatasetReader
from lerobot.datasets.feature_utils import check_delta_timestamps, get_delta_indices
from lerobot.datasets.io_utils import write_episodes, write_info, write_stats, write_tasks
from lerobot.datasets.utils import DatasetInfo, delta_window, resolve_episode_indices
from lerobot.datasets.video_utils import apply_rgb_transforms
from lerobot.utils.constants import HF_LEROBOT_HOME

from rerun.catalog import CatalogClient, TimelineKind
from rerun.experimental.dataloader import (
    DataSource,
    Field,
    FixedRateSampling,
    ImageDecoder,
    NumericDecoder,
    RerunMapDataset,
    SampleIndex,
    VideoFrameDecoder,
)
from rerun.experimental.spans import Curation

from .metadata import LeRobotMetadata

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping

    from lerobot.datasets.dataset_metadata import LeRobotDatasetMetadata

    from rerun.catalog import DatasetEntry

STORAGE_FORMAT = "rerun"
CATALOG_URL_SCHEMES = ("rerun://", "rerun+http://", "rerun+https://")

CATALOG_FINGERPRINT_FILE = "catalog_fingerprint"

NO_DELTAS = (0,)
"""The offsets of a feature that is read at the sampled frame only."""


def localize_root(
    repo_id: str,
    root: str | Path,
    revision: str | None = None,
    *,
    token: str | bool | None = None,
    force_cache_sync: bool = False,
) -> Path:
    """
    Write the LeRobot `meta/` directory for a catalog dataset and return the local directory holding it.

    Parameters
    ----------
    repo_id:
        Name of the dataset in the catalog.
    root:
        URL of the catalog.
    revision:
        Unused: catalog datasets have no Hugging Face Hub revision.
    token:
        Unused: this is a Hugging Face token. The catalog reads `REDAP_TOKEN` from the environment.
    force_cache_sync:
        Rebuild `meta/` even if the dataset has not changed in the catalog since a previous run wrote it.

    """
    catalog_url = str(root)
    if not catalog_url.startswith(CATALOG_URL_SCHEMES):
        # LeRobot asks every registered backend in turn and moves on to the next one on this error.
        raise FileNotFoundError(f"{catalog_url!r} is not a Rerun catalog URL")

    local_root = HF_LEROBOT_HOME / "remote" / re.sub(r"[^A-Za-z0-9._-]+", "_", f"{catalog_url}/{repo_id}")
    meta_dir = local_root / "meta"
    dataset = CatalogClient(catalog_url).get_dataset(repo_id)
    fingerprint = _catalog_fingerprint(dataset)
    fingerprint_path = meta_dir / CATALOG_FINGERPRINT_FILE
    if not force_cache_sync and fingerprint_path.exists() and fingerprint_path.read_text() == fingerprint:
        return local_root
    shutil.rmtree(meta_dir, ignore_errors=True)

    # Write to a scratch directory first so an interrupted run never leaves a partial `meta/` behind.
    # It is per process so that two processes rebuilding at the same time do not share one.
    scratch_root = local_root / f"meta.tmp-{os.getpid()}"
    try:
        _write_metadata(dataset, scratch_root)
        (scratch_root / "meta" / CATALOG_FINGERPRINT_FILE).write_text(fingerprint)
        try:
            (scratch_root / "meta").rename(meta_dir)
        except OSError:
            # Another process wrote the same metadata first.
            if not meta_dir.exists():
                raise
    finally:
        shutil.rmtree(scratch_root, ignore_errors=True)
    return local_root


def _catalog_fingerprint(dataset: DatasetEntry) -> str:
    """A hash that changes whenever a segment or an asset of the dataset is registered again."""
    registrations = hashlib.sha256()
    for segments in (dataset, dataset.asset_dataset()):
        if segments is not None:
            segment_table = segments.segment_table().select(
                col("rerun_segment_id"), col("rerun_storage_urls"), col("rerun_last_updated_at")
            )
            registrations.update(str(segment_table.sort(col("rerun_segment_id")).to_pylist()).encode())
    return registrations.hexdigest()


def _write_metadata(dataset: DatasetEntry, local_root: Path) -> None:
    metadata = LeRobotMetadata.read(dataset)
    info, layout = metadata.info, metadata.layout
    frames = SampleIndex.build(
        data_source(dataset, metadata),
        layout.index,
        fields(metadata),
        timeline_sampling=timeline_sampling(dataset, metadata),
    )
    if frames.total_samples == 0:
        raise ValueError(f"{dataset.name!r} has no frames on timeline {layout.index!r}")
    episode_starts = frames.segment_offsets[:-1]
    episode_ends = frames.segment_offsets[1:]
    segment_ids = [segment.segment_id for segment in frames.segments]

    info |= {
        "storage_format": STORAGE_FORMAT,
        "total_episodes": len(segment_ids),
        "total_frames": frames.total_samples,
        "total_tasks": len(metadata.tasks),
    }
    write_info(DatasetInfo.from_dict(info), local_root)
    write_stats(metadata.stats, local_root)
    write_tasks(
        pd.DataFrame({"task_index": range(len(metadata.tasks))}, index=pd.Index(metadata.tasks, name="task")),
        local_root,
    )
    write_episodes(
        datasets.Dataset.from_dict({
            "episode_index": range(len(segment_ids)),
            "tasks": [metadata.tasks] * len(segment_ids),
            "length": episode_ends - episode_starts,
            "dataset_from_index": episode_starts,
            "dataset_to_index": episode_ends,
        }),
        local_root,
    )


def data_source(dataset: DatasetEntry, metadata: LeRobotMetadata) -> DataSource:
    """
    The frames of the dataset: map index `i` is the frame with LeRobot index `i`.

    Parameters
    ----------
    dataset:
        The catalog dataset.
    metadata:
        The dataset's LeRobot metadata, which names the curation to use.

    """
    tag = metadata.layout.curation_tag
    return DataSource(dataset, curation=None if tag is None else Curation.open(dataset, tag=tag))


def timeline_sampling(dataset: DatasetEntry, metadata: LeRobotMetadata) -> FixedRateSampling | None:
    """
    How the dataset's timeline becomes frames: one per index of a sequence, otherwise one every `1 / fps`.

    Parameters
    ----------
    dataset:
        The catalog dataset.
    metadata:
        The dataset's LeRobot metadata, which names the timeline and the fps.

    """
    index = metadata.layout.index
    kinds = {timeline.name: timeline.kind for timeline in dataset.info().timelines}
    if index not in kinds:
        raise ValueError(f"{dataset.name!r} has no timeline {index!r}, only {sorted(kinds)}")
    return None if kinds[index] is TimelineKind.SEQUENCE else FixedRateSampling(metadata.info["fps"])


def fields(metadata: LeRobotMetadata) -> dict[str, Field]:
    """The catalog column to read for each feature, and how to decode it."""
    return {key: _field(key, metadata.info["features"][key], column) for key, column in metadata.layout.columns.items()}


def _field(key: str, feature: dict[str, Any], column: str) -> Field:
    dtype = feature["dtype"]
    if dtype == "video":
        return Field(column, decode=VideoFrameDecoder(codec=feature["info"]["video.codec"]))
    if dtype == "image":
        return Field(column, decode=ImageDecoder())
    if dtype.startswith("float"):
        return Field(column, decode=NumericDecoder())
    raise NotImplementedError(f"Feature {key!r} has dtype {dtype!r}, only video, image and float are supported")


class RerunDatasetReader(BaseDatasetReader):
    """
    Read LeRobot frames from a Rerun catalog dataset.

    Parameters
    ----------
    meta:
        The metadata that `localize_root` wrote.
    root:
        URL of the catalog.
    episodes:
        Episodes to read, all of them if `None`.
    delta_timestamps:
        Per feature, the offsets in seconds of the frames to return around each sample.
        Offsets outside the episode return its first or last frame and are flagged in `<feature>_is_pad`.
    image_transforms:
        Applied to every camera frame.
    tolerance_s:
        How far `delta_timestamps` may be from a multiple of the frame duration.
    return_uint8:
        Return camera frames as `uint8` instead of `float32` in `[0, 1]`.
    revision:
        Unused: catalog datasets have no Hugging Face Hub revision.
    token:
        Unused: this is a Hugging Face token. The catalog reads `REDAP_TOKEN` from the environment.
    depth_output_unit:
        Unused: depth features are not supported.

    """

    def __init__(
        self,
        *,
        meta: LeRobotDatasetMetadata,
        root: str,
        episodes: list[int] | None,
        delta_timestamps: dict[str, list[float]] | None,
        image_transforms: Callable[[torch.Tensor], torch.Tensor] | None,
        tolerance_s: float,
        return_uint8: bool,
        revision: str | None,
        token: str | bool | None,
        depth_output_unit: str,
    ) -> None:
        self._meta = meta
        self._return_uint8 = return_uint8
        self.set_image_transforms(image_transforms)

        if meta.episodes is None:
            raise ValueError(f"{meta.repo_id!r} has no episodes")
        self._episode_starts = np.array(meta.episodes["dataset_from_index"])
        self._episode_ends = np.array(meta.episodes["dataset_to_index"])

        self.episodes = resolve_episode_indices(episodes, meta.total_episodes)
        self._selected_frames: np.ndarray | None = None
        if self.episodes is not None:
            # Frames are served in storage order whatever the order of `episodes`, like the default reader.
            self._selected_frames = np.concatenate([
                np.arange(self._episode_starts[episode], self._episode_ends[episode])
                for episode in sorted(set(self.episodes))
            ])
        self._absolute_to_relative_idx = (
            None
            if self._selected_frames is None
            else {int(frame): position for position, frame in enumerate(self._selected_frames)}
        )

        self._delta_indices: dict[str, list[int]] = {}
        if delta_timestamps is not None:
            check_delta_timestamps(delta_timestamps, meta.fps, tolerance_s)
            self._delta_indices = get_delta_indices(delta_timestamps, meta.fps)

        dataset = CatalogClient(root).get_dataset(meta.repo_id)
        metadata = LeRobotMetadata.read(dataset)
        [self._task] = metadata.tasks

        # `Field.window` drops the samples whose window leaves the episode, while LeRobot keeps and pads them.
        # So the fields have no window, and `get_items` asks for each frame of a window itself.
        # TODO(RR-6227): give `Field.window` a padding mode and use it here.
        # Features that share offsets share a dataset, so one feature's offsets never fetch another feature.
        fields_by_deltas: dict[tuple[int, ...], dict[str, Field]] = defaultdict(dict)
        for key, field in fields(metadata).items():
            fields_by_deltas[tuple(self._delta_indices.get(key, NO_DELTAS))][key] = field

        source = data_source(dataset, metadata)
        sampling = timeline_sampling(dataset, metadata)
        self._datasets = {
            deltas: RerunMapDataset(source, metadata.layout.index, group_fields, timeline_sampling=sampling)
            for deltas, group_fields in fields_by_deltas.items()
        }

    @property
    def num_frames(self) -> int:
        if self._selected_frames is None:
            return self._meta.total_frames
        return len(self._selected_frames)

    @property
    def num_episodes(self) -> int:
        if self.episodes is None:
            return self._meta.total_episodes
        return len(self.episodes)

    @property
    def absolute_to_relative_idx(self) -> Mapping[int, int] | None:
        return self._absolute_to_relative_idx

    def get_item(self, idx: int) -> dict[str, Any]:
        return self.get_items([idx])[0]

    def get_items(self, indices: list[int]) -> list[dict[str, Any]]:
        frames = np.array([range(self.num_frames)[index] for index in indices])
        if self._selected_frames is not None:
            frames = self._selected_frames[frames]
        episodes = np.searchsorted(self._episode_ends, frames, side="right")
        starts = self._episode_starts[episodes]
        ends = self._episode_ends[episodes]

        items: list[dict[str, Any]] = [
            {
                "index": torch.tensor(frame),
                "episode_index": torch.tensor(episode),
                "frame_index": torch.tensor(frame - start),
                "timestamp": torch.tensor((frame - start) / self._meta.fps, dtype=torch.float32),
                "task_index": torch.tensor(0),
                "task": self._task,
            }
            for frame, episode, start in zip(frames, episodes, starts, strict=True)
        ]

        for deltas, dataset in self._datasets.items():
            windows = [
                delta_window(frame, deltas, start, end) for frame, start, end in zip(frames, starts, ends, strict=True)
            ]
            samples = dataset.__getitems__([
                int(frame_in_window) for window, _ in windows for frame_in_window in window
            ])
            for position, (item, (_, padding)) in enumerate(zip(items, windows, strict=True)):
                window_samples = samples[position * len(deltas) : (position + 1) * len(deltas)]
                for key in window_samples[0]:
                    values = [sample[key] for sample in window_samples]
                    if any(value is None for value in values):
                        raise RuntimeError(
                            f"No {key!r} for episode {item['episode_index']} around frame {item['frame_index']}"
                        )
                    item |= self._feature_item(key, values, padding)

        for item in items:
            apply_rgb_transforms(item, self._image_transforms, self._meta.camera_keys, self._meta.depth_keys)
        return items

    def _feature_item(self, key: str, values: list[Any], padding: torch.Tensor) -> dict[str, Any]:
        """
        The item entries for one feature, from the decoded values of its window.

        Parameters
        ----------
        key:
            The feature.
        values:
            The decoded value at each offset of the window.
        padding:
            Which offsets are outside the episode.

        """
        window = torch.stack(values)
        if key in self._meta.camera_keys:
            if not self._return_uint8:
                window = window.to(torch.float32) / 255
            # Like the default reader, a single frame has no time dimension even when it was asked for as a window.
            window = window.squeeze(0)
        else:
            feature = self._meta.features[key]
            window = window.to(getattr(torch, feature["dtype"]))
            if tuple(feature["shape"]) == (1,):
                # LeRobot stores a feature of shape `(1,)` as a scalar.
                window = window.squeeze(-1)
            if key not in self._delta_indices:
                window = window.squeeze(0)

        if key in self._delta_indices:
            return {key: window, f"{key}_is_pad": padding}
        return {key: window}


DATASET_READER = RerunDatasetReader
