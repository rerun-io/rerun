"""Tests for the validation of `lengths` in `ComponentColumn.partition`."""

from __future__ import annotations

import numpy as np
import pytest
import rerun as rr


def _positions() -> rr.ComponentColumnList:
    return rr.Points3D.columns(positions=np.arange(15.0).reshape(5, 3))


def test_partition_valid_lengths() -> None:
    column = next(iter(_positions().partition(lengths=[2, 0, 3])))
    assert [len(row) for row in column.as_arrow_array().to_pylist()] == [2, 0, 3]


def test_partition_lengths_sum_too_small() -> None:
    with pytest.raises(ValueError, match="must sum to the length"):
        _positions().partition(lengths=[2, 0, 2])


def test_partition_lengths_sum_too_large() -> None:
    with pytest.raises(ValueError, match="must sum to the length"):
        _positions().partition(lengths=[2, 0, 4])


def test_partition_negative_lengths() -> None:
    with pytest.raises(ValueError, match="non-negative"):
        _positions().partition(lengths=[-1, 6])
