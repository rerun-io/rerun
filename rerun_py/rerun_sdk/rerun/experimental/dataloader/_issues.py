"""Reporting of what went wrong while loading, for everything that doesn't end the run."""

from __future__ import annotations

import logging
import threading
from dataclasses import dataclass
from enum import Enum
from typing import TYPE_CHECKING, Literal

if TYPE_CHECKING:
    from ._metrics import _WorkerMetricsPublisher
    from ._sample_index import IndexValue

_logger = logging.getLogger(__name__)


class DataLoaderError(RuntimeError):
    """
    Raised when a dataset gives up on loading, after it skipped or retried what it could.

    The message carries everything there is to know: PyTorch rebuilds an error raised in a
    `DataLoader` worker from its type and message alone.
    """


class TooManySkippedSamplesError(DataLoaderError):
    """Raised when a dataset skipped more samples than its `max_consecutive_skipped_samples` allows."""


class Outcome(Enum):
    """What the loader did about an issue."""

    SKIPPED = "skipped"
    """The sample was dropped at read time."""

    RETRIED = "retried"
    """An operation was repeated, and no sample was lost."""

    @property
    def summary(self) -> str:
        match self:
            case Outcome.SKIPPED:
                return "Skipped a sample"
            case Outcome.RETRIED:
                return "Retried"


class Reason(Enum):
    """
    Why an issue happened.

    The order of the reasons is the layout of the shared metrics table.
    """

    NO_VALUE = "no_value"

    @property
    def outcome(self) -> Outcome:
        match self:
            case Reason.NO_VALUE:
                return Outcome.SKIPPED

    @property
    def description(self) -> str:
        match self:
            case Reason.NO_VALUE:
                return "no value"

    @property
    def waits(self) -> bool:
        """Whether an issue of this reason spends time waiting."""
        match self:
            case Reason.NO_VALUE:
                return False


@dataclass(frozen=True, slots=True)
class _Issue:
    reason: Reason

    field: str | None = None
    """The field the issue is about, or `None` if it isn't about one."""

    segment_id: str | None = None
    index_value: IndexValue | None = None

    wait_ns: int = 0
    """Nanoseconds spent waiting because of this issue."""


@dataclass(frozen=True, slots=True)
class _Missing:
    """Stands in for a field's value in a sample, and says why there is none."""

    reason: Reason
    segment_id: str | None = None
    index_value: IndexValue | None = None


@dataclass(frozen=True, slots=True)
class IssueCount:
    """How often one kind of issue happened, from [`DataLoaderMetrics.issues`][rerun.experimental.dataloader.DataLoaderMetrics.issues]."""

    reason: Literal["no_value"]
    """Why it happened: `"no_value"` when a field had no value for a sample."""

    outcome: Literal["skipped", "retried"]
    """What the dataset did about it: `"skipped"` the sample, or `"retried"` the read."""

    field: str | None
    """The field it happened for, or `None` if the issue isn't about one field."""

    count: int
    """How many times it happened. A sample that is skipped for two fields counts once for each."""

    wait_secs: float | None
    """The seconds spent waiting because of it, or `None` for a reason that doesn't wait, such as `"no_value"`."""


def _is_power_of_ten(total: int) -> bool:
    return total > 0 and total == 10 ** (len(str(total)) - 1)


def _describe(issue: _Issue, total: int) -> str:
    text = f"{issue.reason.outcome.summary}: {issue.reason.description}"
    if issue.field is not None:
        text += f" for field {issue.field!r}"
    where = []
    if issue.segment_id is not None:
        where.append(f"segment {issue.segment_id!r}")
    if issue.index_value is not None:
        where.append(f"index {issue.index_value}")
    if where:
        text += f" ({', '.join(where)})"
    if total > 1:
        return f"{text} ({total} so far)"
    return f"{text}. Further occurrences are counted in `dataset.metrics.issues()`, and logged at 10, 100, and so on."


class _IssueReporter:
    """
    Counts issues in a dataset's metrics, and logs them.

    Never raises, and never changes which samples a dataset yields: when to give up is up to the caller.
    """

    def __init__(self, metrics: _WorkerMetricsPublisher | None = None) -> None:
        self._metrics = metrics

        # Counts of the issues that `metrics` could not take.
        self._unpublished: dict[tuple[Reason, str | None], int] = {}
        self._lock = threading.Lock()

    def record(self, issue: _Issue) -> int:
        """
        Count `issue` without logging it, for a caller that logs a whole episode itself.

        Returns how often this process has counted the issue's reason and field so far.
        """
        total = None
        if self._metrics is not None:
            total = self._metrics.record_issue(issue.reason, issue.field, wait_ns=issue.wait_ns)
        if total is None:
            key = (issue.reason, issue.field)
            with self._lock:
                total = self._unpublished[key] = self._unpublished.get(key, 0) + 1
        return total

    def report(self, issue: _Issue) -> None:
        """Count `issue`, and log it if it is the 1st, 10th, 100th, … of its reason and field in this process."""
        total = self.record(issue)
        if _is_power_of_ten(total):
            _logger.warning("%s", _describe(issue, total))
