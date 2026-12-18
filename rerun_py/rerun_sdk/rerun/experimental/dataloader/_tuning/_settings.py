"""The loader settings a tuning trial varies, and the constructor arguments they become."""

from __future__ import annotations

import multiprocessing as mp
from dataclasses import asdict, dataclass, field
from typing import TYPE_CHECKING, Literal, TypedDict

from typing_extensions import NotRequired

if TYPE_CHECKING:
    from collections.abc import Callable

    from rerun.experimental.dataloader import ShuffleStrategy, TimeAlignedSampling

ShuffleKind = Literal["sample", "block", "none"]
VideoOutputFormat = Literal["rgb", "yuv420p"]


class _DatasetKwargs(TypedDict):
    fetch_block_size: int
    shuffle_strategy: ShuffleStrategy
    timeline_sampling: NotRequired[TimeAlignedSampling]


class _VideoDecoderKwargs(TypedDict):
    thread_count: int
    output_format: VideoOutputFormat


class _DataLoaderKwargs(TypedDict):
    num_workers: int
    pin_memory: bool
    prefetch_factor: NotRequired[int]
    multiprocessing_context: NotRequired[mp.context.BaseContext]
    in_order: NotRequired[bool]


@dataclass(frozen=True)
class LoaderSettings:
    """
    The settings a tuning trial varies, independent of any particular dataset.

    A loader factory receives one per trial and builds its dataset and `DataLoader` with the
    `*_kwargs` methods and `collate_fn`, so every trial measures exactly the settings it records.
    `extra` holds the factory's own settings, which trials record but don't interpret.

    `rerun mcp` validates every setting before a trial, and sends all of them, so this class doesn't
    validate them again. Its defaults are the ones `rerun mcp` starts from.
    """

    num_workers: int = 0
    prefetch_factor: int = 2
    in_order: bool = True
    fetch_block_size: int = 128
    shuffle: ShuffleKind = "sample"
    shuffle_buffer_size: int | None = None
    time_aligned_keyframe_interval: int | None = None
    video_thread_count: int = 1
    video_output_format: VideoOutputFormat = "rgb"
    pooled_batches: bool = False
    pin_memory: bool = False
    extra: dict[str, object] = field(default_factory=dict)

    def to_dict(self) -> dict[str, object]:
        return asdict(self)

    def dataset_kwargs(self) -> _DatasetKwargs:
        """Keyword arguments for `RerunIterableDataset`, after `source`, `index`, and `fields`."""
        from rerun.experimental.dataloader import (
            BlockShuffle,
            NoShuffle,
            SampleShuffle,
            TimeAlignedSampling,
        )

        shuffle_strategy: BlockShuffle | NoShuffle | SampleShuffle
        if self.shuffle == "block":
            shuffle_strategy = BlockShuffle(buffer_size=self.shuffle_buffer_size)
        elif self.shuffle == "none":
            shuffle_strategy = NoShuffle()
        else:
            shuffle_strategy = SampleShuffle()
        kwargs: _DatasetKwargs = {
            "fetch_block_size": self.fetch_block_size,
            "shuffle_strategy": shuffle_strategy,
        }
        if self.time_aligned_keyframe_interval is not None:
            kwargs["timeline_sampling"] = TimeAlignedSampling(keyframe_interval=self.time_aligned_keyframe_interval)
        return kwargs

    def video_decoder_kwargs(self) -> _VideoDecoderKwargs:
        """Keyword arguments for `VideoFrameDecoder`, apart from `codec`."""
        return {"thread_count": self.video_thread_count, "output_format": self.video_output_format}

    def dataloader_kwargs(self) -> _DataLoaderKwargs:
        """Keyword arguments for PyTorch's `DataLoader`, apart from batching and collation."""
        kwargs: _DataLoaderKwargs = {"num_workers": self.num_workers, "pin_memory": self.pin_memory}
        if self.num_workers > 0:
            kwargs["prefetch_factor"] = self.prefetch_factor
            # The Rerun dataset deadlocks in forked workers.
            kwargs["multiprocessing_context"] = mp.get_context("spawn")
            kwargs["in_order"] = self.in_order
        return kwargs

    def collate_fn(self, default: Callable[..., object] | None = None) -> Callable[..., object] | None:
        """
        The collate function these settings call for, or `default` when they call for none.

        Pooled batches collate every field themselves, so they refuse a `default`, whose work they
        would drop. YUV frames need `Yuv420Collator` unless `default` already handles them.
        """
        if self.pooled_batches:
            if default is not None:
                raise ValueError(
                    "Pooled batches replace the training's collate function, so trials would measure "
                    "the loader without its work: call `collate_fn()` without it, once the user agrees "
                    "to move that work into the training step"
                )
            from rerun.experimental.dataloader import PooledBatchCollator

            return PooledBatchCollator()
        if default is None and self.video_output_format == "yuv420p":
            from rerun.experimental.dataloader import Yuv420Collator

            return Yuv420Collator()
        return default
