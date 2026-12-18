"""Tests for the trials behind `rerun mcp --toolsets dataloader`."""

from __future__ import annotations

import dataclasses
import inspect
import json
import os
import py_compile
import subprocess
import sys
import textwrap
from pathlib import Path
from types import SimpleNamespace
from typing import TYPE_CHECKING
from unittest.mock import MagicMock

import psutil
import pytest
import torch
from rerun.experimental.dataloader import (
    BlockShuffle,
    PooledBatchCollator,
    RerunIterableDataset,
    TimeAlignedSampling,
    VideoFrameDecoder,
)
from rerun.experimental.dataloader._tuning import LoaderSettings, _resources
from rerun.experimental.dataloader._tuning._data import inspect_data
from rerun.experimental.dataloader._tuning._trial import run_trial
from torch.utils.data import DataLoader, Dataset, RandomSampler, TensorDataset

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator

# The defaults `rerun mcp` starts from, which its own tests check too.
DEFAULT_SETTINGS = Path(__file__).parents[3] / "crates/top/re_rerun_mcp/src/dataloader/default_settings.json"


def _default(function: Callable[..., object], parameter: str) -> object:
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


def test_a_trial_measures_any_loader_and_counts_its_samples() -> None:
    @dataclasses.dataclass
    class Batch:
        name: str
        images: torch.Tensor

    def trial(
        collate: Callable[[list[object]], object] | None = None,
        *,
        batch_size: int | None = None,
        measured_batches: int = 10,
    ) -> dict[str, object]:
        def make(settings: LoaderSettings) -> tuple[Iterator[object], object]:
            dataset = TensorDataset(torch.arange(256).float())
            loader = DataLoader(dataset, batch_size=8, collate_fn=collate, **settings.dataloader_kwargs())
            return iter(loader), dataset

        return run_trial(
            make, LoaderSettings(), warmup_batches=2, measured_batches=measured_batches, batch_size=batch_size
        )

    # Default collation turns (x,) samples into [xs].
    record = trial()
    assert record["status"] == "ok", record.get("error")
    assert isinstance(record["measured"], dict)
    assert ("gpu_copy" in record["measured"]) == torch.cuda.is_available()
    resources = record["resources"]
    assert isinstance(resources, dict)
    assert resources["peak_threads"] >= 1
    assert (resources["involuntary_switches_per_s"] is None) == (sys.platform != "linux")
    custom = trial(lambda rows: Batch("cameras", torch.zeros(len(rows), 3)))
    opaque = trial(lambda _rows: object(), batch_size=8)
    for result in (record, custom, opaque):
        measured = result["measured"]
        assert isinstance(measured, dict) and measured["samples"] == 80

    record = trial(batch_size=8, measured_batches=40)
    assert isinstance(record["error"], dict)
    assert record["error"]["type"] == "DatasetTooSmall"
    assert "measured" not in record


def test_default_collation_counts_samples_drawn_with_replacement() -> None:
    class Pairs(Dataset[tuple[dict[str, torch.Tensor], dict[str, torch.Tensor]]]):
        def __len__(self) -> int:
            return 16

        def __getitem__(self, index: int) -> tuple[dict[str, torch.Tensor], dict[str, torch.Tensor]]:
            return {"image": torch.ones(3)}, {"target": torch.tensor(index)}

    dataset = Pairs()
    sampler = RandomSampler(dataset, replacement=True, num_samples=96)
    loader = DataLoader(dataset, sampler=sampler, batch_size=8)
    inspection = inspect_data(lambda _: loader, LoaderSettings())
    assert inspection["data"] == {"samples": 16, "batch_size": 8}
    assert inspection["batches_per_epoch"] == 12
    record = run_trial(lambda _: loader, LoaderSettings(), warmup_batches=2, measured_batches=10)
    measured = record["measured"]
    assert isinstance(measured, dict) and measured["samples"] == 80


