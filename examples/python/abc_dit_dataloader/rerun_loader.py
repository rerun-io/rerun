"""Stream the aligned ABC-Sim pouring recordings into ABC-DiT training batches."""

from __future__ import annotations

from itertools import count
from typing import TYPE_CHECKING

import torch
from abc_minimal.preprocess import augment_and_normalize, normalize
from torch.utils.data import DataLoader

from rerun.experimental import dataloader as rdl

if TYPE_CHECKING:
    from collections.abc import Iterator, Mapping

    import numpy as np
    import numpy.typing as npt
    from train import PolicyBatch


_CAMERAS = {"top": "top-camera", "left": "left-wrist-camera", "right": "right-wrist-camera"}
# The checkpoint's normalization and action head use this joint order.
_JOINTS = {"left/arm": 6, "left/gripper": 1, "right/arm": 6, "right/gripper": 1}


def training_batches(
    source: rdl.DataSource,
    *,
    norm_stats: Mapping[str, Mapping[str, npt.NDArray[np.float32]]],
    task_embedding: torch.Tensor,
    device: torch.device,
    batch_size: int = 90,
) -> Iterator[PolicyBatch]:
    """Yield shuffled epochs from selected episodes on the dense, GOP-10 training layer.

    Supply ABC's parsed checkpoint statistics and the CLIP embedding for the
    instruction shared by the selected episodes. Limit consumption to the desired step budget.

    Parameters
    ----------
    source:
        Data source selecting the episodes to draw samples from.
    norm_stats:
        Per-field normalization statistics parsed from the ABC checkpoint.
    task_embedding:
        CLIP embedding of the shared task instruction, shaped `(512,)` or `(1, 512)`.
    device:
        Device the task embedding and the yielded batches are placed on.
    batch_size:
        Number of samples per batch.
    """
    if task_embedding.shape not in ((512,), (1, 512)):
        raise ValueError("Expected one 512-dimensional task embedding for the pouring episodes")
    task_vector = task_embedding.detach().reshape(1, 512).to(device)

    root = "/training_gop10_v1"
    fields = {
        camera: rdl.Field(
            f"{root}/{entity}:VideoStream:sample",
            decode=rdl.VideoFrameDecoder(codec="h264", output_format="yuv420p"),
        )
        for camera, entity in _CAMERAS.items()
    }
    for joint in _JOINTS:
        fields[f"{joint}/state"] = rdl.Field(f"{root}/{joint}/state/q:Scalars:scalars", decode=rdl.NumericDecoder())
        fields[f"{joint}/action"] = rdl.Field(
            f"{root}/{joint}/action/q:Scalars:scalars", decode=rdl.NumericDecoder(), window=tuple(range(30))
        )

    samples = rdl.RerunIterableDataset(
        source,
        index="training_sample_index",
        fields=fields,
        timeline_sampling=rdl.TimeAlignedSampling(keyframe_interval=10),
        shuffle_strategy=rdl.SampleShuffle(),
        fetch_block_size=512,
    )
    loader = DataLoader(samples, batch_size=batch_size, num_workers=0, collate_fn=rdl.PooledBatchCollator())
    for epoch in count():
        samples.set_epoch(epoch)
        saw_batch = False
        for batch in loader:
            saw_batch = True
            rgb = {camera: batch[camera].to_rgb(device="cpu") for camera in _CAMERAS}
            size = len(rgb["top"])
            images = [
                augment_and_normalize({camera: frames[i] for camera, frames in rgb.items()}, train=True)
                for i in range(size)
            ]
            state = torch.cat([batch[f"{j}/state"].reshape(size, width) for j, width in _JOINTS.items()], dim=-1)
            actions = torch.cat([batch[f"{j}/action"].reshape(size, 30, width) for j, width in _JOINTS.items()], dim=-1)
            state = torch.as_tensor(normalize(state.double().numpy(), norm_stats["state"]), dtype=torch.float32)
            actions = torch.as_tensor(normalize(actions.double().numpy(), norm_stats["actions"]), dtype=torch.float32)
            masked = torch.rand(size) < 0.1
            state[masked] = 0
            yield {
                "images": {camera: torch.stack([item[camera] for item in images]).to(device) for camera in _CAMERAS},
                "state": state.to(device),
                "actions": actions.to(device),
                "state_is_masked": masked.to(device),
                "task_vec_clip": task_vector.expand(size, -1),
            }
        if not saw_batch:
            raise ValueError("No complete 30-action training windows in the selected episodes")
