"""Check that the `lerobot_rerun` backend returns the same frames as LeRobot's own reader."""

from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING, Any

import lerobot_rerun.backend
import numpy as np
import pytest
import torch
from datafusion import col
from describe_dataset import describe_dataset
from lerobot.datasets.lerobot_dataset import LeRobotDataset
from prepare_dataset import lerobot_to_combined_rrd, register_to_catalog, split_into_episode_rrds, write_metadata_rrd

import rerun as rr

if TYPE_CHECKING:
    from collections.abc import Iterator, Mapping

    from lerobot_rerun.metadata import LeRobotMetadata

# Three episodes of about 300 frames each, with one camera and one task.
SOURCE_DATASET = (
    Path(__file__).resolve().parents[3] / "crates/data_flow/re_importer/tests/assets/lerobot/v30_apple_storage"
)
FPS = 30
CAMERA = "observation.image"
TASK = "place the apple in the plate"
IMPORTED_COLUMNS = {
    "observation.state": "/observation.state:Scalars:scalars",
    "action": "/action:Scalars:scalars",
    CAMERA: f"/{CAMERA}:VideoStream:sample",
}
STEP_COLUMNS = {"observation.state": "/robot/joint_states:Scalars:scalars", "action": "/robot/command:Scalars:scalars"}

pytestmark = pytest.mark.skipif(
    not SOURCE_DATASET.exists(), reason="needs the LeRobot test dataset from the Rerun repository"
)


@pytest.fixture(scope="module")
def episode_rrds(tmp_path_factory: pytest.TempPathFactory) -> tuple[list[Path], Path]:
    """The per-episode RRDs and the metadata RRD that `prepare_dataset.py` writes for the LeRobot dataset."""
    rrd_dir = tmp_path_factory.mktemp("rrds")
    lerobot_to_combined_rrd(SOURCE_DATASET, rrd_dir / "combined.rrd")
    write_metadata_rrd(SOURCE_DATASET, rrd_dir / "metadata.rrd")
    return split_into_episode_rrds(rrd_dir / "combined.rrd", rrd_dir / "episodes"), rrd_dir / "metadata.rrd"


@pytest.fixture(scope="module")
def catalog_url() -> Iterator[str]:
    with rr.server.Server(host="127.0.0.1") as server:
        yield server.url()


