from __future__ import annotations

import subprocess
import sys
from importlib.metadata import PackageNotFoundError

import pytest
from rerun import _numpy_compatibility


def test_pyarrow_26_with_numpy_1_names_both_fixes(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(_numpy_compatibility, "IS_NUMPY_2", False)
    monkeypatch.setattr(_numpy_compatibility, "version", lambda _name: "26.0.1")

    with pytest.raises(ImportError, match=r"rerun-sdk\[numpy1\].*numpy>=2"):
        _numpy_compatibility.check_pyarrow_supports_numpy()


@pytest.mark.parametrize("pyarrow_version", ["25.0.1", "not-a-version"])
def test_compatible_or_unparsable_pyarrow_with_numpy_1_is_accepted(
    monkeypatch: pytest.MonkeyPatch,
    pyarrow_version: str,
) -> None:
    monkeypatch.setattr(_numpy_compatibility, "IS_NUMPY_2", False)
    monkeypatch.setattr(_numpy_compatibility, "version", lambda _name: pyarrow_version)

    _numpy_compatibility.check_pyarrow_supports_numpy()


def test_missing_pyarrow_with_numpy_1_is_accepted(monkeypatch: pytest.MonkeyPatch) -> None:
    def missing(name: str) -> str:
        raise PackageNotFoundError(name)

    monkeypatch.setattr(_numpy_compatibility, "IS_NUMPY_2", False)
    monkeypatch.setattr(_numpy_compatibility, "version", missing)

    _numpy_compatibility.check_pyarrow_supports_numpy()


def test_pyarrow_26_with_numpy_2_is_accepted(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(_numpy_compatibility, "IS_NUMPY_2", True)
    monkeypatch.setattr(_numpy_compatibility, "version", lambda _name: "26.0.1")

    _numpy_compatibility.check_pyarrow_supports_numpy()


def test_check_runs_before_pyarrow_is_imported() -> None:
    # Otherwise pyarrow raises its own error first, which does not name the fix.
    script = """
import sys

order = []

class Recorder:
    def find_spec(self, name, path=None, target=None):
        order.append(name)
        return None

sys.meta_path.insert(0, Recorder())
import rerun

assert "pyarrow" in order, order
assert order.index("rerun._numpy_compatibility") < order.index("pyarrow"), order
"""
    subprocess.run([sys.executable, "-c", script], check=True)
