"""One trial: build a loader through the user's factory, consume warm-up batches, then time a window."""

from __future__ import annotations

import dataclasses
import gc
import os
import time
import traceback
from collections.abc import Callable, Iterable, Iterator, Mapping, Sequence, Sized
from typing import TYPE_CHECKING

import numpy as np

from ._resources import ProcessTreeSampler
from ._settings import LoaderSettings

if TYPE_CHECKING:
    import torch

LoaderFactory = Callable[[LoaderSettings], object]

# A worker fetches and decodes a whole block at a time, and a BlockShuffle buffer emits from half
# full, so a window spanning fewer blocks or buffers per worker measures where it falls relative to
# their boundaries rather than steady state.
MIN_SPANS_PER_WORKER = 3

# Other processes may keep this share of the machine's cores busy before a trial warns about them.
OTHER_CORES_SHARE = 0.1


class DatasetTooSmall(ValueError):
    """The dataset holds too few samples for a trial's warm-up and measured batches in one epoch."""


@dataclasses.dataclass(kw_only=True)
class _Measurement:
    batch_size: int | None
    default_collate: bool
    device: torch.device | None
    waits_s: list[float] = dataclasses.field(default_factory=list)
    samples: int = 0
    copy_s: float = 0.0
    pinned: bool | None = None
    exhausted: bool = False

    def add(self, batch: object, *, wait_s: float) -> None:
        self.waits_s.append(wait_s)
        self.samples += _count_samples(batch, self.batch_size, default_collate=self.default_collate)
        if self.device is not None:
            copy_started = time.perf_counter()
            pinned = _copy_to(batch, self.device)
            self.copy_s += time.perf_counter() - copy_started
            if self.pinned is None:
                self.pinned = pinned

    def summary(self, wall_s: float) -> dict[str, object]:
        if not self.waits_s:
            raise RuntimeError("The loader produced no measured batches")

        batches = len(self.waits_s)
        wait_s = sum(self.waits_s)
        p50, p95 = np.percentile(self.waits_s, [50, 95])
        result: dict[str, object] = {
            "batches": batches,
            "samples": self.samples,
            "samples_per_s": self.samples / wall_s,
            "wait_share": wait_s / wall_s,
            "wait_ms": {
                "mean": 1000.0 * wait_s / batches,
                "p50": 1000.0 * float(p50),
                "p95": 1000.0 * float(p95),
            },
        }
        if self.device is not None:
            result["gpu_copy"] = {
                "ms_mean": 1000.0 * self.copy_s / batches,
                "share": self.copy_s / wall_s,
                "pinned": self.pinned,
            }
        return result


