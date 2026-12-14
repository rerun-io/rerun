"""Tests that a live `RerunIterableDataset` or `RerunMapDataset` resumes an epoch mid-way, and that `set_epoch` reaches its workers."""

from __future__ import annotations

import io
import multiprocessing
import weakref
from types import SimpleNamespace
from typing import TYPE_CHECKING, Any, ClassVar, cast

import numpy as np
import pytest
import torch
from rerun.experimental.dataloader import (
    BlockShuffle,
    Field,
    NoShuffle,
    NumericDecoder,
    RerunDataLoader,
    RerunIterableDataset,
    RerunMapDataset,
    SampleShuffle,
    ShuffleStrategy,
    _iterable_dataset as iterable_dataset,
    _map_dataset as map_dataset,
)
from rerun.experimental.dataloader._issues import Reason, _Missing
from rerun.experimental.dataloader._sample_index import SampleIndex, SegmentMetadata
from torch.utils.data import DataLoader, DistributedSampler, Sampler

if TYPE_CHECKING:
    from collections.abc import Iterable

    from rerun.experimental.dataloader._config import DataSource
    from rerun.experimental.dataloader.decoders._base import DecodedSample

pytestmark = [
    pytest.mark.filterwarnings("ignore::RuntimeWarning"),  # fork-safety and skipped-sample warnings
    pytest.mark.usefixtures("stub_catalog"),
]


# 12 samples across two segments, with globally unique anchors so a sample is identified by its anchor.
SEGMENT_IDS = ["a"] * 8 + ["b"] * 4
ANCHORS = [*range(8), *range(100, 104)]
SEED = 3
FETCH_BLOCK_SIZE = 4

_SOURCE = cast(
    "DataSource",
    SimpleNamespace(
        dataset=SimpleNamespace(
            catalog=SimpleNamespace(url="rerun+http://fake", _internal=SimpleNamespace(token=None)), name="ds", id="id"
        ),
        curation=None,
        segments=None,
        _content_filters=None,
    ),
)
_FIELDS = {"x": Field("/e:Scalars:scalars", decode=NumericDecoder())}

# Only `BlockShuffle` can carry an emission buffer; the other strategies emit in fetch order.
_STRATEGIES = [
    pytest.param(NoShuffle(), id="no-shuffle"),
    pytest.param(SampleShuffle(), id="uniform"),
    pytest.param(BlockShuffle(), id="block"),
    pytest.param(BlockShuffle(buffer_size=6), id="block+buffer"),
    pytest.param(BlockShuffle(buffer_size=6, min_fill=1), id="block+buffer+min_fill"),
]


def _build_live(strategy: ShuffleStrategy) -> RerunIterableDataset:
    ds = RerunIterableDataset(
        _SOURCE,
        "t",
        _FIELDS,
        fetch_block_size=FETCH_BLOCK_SIZE,
        shuffle_strategy=strategy,
    )
    ds.set_epoch(SEED)
    return ds


def _stub_catalog(monkeypatch: pytest.MonkeyPatch) -> None:
    """Skip the server: index the fake dataset locally and fetch nothing."""
    sample_index = SampleIndex([
        SegmentMetadata(segment_id="a", index_start=0, index_end=7, num_samples=8),
        SegmentMetadata(segment_id="b", index_start=100, index_end=103, num_samples=4),
    ])
    for module in (iterable_dataset, map_dataset):
        monkeypatch.setattr(module, "_validate_source_schema", lambda *_a, **_k: None)
        monkeypatch.setattr(
            module,
            "_locate_samples",
            lambda indices, **_: [
                (
                    SegmentMetadata(segment_id=SEGMENT_IDS[int(i)], index_start=0, index_end=0, num_samples=0),
                    int(ANCHORS[int(i)]),
                )
                for i in indices
            ],
        )
        monkeypatch.setattr(module, "_fetch_queries_parallel", lambda *_a, **_k: [])
    monkeypatch.setattr(iterable_dataset.SampleIndex, "build", lambda *_a, **_k: sample_index)
    monkeypatch.setattr(
        iterable_dataset._WorkerConnection,
        "ensure",
        lambda self: (None, {k: f.decode for k, f in self._fields.items()}),
    )


