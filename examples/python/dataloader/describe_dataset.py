"""Describe which columns of a Rerun catalog dataset are LeRobot features, so that `lerobot-train` can read it.

This script:
1. Saves the frames to train on as a curation: each segment from its first frame at which every feature has a value.
2. Works out the type and shape of each feature from the data.
3. Computes the normalization statistics of the features.
4. Registers them as the `lerobot_metadata` asset of the dataset.

"""

from __future__ import annotations

import argparse
from itertools import batched
from pathlib import Path
from typing import TYPE_CHECKING, Any

import numpy as np
import pyarrow as pa
from lerobot.datasets.compute_stats import RunningQuantileStats, auto_downsample_height_width, sample_indices
from lerobot.datasets.dataset_metadata import CODEBASE_VERSION
from lerobot.datasets.feature_utils import create_empty_dataset_info
from lerobot.utils.constants import DEFAULT_FEATURES
from lerobot_rerun.backend import data_source, fields, timeline_sampling
from lerobot_rerun.metadata import CatalogLayout, LeRobotMetadata

import rerun as rr
from rerun.experimental.dataloader import DataSource, RerunMapDataset, SampleIndex
from rerun.experimental.spans import Curation

if TYPE_CHECKING:
    from collections.abc import Iterator

    from rerun.experimental.dataloader import Field, FixedRateSampling

DEFAULT_OUTPUT_DIR = Path(__file__).resolve().parent / "data"
CAMERA_DTYPES = {"VideoStream": "video", "EncodedImage": "image"}
"""The LeRobot dtype of the archetypes that hold camera frames. Every other archetype is read as numbers."""

NUMERIC_BATCH_SIZE = 4096
CAMERA_BATCH_SIZE = 16


def describe_dataset(
    dataset: rr.catalog.DatasetEntry, *, index: str, fps: int, columns: dict[str, str], task: str, curation: str
) -> LeRobotMetadata:
    """
    Save the frames of a catalog dataset as a curation and build its LeRobot metadata.

    Parameters
    ----------
    dataset:
        The dataset, in which every segment is one episode.
    index:
        The timeline to sample frames on.
    fps:
        Frames per second to sample a timestamp or duration timeline at. It must be the rate of a sequence timeline.
    columns:
        The `entity_path:Archetype:component` column of each LeRobot feature.
    task:
        The task of every episode.
    curation:
        A new tag to save the frames under.

    """
    features = {key: _feature(dataset, column) for key, column in columns.items()}
    info = create_empty_dataset_info(CODEBASE_VERSION, fps, features | DEFAULT_FEATURES, use_videos=True).to_dict()
    metadata = LeRobotMetadata(
        info=info,
        stats={},
        tasks=[task],
        layout=CatalogLayout(index=index, columns=columns, curation_tag=curation),
    )

    sampling = timeline_sampling(dataset, metadata)
    all_fields = fields(metadata)
    try:
        Curation.save(dataset, _complete_frames(dataset, index, all_fields, sampling), tag=curation)
    except rr.catalog.AlreadyExistsError as err:
        raise ValueError(f"{dataset.name!r} already has a curation {curation!r}, pass a new tag") from err
    source = data_source(dataset, metadata)

    def read(keys: list[str], frames: list[int], batch_size: int) -> Iterator[dict[str, np.ndarray]]:
        """
        The decoded values of some features at some frames, one batch at a time.

        Parameters
        ----------
        keys:
            The features to read.
        frames:
            Indices of the frames to read.
        batch_size:
            Frames to read at once.

        """
        frame_reader = RerunMapDataset(
            source, index, {key: all_fields[key] for key in keys}, timeline_sampling=sampling
        )
        for batch in batched(frames, batch_size):
            samples = frame_reader.__getitems__(list(batch))
            for frame, sample in zip(batch, samples, strict=True):
                for key in keys:
                    if not _has_value(sample[key]):
                        segment, index_value = frame_reader.sample_index.global_to_local(frame)
                        raise ValueError(f"{key!r} has no value at {index_value} in segment {segment.segment_id!r}")
            yield {key: np.stack([np.asarray(sample[key]) for sample in samples]) for key in keys}

    camera_keys = [key for key, feature in features.items() if feature["dtype"] in CAMERA_DTYPES.values()]
    numeric_keys = [key for key in features if key not in camera_keys]
    num_frames = SampleIndex.build(source, index, all_fields, timeline_sampling=sampling).total_samples
    all_frames = list(range(num_frames))
    print(f"  {num_frames} frames at {fps} fps")

    for key, [value] in next(read(list(features), all_frames[:1], batch_size=1)).items():
        # Camera frames are decoded channels first, and LeRobot's metadata has them channels last.
        features[key]["shape"] = value.shape[1:] + value.shape[:1] if key in camera_keys else value.shape

    running_stats = {key: RunningQuantileStats() for key in features}
    print(f"  computing the statistics of {numeric_keys}")
    for batch in read(numeric_keys, all_frames, NUMERIC_BATCH_SIZE):
        for key, values in batch.items():
            running_stats[key].update(values)
    print(f"  computing the statistics of {camera_keys}")
    for batch in read(camera_keys, sample_indices(num_frames), CAMERA_BATCH_SIZE):
        for key, frames in batch.items():
            # LeRobot normalizes camera frames per channel, as floats in [0, 1].
            pixels = np.stack([auto_downsample_height_width(frame) for frame in frames]).astype(np.float32) / 255
            running_stats[key].update(pixels.transpose(0, 2, 3, 1))
    stats = {key: running_stats[key].get_statistics() | {"count": np.array([num_frames])} for key in features}
    for key in camera_keys:
        stats[key] = {
            name: value if name == "count" else value[:, np.newaxis, np.newaxis] for name, value in stats[key].items()
        }

    info["features"] = features | DEFAULT_FEATURES
    return LeRobotMetadata(
        info=info,
        stats={
            key: {name: value.tolist() for name, value in feature_stats.items()} for key, feature_stats in stats.items()
        },
        tasks=metadata.tasks,
        layout=metadata.layout,
    )