def run_trial(
    make_loader: LoaderFactory,
    settings: LoaderSettings,
    *,
    warmup_batches: int,
    measured_batches: int,
    batch_size: int | None = None,
) -> dict[str, object]:
    """
    Measure one loader configuration, including host-to-device copies when CUDA is available.

    Parameters
    ----------
    make_loader
        Builds the training loader or a pair of its wrapper and dataset.
    settings
        Configuration passed to the factory and recorded with the result.
    warmup_batches
        Batches to consume before timing begins.
    measured_batches
        Target length of the timed window within the same epoch.
    batch_size
        Sample count for batches whose structure hides it. Defaults to the loader's batch size.

    """
    from torch.utils.data import default_collate

    record: dict[str, object] = {"settings": settings.to_dict()}
    loader = dataset = batches = None
    sampler = ProcessTreeSampler()
    try:
        device = _training_gpu()
        sampler.baseline()
        loader, dataset = loader_and_dataset(make_loader(settings))
        batch_size = batch_size or getattr(loader, "batch_size", None)
        available = batches_per_epoch(loader, dataset, batch_size)
        needed = warmup_batches + measured_batches
        if available is not None and available < needed:
            raise DatasetTooSmall(
                f"The loader supplies {available} batches per epoch, but a trial needs {needed} for warm-up "
                "and measurement. Tune on more data or increase the number of samples drawn per epoch."
            )
        set_epoch = getattr(dataset, "set_epoch", None)
        if callable(set_epoch):
            set_epoch(0)

        measured = _Measurement(
            batch_size=batch_size, default_collate=getattr(loader, "collate_fn", None) is default_collate, device=device
        )
        iter_started = time.perf_counter()
        batches = iter(loader)
        first_batch_s: float | None = None
        for _ in range(warmup_batches):
            batch = next(batches, None)
            if batch is None:
                measured.exhausted = True
                break
            if first_batch_s is None:
                first_batch_s = time.perf_counter() - iter_started
            if device is not None:
                _copy_to(batch, device)
            del batch

        sampler.start()
        try:
            measured_started = last_batch_done = time.perf_counter()
            while not measured.exhausted and len(measured.waits_s) < measured_batches:
                wait_started = time.perf_counter()
                batch = next(batches, None)
                received = time.perf_counter()
                if batch is None:
                    # The epoch's end includes shutting the workers down, which isn't throughput.
                    measured.exhausted = True
                    break
                if first_batch_s is None:
                    first_batch_s = received - iter_started
                measured.add(batch, wait_s=received - wait_started)
                del batch
                last_batch_done = time.perf_counter()
        finally:
            resources = sampler.stop()
            record["resources"] = resources

        record["measured"] = measured.summary(max(last_batch_done - measured_started, 1e-9))
        record["time_to_first_batch_s"] = first_batch_s
        record["sdk_metrics"] = _sdk_metrics(dataset)
        record["warnings"] = _warnings(settings, measured, resources.get("other_cores_busy"))
        record["status"] = "ok"
    except Exception as error:
        record.update(error_record(error))
    finally:
        # Dropping the iterator shuts its workers down.
        del batches, loader, dataset
        gc.collect()
    return record


def error_record(error: Exception) -> dict[str, object]:
    return {
        "status": "error",
        "error": {
            "type": type(error).__name__,
            "message": str(error),
            "traceback": traceback.format_exc(limit=8),
        },
    }


def _training_gpu() -> torch.device | None:
    """The CUDA device training copies batches to, with its context created, or `None` without one."""
    import torch

    if not torch.cuda.is_available():
        return None
    device = torch.device("cuda", torch.cuda.current_device())
    # Creating the context takes seconds, which would otherwise land in the first batch.
    torch.zeros(1, device=device)
    return device


def _copy_to(batch: object, device: torch.device) -> bool | None:
    import torch

    tensors = [tensor for tensor in _tensors(batch) if tensor.device.type == "cpu"]
    copies = [tensor.to(device, non_blocking=True) for tensor in tensors]
    # Include the transfer itself in the measured window, even for non-blocking copies.
    torch.cuda.synchronize(device)
    # Freed at once, so that the caching allocator reuses their memory for the next batch.
    del copies
    return tensors[0].is_pinned() if tensors else None


def _tensors(value: object, *, seen: set[int] | None = None) -> Iterator[torch.Tensor]:
    import torch

    if isinstance(value, torch.Tensor):
        yield value
        return
    if isinstance(value, (type, str, bytes, bytearray)):
        return

    children: Iterable[object]
    if isinstance(value, Mapping):
        children = value.values()
    elif isinstance(value, Sequence):
        children = value
    elif dataclasses.is_dataclass(value):
        children = (getattr(value, field.name) for field in dataclasses.fields(value))
    elif hasattr(value, "__dict__"):
        children = vars(value).values()
    else:
        return

    # Custom batch objects may contain a reference back to a parent.
    if seen is None:
        seen = set()
    if id(value) in seen:
        return
    seen.add(id(value))
    for child in children:
        yield from _tensors(child, seen=seen)


def dataset_size(dataset: object) -> int | None:
    """Return the advertised length, if available. A wrapper can forward `len` to an unsized dataset."""
    if not isinstance(dataset, Sized):
        return None
    try:
        return len(dataset)
    except TypeError:
        return None


