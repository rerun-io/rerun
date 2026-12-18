"""IterableDataset backed by a Rerun DB server."""

from __future__ import annotations

import dataclasses
import itertools
import time
from dataclasses import dataclass, field, replace
from typing import TYPE_CHECKING, Any, cast

import numpy as np
import torch
import torch.utils.data

from rerun._tracing import set_current_span_attributes, tracing_scope, with_tracing

from ._config import TimeAlignedSampling
from ._issues import TooManySkippedSamplesError, _Issue, _IssueReporter, _Missing
from ._metrics import DataLoaderMetrics
from ._sample_index import SampleIndex
from ._shuffle import SampleShuffle, ShuffleStrategy
from ._utils import (
    FetchedBlock,
    FetchMetricsAccumulator,
    _build_query_plans,
    _build_targets,
    _decode_iter,
    _decode_pool,
    _discover_prior_keyframes,
    _fetch_queries_parallel,
    _index_fetched_block,
    _locate_samples,
    _pipeline_blocks,
    _record_query_metrics,
    _resolve_decode_requests_in_block,
    _resolve_decode_threads,
    _validate_source_schema,
    _WorkerConnection,
)
from .decoders._base import DecodedSample

if TYPE_CHECKING:
    from collections.abc import Generator, Iterable, Iterator

    from rerun.experimental.spans import Curation

    from ._config import DataSource, Field, FixedRateSampling
    from ._metrics import _WorkerMetricsPublisher
    from ._shuffle import ShuffleBuffer, _WorkOrder
    from ._utils import _RawSample


_DEFAULT_MAX_CONSECUTIVE_SKIPPED_SAMPLES = 1000
_YIELDED_METRICS_BATCH_SIZE = 4096
_YIELDED_METRICS_PUBLISH_INTERVAL_SECONDS = 1.0

# A shuffled run can span hundreds of segments. Keep its error message short enough for worker logs.
_MAX_NAMED_SEGMENTS = 5


def _skip_incomplete(
    samples: Generator[_RawSample, None, None],
    *,
    max_consecutive_skipped_samples: int | None = _DEFAULT_MAX_CONSECUTIVE_SKIPPED_SAMPLES,
    metrics: _WorkerMetricsPublisher | None = None,
) -> Generator[DecodedSample, None, None]:
    """
    Drop emitted samples with missing fields up to the configured limit.

    Parameters
    ----------
    samples
        Decoded samples; a sample is incomplete if any of its field values is `None`.
    max_consecutive_skipped_samples
        Raise once more than this many incomplete samples are skipped in a row.
        `None` applies no limit.
    metrics
        Publisher to count skipped samples on, if any.

    """
    if max_consecutive_skipped_samples is not None and max_consecutive_skipped_samples < 0:
        raise ValueError(f"max_consecutive_skipped_samples must be non-negative, got {max_consecutive_skipped_samples}")

    skipped = 0
    consecutive_skipped = 0
    skipped_by_field: dict[str, int] = {}
    run_segments: dict[str, None] = {}
    issues = _IssueReporter(metrics)
    try:
        for sample in samples:
            missing = {key: value for key, value in sample.items() if isinstance(value, _Missing)}
            if not missing:
                if consecutive_skipped:
                    run_segments.clear()
                    consecutive_skipped = 0
                yield cast("DecodedSample", sample)
                continue

            skipped += 1
            consecutive_skipped += 1
            if metrics is not None:
                metrics.record_skipped_samples()
            for key in missing:
                skipped_by_field[key] = skipped_by_field.get(key, 0) + 1
            set_current_span_attributes({"rerun.dataloader.iter.num_samples_skipped": skipped})
            for key in sorted(missing):
                value = missing[key]
                if max_consecutive_skipped_samples is not None and value.segment_id is not None:
                    run_segments[value.segment_id] = None
                issues.report(
                    _Issue(value.reason, field=key, segment_id=value.segment_id, index_value=value.index_value)
                )
            if max_consecutive_skipped_samples is not None and consecutive_skipped > max_consecutive_skipped_samples:
                field_counts = ", ".join(f"{key}={skipped_by_field[key]}" for key in sorted(skipped_by_field))
                raise TooManySkippedSamplesError(
                    f"Exceeded max_consecutive_skipped_samples={max_consecutive_skipped_samples} after "
                    f"encountering {consecutive_skipped} consecutive incomplete samples "
                    f"({skipped} total; missing fields: {field_counts}){_describe_segments(run_segments)}. "
                    "Check whether a field is missing throughout a segment. Fix or exclude that segment, "
                    "raise max_consecutive_skipped_samples, or pass None for no limit."
                )
    finally:
        samples.close()


