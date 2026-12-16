"""A `DataLoader` that can resume a `RerunIterableDataset` or `RerunMapDataset` mid-epoch."""

from __future__ import annotations

import copy
import hashlib
import itertools
import weakref
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Generic, TypeVar

import numpy as np
import torch
from torch.utils.data import BatchSampler, DataLoader, get_worker_info

from ._iterable_dataset import RerunIterableDataset, _LoaderResume
from ._map_dataset import RerunMapDataset

_DatasetT = TypeVar("_DatasetT", RerunIterableDataset, RerunMapDataset)

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Iterator


@dataclass
class _WorkerState:
    """A worker's dataset state; a plain object, so that `pin_memory` does not walk it."""

    worker: int
    state: dict[str, Any]


class _WithWorkerState:
    """Collates in a `DataLoader` worker, attaching that worker's dataset state as of the end of the batch."""

    def __init__(self, collate_fn: Callable[[Any], Any]) -> None:
        self._collate_fn = collate_fn

    def __call__(self, samples: object) -> tuple[Any, _WorkerState]:
        worker_info = get_worker_info()
        assert worker_info is not None
        state = worker_info.dataset.state_dict()  # type: ignore[attr-defined]
        return self._collate_fn(samples), _WorkerState(state["setup"]["worker"], state)


class _ResumeWorkers:
    """A `worker_init_fn` that hands each worker's dataset copy the resume it starts from, then runs the wrapped one."""

    def __init__(self, worker_init_fn: Callable[[int], None] | None) -> None:
        self._worker_init_fn = worker_init_fn
        # Read by the workers an iteration starts; persistent workers that are already running never see it again.
        self.resume: _LoaderResume | None = None

    def __call__(self, worker_id: int) -> None:
        worker_info = get_worker_info()
        assert worker_info is not None
        worker_info.dataset._loader_resume = self.resume  # type: ignore[attr-defined]
        if self._worker_init_fn is not None:
            self._worker_init_fn(worker_id)


class _IterableResume:
    """Resumes a `RerunIterableDataset`, whose progress lives in each worker's copy of the dataset."""

    def __init__(self, loader: DataLoader[Any], dataset: RerunIterableDataset) -> None:
        # Weak, so that a dropped loader is freed at once: collected as garbage, its worker queues would close
        # before its persistent workers are told to stop.
        self._loader = weakref.ref(loader)
        self._num_workers = loader.num_workers
        self._dataset = dataset
        # Per worker, the state attached to the last batch the training loop received from it.
        self._worker_states: dict[int, dict[str, Any]] = {}
        self._next_worker = 0
        self._pending: _LoaderResume | None = None
        self.worker_init_fn = _ResumeWorkers(loader.worker_init_fn)

    def iterate(self, start: Callable[[], Iterator[Any]]) -> Iterator[Any]:
        if self._num_workers == 0:
            return start()

        resume = self._pending
        if resume is not None:
            # A worker's check fails only after it has consumed the resume, so a retry would restart the epoch.
            self._dataset._check_loader_resume(resume.worker_states, self._num_workers)
            self._pending = None
        else:
            self._worker_states = {}
            self._next_worker = 0
        self.worker_init_fn.resume = resume
        return self._track(start())

    def _track(self, batches: Iterator[tuple[Any, _WorkerState]]) -> Iterator[Any]:
        for batch, tag in batches:
            self._worker_states[tag.worker] = tag.state
            self._next_worker = (tag.worker + 1) % self._num_workers
            yield batch

    def state_dict(self) -> dict[str, Any]:
        num_workers = self._num_workers
        if num_workers == 0:
            workers = {0: self._dataset.state_dict()}
        else:
            workers = copy.deepcopy(self._worker_states)
        return {"num_workers": num_workers, "next_worker": self._next_worker, "workers": workers}

    def load_state_dict(self, state_dict: dict[str, Any]) -> None:
        if "map" in state_dict:
            raise ValueError("Cannot resume: the state was saved by a RerunDataLoader over a RerunMapDataset")
        num_workers = self._num_workers
        if state_dict["num_workers"] != num_workers:
            raise ValueError(
                f"Cannot resume: the state was saved with num_workers={state_dict['num_workers']}, now {num_workers}"
            )
        loader = self._loader()
        if loader is not None and loader._iterator is not None:
            raise RuntimeError("load_state_dict must be called before the loader's persistent workers have started")

        workers = state_dict["workers"]
        if num_workers == 0:
            if 0 in workers:
                self._dataset.load_state_dict(workers[0])
            return
        self._worker_states = copy.deepcopy(workers)
        self._next_worker = state_dict["next_worker"]
        self._pending = _LoaderResume(first_worker=self._next_worker, worker_states=dict(self._worker_states))


