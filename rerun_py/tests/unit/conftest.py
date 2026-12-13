"""
Restores the process-global strict mode after every test.

Skips tests that need packages from the `catalog` or `dataloader` extras when those packages are missing.

Only active when `RERUN_TEST_SKIP_MISSING_EXTRAS=1`, which `scripts/ci/test_wheel_extra.py` sets.
Everywhere else a missing extra must fail loudly instead of shrinking the test suite.
"""

from __future__ import annotations

import os
import sys
from importlib.machinery import ModuleSpec, PathFinder
from typing import TYPE_CHECKING

import pytest
import rerun as rr

if TYPE_CHECKING:
    from collections.abc import Iterator, Sequence

# Import names of the packages that only the `catalog` and `dataloader` extras install.
EXTRAS_ONLY_PACKAGES = ("av", "datafusion", "torchvision")


class _SkipOnMissingExtra:
    """
    Turns an import of a missing extras-only package into a pytest skip.

    A skip raised while a test module is imported skips the whole module, and one raised inside a test skips that test,
    so no list of affected tests needs maintaining.
    """

    def __init__(self, missing: set[str]) -> None:
        self._missing = missing

    def find_spec(
        self,
        name: str,
        _path: Sequence[str] | None = None,
        _target: object = None,
    ) -> ModuleSpec | None:
        package = name.partition(".")[0]
        if package in self._missing:
            pytest.skip(f"needs `{package}` from the `catalog` or `dataloader` extra", allow_module_level=True)
        return None


if os.environ.get("RERUN_TEST_SKIP_MISSING_EXTRAS") == "1":
    missing = {package for package in EXTRAS_ONLY_PACKAGES if PathFinder.find_spec(package) is None}
    sys.meta_path.insert(0, _SkipOnMissingExtra(missing))


@pytest.fixture(autouse=True)
def _restore_strict_mode() -> Iterator[None]:
    saved = rr.strict_mode()
    yield
    rr.set_strict_mode(saved)
