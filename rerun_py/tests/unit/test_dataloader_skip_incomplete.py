"""Tests for the iterable dataloader's missing-sample handling."""

from __future__ import annotations

import logging
from typing import TYPE_CHECKING

import pytest
import torch
from rerun.experimental.dataloader import (
    DataLoaderMetrics,
    IssueCount,
    TooManySkippedSamplesError,
)
from rerun.experimental.dataloader._issues import Reason, _Missing
from rerun.experimental.dataloader._iterable_dataset import _skip_incomplete

if TYPE_CHECKING:
    from collections.abc import Generator

    from rerun.experimental.dataloader._utils import _RawSample


_NO_VALUE = _Missing(Reason.NO_VALUE)


def _stream(
    *samples: _RawSample,
) -> Generator[_RawSample, None, None]:
    yield from samples


def _complete(value: float = 1.0) -> _RawSample:
    return {"image": torch.full((3, 2, 2), value), "action": torch.full((7,), value)}


def test_drops_missing_but_keeps_valid_empty_tensors() -> None:
    incomplete: _RawSample = {"image": _NO_VALUE, "action": torch.ones(7)}
    valid_empty: _RawSample = {
        "image": torch.empty(0, 3, 2, 2),
        "action": torch.ones(7),
    }

    kept = list(_skip_incomplete(_stream(_complete(1.0), incomplete, _complete(2.0), valid_empty)))

    assert len(kept) == 3
    assert kept[-1] is valid_empty


def test_records_one_skipped_sample_when_multiple_fields_are_missing() -> None:
    metrics = DataLoaderMetrics(max_workers=1, fields=["image", "action"])
    try:
        missing_both: _RawSample = {"image": _NO_VALUE, "action": _NO_VALUE}
        missing_action: _RawSample = {"image": torch.ones(3, 2, 2), "action": _NO_VALUE}
        kept = list(
            _skip_incomplete(
                _stream(missing_both, _complete(), missing_both, missing_action),
                metrics=metrics._worker_publisher(),
            )
        )

        assert len(kept) == 1
        assert metrics.summary() == {"skipped_samples": 3.0}
        assert metrics.issues() == [
            IssueCount(reason="no_value", outcome="skipped", field="image", count=2, wait_secs=None),
            IssueCount(reason="no_value", outcome="skipped", field="action", count=3, wait_secs=None),
        ]
    finally:
        metrics.close()


def test_logs_where_the_first_and_then_every_tenfold_skip_of_a_field_was(caplog: pytest.LogCaptureFixture) -> None:
    def incomplete(index_value: int) -> _RawSample:
        return {"image": _Missing(Reason.NO_VALUE, "episode_7", index_value), "action": torch.ones(7)}

    samples = _stream(*(incomplete(index_value) for index_value in range(1, 121)))

    with caplog.at_level(logging.WARNING, logger="rerun.experimental.dataloader"):
        assert list(_skip_incomplete(samples)) == []

    assert [record.getMessage() for record in caplog.records] == [
        (
            "Skipped a sample: no value for field 'image' (segment 'episode_7', index 1). "
            "Further occurrences are counted in `dataset.metrics.issues()`, and logged at 10, 100, and so on."
        ),
        "Skipped a sample: no value for field 'image' (segment 'episode_7', index 10) (10 so far)",
        "Skipped a sample: no value for field 'image' (segment 'episode_7', index 100) (100 so far)",
    ]


def test_default_consecutive_skip_limit_is_1000() -> None:
    incomplete: _RawSample = {"image": _NO_VALUE, "action": torch.ones(7)}

    with pytest.raises(RuntimeError, match="Exceeded max_consecutive_skipped_samples=1000"):
        list(_skip_incomplete(_stream(*(incomplete for _ in range(1001)))))


def test_allows_exactly_the_configured_number_of_consecutive_skipped_samples() -> None:
    incomplete: _RawSample = {"image": _NO_VALUE, "action": torch.ones(7)}

    kept = list(
        _skip_incomplete(
            _stream(incomplete, incomplete, _complete()),
            max_consecutive_skipped_samples=2,
        )
    )

    assert len(kept) == 1


def test_valid_sample_resets_consecutive_skip_count() -> None:
    incomplete: _RawSample = {"image": _NO_VALUE, "action": torch.ones(7)}

    kept = list(
        _skip_incomplete(
            _stream(incomplete, _complete(1.0), incomplete, _complete(2.0)),
            max_consecutive_skipped_samples=1,
        )
    )

    assert len(kept) == 2


def test_zero_skip_budget_raises_on_the_first_incomplete_sample() -> None:
    samples = _skip_incomplete(
        _stream(_complete(), {"image": _NO_VALUE, "action": torch.ones(7)}),
        max_consecutive_skipped_samples=0,
    )

    assert isinstance(next(samples)["image"], torch.Tensor)
    with pytest.raises(TooManySkippedSamplesError, match="Exceeded max_consecutive_skipped_samples=0"):
        next(samples)


def test_none_skip_budget_allows_an_arbitrary_incomplete_run() -> None:
    incomplete: _RawSample = {"image": _NO_VALUE, "action": torch.ones(7)}
    valid = _complete()

    kept = list(
        _skip_incomplete(
            _stream(*(incomplete for _ in range(1001)), valid),
            max_consecutive_skipped_samples=None,
        )
    )

    assert kept == [valid]


def test_raises_after_consecutive_skip_limit_with_per_field_counts() -> None:
    missing_image: _RawSample = {"image": _NO_VALUE, "action": torch.ones(7)}
    missing_both: _RawSample = {"image": _NO_VALUE, "action": _NO_VALUE}

    with pytest.raises(RuntimeError, match="Exceeded max_consecutive_skipped_samples=1") as error:
        list(
            _skip_incomplete(
                _stream(missing_image, missing_both),
                max_consecutive_skipped_samples=1,
            )
        )

    assert "2 total; missing fields: action=1, image=2" in str(error.value)


def test_skip_limit_names_distinct_segments_in_the_current_run() -> None:
    def incomplete(segment: str) -> _RawSample:
        return {"image": _Missing(Reason.NO_VALUE, segment), "action": torch.ones(7)}

    samples = _stream(incomplete("previous"), _complete(), *(incomplete(segment) for segment in "bbacdef"))
    with pytest.raises(TooManySkippedSamplesError, match=r"from segments b, a, c, d, e and 1 more\."):
        list(_skip_incomplete(samples, max_consecutive_skipped_samples=6))


def test_rejects_a_negative_skip_budget() -> None:
    with pytest.raises(ValueError, match="max_consecutive_skipped_samples must be non-negative"):
        list(_skip_incomplete(_stream(), max_consecutive_skipped_samples=-1))


def test_closes_the_source_when_the_consumer_stops_early() -> None:
    closed = False

    def source() -> Generator[_RawSample, None, None]:
        nonlocal closed
        try:
            while True:
                yield _complete()
        finally:
            closed = True

    samples = _skip_incomplete(source())
    next(samples)
    samples.close()

    assert closed
