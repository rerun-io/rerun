"""PyTorch Datasets for training on data from the Rerun catalog."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from rerun._tracing import tracing_scope, with_tracing

from ._config import DataSource, Field, FixedRateSampling, TimeAlignedSampling
from ._sample_index import (
    IndexValue,
    SampleIndex,
    SegmentMetadata,
)
from ._shuffle import BlockShuffle, NoShuffle, SampleShuffle, ShuffleStrategy

if TYPE_CHECKING:
    from ._dataloader import RerunDataLoader
    from ._issues import DataLoaderError, IssueCount, TooManySkippedSamplesError
    from ._iterable_dataset import RerunIterableDataset
    from ._map_dataset import RerunMapDataset
    from ._metrics import DataLoaderMetrics, DataLoaderMetricsSnapshot
    from ._pooled_batches import PackedBatch, PooledBatchCollator
    from ._yuv import Yuv420Collator, Yuv420Frame
    from .decoders import (
        ColumnDecoder,
        DecodeRequest,
        FieldBatch,
        ImageDecoder,
        NumericDecoder,
        VideoFrameDecoder,
    )

__all__ = [
    "BlockShuffle",
    "ColumnDecoder",
    "DataLoaderError",
    "DataLoaderMetrics",
    "DataLoaderMetricsSnapshot",
    "DataSource",
    "DecodeRequest",
    "Field",
    "FieldBatch",
    "FixedRateSampling",
    "ImageDecoder",
    "IndexValue",
    "IssueCount",
    "NoShuffle",
    "NumericDecoder",
    "PackedBatch",
    "PooledBatchCollator",
    "RerunDataLoader",
    "RerunIterableDataset",
    "RerunMapDataset",
    "SampleIndex",
    "SampleShuffle",
    "SegmentMetadata",
    "ShuffleStrategy",
    "TimeAlignedSampling",
    "TooManySkippedSamplesError",
    "VideoFrameDecoder",
    "Yuv420Collator",
    "Yuv420Frame",
    "tracing_scope",
    "with_tracing",
]

# These names require the optional `dataloader` extra (torch, av, torchcodec,
# torchvision, pillow); they are imported lazily (PEP 562) so the package imports without the
# extra, and decoding pulls it in only on first use.
_LAZY_SUBMODULES = {
    "ColumnDecoder": ".decoders",
    "DataLoaderError": "._issues",
    "DecodeRequest": ".decoders",
    "FieldBatch": ".decoders",
    "ImageDecoder": ".decoders",
    "IssueCount": "._issues",
    "NumericDecoder": ".decoders",
    "DataLoaderMetrics": "._metrics",
    "DataLoaderMetricsSnapshot": "._metrics",
    "PooledBatchCollator": "._pooled_batches",
    "TooManySkippedSamplesError": "._issues",
    "PackedBatch": "._pooled_batches",
    "VideoFrameDecoder": ".decoders",
    "Yuv420Collator": "._yuv",
    "Yuv420Frame": "._yuv",
    "RerunDataLoader": "._dataloader",
    "RerunIterableDataset": "._iterable_dataset",
    "RerunMapDataset": "._map_dataset",
}


# Type checkers give every forwarded name this return type, so it must be `Any` (PEP 562).
def __getattr__(name: str) -> Any:  # noqa: ANN401
    submodule = _LAZY_SUBMODULES.get(name)
    if submodule is None:
        raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
    from importlib import import_module

    return getattr(import_module(submodule, __name__), name)


def __dir__() -> list[str]:
    return sorted(__all__)
