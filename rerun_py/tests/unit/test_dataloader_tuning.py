"""Tests for the trials behind `rerun mcp --toolsets dataloader`."""

from __future__ import annotations

import inspect
import json
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import MagicMock

import psutil
import pytest
from rerun.experimental.dataloader import (
    BlockShuffle,
    PooledBatchCollator,
    RerunIterableDataset,
    TimeAlignedSampling,
    VideoFrameDecoder,
)
from rerun.experimental.dataloader._tuning import LoaderSettings, _resources
from torch.utils.data import DataLoader

# The defaults `rerun mcp` starts from, which its own tests check too.
DEFAULT_SETTINGS = Path(__file__).parents[3] / "crates/top/re_rerun_mcp/src/dataloader/default_settings.json"


def _default(function: Any, parameter: str) -> Any:
    return inspect.signature(function).parameters[parameter].default


def test_settings_become_constructor_arguments() -> None:
    defaults = LoaderSettings()
    assert defaults.to_dict() == json.loads(DEFAULT_SETTINGS.read_text(encoding="utf-8"))
    assert defaults.fetch_block_size == _default(RerunIterableDataset.__init__, "fetch_block_size")
    assert defaults.video_decoder_kwargs() == {
        "thread_count": _default(VideoFrameDecoder.__init__, "thread_count"),
        "output_format": _default(VideoFrameDecoder.__init__, "output_format"),
    }
    assert defaults.dataloader_kwargs() == {
        "num_workers": _default(DataLoader.__init__, "num_workers"),
        "pin_memory": _default(DataLoader.__init__, "pin_memory"),
    }

    settings = LoaderSettings(
        num_workers=4,
        shuffle="block",
        shuffle_buffer_size=1024,
        time_aligned_keyframe_interval=10,
        pooled_batches=True,
    )
    dataset = settings.dataset_kwargs()
    assert dataset["shuffle_strategy"] == BlockShuffle(buffer_size=1024)
    assert dataset["timeline_sampling"] == TimeAlignedSampling(keyframe_interval=10)
    assert settings.dataloader_kwargs()["multiprocessing_context"].get_start_method() == "spawn"
    assert isinstance(settings.collate_fn(), PooledBatchCollator)
    with pytest.raises(ValueError, match="replace the training's collate function"):
        settings.collate_fn(list)


def test_machine_info_does_not_import_torch() -> None:
    # A cold torch import can stall session startup for tens of seconds.
    code = (
        "import sys; from rerun.experimental.dataloader._tuning._resources import machine_info; "
        "machine_info(); assert 'torch' not in sys.modules"
    )
    subprocess.run([sys.executable, "-c", code], timeout=120, check=True)


def test_denied_pss_keeps_cpu_time_and_falls_back_to_rss(monkeypatch: pytest.MonkeyPatch) -> None:
    process = MagicMock(pid=42)
    process.children.return_value = []
    process.cpu_times.return_value = SimpleNamespace(user=1.0, system=0.0)
    process.num_ctx_switches.return_value = SimpleNamespace(involuntary=0)
    process.num_threads.return_value = 1
    process.memory_full_info.side_effect = psutil.AccessDenied(process.pid)
    process.memory_info.return_value = SimpleNamespace(rss=1024)
    monkeypatch.setattr(_resources, "sys", SimpleNamespace(platform="linux"))
    monkeypatch.setattr(psutil, "Process", lambda: process)

    sampler = _resources.ProcessTreeSampler()
    sampler.start()
    process.cpu_times.return_value = SimpleNamespace(user=2.0, system=0.0)
    result = sampler.stop()

    assert result["cores_busy"] > 0
    assert result["memory_kind"] == "rss"
    assert result["peak_memory_bytes"] == 1024
