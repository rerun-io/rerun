"""Support for running the SDK on both numpy 1 and numpy 2."""

from __future__ import annotations

from importlib.metadata import PackageNotFoundError, version
from typing import Any

import numpy as np
import numpy.typing as npt

IS_NUMPY_2 = int(np.__version__.split(".")[0]) >= 2


def check_pyarrow_supports_numpy() -> None:
    """Raise an actionable error if the installed pyarrow cannot run with the installed numpy."""
    if IS_NUMPY_2:
        return
    try:
        pyarrow_version = version("pyarrow")
        pyarrow_major = int(pyarrow_version.split(".")[0])
    except (PackageNotFoundError, ValueError):
        return
    if pyarrow_major >= 26:
        raise ImportError(
            f"pyarrow {pyarrow_version} requires numpy 2, but numpy {np.__version__} is installed. "
            "Either keep numpy 1 and run `pip install 'rerun-sdk[numpy1]'`, which picks a compatible pyarrow, "
            "or run `pip install --upgrade 'numpy>=2'`.",
        )


# Runs on import, so `rerun/__init__.py` must import this module before anything that imports pyarrow.
check_pyarrow_supports_numpy()


# Mirrors `np.asarray`, which accepts any object at runtime.
def asarray(item: Any, dtype: npt.DTypeLike = None, *, copy: bool | None = None) -> np.ndarray:  # noqa: ANN401
    """
    A compatibility wrapper around `np.asarray`, whose `copy` parameter is new in numpy 2.

    Parameters
    ----------
    item:
        The object to convert to an array.
    dtype:
        The desired data type, or `None` to infer it from `item`.
    copy:
        `True` to always copy, `None` to copy only when needed.
        `False` raises if a copy is needed on numpy 2; on numpy 1 it behaves like `None`.

    """
    if IS_NUMPY_2:
        return np.asarray(item, dtype=dtype, copy=copy)
    if copy is not None:
        return np.array(item, dtype=dtype, copy=copy)
    return np.asarray(item, dtype=dtype)