def test_nested_collated_fields_count_examples_instead_of_fields() -> None:
    from rerun.experimental.dataloader._tuning._trial import _count_samples

    images = {"camera": torch.zeros(8, 3)}
    labels = torch.arange(8)
    assert _count_samples((images, labels), None) == 8
    assert _count_samples([images, labels], None) == 8
    assert _count_samples([images, {"labels": labels}], 8) == 8
    assert _count_samples([{"camera": image} for image in images["camera"]], None) == 8


def test_gpu_copy_finds_tensors_inside_custom_batches() -> None:
    from rerun.experimental.dataloader._tuning._trial import _tensors

    @dataclasses.dataclass(slots=True)
    class Images:
        rgb: torch.Tensor

    class Batch:
        def __init__(self) -> None:
            self.parent = self
            self.images = Images(torch.zeros(8, 3))
            self.labels = torch.arange(8)

    batch = Batch()
    assert list(_tensors(batch)) == [batch.images.rgb, batch.labels]


def _ask(**request: object) -> dict[str, object]:
    completed = subprocess.run(
        [sys.executable, "-m", "rerun.experimental.dataloader._tuning"],
        input=json.dumps(request),
        capture_output=True,
        text=True,
        timeout=120,
        check=True,
    )
    lines = completed.stdout.splitlines()
    assert len(lines) == 1, lines
    answer: dict[str, object] = json.loads(lines[0])
    return answer


def test_spawned_worker_can_load_the_collator_without_corrupting_stdout(tmp_path: Path) -> None:
    (tmp_path / "training_data.py").write_text("BATCH_SIZE = 16\n")
    (tmp_path / "scale.txt").write_text("2")
    factory = tmp_path / "factory_that_prints.py"
    factory.write_text("raise RuntimeError('stale collator')\n")
    py_compile.compile(str(factory), doraise=True, invalidation_mode=py_compile.PycInvalidationMode.UNCHECKED_HASH)
    factory.write_text(
        textwrap.dedent(
            """
            from pathlib import Path
            import torch
            from torch.utils.data import DataLoader
            from training_data import BATCH_SIZE


            def collate(rows):
                print("the worker writes to stdout")
                return torch.stack(rows) * int(Path(__file__).with_name("scale.txt").read_text())


            def make_loader(settings):
                print("the factory writes to stdout")
                return DataLoader(torch.arange(512), batch_size=BATCH_SIZE, collate_fn=collate, **settings.dataloader_kwargs())
            """
        )
    )
    record = _ask(
        kind="trial",
        factory=f"{factory}:make_loader",
        warmup_batches=1,
        measured_batches=4,
        settings={"num_workers": 1, "extra": {"window": 4}},
    )
    assert record["status"] == "ok", record.get("error")
    assert isinstance(record["settings"], dict) and record["settings"]["extra"] == {"window": 4}
    assert isinstance(record["measured"], dict)
    assert record["measured"]["samples"] == 64


def test_inspection_reads_the_factory_file_even_with_stale_bytecode(tmp_path: Path) -> None:
    factory = tmp_path / "loader_factory.py"
    source = "from torch.utils.data import DataLoader\ndef make(settings): return DataLoader(range(128), 16)\n"
    factory.write_text(source)
    timestamp = factory.stat().st_mtime_ns
    py_compile.compile(str(factory), doraise=True, invalidation_mode=py_compile.PycInvalidationMode.TIMESTAMP)
    factory.write_text(source.replace("128", "512"))
    os.utime(factory, ns=(timestamp, timestamp))

    record = _ask(kind="data", factory=f"{factory}:make")
    assert record["data"] == {"samples": 512, "batch_size": 16}


def test_a_factory_shadowed_by_an_imported_module_is_rejected_before_charging_a_trial(tmp_path: Path) -> None:
    shadowed = tmp_path / "json.py"
    shadowed.write_text("def dumps(settings): pass\n")
    record = _ask(kind="trial", factory=f"{shadowed}:dumps")
    assert isinstance(record["error"], dict)
    assert record["error"]["type"] == "ImportError"
    assert "settings" not in record
    assert "Traceback" in record["error"]["traceback"]