def _has_value(value: object) -> bool:
    """Whether a decoded field holds data: it is `None` before its first value, and empty where its value was cleared."""
    return value is not None and np.asarray(value).size > 0


def _complete_frames(
    dataset: rr.catalog.DatasetEntry, index: str, fields: dict[str, Field], sampling: FixedRateSampling | None
) -> pa.Table:
    """
    The curation coordinates of each segment from its first frame at which every field has a value.

    A field keeps its latest value, so every later frame of the segment has a value for every field too.

    Parameters
    ----------
    dataset:
        The dataset, in which every segment is one episode.
    index:
        The timeline to sample frames on.
    fields:
        The fields that a complete frame has values for.
    sampling:
        How frames are sampled from a timestamp or duration timeline, `None` for a sequence timeline.

    """
    whole_segments = Curation.from_source(dataset, index=index)
    # TODO(isaac): the dataloader should say where every field has a value, so that nothing has to probe for it.
    probe = RerunMapDataset.from_curation(whole_segments, DataSource(dataset), fields, timeline_sampling=sampling)
    frames = probe.sample_index

    def is_complete(positions: np.ndarray) -> np.ndarray:
        return np.array([
            all(_has_value(value) for value in sample.values())
            for batch in batched(positions.tolist(), CAMERA_BATCH_SIZE)
            for sample in probe.__getitems__(list(batch))
        ])

    # Binary search: the first complete frame of a segment is in `[low, high]`, and `high` is its end if it has none.
    segment_starts, segment_ends = frames.segment_offsets[:-1], frames.segment_offsets[1:]
    starts_complete = is_complete(segment_starts)
    low = np.where(starts_complete, segment_starts, segment_starts + 1)
    high = np.where(starts_complete, segment_starts, segment_ends)
    while (searching := low < high).any():
        middle = (low[searching] + high[searching]) // 2
        complete = is_complete(middle)
        high[searching] = np.where(complete, middle, high[searching])
        low[searching] = np.where(complete, low[searching], middle + 1)

    first_frames = {
        segment.segment_id: frames.resolve_local_index(segment, int(first_frame - segment_start))
        for segment, segment_start, segment_end, first_frame in zip(
            frames.segments, segment_starts, segment_ends, low, strict=True
        )
        if first_frame < segment_end
    }
    if not first_frames:
        raise ValueError(f"{dataset.name!r} has no frame at which every feature has a value")
    incomplete = [segment.segment_id for segment in frames.segments if segment.segment_id not in first_frames]
    if incomplete:
        print(f"  leaving out {incomplete}: they have no frame at which every feature has a value")
    coordinates = whole_segments.to_arrow()
    is_kept = [segment_id in first_frames for segment_id in coordinates["segment_id"].to_pylist()]
    coordinates = coordinates.filter(pa.array(is_kept))
    starts = np.array([first_frames[segment_id] for segment_id in coordinates["segment_id"].to_pylist()])
    start = coordinates.schema.field("start")
    return coordinates.set_column(coordinates.schema.get_field_index("start"), start, pa.array(starts).cast(start.type))


