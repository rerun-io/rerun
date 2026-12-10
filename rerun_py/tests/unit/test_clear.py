from __future__ import annotations

import warnings

import numpy as np
import rerun as rr
from rerun.components import ClearIsRecursive, ClearIsRecursiveBatch


def test_clear() -> None:
    arch = rr.Clear()
    print(f"{arch}\n")

    assert arch.is_recursive == ClearIsRecursiveBatch([False])


def test_clear_factory_methods() -> None:
    assert rr.Clear(recursive=False) == rr.Clear.flat()  # NOLINT
    assert rr.Clear() == rr.Clear.flat()  # NOLINT


def test_recursive_clears_are_deprecated() -> None:
    with warnings.catch_warnings(record=True) as from_init:
        warnings.simplefilter("always")
        clear_from_init = rr.Clear(recursive=True)

    with warnings.catch_warnings(record=True) as from_factory:
        warnings.simplefilter("always")
        clear_from_factory = rr.Clear.recursive()  # ty: ignore[deprecated]

    assert clear_from_init == clear_from_factory
    assert clear_from_init.is_recursive == ClearIsRecursiveBatch([True])

    # Both forms warn once, with the same message, pointing at the caller.
    for caught in (from_init, from_factory):
        assert len(caught) == 1
        assert caught[0].category is DeprecationWarning
        assert caught[0].filename == __file__
    assert str(from_init[0].message) == str(from_factory[0].message)


def test_truthiness() -> None:
    assert ClearIsRecursive(recursive=True)
    assert not ClearIsRecursive(recursive=False)

    assert np.array_equal(
        np.array([ClearIsRecursive(recursive=True), ClearIsRecursive(recursive=False)], dtype=np.bool_),
        np.array([True, False], dtype=np.bool_),
    )


if __name__ == "__main__":
    test_clear()