@pytest.fixture(autouse=True)
def metadata_cache(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """Keep the metadata that the backend caches out of the user's LeRobot home."""
    monkeypatch.setattr(lerobot_rerun.backend, "HF_LEROBOT_HOME", tmp_path)


def describe(dataset: rr.catalog.DatasetEntry, tmp_path: Path, **description: Any) -> LeRobotMetadata:
    """Describe the dataset and register the description, as `describe_dataset.py` does."""
    metadata = describe_dataset(dataset, fps=FPS, **description)
    metadata.write_rrd(tmp_path / f"{description['curation']}.rrd")
    dataset.register_asset(f"file://{tmp_path / description['curation']}.rrd")
    return metadata


@pytest.fixture(scope="module")
def imported_dataset(
    catalog_url: str, episode_rrds: tuple[list[Path], Path], tmp_path_factory: pytest.TempPathFactory
) -> rr.catalog.DatasetEntry:
    """The LeRobot dataset as `prepare_dataset.py` registers it, described."""
    register_to_catalog(*episode_rrds, catalog_url=catalog_url, dataset_name="apple_storage")
    dataset = rr.catalog.CatalogClient(catalog_url).get_dataset("apple_storage")
    describe(
        dataset,
        tmp_path_factory.mktemp("description"),
        index="frame_index",
        columns=IMPORTED_COLUMNS,
        task=TASK,
        curation="frames",
    )
    return dataset


def camera_error(frames: torch.Tensor, expected_frames: torch.Tensor) -> float:
    return (frames.float() - expected_frames.float()).abs().mean().item()


@pytest.mark.parametrize(
    "delta_timestamps",
    [
        None,
        {"action": [step / FPS for step in range(10)]},
        {"action": [-1 / FPS, 0.0, 1 / FPS], "observation.state": [-1 / FPS, 0.0], CAMERA: [-1 / FPS, 0.0]},
    ],
    ids=["no windows", "action chunk", "history"],
)
@pytest.mark.parametrize("episodes", [None, [2, 0]], ids=["all episodes", "episode subset"])
def test_items_match_default_reader(
    catalog_url: str,
    imported_dataset: rr.catalog.DatasetEntry,
    delta_timestamps: dict[str, list[float]] | None,
    episodes: list[int] | None,
) -> None:
    def open_dataset(root: str | Path) -> LeRobotDataset:
        return LeRobotDataset(
            "apple_storage", root=root, episodes=episodes, delta_timestamps=delta_timestamps, return_uint8=True
        )

    expected = open_dataset(SOURCE_DATASET)
    actual = open_dataset(catalog_url)

    assert actual.absolute_to_relative_idx == expected.absolute_to_relative_idx
    assert expected.meta.episodes is not None
    selected = range(expected.meta.total_episodes) if episodes is None else episodes
    lengths = [expected.meta.episodes[episode]["length"] for episode in sorted(selected)]
    assert len(actual) == sum(lengths)

    # The first and last frames of every selected episode, where windows get padded.
    indices = [0, 1, lengths[0] - 1, lengths[0], len(actual) - 2, len(actual) - 1]
    expected_items = expected.__getitems__(indices)
    actual_items = actual.__getitems__(indices)
    for index, expected_item, actual_item in zip(indices, expected_items, actual_items, strict=True):
        assert actual_item.keys() == expected_item.keys()
        for key, expected_value in expected_item.items():
            actual_value = actual_item[key]
            if isinstance(expected_value, str):
                assert actual_value == expected_value, (index, key)
                continue
            assert actual_value.dtype == expected_value.dtype, (index, key)
            assert actual_value.shape == expected_value.shape, (index, key)
            if key == CAMERA:
                # Rerun's importer re-encodes this video, so the frames are close but not equal.
                assert camera_error(actual_value, expected_value) < 5, (index, key)
            else:
                assert torch.equal(actual_value, expected_value), (index, key)

    # The scene changes between episodes, so a frame taken from the wrong side of an episode boundary stands out.
    last_frame, next_first_frame = (item[CAMERA] for item in actual_items[2:4])
    expected_last_frame, expected_next_first_frame = (item[CAMERA] for item in expected_items[2:4])
    assert camera_error(last_frame, expected_last_frame) < camera_error(last_frame, expected_next_first_frame)
    assert camera_error(next_first_frame, expected_next_first_frame) < camera_error(
        next_first_frame, expected_last_frame
    )


def test_cached_metadata_follows_the_catalog(
    catalog_url: str, episode_rrds: tuple[list[Path], Path], tmp_path: Path
) -> None:
    rrd_paths, metadata_rrd = episode_rrds
    description = {"index": "frame_index", "columns": IMPORTED_COLUMNS, "task": TASK}
    register_to_catalog(rrd_paths[:2], metadata_rrd, catalog_url=catalog_url, dataset_name="growing")
    dataset = rr.catalog.CatalogClient(catalog_url).get_dataset("growing")
    describe(dataset, tmp_path, **description, curation="two-episodes")
    assert LeRobotDataset("growing", root=catalog_url).num_episodes == 2

    register_to_catalog(rrd_paths, metadata_rrd, catalog_url=catalog_url, dataset_name="growing")
    describe(dataset, tmp_path, **description, curation="three-episodes")
    assert LeRobotDataset("growing", root=catalog_url).num_episodes == 3


@pytest.fixture(scope="module")
def robot_log_rrds(
    catalog_url: str, episode_rrds: tuple[list[Path], Path], tmp_path_factory: pytest.TempPathFactory
) -> list[Path]:
    """
    The episodes as a robot would log them, with nothing of LeRobot's layout left.

    Everything is on a wall-clock timeline that starts when the robot does, a little before the first frame.
    The joint states and commands arrive just before each camera frame.
    The robot starts on a point of the 30 fps grid that the backend samples, which counts from the timeline's zero,
    so every grid point falls between two camera frames and pairs a camera frame with its own state and command.
    """
    frame_duration = np.timedelta64(round(1e9 / FPS), "ns")
    rrd_paths, metadata_rrd = episode_rrds
    register_to_catalog(rrd_paths, metadata_rrd, catalog_url=catalog_url, dataset_name="imported")
    imported = rr.catalog.CatalogClient(catalog_url).get_dataset("imported")
    [codec_row] = imported.reader(index=None).select(f"/{CAMERA}:VideoStream:codec").limit(1).to_pylist()

    rrd_dir = tmp_path_factory.mktemp("robot_logs")
    robot_log_paths = []
    for run, segment_id in enumerate(sorted(imported.segment_ids())):
        frames = imported.filter_segments([segment_id]).reader(index="frame_index").sort(col("frame_index")).to_pylist()
        recording = rr.RecordingStream("rerun_example_robot_logs", recording_id=f"run_{run}")
        robot_log_paths.append(rrd_dir / f"run_{run}.rrd")
        recording.save(robot_log_paths[-1])
        codec = rr.components.VideoCodec(codec_row[f"/{CAMERA}:VideoStream:codec"][0])
        recording.log("/camera", rr.VideoStream(codec=codec), static=True)
        start = np.datetime64("2027-01-15", "ns") + np.timedelta64(run, "h")
        start -= (start - np.datetime64(0, "ns")) % frame_duration
        recording.set_time("robot_clock", timestamp=start)
        recording.log("/robot/status", rr.TextLog("started"))
        for frame in frames:
            frame_time = start + np.timedelta64(10, "ms") + frame["frame_index"] * frame_duration
            if (state := frame["/observation.state:Scalars:scalars"]) is not None:
                recording.set_time("robot_clock", timestamp=frame_time - np.timedelta64(3, "ms"))
                recording.log("/robot/joint_states", rr.Scalars(state))
            if (action := frame["/action:Scalars:scalars"]) is not None:
                recording.set_time("robot_clock", timestamp=frame_time - np.timedelta64(1, "ms"))
                recording.log("/robot/command", rr.Scalars(action))
            if (sample := frame[f"/{CAMERA}:VideoStream:sample"]) is not None:
                is_keyframe = frame[f"/{CAMERA}:VideoStream:is_keyframe"]
                recording.set_time("robot_clock", timestamp=frame_time)
                recording.log(
                    "/camera",
                    rr.VideoStream.from_fields(sample=sample[0], is_keyframe=is_keyframe and is_keyframe[0]),
                )
        recording.flush()
    return robot_log_paths


def test_recording_that_was_never_a_lerobot_dataset(
    catalog_url: str, robot_log_rrds: list[Path], tmp_path: Path
) -> None:
    dataset = rr.catalog.CatalogClient(catalog_url).create_dataset("robot_logs")
    dataset.register([f"file://{path}" for path in robot_log_rrds]).wait()

    delta_timestamps = {"action": [step / FPS for step in range(10)]}
    expected = LeRobotDataset(
        "apple_storage", root=SOURCE_DATASET, delta_timestamps=delta_timestamps, return_uint8=True
    )
    assert expected.meta.episodes is not None
    assert expected.meta.stats is not None

    metadata = describe(
        dataset,
        tmp_path,
        index="robot_clock",
        columns={
            "observation.state": "/robot/joint_states:Scalars:scalars",
            "action": "/robot/command:Scalars:scalars",
            CAMERA: "/camera:VideoStream:sample",
        },
        task=TASK,
        curation="frames",
    )
    actual = LeRobotDataset("robot_logs", root=catalog_url, delta_timestamps=delta_timestamps, return_uint8=True)

    # The robot starts on a grid point, 10 ms before the first camera frame.
    # So that grid point has no values and is not a frame of the dataset,
    # and the last grid point is 23 ms before the last camera frame.
    lengths = [length - 1 for length in expected.meta.episodes["length"]]
    assert actual.meta.episodes is not None
    assert list(actual.meta.episodes["length"]) == lengths

    actual_starts = np.cumsum([0, *lengths[:-1]])
    expected_starts = np.array(expected.meta.episodes["dataset_from_index"])
    # The first and last frames of every episode, where the action chunk gets padded.
    offsets = [0, 1, lengths[0] - 2, lengths[0] - 1]
    actual_items = actual.__getitems__([int(start + offset) for start in actual_starts for offset in offsets])
    expected_items = expected.__getitems__([int(start + offset) for start in expected_starts for offset in offsets])
    for actual_item, expected_item in zip(actual_items, expected_items, strict=True):
        assert actual_item.keys() == expected_item.keys()
        for key in ("episode_index", "frame_index", "timestamp", "task_index", "observation.state"):
            assert torch.equal(actual_item[key], expected_item[key]), key
        assert actual_item["task"] == expected_item["task"]
        assert camera_error(actual_item[CAMERA], expected_item[CAMERA]) < 5
        # The dataset is one frame shorter, so the last frame of an action chunk is padding one frame earlier.
        num_actions = int((~actual_item["action_is_pad"]).sum())
        assert num_actions >= int((~expected_item["action_is_pad"]).sum()) - 1
        assert torch.equal(actual_item["action"][:num_actions], expected_item["action"][:num_actions])

    for key in ("observation.state", "action"):
        for statistic in ("mean", "std", "min", "max"):
            np.testing.assert_allclose(
                metadata.stats[key][statistic], expected.meta.stats[key][statistic], rtol=0.05, atol=0.05
            )
    np.testing.assert_allclose(
        np.ravel(metadata.stats[CAMERA]["mean"]), np.ravel(expected.meta.stats[CAMERA]["mean"]), atol=0.05
    )


def register_steps(
    catalog_url: str, tmp_path: Path, name: str, commands: Mapping[int, rr.Scalars | rr.Clear]
) -> rr.catalog.DatasetEntry:
    """A dataset of one recording on a sequence timeline, with a joint state at every step and the given commands."""
    recording = rr.RecordingStream("rerun_example_steps", recording_id="run")
    recording.save(tmp_path / "run.rrd")
    for step in range(20):
        recording.set_time("step", sequence=step)
        recording.log("/robot/joint_states", rr.Scalars([step, -step]))
        if step in commands:
            recording.log("/robot/command", commands[step])
    recording.flush()

    dataset = rr.catalog.CatalogClient(catalog_url).create_dataset(name)
    dataset.register([f"file://{tmp_path / 'run.rrd'}"]).wait()
    return dataset


def test_episode_starts_at_the_first_frame_with_every_feature(catalog_url: str, tmp_path: Path) -> None:
    first_command = 7
    commands = {step: rr.Scalars([step]) for step in range(first_command, 20)}
    dataset = register_steps(catalog_url, tmp_path, "late_feature", commands)
    describe(dataset, tmp_path, index="step", columns=STEP_COLUMNS, task="Move.", curation="frames")

    frames = LeRobotDataset("late_feature", root=catalog_url)
    assert len(frames) == 20 - first_command
    assert frames[0]["observation.state"].tolist() == [first_command, -first_command]
    assert frames[0]["action"].tolist() == first_command

    with pytest.raises(ValueError, match="already has a curation 'frames'"):
        describe_dataset(dataset, index="step", fps=FPS, columns=STEP_COLUMNS, task="Move.", curation="frames")


def test_describe_fails_where_a_feature_was_cleared(catalog_url: str, tmp_path: Path) -> None:
    commands: dict[int, rr.Scalars | rr.Clear] = {step: rr.Scalars([step]) for step in range(20)}
    commands[12] = rr.Clear()
    dataset = register_steps(catalog_url, tmp_path, "cleared_feature", commands)

    with pytest.raises(ValueError, match="'action' has no value at 12 in segment 'run'"):
        describe_dataset(dataset, index="step", fps=FPS, columns=STEP_COLUMNS, task="Move.", curation="frames")