def _feature(dataset: rr.catalog.DatasetEntry, column: str) -> dict[str, Any]:
    """
    The LeRobot feature of a column, without its shape.

    Parameters
    ----------
    dataset:
        The dataset that has the column.
    column:
        The `entity_path:Archetype:component` column.

    """
    entity, archetype, _component = column.rsplit(":", 2)
    dtype = CAMERA_DTYPES.get(archetype)
    if dtype is None:
        return {"dtype": "float32", "shape": None, "names": None}

    feature: dict[str, Any] = {"dtype": dtype, "shape": None, "names": ["height", "width", "channels"]}
    if dtype == "video":
        codec_column = f"{entity}:VideoStream:codec"
        [row] = dataset.filter_contents([entity]).reader(index=None).select(codec_column).limit(1).to_pylist()
        feature["info"] = {"video.codec": rr.components.VideoCodec(row[codec_column][0]).name.lower()}
    return feature


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--catalog-url", default="rerun+http://127.0.0.1:51234", help="Rerun catalog URL.")
    parser.add_argument("--dataset", required=True, help="Name of the dataset in the catalog.")
    parser.add_argument("--index", required=True, help="Timeline to sample frames on.")
    parser.add_argument("--fps", type=int, required=True, help="Frames per second to sample the timeline at.")
    parser.add_argument(
        "--feature",
        action="append",
        required=True,
        metavar="KEY=COLUMN",
        help="A LeRobot feature and the column to read it from, "
        "e.g. `action=/robot/command:Scalars:scalars`. Repeat for every feature.",
    )
    parser.add_argument("--task", required=True, help="The task of every episode, in natural language.")
    parser.add_argument(
        "--curation",
        required=True,
        help="A new tag to save the frames to train on under, e.g. `lerobot-v1`. Saved curations cannot be replaced.",
    )
    parser.add_argument(
        "--metadata-rrd",
        type=Path,
        default=None,
        help=f"Where to write the metadata before registering it (default: {DEFAULT_OUTPUT_DIR}/<dataset>_metadata.rrd).",
    )
    args = parser.parse_args()

    dataset = rr.catalog.CatalogClient(args.catalog_url).get_dataset(args.dataset)
    print(f"Describing dataset '{args.dataset}' on {args.catalog_url} …")
    metadata = describe_dataset(
        dataset,
        index=args.index,
        fps=args.fps,
        columns=dict(feature.split("=", 1) for feature in args.feature),
        task=args.task,
        curation=args.curation,
    )

    metadata_rrd = args.metadata_rrd or DEFAULT_OUTPUT_DIR / f"{args.dataset}_metadata.rrd"
    metadata_rrd.parent.mkdir(parents=True, exist_ok=True)
    metadata.write_rrd(metadata_rrd)
    dataset.register_asset(f"file://{metadata_rrd.resolve()}")
    print(f"  registered {metadata_rrd} as the metadata of '{args.dataset}'")


if __name__ == "__main__":
    main()