_NEEDS_FORK = pytest.mark.skipif(
    "fork" not in multiprocessing.get_all_start_methods(), reason="the catalog stubs need fork"
)


@pytest.fixture
def stub_catalog(monkeypatch: pytest.MonkeyPatch) -> set[int]:
    """Decode each sample to its anchor; anchors added to the returned set decode to nothing."""
    missing: set[int] = set()
    for module in (iterable_dataset, map_dataset):
        monkeypatch.setattr(module, "_resolve_decode_requests_in_block", lambda indexed, **_: indexed)
        monkeypatch.setattr(
            module,
            "_decode_iter",
            lambda *, prepared, **_: (
                {
                    "anchor": int(t.index_value),
                    "x": _Missing(Reason.NO_VALUE) if int(t.index_value) in missing else torch.ones(1),
                }
                for t in prepared.targets
            ),
        )
    _stub_catalog(monkeypatch)
    return missing


def _anchors(samples: Iterable[DecodedSample]) -> list[int]:
    return [cast("int", s["anchor"]) for s in samples]


def _saved(state: dict[str, Any]) -> dict[str, Any]:
    """Round-trip a state through `torch.save` and a `weights_only` load, as a checkpoint would."""
    buffer = io.BytesIO()
    torch.save(state, buffer)
    buffer.seek(0)
    return cast("dict[str, Any]", torch.load(buffer, weights_only=True))


def _state_after(strategy: ShuffleStrategy, num_consumed: int) -> tuple[list[int], dict[str, Any]]:
    """Consume `num_consumed` samples and return them with the state, round-tripped through a checkpoint."""
    ds = _build_live(strategy)
    it = iter(ds)
    consumed = [cast("int", next(it)["anchor"]) for _ in range(num_consumed)]
    return consumed, _saved(ds.state_dict())


@pytest.mark.parametrize("missing", [set(), {2, 5, 101}], ids=["complete", "incomplete"])
@pytest.mark.parametrize("strategy", _STRATEGIES)
def test_resume_continues_the_epoch_exactly(
    stub_catalog: set[int], strategy: ShuffleStrategy, missing: set[int]
) -> None:
    stub_catalog.update(missing)
    full = _anchors(_build_live(strategy))
    assert sorted(full) == sorted(set(ANCHORS) - missing)

    for num_consumed in range(len(full) + 1):
        consumed, state = _state_after(strategy, num_consumed)
        resumed = _build_live(strategy)
        resumed.load_state_dict(state)
        assert consumed + _anchors(resumed) == full, f"resume after {num_consumed} samples diverged"


def test_resume_in_another_epoch_raises() -> None:
    strategy = BlockShuffle(buffer_size=6)
    for num_consumed in (2, len(ANCHORS)):
        _, state = _state_after(strategy, num_consumed)
        later = _build_live(strategy)
        later.set_epoch(SEED + 1)
        later.load_state_dict(state)
        with pytest.raises(ValueError, match=rf"set_epoch\({SEED}\)"):
            iter(later)


def test_resume_over_different_samples_raises(monkeypatch: pytest.MonkeyPatch) -> None:
    _, state = _state_after(BlockShuffle(buffer_size=6), 2)

    # Same segments and sample counts, but segment "b" now covers other index values.
    shifted = SampleIndex([
        SegmentMetadata(segment_id="a", index_start=0, index_end=7, num_samples=8),
        SegmentMetadata(segment_id="b", index_start=200, index_end=203, num_samples=4),
    ])
    monkeypatch.setattr(iterable_dataset.SampleIndex, "build", lambda *_a, **_k: shifted)
    resumed = _build_live(BlockShuffle(buffer_size=6))
    assert len(resumed) == len(ANCHORS)
    resumed.load_state_dict(state)
    with pytest.raises(ValueError, match="the samples differ"):
        iter(resumed)


class _Reversed(ShuffleStrategy):
    """A custom strategy that is not a dataclass, so it has no default `config()`."""

    RECIPE_TAG: ClassVar[str] = "reversed"

    def epoch_order(
        self,
        sample_index: SampleIndex,
        *,
        fetch_block_size: int,  # noqa: ARG002
        seed: int,  # noqa: ARG002
    ) -> tuple[np.ndarray, np.ndarray]:
        total = int(sample_index.segment_offsets[-1])
        return np.arange(total - 1, -1, -1, dtype=np.int64), np.arange(1, total + 1, dtype=np.int64)


