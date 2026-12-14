"""Tests for how the dataloader counts, logs and raises what goes wrong while loading."""

from __future__ import annotations

import logging
import pickle
from types import SimpleNamespace
from typing import TYPE_CHECKING, Any, cast

import pytest
import torch
from rerun.experimental.dataloader import (
    DataLoaderError,
    DataLoaderMetrics,
    IssueCount,
    TooManySkippedSamplesError,
)
from rerun.experimental.dataloader._issues import (
    Reason,
    _Issue,
    _IssueReporter,
    _Missing,
)
from rerun.experimental.dataloader._iterable_dataset import _skip_incomplete

if TYPE_CHECKING:
    from collections.abc import Generator, Iterator

    from rerun.experimental.dataloader._metrics import _WorkerMetricsPublisher
    from rerun.experimental.dataloader._utils import _RawSample

_LOGGER = "rerun.experimental.dataloader"


def test_a_restarted_worker_continues_its_counts(
    monkeypatch: pytest.MonkeyPatch, caplog: pytest.LogCaptureFixture
) -> None:
    metrics = DataLoaderMetrics(max_workers=1, fields=["image"])
    monkeypatch.setattr(torch.utils.data, "get_worker_info", lambda: SimpleNamespace(id=0))

    def restarted_worker() -> _WorkerMetricsPublisher:
        return cast("_WorkerMetricsPublisher", pickle.loads(pickle.dumps(metrics._worker_publisher())))

    try:
        with caplog.at_level(logging.WARNING, logger=_LOGGER):
            for _epoch in range(3):
                publisher = restarted_worker()
                _IssueReporter(publisher).report(_Issue(Reason.NO_VALUE, field="image"))
                publisher.close()

        assert len(caplog.records) == 1
        assert metrics.issues() == [
            IssueCount(reason="no_value", outcome="skipped", field="image", count=3, wait_secs=None)
        ]
    finally:
        metrics.close()


class _AlwaysIncomplete(torch.utils.data.IterableDataset[Any]):
    def __iter__(self) -> Iterator[Any]:
        incomplete: _RawSample = {"image": _Missing(Reason.NO_VALUE)}
        samples: Generator[_RawSample, None, None] = (sample for sample in [incomplete])
        return _skip_incomplete(samples, max_consecutive_skipped_samples=0)


def test_an_error_raised_in_a_worker_keeps_its_type_and_message() -> None:
    loader = torch.utils.data.DataLoader(
        _AlwaysIncomplete(), batch_size=None, num_workers=1, multiprocessing_context="spawn"
    )

    with pytest.raises(DataLoaderError, match="Exceeded max_consecutive_skipped_samples=0") as raised:
        list(loader)

    assert type(raised.value) is TooManySkippedSamplesError