def _describe_segments(segments: dict[str, None]) -> str:
    if not segments:
        return ""
    named = list(itertools.islice(segments, _MAX_NAMED_SEGMENTS))
    more = len(segments) - len(named)
    suffix = f" and {more} more" if more else ""
    return f", from segment{'s' if len(segments) > 1 else ''} {', '.join(named)}{suffix}"


def _count_yields(
    samples: Generator[DecodedSample, None, None],
    *,
    metrics: _WorkerMetricsPublisher | None = None,
) -> Generator[DecodedSample, None, None]:
    """
    Yield `samples` through, recording the yield count and downstream pull gaps on the current span.

    A pull gap is the wall-clock time from yielding a sample until the consumer resumes the generator.
    Closes `samples` on exit: a plain `for` loop does not delegate `close()` to
    the source the way `yield from` does, and the fetch executor's shutdown
    hangs off that close.

    Parameters
    ----------
    samples
        Source generator whose samples are yielded unchanged.
    metrics
        Worker metrics publisher that receives batched yield counts.

    """
    count = 1
    pending_yielded = 0
    last_metrics_publish = time.perf_counter()
    pull_gap_seconds_total = 0.0
    pull_gap_seconds_max = 0.0
    try:
        for sample in samples:
            now = time.perf_counter()
            pending_yielded += 1
            if pending_yielded >= _YIELDED_METRICS_BATCH_SIZE or (
                now - last_metrics_publish >= _YIELDED_METRICS_PUBLISH_INTERVAL_SECONDS
            ):
                if metrics is not None:
                    metrics.record_samples_yielded(pending_yielded)
                pending_yielded = 0
                last_metrics_publish = now

            set_current_span_attributes({"rerun.dataloader.iter.num_samples_yielded": count})
            before_yield = time.perf_counter()
            try:
                yield sample
            finally:
                pull_gap_seconds = time.perf_counter() - before_yield
                pull_gap_seconds_total += pull_gap_seconds
                pull_gap_seconds_max = max(pull_gap_seconds_max, pull_gap_seconds)
                set_current_span_attributes({
                    "rerun.dataloader.iter.pull_gap_seconds_total": pull_gap_seconds_total,
                    "rerun.dataloader.iter.pull_gap_seconds_max": pull_gap_seconds_max,
                })
            count += 1
    finally:
        if metrics is not None and pending_yielded > 0:
            metrics.record_samples_yielded(pending_yielded)
        samples.close()


@dataclass(frozen=True)
class _Setup:
    """What must be unchanged for an iterator's fetch-order positions to address the same samples."""

    rank: int
    world_size: int
    worker: int
    num_workers: int
    index: str
    num_samples: int
    fetch_block_size: int
    seed: int


@dataclass(frozen=True)
class _CheckpointKey:
    """
    What a resume must match beyond the `_Setup`, computed only when a state is saved or resumed.

    Building one raises for a shuffle strategy without `ShuffleStrategy.config`.
    """

    shuffle_strategy: dict[str, Any]
    sample_index: str


@dataclass
class _Progress:
    """
    How far one iterator has got through its shard, in fetch-order positions.

    `buffered` is the shuffle buffer itself, holding positions in buffer order, and `rng` is its generator.
    """

    epoch: int
    setup: _Setup
    rng: np.random.Generator
    next_position: int = 0
    buffered: list[int] = field(default_factory=list)


@dataclass
class _Checkpoint:
    """A `_Progress` together with the `_CheckpointKey` it was saved with: the parsed form of a state dict."""

    progress: _Progress
    key: _CheckpointKey

    def to_state_dict(self) -> dict[str, Any]:
        progress = self.progress
        return {
            "epoch": progress.epoch,
            "setup": {**dataclasses.asdict(progress.setup), **dataclasses.asdict(self.key)},
            "rng_state": progress.rng.bit_generator.state,
            "position": progress.next_position,
            "buffered": list(progress.buffered),
        }

    @classmethod
    def from_state_dict(cls, state: dict[str, Any]) -> _Checkpoint:
        rng = np.random.default_rng()
        rng.bit_generator.state = state["rng_state"]
        setup = state["setup"]
        return cls(
            progress=_Progress(
                epoch=state["epoch"],
                setup=_Setup(**{f.name: setup[f.name] for f in dataclasses.fields(_Setup)}),
                rng=rng,
                next_position=state["position"],
                buffered=list(state["buffered"]),
            ),
            key=_CheckpointKey(**{f.name: setup[f.name] for f in dataclasses.fields(_CheckpointKey)}),
        )