def _seeded_generator() -> torch.Generator:
    """A generator seeded from torch's global RNG, the way a sampler without a generator seeds itself."""
    generator = torch.Generator()
    generator.manual_seed(int(torch.empty((), dtype=torch.int64).random_().item()))
    return generator


def _digest_batch(digest: Any, batch: object) -> None:  # noqa: ANN401
    indices = np.asarray(batch, dtype=np.int64).reshape(-1)
    digest.update(len(indices).to_bytes(8, "little"))
    digest.update(indices.tobytes())


@dataclass(frozen=True)
class _MapCheckpoint:
    """The parsed form of a map-style `RerunDataLoader` state."""

    num_batches: int
    order_digest: str
    sampler_epoch: int | None
    # `None` if the state was saved before the loader was first iterated: nothing had been drawn yet,
    # so the resumed run draws as a fresh run would.
    generator_states: list[bytes] | None
    sample_index: str

    def to_state_dict(self) -> dict[str, Any]:
        return {
            "num_batches": self.num_batches,
            "order_digest": self.order_digest,
            "sampler_epoch": self.sampler_epoch,
            "generator_states": None if self.generator_states is None else list(self.generator_states),
            "sample_index": self.sample_index,
        }

    @classmethod
    def from_state_dict(cls, state: dict[str, Any]) -> _MapCheckpoint:
        generator_states = state["generator_states"]
        return cls(
            num_batches=state["num_batches"],
            order_digest=state["order_digest"],
            sampler_epoch=state["sampler_epoch"],
            generator_states=None if generator_states is None else list(generator_states),
            sample_index=state["sample_index"],
        )


@dataclass
class _MapIteration:
    """How far the training loop has got through one iteration of a map-style loader."""

    received: int = 0
    # Set once the iteration has begun.
    sampler_epoch: int | None = None
    generator_states: list[bytes] | None = None
    # The running digest of the drawn batch indices after each batch count, for the counts not yet received.
    digests: dict[int, Any] = field(default_factory=dict)