class _ConfiguredReversed(_Reversed):
    def config(self) -> dict[str, Any]:
        return {}


def test_custom_strategy_resumes_with_a_new_instance() -> None:
    full = _anchors(_build_live(_ConfiguredReversed()))
    consumed, state = _state_after(_ConfiguredReversed(), 5)
    resumed = _build_live(_ConfiguredReversed())
    resumed.load_state_dict(state)
    assert consumed + _anchors(resumed) == full


def test_custom_strategy_without_config_cannot_checkpoint() -> None:
    ds = _build_live(_Reversed())
    assert sorted(_anchors(ds)) == sorted(ANCHORS)
    with pytest.raises(NotImplementedError, match="config"):
        ds.state_dict()


@_NEEDS_FORK
def test_set_epoch_reaches_persistent_workers() -> None:
    ds = _build_live(SampleShuffle())
    loader = DataLoader(
        ds,
        batch_size=len(ANCHORS),
        num_workers=2,
        persistent_workers=True,
        multiprocessing_context="fork",  # carries the catalog stubs into the workers
        collate_fn=lambda samples: [int(s["anchor"]) for s in samples],
    )

    orders: list[list[int]] = []
    for epoch in range(3):
        ds.set_epoch(epoch)
        orders.append([anchor for batch in loader for anchor in batch])

    assert all(sorted(order) == sorted(ANCHORS) for order in orders)
    assert len({tuple(order) for order in orders}) == 3, "persistent workers ignored set_epoch"


_NUM_WORKERS = [0, pytest.param(2, marks=_NEEDS_FORK), pytest.param(3, marks=_NEEDS_FORK)]


def _loader(
    strategy: ShuffleStrategy, num_workers: int, *, epoch: int = SEED, **kwargs: Any
) -> RerunDataLoader[RerunIterableDataset]:
    ds = _build_live(strategy)
    ds.set_epoch(epoch)
    return RerunDataLoader(
        ds,
        batch_size=2,
        num_workers=num_workers,
        multiprocessing_context="fork" if num_workers else None,  # carries the catalog stubs into the workers
        collate_fn=_anchors,
        **kwargs,
    )


def _loader_state_after(loader: RerunDataLoader[Any], num_batches: int) -> tuple[list[list[int]], dict[str, Any]]:
    """Consume `num_batches` batches and return them with the state, round-tripped through a checkpoint."""
    it = iter(loader)
    consumed = [next(it) for _ in range(num_batches)]
    return consumed, _saved(loader.state_dict())


@pytest.mark.parametrize("num_workers", _NUM_WORKERS)
@pytest.mark.parametrize("strategy", [SampleShuffle(), BlockShuffle(buffer_size=6)], ids=["uniform", "block+buffer"])
def test_loader_resume_continues_the_epoch_exactly(
    stub_catalog: set[int], strategy: ShuffleStrategy, num_workers: int
) -> None:
    stub_catalog.update({2, 5, 101})
    full = list(_loader(strategy, num_workers))
    assert sorted(anchor for batch in full for anchor in batch) == sorted(set(ANCHORS) - stub_catalog)

    for num_batches in range(len(full) + 1):
        consumed, state = _loader_state_after(_loader(strategy, num_workers), num_batches)
        resumed = _loader(strategy, num_workers)
        resumed.load_state_dict(state)
        assert consumed + list(resumed) == full, f"resume after {num_batches} batches diverged"


@_NEEDS_FORK
def test_loader_resumes_a_resumed_run_and_then_starts_the_next_epoch() -> None:
    strategy = BlockShuffle(buffer_size=6)
    full = list(_loader(strategy, 3))
    next_epoch = list(_loader(strategy, 3, epoch=SEED + 1))

    first, state = _loader_state_after(_loader(strategy, 3), 1)
    resumed = _loader(strategy, 3)
    resumed.load_state_dict(state)
    assert resumed.state_dict() == state
    second, state = _loader_state_after(resumed, 2)

    resumed = _loader(strategy, 3, persistent_workers=True)
    resumed.load_state_dict(state)
    assert first + second + list(resumed) == full
    resumed.dataset.set_epoch(SEED + 1)
    assert list(resumed) == next_epoch