@dataclass(frozen=True)
class _LoaderResume:
    """
    Where the workers of a `RerunDataLoader` continue an interrupted epoch.

    `DataLoader` worker `i` takes shard `(i + first_worker) % num_workers`, so the worker asked for the
    first batch takes the shard that was next in line. `worker_states` holds a state per shard.
    """

    first_worker: int
    worker_states: dict[int, dict[str, Any]]


def _resumed_fetch_blocks(
    blocks: Iterator[np.ndarray],
    *,
    start: int,
    restored: list[int],
    fetch_block_size: int,
) -> Iterator[np.ndarray]:
    """
    Yield the samples at the sorted positions `restored`, then those from position `start` on.

    `blocks` are the fetch blocks of a whole shard. Blocks after `start` keep their uninterrupted
    boundaries, and only one block before `start` is materialized at a time.

    Parameters
    ----------
    blocks
        The shard's fetch blocks of sample indices, in fetch order.
    start
        First fetch-order position not yet consumed when the state was saved.
    restored
        Sorted fetch-order positions before `start` to fetch again (the saved shuffle buffer).
    fetch_block_size
        Maximum number of samples per block yielded for the `restored` positions.

    """
    wanted = np.asarray(restored, dtype=np.int64)
    refetched: list[np.ndarray] = []
    offset = 0
    first_remaining: np.ndarray | None = None
    for block in blocks:
        end = offset + len(block)
        selected = wanted[(wanted >= offset) & (wanted < end)]
        if len(selected):
            refetched.append(block[selected - offset])
        if end > start:
            first_remaining = block[max(start - offset, 0) :]
            break
        offset = end

    if refetched:
        refetched_indices = np.concatenate(refetched)
        for i in range(0, len(refetched_indices), fetch_block_size):
            yield refetched_indices[i : i + fetch_block_size]
    if first_remaining is not None:
        yield first_remaining
        yield from blocks


def _with_positions(
    samples: Generator[_RawSample, None, None],
    positions: Iterable[int],
    progress: _Progress,
) -> Generator[tuple[int, _RawSample], None, None]:
    """
    Pair each sample with its fetch-order position, advancing `progress.next_position` past it.

    Parameters
    ----------
    samples
        Decoded samples, in fetch order.
    positions
        Fetch-order position of each sample in `samples`; must have the same length.
    progress
        Iterator progress to advance.

    """
    try:
        for position, sample in zip(positions, samples, strict=True):
            # Re-fetched buffer positions lie before `next_position`, so only new positions advance it.
            progress.next_position = max(progress.next_position, int(position) + 1)
            yield int(position), sample
    finally:
        samples.close()


def _emit(
    samples: Generator[tuple[int, _RawSample], None, None],
    *,
    held: dict[int, _RawSample],
    shuffle_buffer: ShuffleBuffer | None,
    progress: _Progress,
) -> Generator[_RawSample, None, None]:
    """
    Yield `samples` in the buffer's pick order: `progress.buffered` holds positions, `held` their decoded samples.

    Parameters
    ----------
    samples
        `(position, sample)` pairs, in fetch order.
    held
        Decoded samples waiting in the shuffle buffer, keyed by position; filled and drained in place.
    shuffle_buffer
        Post-decode buffer that picks the emission order. `None` yields samples in fetch order.
    progress
        Iterator progress whose `rng` and `buffered` drive the shuffle buffer.

    """

    def positions() -> Generator[int, None, None]:
        try:
            for position, sample in samples:
                held[position] = sample
                yield position
        finally:
            samples.close()

    order = (
        positions()
        if shuffle_buffer is None
        else shuffle_buffer.shuffle(positions(), rng=progress.rng, buffer=progress.buffered)
    )
    try:
        for position in order:
            yield held.pop(position)
    finally:
        order.close()


