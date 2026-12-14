"""Build the ABC-DiT training layer from one extracted ABC-Sim pouring episode."""

from __future__ import annotations

import argparse
import json
import os
from fractions import Fraction
from itertools import chain, islice, tee
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import TYPE_CHECKING
from uuid import UUID

import av
import numpy as np

import rerun as rr
from rerun.chunk import Chunk, LazyChunkStream

if TYPE_CHECKING:
    from collections.abc import Iterator

    import numpy.typing as npt


_ROOT = "/training_gop10_v1"
_GOP = 10
_NUMERIC_CHUNK = 1000
_CAMERAS = {"top": "top-camera", "left": "left-wrist-camera", "right": "right-wrist-camera"}
_JOINTS = {"left/arm": (0, 6), "left/gripper": (6, 7), "right/arm": (7, 13), "right/gripper": (13, 14)}


def _indexes(start: int, stop: int, start_ns: int) -> list[rr.TimeColumn]:
    frames = np.arange(start, stop, dtype=np.int64)
    timestamps = (start_ns + frames * 33_333_333).astype("datetime64[ns]")
    return [
        rr.TimeColumn("training_sample_index", sequence=frames),
        rr.TimeColumn("message_log_time", timestamp=timestamps),
    ]


def _numeric_chunks(table: npt.NDArray[np.float64], start_ns: int) -> Iterator[Chunk]:
    # Put fields read by one query next to each other on disk.
    for kind, offset in (("state", 0), ("action", 14)):
        for start in range(0, len(table), _NUMERIC_CHUNK):
            stop = min(start + _NUMERIC_CHUNK, len(table))
            indexes = _indexes(start, stop, start_ns)
            for joint, (left, right) in _JOINTS.items():
                yield Chunk.from_columns(
                    f"{_ROOT}/{joint}/{kind}/q",
                    indexes=indexes,
                    columns=rr.Scalars.columns(scalars=table[start:stop, offset + left : offset + right]),
                )


def _rgb_frames(path: Path, num_frames: int) -> Iterator[npt.NDArray[np.uint8]]:
    with av.open(str(path)) as container:
        stream = container.streams.video[0]
        stream.codec_context.thread_count = 1
        count = 0
        for frame in container.decode(stream):
            if (frame.width, frame.height) != (224, 3 * 168):
                raise ValueError(f"Expected three stacked 224×168 camera views, got {frame.width}×{frame.height}")
            count += 1
            yield np.asarray(frame.to_ndarray(format="rgb24"), dtype=np.uint8)
        if count != num_frames:
            raise ValueError(f"Expected {num_frames} video frames, decoded {count}")


def _encode_camera(frames: Iterator[npt.NDArray[np.uint8]], band: int) -> Iterator[av.Packet]:
    encoder = av.CodecContext.create("libx264", "w")
    encoder.width, encoder.height = 224, 168
    encoder.pix_fmt = "yuv420p"
    encoder.time_base = Fraction(1, 1)
    encoder.thread_count = 1
    encoder.options = {
        "preset": "veryfast",
        "crf": "18",
        "x264-params": f"keyint={_GOP}:min-keyint={_GOP}:scenecut=0:bframes=0",
    }
    for index, stacked in enumerate(frames):
        rgb = stacked[band * 168 : (band + 1) * 168]
        frame = av.VideoFrame.from_ndarray(np.ascontiguousarray(rgb), format="rgb24").reformat(format="yuv420p")
        frame.pts = index
        frame.time_base = Fraction(1, 1)
        frame.pict_type = av.video.frame.PictureType.NONE
        yield from encoder.encode(frame)
    yield from encoder.encode(None)


def _video_chunks(path: Path, camera_order: list[str], num_frames: int, start_ns: int) -> Iterator[Chunk]:
    # Drain all three encoders one GOP at a time so they can share one decoder.
    streams = [
        _encode_camera(frames, camera_order.index(camera))
        for camera, frames in zip(_CAMERAS, tee(_rgb_frames(path, num_frames), len(_CAMERAS)), strict=True)
    ]
    for start in range(0, num_frames, _GOP):
        stop = min(start + _GOP, num_frames)
        indexes = _indexes(start, stop, start_ns)
        for camera, stream in zip(_CAMERAS.values(), streams, strict=True):
            packets = list(islice(stream, stop - start))
            keyframes = [packet.is_keyframe for packet in packets]
            if keyframes != [True] + [False] * (stop - start - 1):
                raise ValueError(f"Unexpected frame count or keyframe cadence in {camera} at frame {start}")
            yield Chunk.from_columns(
                f"{_ROOT}/{camera}",
                indexes=indexes,
                columns=rr.VideoStream.columns(
                    codec=[rr.VideoCodec.H264] * len(packets),
                    sample=[bytes(packet) for packet in packets],
                    is_keyframe=keyframes,
                ),
            )
    if any(next(stream, None) is not None for stream in streams):
        raise ValueError(f"Encoded more than {num_frames} frames")


def prepare_training_layer(episode: Path, output: Path) -> None:
    """Write one training RRD under the same recording identity as the ABC-Sim base layer.

    Parameters
    ----------
    episode:
        Episode directory, named `episode_<uuid>`, with the metadata, numeric table and combined camera video.
    output:
        Path of the training RRD to write. Must not already exist.
    """
    episode = episode.resolve(strict=True)
    metadata = json.loads((episode / "episode_metadata.json").read_text(encoding="utf-8"))
    num_frames = metadata["num_steps"]
    if type(num_frames) is not int or num_frames <= 0 or metadata["fps"] != 30:
        raise ValueError("Expected a positive frame count and a 30 Hz episode")
    if metadata["task_name"] != "sim_pouring_beads" or metadata["episode_id"] != episode.name:
        raise ValueError("Expected a pouring episode in the directory named by its episode_id")
    cameras = metadata["cameras"]
    if sorted(cameras) != sorted(_CAMERAS) or (metadata["image_width"], metadata["image_height"]) != (224, 168):
        raise ValueError("Expected top, left and right cameras at 224×168")
    if output.exists():
        raise FileExistsError(output)

    uuid_text = episode.name.removeprefix("episode_")
    episode_uuid = UUID(uuid_text)
    # ABC-Sim uses the UUIDv7 creation time as the origin of its synthetic 30 Hz clock.
    start_ns = (episode_uuid.int >> 80) * 1_000_000 if episode_uuid.version == 7 else 0
    numeric = episode / "states_actions.bin"
    if numeric.stat().st_size != num_frames * 28 * 8:
        raise ValueError(f"Expected {num_frames} rows of 28 float64 values in {numeric.name}")
    table = np.fromfile(numeric, dtype="<f8").reshape(num_frames, 28)
    if not np.isfinite(table).all():
        raise ValueError("Nonfinite value in the episode states or actions")
    video = episode / "combined_camera-images-rgb.mp4"
    chunks = chain(_numeric_chunks(table, start_ns), _video_chunks(video, cameras, num_frames, start_ns))

    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=output.parent) as tmp:
        partial = Path(tmp) / "training.rrd"
        LazyChunkStream.from_iter(chunks).write_rrd(
            partial, application_id="abc_sim", recording_id=f"{metadata['task_name']}__{uuid_text}"
        )
        # Publish only the complete recording, including when two conversions target the same path.
        os.link(partial, output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("episode", type=Path, help="Extracted episode_<uuid> directory")
    parser.add_argument("output", type=Path, help="New training-layer .rrd file")
    args = parser.parse_args()
    prepare_training_layer(args.episode, args.output)


if __name__ == "__main__":
    main()