@_NEEDS_FORK
def test_loader_rejects_a_state_from_another_worker_count() -> None:
    _, state = _loader_state_after(_loader(SampleShuffle(), 2), 1)
    with pytest.raises(ValueError, match="num_workers=2, now 3"):
        _loader(SampleShuffle(), 3).load_state_dict(state)


def test_a_dropped_loader_is_freed_without_the_garbage_collector() -> None:
    """Collected as garbage, a loader's worker queues close before its persistent workers are told to stop."""
    loader = _loader(SampleShuffle(), 0)
    list(loader)
    freed = weakref.ref(loader)

    del loader

    assert freed() is None


def test_loader_rejects_a_dataset_that_cannot_checkpoint() -> None:
    with pytest.raises(NotImplementedError, match="config"):
        _loader(_Reversed(), 0)


@pytest.mark.parametrize(
    ("num_workers", "persistent_workers"),
    [(0, False), pytest.param(2, False, marks=_NEEDS_FORK), pytest.param(2, True, marks=_NEEDS_FORK)],
)
def test_loader_resume_can_be_retried_after_a_setup_error(num_workers: int, *, persistent_workers: bool) -> None:
    strategy = BlockShuffle(buffer_size=6)
    full = list(_loader(strategy, num_workers))
    consumed, state = _loader_state_after(_loader(strategy, num_workers), 2)

    resumed = _loader(strategy, num_workers, epoch=SEED + 1, persistent_workers=persistent_workers)
    resumed.load_state_dict(state)
    with pytest.raises(ValueError, match=rf"set_epoch\({SEED}\)"):
        list(resumed)

    resumed.dataset.set_epoch(SEED)
    assert consumed + list(resumed) == full


def _map_loader(
    num_workers: int = 0,
    *,
    batch_size: int = 2,
    sampler: Sampler[int] | None = None,
    **kwargs: Any,
) -> RerunDataLoader[RerunMapDataset]:
    return RerunDataLoader(
        RerunMapDataset(_SOURCE, "t", _FIELDS),
        batch_size=batch_size,
        shuffle=sampler is None,
        sampler=sampler,
        num_workers=num_workers,
        multiprocessing_context="fork" if num_workers else None,  # carries the catalog stubs into the workers
        collate_fn=_anchors,
        **kwargs,
    )


def _distributed_sampler(epoch: int = SEED) -> DistributedSampler[int]:
    sampler: DistributedSampler[int] = DistributedSampler(
        RerunMapDataset(_SOURCE, "t", _FIELDS), num_replicas=2, rank=1, seed=SEED
    )
    sampler.set_epoch(epoch)
    return sampler


@pytest.mark.parametrize("resumed_workers", _NUM_WORKERS)
@pytest.mark.parametrize("num_workers", _NUM_WORKERS)
def test_map_loader_resume_continues_the_epoch_exactly(
    stub_catalog: set[int], num_workers: int, resumed_workers: int
) -> None:
    stub_catalog.update({2, 5, 101})
    torch.manual_seed(SEED)
    full = list(_map_loader(num_workers))
    assert sorted(anchor for batch in full for anchor in batch) == sorted(ANCHORS)

    for num_batches in range(len(full) + 1):
        torch.manual_seed(SEED)
        consumed, state = _loader_state_after(_map_loader(num_workers), num_batches)
        torch.manual_seed(SEED + 1)  # the sampler's generator comes from the state, not from the global RNG
        resumed = _map_loader(resumed_workers)
        resumed.load_state_dict(state)
        assert consumed + list(resumed) == full, f"resume after {num_batches} batches diverged"


def test_map_loader_resumes_a_resumed_run_and_then_starts_the_next_epoch() -> None:
    torch.manual_seed(SEED)
    uninterrupted = _map_loader()
    full, next_epoch = list(uninterrupted), list(uninterrupted)
    assert full != next_epoch

    torch.manual_seed(SEED)
    first, state = _loader_state_after(_map_loader(), 1)
    resumed = _map_loader()
    resumed.load_state_dict(state)
    assert resumed.state_dict() == state
    second, state = _loader_state_after(resumed, 2)

    resumed = _map_loader()
    resumed.load_state_dict(state)
    assert first + second + list(resumed) == full
    assert list(resumed) == next_epoch