def _strategy_key(strategy: ShuffleStrategy) -> dict[str, Any]:
    """What identifies `strategy` in a checkpoint; raises if it can't be checkpointed."""
    return {"type": f"{type(strategy).__module__}.{type(strategy).__qualname__}", **strategy.config()}


def _new_shared_epoch() -> torch.Tensor:
    """A 0-d tensor in shared memory, so `set_epoch` reaches `DataLoader` workers that outlive one epoch."""
    epoch = torch.zeros((), dtype=torch.int64)
    epoch.share_memory_()
    return epoch


def _live_ddp_topology() -> tuple[int, int] | None:
    """`(rank, world_size)` of this process's default process group, or `None` outside DDP."""
    if torch.distributed.is_available() and torch.distributed.is_initialized():
        return torch.distributed.get_rank(), torch.distributed.get_world_size()
    return None


class RerunIterableDataset(torch.utils.data.IterableDataset[DecodedSample]):
    """
    Iterable dataset backed by a Rerun DB server.

    Fetches samples in blocks and yields them individually. The `DataLoader`
    controls the training batch size independently.

    The index list is partitioned across DDP ranks and DataLoader workers
    internally. With shuffling enabled (default), the sample order is permuted
    once per epoch before partitioning; call `set_epoch` to re-seed between
    epochs. When a finite dataset is consumed to exhaustion under DDP,
    wrap the training loop in `DistributedDataParallel.join()`: rank shards can
    have different lengths, especially when incomplete samples are skipped
    after sharding.

    A dataset can resume an epoch mid-way through `state_dict` and
    `load_state_dict`. Under `DataLoader` workers, use
    [`RerunDataLoader`][rerun.experimental.dataloader.RerunDataLoader], which
    records each worker's state at the batch the training loop last received.

    Parameters
    ----------
    source
        The dataset to read from (with optional segment filter).
    index
        Timeline to iterate (e.g. `"frame_nr"`).
    fields
        Sample fields, keyed by output name.
    timeline_sampling
        `None` uses ordinary integer sampling.
        [`TimeAlignedSampling`][rerun.experimental.dataloader.TimeAlignedSampling] declares aligned integer fields.
        Use [`FixedRateSampling`][rerun.experimental.dataloader.FixedRateSampling]
        for timestamp and duration timelines.
    fetch_block_size
        Number of samples to fetch per block. Larger values
        amortize network overhead but use more memory. Defaults to 128.
    shuffle_strategy
        The [`ShuffleStrategy`][rerun.experimental.dataloader.ShuffleStrategy]
        that determines the order samples are fetched in, and — for
        [`BlockShuffle`][rerun.experimental.dataloader.BlockShuffle] — the
        optional post-decode buffer samples are emitted through. Defaults to
        [`SampleShuffle`][rerun.experimental.dataloader.SampleShuffle]; pass
        [`NoShuffle`][rerun.experimental.dataloader.NoShuffle] for natural order.
    seed
        Base shuffle seed. The epoch selects a reproducible order using `seed + epoch`.
    decode_threads
        Fields to decode concurrently within each `DataLoader` worker.
        Defaults to one per video field, and at least one.
    max_consecutive_skipped_samples
        Maximum number of consecutive incomplete samples to skip in each
        iterator, independently for every rank and `DataLoader` worker. A valid
        sample resets the count. The next missing sample raises
        [`TooManySkippedSamplesError`][rerun.experimental.dataloader.TooManySkippedSamplesError]
        with total and per-field counts. Defaults to 1000; pass `None` to apply
        no limit, or 0 to raise on the first skipped sample.

    """

    def __init__(
        self,
        source: DataSource,
        index: str,
        fields: dict[str, Field],
        *,
        timeline_sampling: TimeAlignedSampling | FixedRateSampling | None = None,
        fetch_block_size: int = 128,
        shuffle_strategy: ShuffleStrategy | None = None,
        seed: int = 0,
        decode_threads: int | None = None,
        max_consecutive_skipped_samples: int | None = _DEFAULT_MAX_CONSECUTIVE_SKIPPED_SAMPLES,
    ) -> None:
        super().__init__()

        if type(seed) is not int or seed < 0:
            raise ValueError("seed must be a non-negative integer")
        if type(fetch_block_size) is not int or fetch_block_size <= 0:
            raise ValueError("fetch_block_size must be a positive integer")
        if max_consecutive_skipped_samples is not None and max_consecutive_skipped_samples < 0:
            raise ValueError(
                f"max_consecutive_skipped_samples must be non-negative, got {max_consecutive_skipped_samples}"
            )

        self._fields = fields
        self._timeline_sampling = timeline_sampling
        self._index = index
        self._fetch_block_size = fetch_block_size
        self._decode_threads = _resolve_decode_threads(decode_threads, fields)
        self._max_consecutive_skipped_samples = max_consecutive_skipped_samples

        self._shuffle_strategy = shuffle_strategy if shuffle_strategy is not None else SampleShuffle()
        self._shuffle_buffer = self._shuffle_strategy.emission_buffer()
        self._shared_epoch = _new_shared_epoch()
        self._seed = seed
        self._parent_ddp_topology: tuple[int, int] | None = None
        self._resume_from: _Checkpoint | None = None
        # Set in a `DataLoader` worker by `RerunDataLoader`'s `worker_init_fn`, and consumed by the next `__iter__`.
        self._loader_resume: _LoaderResume | None = None
        self._progress: _Progress | None = None

        _validate_source_schema(source, index, fields)
        self._sample_index = SampleIndex.build(
            source,
            index,
            self._fields,
            timeline_sampling=timeline_sampling,
        )
        self._metrics: DataLoaderMetrics | None = DataLoaderMetrics(fields=list(fields))
        self._metrics_publisher = self._metrics._worker_publisher()

        self._connection = _WorkerConnection.from_source(source, fields)

    @classmethod
    def from_curation(
        cls,
        curation: Curation,
        source: DataSource,
        fields: dict[str, Field],
        *,
        timeline_sampling: TimeAlignedSampling | FixedRateSampling | None = None,
        fetch_block_size: int = 128,
        shuffle_strategy: ShuffleStrategy | None = None,
        seed: int = 0,
        decode_threads: int | None = None,
        max_consecutive_skipped_samples: int | None = _DEFAULT_MAX_CONSECUTIVE_SKIPPED_SAMPLES,
    ) -> RerunIterableDataset:
        """
        Sample selected intervals with deterministic shuffling and rank/worker assignments.

        Sampling determines candidate anchors without reading source fields.
        Field windows may extend beyond selected intervals. Fields and video keyframes
        are resolved at runtime; missing samples are skipped
        after shuffling without replacement. Reproducing assignments requires the same
        source contents, settings, epoch, and rank/worker counts.

        Parameters
        ----------
        curation
            The selected intervals; its index name becomes the dataset's index.
        source
            The dataset to read from (with optional segment filter); it must not already have a curation.
        fields
            Sample fields, keyed by output name.
        timeline_sampling
            `None` uses ordinary integer sampling.
            [`TimeAlignedSampling`][rerun.experimental.dataloader.TimeAlignedSampling] declares aligned integer fields.
            Use [`FixedRateSampling`][rerun.experimental.dataloader.FixedRateSampling]
            for timestamp and duration timelines.
        fetch_block_size
            Number of samples to fetch per block. Larger values
            amortize network overhead but use more memory. Defaults to 128.
        shuffle_strategy
            The [`ShuffleStrategy`][rerun.experimental.dataloader.ShuffleStrategy]
            that determines the order samples are fetched in, and — for
            [`BlockShuffle`][rerun.experimental.dataloader.BlockShuffle] — the
            optional post-decode buffer samples are emitted through. Defaults to
            [`SampleShuffle`][rerun.experimental.dataloader.SampleShuffle]; pass
            [`NoShuffle`][rerun.experimental.dataloader.NoShuffle] for natural order.
        seed
            Base shuffle seed. The epoch selects a reproducible order using `seed + epoch`.
        decode_threads
            Fields to decode concurrently within each `DataLoader` worker.
            Defaults to one per video field, and at least one.
        max_consecutive_skipped_samples
            Maximum number of consecutive incomplete samples to skip in each
            iterator, independently for every rank and `DataLoader` worker. A valid
            sample resets the count. The next missing sample raises
            [`TooManySkippedSamplesError`][rerun.experimental.dataloader.TooManySkippedSamplesError]
            with total and per-field counts. Defaults to 1000; pass `None` to apply
            no limit, or 0 to raise on the first skipped sample.

        """
        return cls(
            source._with_curation(curation),
            curation.index_name,
            fields,
            timeline_sampling=timeline_sampling,
            fetch_block_size=fetch_block_size,
            shuffle_strategy=shuffle_strategy,
            seed=seed,
            decode_threads=decode_threads,
            max_consecutive_skipped_samples=max_consecutive_skipped_samples,
        )

    @property
    def metrics(self) -> DataLoaderMetrics:
        """Cumulative fetch and decode metrics aggregated across this dataset's workers."""
        if self._metrics is None:
            raise RuntimeError("Dataloader metrics are only available from the process that created the dataset")
        return self._metrics

    @property
    def sample_index(self) -> SampleIndex:
        """The underlying [`SampleIndex`][rerun.experimental.dataloader.SampleIndex]."""
        return self._sample_index

    def __len__(self) -> int:
        """Candidate count across all workers, before missing samples are skipped."""
        return self._sample_index.total_samples

    def set_epoch(self, epoch: int) -> None:
        """
        Set the epoch for shuffling (like `DistributedSampler.set_epoch`).

        Also reaches `DataLoader` workers that are already running, e.g. with `persistent_workers=True`.
        """
        self._shared_epoch.fill_(epoch)

    @property
    def _epoch(self) -> int:
        return int(self._shared_epoch.item())

    def __getstate__(self) -> dict[str, Any]:
        """Carry the parent's DDP rank into spawned workers, which have no process group of their own."""
        state = self.__dict__.copy()
        state["_parent_ddp_topology"] = _live_ddp_topology() or self._parent_ddp_topology
        state["_metrics"] = None
        state["_progress"] = None  # belongs to this process's iterator
        return state

    def __setstate__(self, state: dict[str, Any]) -> None:
        self.__dict__.update(state)
        # A plain unpickle copies the epoch into private memory, which forked workers would not share.
        self._shared_epoch.share_memory_()

    def _ddp_topology(self) -> tuple[int, int]:
        """`(rank, world_size)` to shard by: this process's group, else the one captured when pickled."""
        return _live_ddp_topology() or self._parent_ddp_topology or (0, 1)

    def state_dict(self) -> dict[str, Any]:
        """
        Where this process's iterator is in the current epoch, for [`load_state_dict`][rerun.experimental.dataloader.RerunIterableDataset.load_state_dict].

        Only covers samples already yielded. Under `DataLoader` workers, the copy in the main
        process never iterates, so take the state through
        [`RerunDataLoader`][rerun.experimental.dataloader.RerunDataLoader].
        """
        if self._resume_from is not None:
            return self._resume_from.to_state_dict()
        progress = self._progress or self._new_progress()
        return _Checkpoint(progress, self._checkpoint_key()).to_state_dict()

    def _checkpoint_key(self) -> _CheckpointKey:
        return _CheckpointKey(
            shuffle_strategy=_strategy_key(self._shuffle_strategy),
            sample_index=self._sample_index._fingerprint,
        )

    def load_state_dict(self, state_dict: dict[str, Any]) -> None:
        """
        Make the next iteration continue from a [`state_dict`][rerun.experimental.dataloader.RerunIterableDataset.state_dict].

        The state must come from the same rank and `DataLoader` worker, with the same samples
        (dataset recordings, curation, segment selection, and timeline sampling),
        `fetch_block_size`, `seed`, shuffle strategy, and epoch (see `set_epoch`).
        Samples held in a shuffle buffer when the state was taken are fetched again.
        """
        self._resume_from = _Checkpoint.from_state_dict(state_dict)

    def _new_progress(self, first_worker: int = 0) -> _Progress:
        """
        The start of the current epoch on this rank and worker.

        `first_worker` is the shard that `DataLoader` worker 0 takes, with the other workers following in order.
        """
        rank, world_size = self._ddp_topology()
        worker_info = torch.utils.data.get_worker_info()
        num_workers = worker_info.num_workers if worker_info is not None else 1
        worker = (worker_info.id + first_worker) % num_workers if worker_info is not None else 0
        epoch = self._epoch
        return _Progress(
            epoch=epoch,
            setup=_Setup(
                rank=rank,
                world_size=world_size,
                worker=worker,
                num_workers=num_workers,
                index=self._index,
                num_samples=self._sample_index.total_samples,
                fetch_block_size=self._fetch_block_size,
                seed=self._seed,
            ),
            rng=np.random.default_rng([self._seed + epoch, rank, worker]),
        )

    def _start_progress(self) -> _Progress:
        """
        Consume a pending resume state, checking it still applies, or start the epoch from scratch.

        A state that fails its checks stays pending, so the caller can fix the setup and retry.
        """
        loader_resume, self._loader_resume = self._loader_resume, None
        fresh = self._new_progress(loader_resume.first_worker if loader_resume is not None else 0)
        if loader_resume is not None and fresh.setup.worker in loader_resume.worker_states:
            self._resume_from = _Checkpoint.from_state_dict(loader_resume.worker_states[fresh.setup.worker])
        restored = self._resume_from
        if restored is None:
            return fresh

        self._check_resume(restored, fresh)
        self._resume_from = None
        return restored.progress

    def _check_loader_resume(self, worker_states: dict[int, dict[str, Any]], num_workers: int) -> None:
        """
        Check `RerunDataLoader` worker states against this dataset, in the main process.

        Runs before the workers start, so a failed check leaves the loader's pending resume intact.

        Parameters
        ----------
        worker_states
            Saved per-worker states, keyed by `DataLoader` worker id.
        num_workers
            Number of `DataLoader` workers the loader will start.

        """
        main = self._new_progress()
        for state in worker_states.values():
            restored = _Checkpoint.from_state_dict(state)
            setup = replace(main.setup, worker=restored.progress.setup.worker, num_workers=num_workers)
            self._check_resume(restored, replace(main, setup=setup))

    def _check_resume(self, restored: _Checkpoint, fresh: _Progress) -> None:
        """
        Raise unless `restored` addresses the same samples in the same order as `fresh` would.

        Parameters
        ----------
        restored
            The checkpoint to resume from.
        fresh
            The progress this iterator would start the current epoch with.

        """
        changed: list[str] = []
        for saved, current in ((restored.progress.setup, fresh.setup), (restored.key, self._checkpoint_key())):
            for f in dataclasses.fields(saved):
                old, new = getattr(saved, f.name), getattr(current, f.name)
                if old == new:
                    continue
                if f.name == "sample_index":
                    changed.append(
                        "the samples differ "
                        "(a different curation, segment selection, timeline sampling, or set of recordings)"
                    )
                else:
                    changed.append(f"{f.name} was {old!r}, now {new!r}")
        if changed:
            raise ValueError(f"Cannot resume: the state was saved for a different setup ({'; '.join(changed)})")
        epoch = restored.progress.epoch
        if epoch != fresh.epoch:
            raise ValueError(
                f"Cannot resume: the state was saved in epoch {epoch}, but the dataset is at epoch "
                f"{fresh.epoch}. Call set_epoch({epoch}) before resuming."
            )

    def __iter__(self) -> Iterator[DecodedSample]:
        """Yield this worker's samples, continuing from a state passed to `load_state_dict` if there is one."""
        # Eager, so `state_dict` describes this iteration (not the last one) as soon as `iter()` returns.
        self._progress = self._start_progress()
        return self._iter_catalog(self._progress)

    def _iter_catalog(self, progress: _Progress) -> Iterator[DecodedSample]:
        """
        Yield individual samples as they are decoded.

        The arrow fetch for block N+1 runs on a background thread while
        block N is being decoded, so samples stream out during decode.
        When the strategy defines an emission buffer, decoded samples pass
        through that buffer before being yielded.

        Blocks address positions in this worker's fetch order, so a resumed
        iterator starts at `progress.next_position`, after first re-fetching
        the samples its shuffle buffer held.
        """
        with (
            tracing_scope("RerunIterableDataset.__iter__"),
            _decode_pool(self._decode_threads, len(self._fields)) as executor,
        ):
            work_order = self._worker_order(progress)
            start = progress.next_position
            restored = sorted(progress.buffered)

            set_current_span_attributes({
                "rerun.dataloader.iter.num_candidates": work_order.num_samples,
                "rerun.dataloader.iter.num_samples_yielded": 0,
                "rerun.dataloader.iter.resume_position": start,
                "rerun.dataloader.shuffle_strategy": self._shuffle_strategy.RECIPE_TAG,
            })
            if work_order.num_samples == 0:
                return

            blocks = work_order.fetch_blocks(fetch_block_size=self._fetch_block_size)
            if start > 0 or restored:
                blocks = _resumed_fetch_blocks(
                    blocks, start=start, restored=restored, fetch_block_size=self._fetch_block_size
                )
            view, decoders = self._connection.ensure()

            @with_tracing("RerunDataset._fetch_block")
            def fetch_block(block: np.ndarray) -> FetchedBlock:
                fetch_metrics = FetchMetricsAccumulator()
                located = _locate_samples(
                    block,
                    sample_index=self._sample_index,
                    num_fields=len(self._fields),
                )
                with _record_query_metrics(fetch_metrics):
                    keyframes = (
                        {}
                        if isinstance(self._timeline_sampling, TimeAlignedSampling)
                        else _discover_prior_keyframes(
                            view=view,
                            index=self._index,
                            fields=self._fields,
                            located=located,
                            sample_index=self._sample_index,
                        )
                    )
                    targets = _build_targets(
                        located,
                        keyframes,
                        fields=self._fields,
                        sample_index=self._sample_index,
                        timeline_sampling=self._timeline_sampling,
                    )
                    query_plans = _build_query_plans(
                        targets,
                        self._fields,
                        sample_index=self._sample_index,
                        timeline_sampling=self._timeline_sampling,
                        index=self._index,
                    )
                    fetched_groups = _fetch_queries_parallel(query_plans, view=view, index=self._index)
                return FetchedBlock(
                    targets=targets,
                    fetched_groups=fetched_groups,
                    fetch_direct_original_ranges=fetch_metrics.direct_original_ranges,
                    fetch_direct_merged_ranges=fetch_metrics.direct_merged_ranges,
                    fetch_grpc_requests=fetch_metrics.grpc_requests,
                    delivered_bytes=fetch_metrics.delivered_bytes,
                )

            def process(fetched: FetchedBlock) -> Iterator[_RawSample]:
                preparation_started_ns = time.perf_counter_ns()
                # 1. Group each fetched table into contiguous, index-ordered segment spans.
                indexed = _index_fetched_block(fetched, self._index)
                # 2. Map each requested timeline range to physical Arrow rows.
                prepared = _resolve_decode_requests_in_block(indexed)
                preparation_elapsed_ns = time.perf_counter_ns() - preparation_started_ns
                # 3. Decode field batches and scatter their results back into sample order.
                return _decode_iter(
                    prepared=prepared,
                    decoders=decoders,
                    executor=executor,
                    metrics=self._metrics_publisher,
                    preparation_elapsed_ns=preparation_elapsed_ns,
                )

            fetched = _pipeline_blocks(blocks, fetch=fetch_block, process=process, metrics=self._metrics_publisher)
            positioned = _with_positions(
                fetched, itertools.chain(restored, range(start, work_order.num_samples)), progress
            )
            held = dict(itertools.islice(positioned, len(restored)))
            samples = _skip_incomplete(
                _emit(positioned, held=held, shuffle_buffer=self._shuffle_buffer, progress=progress),
                max_consecutive_skipped_samples=self._max_consecutive_skipped_samples,
                metrics=self._metrics_publisher,
            )
            yield from _count_yields(samples, metrics=self._metrics_publisher)

    def _worker_order(self, progress: _Progress) -> _WorkOrder:
        """Return the lazily materialized shard of `progress`'s epoch and worker, in fetch order."""
        with tracing_scope("RerunIterableDataset._worker_order.epoch_order"):
            work_order = self._shuffle_strategy._work_order(
                self._sample_index,
                fetch_block_size=self._fetch_block_size,
                seed=self._seed + progress.epoch,
            )
            set_current_span_attributes({"rerun.dataloader.worker_order.num_samples": work_order.num_samples})

        # Partition across distributed ranks first (DDP), then across
        # DataLoader workers within this rank. Contiguous (not interleaved)
        # slices keep a worker on a small set of segments.
        rank, world_size = self._ddp_topology()
        if world_size > 1:
            with tracing_scope("RerunIterableDataset._worker_order.ddp_shard"):
                work_order = work_order.shard(rank=rank, world_size=world_size)

        if progress.setup.num_workers > 1:
            with tracing_scope("RerunIterableDataset._worker_order.worker_shard"):
                work_order = work_order.shard(rank=progress.setup.worker, world_size=progress.setup.num_workers)

        with tracing_scope("RerunIterableDataset._worker_order.compact"):
            work_order = work_order.compact()
            set_current_span_attributes({"rerun.dataloader.worker_order.num_samples": work_order.num_samples})

        return work_order