class _ReplayingSampler:
    """
    Resumes a `RerunMapDataset` as the loader's index sampler: it records the order each iteration draws, and replays one.

    It captures the sampler's generators after the `DataLoader` has drawn its worker seed, so a resume that
    restores them there draws the same order regardless of what the `DataLoader` drew from them before.
    A sampler without a generator gets one when it first draws, seeded from torch's global RNG at the point
    where the sampler would seed itself, so the first epoch's order matches a plain `DataLoader`'s for the same seed.
    The generator then carries over to later epochs, which keeps their order in the saved state.
    """

    def __init__(self, inner: Iterable[Any], order_sampler: object, dataset: RerunMapDataset) -> None:
        self._inner = inner
        self._order_sampler = order_sampler
        self._dataset = dataset
        generator = getattr(order_sampler, "generator", None)
        self._seeds_generator = hasattr(order_sampler, "generator") and generator is None
        self._num_generators = 1 if self._seeds_generator or isinstance(generator, torch.Generator) else 0
        self._iteration = _MapIteration()
        # Kept until a replay has confirmed it, so that a failed resume can be retried.
        self._pending: _MapCheckpoint | None = None

    def __len__(self) -> int:
        return len(self._inner)  # type: ignore[arg-type]

    def _generators(self) -> list[torch.Generator]:
        generator = getattr(self._order_sampler, "generator", None)
        return [generator] if self._num_generators == 1 and isinstance(generator, torch.Generator) else []

    def _sampler_epoch(self) -> int | None:
        epoch = getattr(self._order_sampler, "epoch", None)
        return epoch if isinstance(epoch, int) else None

    def _check(self, checkpoint: _MapCheckpoint, *, epoch: bool) -> None:
        """
        Raise unless `checkpoint` can be replayed by this loader as it is set up now, at its epoch if `epoch`.

        Parameters
        ----------
        checkpoint:
            The parsed loader state to validate.
        epoch:
            Whether to also require that the sampler is at the epoch the state was saved in.

        """
        if checkpoint.sample_index != self._dataset.sample_index._fingerprint:
            raise ValueError(
                "Cannot resume: the samples differ from those the state was saved with "
                "(a different curation, segment selection, timeline sampling, or set of recordings)"
            )
        if checkpoint.generator_states is not None and len(checkpoint.generator_states) != self._num_generators:
            raise ValueError("Cannot resume: the state was saved with a different sampler")
        current = self._sampler_epoch()
        if epoch and checkpoint.sampler_epoch != current:
            raise ValueError(
                f"Cannot resume: the state was saved in sampler epoch {checkpoint.sampler_epoch}, but the sampler is "
                f"at epoch {current}. Call sampler.set_epoch({checkpoint.sampler_epoch}) before resuming."
            )

    def _checkpoint(self) -> _MapCheckpoint:
        if self._pending is not None:
            return self._pending
        iteration = self._iteration
        if iteration.generator_states is None:
            return _MapCheckpoint(
                num_batches=0,
                order_digest=hashlib.blake2b(digest_size=16).hexdigest(),
                sampler_epoch=self._sampler_epoch(),
                generator_states=None,
                sample_index=self._dataset.sample_index._fingerprint,
            )
        return _MapCheckpoint(
            num_batches=iteration.received,
            order_digest=iteration.digests[iteration.received].hexdigest(),
            sampler_epoch=iteration.sampler_epoch,
            generator_states=iteration.generator_states,
            sample_index=self._dataset.sample_index._fingerprint,
        )

    def _begin(self, iteration: _MapIteration) -> None:
        """Restore the sampler's generators if resuming, and capture them, once per iteration."""
        if iteration.generator_states is not None:
            return
        if self._seeds_generator and self._order_sampler.generator is None:  # type: ignore[attr-defined]
            self._order_sampler.generator = _seeded_generator()  # type: ignore[attr-defined]
        resume = self._pending
        if resume is not None and resume.generator_states is not None:
            for generator, state in zip(self._generators(), resume.generator_states, strict=True):
                generator.set_state(torch.frombuffer(bytearray(state), dtype=torch.uint8))
        iteration.sampler_epoch = self._sampler_epoch()
        iteration.generator_states = [g.get_state().numpy().tobytes() for g in self._generators()]

    def iterate(self, start: Callable[[], Iterator[Any]]) -> Iterator[Any]:
        resume = self._pending
        if resume is not None:
            self._check(resume, epoch=True)
        iteration = _MapIteration(received=resume.num_batches if resume is not None else 0)
        if resume is None:
            iteration.digests[0] = hashlib.blake2b(digest_size=16)
        self._iteration = iteration
        batches = start()
        # Without workers nothing has been drawn from the sampler yet; begin now, so that a state saved
        # before the first batch already pins the order.
        self._begin(iteration)
        return self._track(batches, iteration)

    @staticmethod
    def _track(batches: Iterator[Any], iteration: _MapIteration) -> Iterator[Any]:
        for batch in batches:
            iteration.digests.pop(iteration.received, None)
            iteration.received += 1
            yield batch

    def state_dict(self) -> dict[str, Any]:
        return {"map": self._checkpoint().to_state_dict()}

    def load_state_dict(self, state_dict: dict[str, Any]) -> None:
        if "map" not in state_dict:
            raise ValueError("Cannot resume: the state was saved by a RerunDataLoader over a RerunIterableDataset")
        checkpoint = _MapCheckpoint.from_state_dict(state_dict["map"])
        self._check(checkpoint, epoch=False)
        self._pending = checkpoint

    def __iter__(self) -> Iterator[Any]:
        iteration = self._iteration
        self._begin(iteration)
        resume = self._pending

        digest = hashlib.blake2b(digest_size=16)
        batches = iter(self._inner)
        count = 0
        if resume is not None:
            for batch in itertools.islice(batches, resume.num_batches):
                _digest_batch(digest, batch)
                count += 1
            if count != resume.num_batches or digest.hexdigest() != resume.order_digest:
                raise ValueError(
                    "Cannot resume: the sampler did not repeat the order the state was saved with "
                    "(a different batch size, sampler, or DDP world size, or a sampler whose order is not reproducible)"
                )
            self._pending = None
        iteration.digests[count] = digest.copy()

        for batch in batches:
            _digest_batch(digest, batch)
            count += 1
            iteration.digests[count] = digest.copy()
            yield batch


