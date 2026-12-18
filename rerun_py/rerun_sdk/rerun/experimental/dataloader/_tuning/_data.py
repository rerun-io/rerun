"""What a loader reads: the facts an agent needs before asking the user which options to consider."""

from __future__ import annotations

import gc
import time
from typing import TYPE_CHECKING

from ._trial import batches_per_epoch, dataset_size, loader_and_dataset

if TYPE_CHECKING:
    from rerun.experimental.dataloader import Field

    from ._settings import LoaderSettings
    from ._trial import LoaderFactory

# Longer windows, such as an action chunk, are summarized by their count and ends.
MAX_LISTED_OFFSETS = 5


def inspect_data(make_loader: LoaderFactory, settings: LoaderSettings) -> dict[str, object]:
    """
    Describe the training data without requesting a batch.

    Parameters
    ----------
    make_loader
        Builds the same training loader used for a trial.
    settings
        Configuration to inspect before the user chooses which options to try.

    """
    started = time.perf_counter()
    loader, dataset = loader_and_dataset(make_loader(settings))
    setup_s = time.perf_counter() - started
    data = describe_data(dataset)
    if isinstance(batch_size := getattr(loader, "batch_size", None), int):
        data["batch_size"] = batch_size
    batches = batches_per_epoch(loader, dataset, batch_size)
    del loader, dataset
    gc.collect()
    return {"status": "ok", "setup_s": setup_s, "data": data, "batches_per_epoch": batches}


def describe_data(dataset: object) -> dict[str, object]:
    """Return the sample count when available, plus index, sampling, and field details for Rerun datasets."""
    from rerun.experimental.dataloader import FixedRateSampling, TimeAlignedSampling

    facts: dict[str, object] = {}
    if (size := dataset_size(dataset)) is not None:
        facts["samples"] = size

    try:
        from rerun.experimental.dataloader import RerunIterableDataset, RerunMapDataset
    except ImportError:
        # Third-party PyTorch datasets can run without the optional Rerun dataloader dependencies.
        return facts
    if not isinstance(dataset, (RerunIterableDataset, RerunMapDataset)):
        return facts

    facts["index"] = dataset._index
    sample_index = dataset.sample_index
    if sample_index.ns_dtype is None:
        facts["timeline"] = "integer"
    else:
        facts["timeline"] = "timestamp" if sample_index.is_timestamp else "duration"
    facts["segments"] = len({segment.segment_id for segment in sample_index.segments})

    sampling = dataset._timeline_sampling
    if isinstance(sampling, TimeAlignedSampling):
        facts["sampling"] = {"kind": "time_aligned", "keyframe_interval": sampling.keyframe_interval}
    elif isinstance(sampling, FixedRateSampling):
        facts["sampling"] = {"kind": "fixed_rate", "rate_hz": sampling.rate_hz}
    else:
        facts["sampling"] = {"kind": "none"}
    facts["fields"] = {name: _describe_field(field) for name, field in dataset._fields.items()}
    return facts


def _describe_field(field: Field) -> dict[str, object]:
    described: dict[str, object] = {"path": field.path, "decoder": type(field.decode).__name__}
    if (codec := getattr(field.decode, "codec", None)) is not None:
        described["codec"] = codec
    if (window := field.window) is not None:
        if len(window) > MAX_LISTED_OFFSETS:
            described["window"] = {"offsets": len(window), "first": window[0], "last": window[-1]}
        else:
            described["window"] = list(window)
    return described
