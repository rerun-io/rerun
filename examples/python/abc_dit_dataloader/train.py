"""Stream prepared pouring episodes from a Rerun catalog and fine-tune ABC-DiT XL.

In the amazon-far/abc checkout, `uv run prepare.py --pretrained` downloads the
starting weights to `cache/abc_dit_xl_200k_model.pt`. With `abc_minimal` on
the Python path, call `finetune_from_rerun(checkpoint, source, device=device)`
from the example directory. Select training episodes when constructing `source`.
"""

from __future__ import annotations

from itertools import islice
from typing import TYPE_CHECKING, TypedDict

import torch
from abc_minimal.config import ClipConfig, DiTConfig
from abc_minimal.dit import DiTPolicy, encode_clip_text, load_pretrained
from abc_minimal.preprocess import load_norm_stats, parse_norm_stats
from rerun_loader import training_batches

if TYPE_CHECKING:
    from collections.abc import Iterable
    from pathlib import Path

    from rerun.experimental.dataloader import DataSource


class PolicyBatch(TypedDict):
    """One batch on the policy's device, using the pretrained checkpoint's normalization."""

    images: dict[str, torch.Tensor]  # top, left, right: each [B, 3, 224, 224], preprocessed RGB
    state: torch.Tensor  # [B, 14]
    actions: torch.Tensor  # [B, 30, 14], beginning at the observation frame
    state_is_masked: torch.Tensor  # [B], true where the normalized state was zeroed
    task_vec_clip: torch.Tensor  # [B, 512], CLIP embedding of each sample's instruction


def train(
    policy: DiTPolicy,
    batches: Iterable[PolicyBatch],
    *,
    optimizer: torch.optim.Optimizer,
    scheduler: torch.optim.lr_scheduler.LRScheduler,
    steps: int,
) -> None:
    """Fine-tune the supplied ABC-DiT policy for up to `steps` batches.

    Parameters
    ----------
    policy:
        Policy to fine-tune, updated in place.
    batches:
        Batches to train on. Consumption stops after `steps` batches.
    optimizer:
        Optimizer stepped once per batch.
    scheduler:
        Learning-rate scheduler stepped once per batch.
    steps:
        Maximum number of batches to train on.
    """

    policy.train()
    optimizer.zero_grad(set_to_none=True)
    for batch in islice(batches, steps):
        loss = policy(batch, max_action_prefix=8, prefix_conditioning_prob=1.0, prefix_noise_scale=0.0)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(policy.parameters(), max_norm=10.0)
        optimizer.step()
        optimizer.zero_grad(set_to_none=True)
        scheduler.step()


def _load_policy(checkpoint: Path, device: torch.device) -> tuple[DiTPolicy, dict[str, object] | None]:
    policy = DiTPolicy(DiTConfig())
    stats = load_pretrained(policy, checkpoint).get("norm_stats")
    if device.type == "cuda":
        policy.img_backbone.set_bfloat16(True)
    policy.to(device)
    return policy, stats


def _fit(policy: DiTPolicy, batches: Iterable[PolicyBatch], steps: int) -> DiTPolicy:
    optimizer = torch.optim.AdamW(policy.parameters(), lr=1e-4, betas=(0.9, 0.95), weight_decay=0.01)
    scheduler = torch.optim.lr_scheduler.LambdaLR(optimizer, lambda step: min((step + 1) / 1_000, 1.0))
    train(policy, batches, optimizer=optimizer, scheduler=scheduler, steps=steps)
    return policy


def finetune_from_rerun(
    checkpoint: Path,
    source: DataSource,
    *,
    device: torch.device,
    batch_size: int = 90,
    steps: int = 25_000,
) -> DiTPolicy:
    """Stream batches from the selected pouring episodes and fine-tune the pretrained policy.

    Parameters
    ----------
    checkpoint:
        Path of the pretrained policy checkpoint.
    source:
        Data source selecting the pouring episodes to stream.
    device:
        Device the policy and batches are placed on.
    batch_size:
        Number of samples per batch.
    steps:
        Maximum number of batches to train on.
    """

    policy, stats = _load_policy(checkpoint, device)
    norm_stats = (
        parse_norm_stats(stats) if stats is not None else load_norm_stats(checkpoint.with_name("norm_stats.json"))
    )
    task_embedding = encode_clip_text(["sim pouring beads"], ClipConfig(), device=device)
    batches = training_batches(
        source, norm_stats=norm_stats, task_embedding=task_embedding, device=device, batch_size=batch_size
    )
    return _fit(policy, batches, steps)


def finetune(
    checkpoint: Path,
    batches: Iterable[PolicyBatch],
    *,
    device: torch.device,
    steps: int = 25_000,
) -> DiTPolicy:
    """Fine-tune the pretrained XL policy on batches already prepared on `device`.

    Parameters
    ----------
    checkpoint:
        Path of the pretrained policy checkpoint.
    batches:
        Batches already placed on `device`.
    device:
        Device the policy is loaded onto.
    steps:
        Maximum number of batches to train on.
    """

    policy, _ = _load_policy(checkpoint, device)
    return _fit(policy, batches, steps)