class RerunDataLoader(DataLoader[Any], Generic[_DatasetT]):
    """
    A `DataLoader` over a Rerun dataset that can resume an epoch mid-way.

    Works with [`RerunIterableDataset`][rerun.experimental.dataloader.RerunIterableDataset]
    and [`RerunMapDataset`][rerun.experimental.dataloader.RerunMapDataset].
    `state_dict` covers exactly the batches the training loop has received, however far the workers have run ahead.
    Takes the same arguments as `torch.utils.data.DataLoader`, except that it needs `in_order=True`.

    For a `RerunMapDataset`, a resume replays the sampler's order for the epoch and skips the batches
    already received, without fetching them.
    A sampler that draws from a `torch.Generator` (such as `RandomSampler`, which `shuffle=True` creates)
    has that generator saved with the state; one without a generator is given one when it first draws,
    seeded from torch's global RNG.
    Other samplers, such as `DistributedSampler`, must draw the same order again for the same epoch.

    Raises
    ------
    TypeError
        If `dataset` is neither a `RerunIterableDataset` nor a `RerunMapDataset`.
    ValueError
        If `in_order` is `False`.
    NotImplementedError
        If the dataset can't be checkpointed: a `RerunIterableDataset` with a custom shuffle strategy without
        [`config`][rerun.experimental.dataloader.ShuffleStrategy.config].

    """

    dataset: _DatasetT  # ty: ignore[incompatible-mutable-override]

    def __init__(self, dataset: _DatasetT, *args: Any, **kwargs: Any) -> None:
        if not isinstance(dataset, (RerunIterableDataset, RerunMapDataset)):
            raise TypeError(
                f"RerunDataLoader needs a RerunIterableDataset or RerunMapDataset, got {type(dataset).__name__}"
            )
        if isinstance(dataset, RerunIterableDataset):
            dataset.state_dict()  # raises if the dataset can't be checkpointed
        super().__init__(dataset, *args, **kwargs)
        if not self.in_order:
            raise ValueError("RerunDataLoader needs in_order=True to know which batches the training loop received")

        self._resume: _IterableResume | _ReplayingSampler
        if isinstance(dataset, RerunMapDataset):
            inner = super()._index_sampler
            order_sampler = inner.sampler if isinstance(inner, BatchSampler) else inner
            self._resume = _ReplayingSampler(inner, order_sampler, dataset)
        else:
            self._resume = _IterableResume(self, dataset)
            if self.num_workers > 0:
                self.collate_fn = _WithWorkerState(self.collate_fn)
                self.worker_init_fn = self._resume.worker_init_fn

    @property
    def _index_sampler(self) -> Any:  # noqa: ANN401
        # Overrides a private `DataLoader` property: its iterators draw every iteration's batch indices from it,
        # and it is the only place to intercept them without changing `sampler`, `batch_sampler` or `batch_size`.
        resume = getattr(self, "_resume", None)
        return resume if isinstance(resume, _ReplayingSampler) else super()._index_sampler

    def __iter__(self) -> Iterator[Any]:  # type: ignore[override]  # ty: ignore[incompatible-method-override]
        return self._resume.iterate(super().__iter__)

    def state_dict(self) -> dict[str, Any]:
        """Where the training loop is in the current epoch, for [`load_state_dict`][rerun.experimental.dataloader.RerunDataLoader.load_state_dict]."""
        return self._resume.state_dict()

    def load_state_dict(self, state_dict: dict[str, Any]) -> None:
        """
        Make the next iteration continue from a [`state_dict`][rerun.experimental.dataloader.RerunDataLoader.state_dict].

        Call it before the loader is first iterated, at the epoch the state was saved in.
        For a `RerunIterableDataset`, the setup must be the same as
        [`RerunIterableDataset.load_state_dict`][rerun.experimental.dataloader.RerunIterableDataset.load_state_dict] requires.
        For a `RerunMapDataset`, the samples, sampler, batch size, and DDP world size must be the same,
        and `num_workers` may differ.
        """
        self._resume.load_state_dict(state_dict)