def batches_per_epoch(loader: object, dataset: object, batch_size: int | None) -> int | None:
    """
    Estimate how many batches are available before workers shut down at the end of an epoch.

    Parameters
    ----------
    loader
        A map-style loader supplies its own batch count through its sampler.
    dataset
        Source of the sample count for iterable datasets and wrappers.
    batch_size
        Samples per batch for converting the dataset length to full batches.

    """
    from torch.utils.data import DataLoader, IterableDataset

    # A map-style loader's sampler can draw more or fewer examples than the dataset holds.
    if isinstance(loader, DataLoader) and not isinstance(loader.dataset, IterableDataset):
        return dataset_size(loader)
    samples = dataset_size(dataset)
    if samples is None or not isinstance(batch_size, int) or batch_size < 1:
        return None
    return samples // batch_size


def _count_samples(batch: object, batch_size: object, *, default_collate: bool = False) -> int:
    # Default collation transposes tuples into lists of batched fields. Custom collators can leave samples unstacked.
    tensor = next(_tensors(batch), None)
    if not default_collate and isinstance(batch, list) and batch and all(isinstance(item, Mapping) for item in batch):
        if tensor is None or not tensor.ndim or tensor.shape[0] != batch_size:
            return len(batch)
    if tensor is not None:
        return int(tensor.shape[0]) if tensor.ndim else 1
    if isinstance(batch, Sequence) and not isinstance(batch, (str, bytes, bytearray)) and batch:
        return len(batch)
    if isinstance(batch_size, int) and batch_size > 0:
        return batch_size
    raise ValueError(
        f"Couldn't count the samples in a batch of type {type(batch).__name__}: "
        "pass the batch size, or return a batch holding tensors"
    )


def loader_and_dataset(result: object) -> tuple[Iterable[object], object]:
    """
    The loader a factory built and the dataset it reads.

    A factory returns a `DataLoader`, or a `(loader, dataset)` pair when the training wraps its
    `DataLoader`, e.g. to mix batches from several workers, so trials measure the wrapper too.
    """
    import torch

    expected = "a DataLoader, or a (loader, dataset) pair"
    if isinstance(result, torch.utils.data.DataLoader):
        return result, result.dataset
    if not isinstance(result, tuple) or len(result) != 2:
        raise TypeError(f"A loader factory must return {expected}, got {type(result).__name__}")
    loader, dataset = result
    if not isinstance(loader, Iterable):
        raise TypeError(f"A loader factory must return {expected}; the loader isn't iterable")
    return loader, dataset


def _sdk_metrics(dataset: object) -> dict[str, float] | None:
    summary = getattr(getattr(dataset, "metrics", None), "summary", None)
    return dict(summary()) if callable(summary) else None


def _warnings(settings: LoaderSettings, measured: _Measurement, other: float | None) -> list[str]:
    warnings = []
    cores = os.cpu_count() or 1
    if other is not None and other > max(1.0, OTHER_CORES_SHARE * cores):
        warnings.append(
            f"Other processes kept {other:.1f} of the machine's {cores} cores busy during the trial, so its "
            "throughput depends on their load: compare it with other trials only through repeats"
        )
    workers = max(settings.num_workers, 1)
    blocks_per_worker = measured.samples / settings.fetch_block_size / workers
    if blocks_per_worker < MIN_SPANS_PER_WORKER:
        warnings.append(
            f"The measured batches span {blocks_per_worker:.1f} fetch blocks per worker; measure at least "
            f"{MIN_SPANS_PER_WORKER} so the result doesn't depend on block boundaries"
        )
    if settings.shuffle == "block" and settings.shuffle_buffer_size:
        per_worker = measured.samples / workers
        if per_worker < MIN_SPANS_PER_WORKER * settings.shuffle_buffer_size:
            warnings.append(
                f"Each worker delivered {per_worker:.0f} measured samples against a shuffle buffer of "
                f"{settings.shuffle_buffer_size}; measure at least {MIN_SPANS_PER_WORKER}x the buffer per worker"
            )
    if measured.exhausted:
        warnings.append(
            f"The epoch ended after {len(measured.waits_s)} measured batches, so the result includes workers "
            "finishing their shards at different times"
        )
    return warnings