@_NEEDS_FORK
def test_map_loader_resumes_with_a_generator_it_shares_with_the_workers() -> None:
    def loader() -> RerunDataLoader[RerunMapDataset]:
        return _map_loader(2, persistent_workers=True, generator=torch.Generator().manual_seed(SEED))

    uninterrupted = loader()
    epochs = [list(uninterrupted) for _ in range(3)]

    interrupted = loader()
    list(interrupted)
    consumed, state = _loader_state_after(interrupted, 2)
    resumed = loader()
    resumed.load_state_dict(state)
    assert consumed + list(resumed) == epochs[1]
    assert list(resumed) == epochs[2]


def test_map_loader_draws_the_first_epoch_in_the_same_order_as_a_plain_dataloader() -> None:
    torch.manual_seed(SEED)
    plain = DataLoader(RerunMapDataset(_SOURCE, "t", _FIELDS), batch_size=2, shuffle=True, collate_fn=_anchors)
    expected = list(plain)

    torch.manual_seed(SEED)
    assert list(_map_loader()) == expected


@pytest.mark.parametrize("num_workers", [0, pytest.param(2, marks=_NEEDS_FORK)])
def test_map_loader_state_saved_before_the_first_iteration_resumes_as_a_fresh_run(num_workers: int) -> None:
    def loader() -> RerunDataLoader[RerunMapDataset]:
        return _map_loader(num_workers, generator=torch.Generator().manual_seed(SEED))

    full = list(loader())
    state = _saved(loader().state_dict())
    resumed = loader()
    resumed.load_state_dict(state)
    assert list(resumed) == full


@pytest.mark.parametrize("num_workers", [0, pytest.param(2, marks=_NEEDS_FORK)])
def test_map_loader_resume_with_a_distributed_sampler(num_workers: int) -> None:
    full = list(_map_loader(num_workers, sampler=_distributed_sampler()))
    consumed, state = _loader_state_after(_map_loader(num_workers, sampler=_distributed_sampler()), 2)

    sampler = _distributed_sampler(SEED + 1)
    resumed = _map_loader(num_workers, sampler=sampler)
    resumed.load_state_dict(state)
    with pytest.raises(ValueError, match=rf"sampler.set_epoch\({SEED}\)"):
        list(resumed)

    sampler.set_epoch(SEED)
    assert consumed + list(resumed) == full


@pytest.mark.parametrize("num_workers", [0, pytest.param(2, marks=_NEEDS_FORK)])
def test_map_loader_resume_with_another_batch_size_raises(num_workers: int) -> None:
    _, state = _loader_state_after(_map_loader(sampler=_distributed_sampler()), 2)
    resumed = _map_loader(num_workers, batch_size=3, sampler=_distributed_sampler())
    resumed.load_state_dict(state)
    with pytest.raises(ValueError, match="did not repeat the order"):
        list(resumed)


def test_map_loader_resume_over_different_samples_raises(monkeypatch: pytest.MonkeyPatch) -> None:
    _, state = _loader_state_after(_map_loader(), 2)

    shifted = SampleIndex([
        SegmentMetadata(segment_id="a", index_start=0, index_end=7, num_samples=8),
        SegmentMetadata(segment_id="b", index_start=200, index_end=203, num_samples=4),
    ])
    monkeypatch.setattr(map_dataset.SampleIndex, "build", lambda *_a, **_k: shifted)
    with pytest.raises(ValueError, match="the samples differ"):
        _map_loader().load_state_dict(state)


def test_loader_rejects_a_state_from_the_other_dataset_style() -> None:
    _, iterable_state = _loader_state_after(_loader(SampleShuffle(), 0), 1)
    with pytest.raises(ValueError, match="over a RerunIterableDataset"):
        _map_loader().load_state_dict(iterable_state)

    _, map_state = _loader_state_after(_map_loader(), 1)
    with pytest.raises(ValueError, match="over a RerunMapDataset"):
        _loader(SampleShuffle(), 0).load_state_dict(map_state)


def test_loader_rejects_out_of_order_batches() -> None:
    with pytest.raises(ValueError, match="in_order=True"):
        _map_loader(2, in_order=False)
