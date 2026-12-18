"""
Answer one request from `rerun mcp`'s dataloader tools, in a fresh process.

Reads one JSON object from stdin and writes one JSON line to stdout:

- `{"kind": "machine"}` returns the machine's facts.
- `{"kind": "trial", "factory": "path/to/file.py:name", "settings": {…}, "warmup_batches": 10,
  "measured_batches": 100, "batch_size": 32}` runs one trial and returns its record.
- `{"kind": "data", "factory": "path/to/file.py:name", "settings": {…}}` builds the loader without
  iterating it, and returns the facts of the data it reads.
"""

from __future__ import annotations

import contextlib
import importlib.util
import json
import os
import py_compile
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any, Literal, TextIO, TypedDict

from ._data import inspect_data
from ._resources import machine_info
from ._settings import LoaderSettings
from ._trial import error_record, run_trial

if TYPE_CHECKING:
    from collections.abc import Generator

    from ._trial import LoaderFactory


class _Request(TypedDict, total=False):
    kind: Literal["machine", "trial", "data"]
    factory: str
    # The Rust schema validates the heterogeneous keyword arguments for LoaderSettings.
    settings: dict[str, Any]
    warmup_batches: int
    measured_batches: int
    batch_size: int


def main() -> int:
    with _stdout_to_stderr() as result_stream:
        try:
            result = _answer(json.loads(sys.stdin.read()))
        except Exception as error:
            result = error_record(error)
        result_stream.write(json.dumps(result) + "\n")
        result_stream.flush()
    return 0


def _answer(request: _Request) -> dict[str, object]:
    kind = request.get("kind")
    if kind == "machine":
        return {"status": "ok", "machine": machine_info()}
    if kind not in ("trial", "data"):
        raise ValueError(f"Unknown request kind {kind!r}")

    import torch.multiprocessing

    # This process is fresh and only runs the trial, so forcing `spawn` affects nothing else, and
    # covers factories that leave the `DataLoader`'s context unset: forked workers deadlock.
    torch.multiprocessing.set_start_method("spawn", force=True)
    settings = LoaderSettings(**(request.get("settings") or {}))
    make_loader = _load_factory(request["factory"])
    if kind == "data":
        return inspect_data(make_loader, settings)
    return run_trial(
        make_loader,
        settings,
        warmup_batches=int(request.get("warmup_batches", 10)),
        measured_batches=int(request.get("measured_batches", 100)),
        batch_size=request.get("batch_size"),
    )


def _load_factory(spec: str) -> LoaderFactory:
    """Import a trusted factory for this process and its spawned workers."""
    target, _, attribute = spec.rpartition(":")
    if not target or not attribute:
        raise ValueError(f"Expected path/to/file.py:name or package.module:name, got {spec!r}")

    if target.lower().endswith(".py"):
        path = Path(target).resolve()
        target = path.stem
        if not path.is_file():
            raise FileNotFoundError(f"No such file: {path}")
        # Spawned workers inherit sys.path and import the factory's collator by module name.
        sys.path.insert(0, str(path.parent))
        found = importlib.util.find_spec(target) if "." not in target and target not in sys.modules else None
        if found is None or found.origin != str(path):
            raise ImportError(f"Choose a unique factory filename that Python can import as a module: {path}")

        # A same-size edit within a second can leave valid-looking stale bytecode. Refresh only
        # the session's factory file, so workers can still reuse the caches of its dependencies.
        if found.cached and Path(found.cached).is_file():
            py_compile.compile(str(path), doraise=True, invalidation_mode=py_compile.PycInvalidationMode.CHECKED_HASH)

    factory: object = getattr(importlib.import_module(target), attribute)
    if not callable(factory):
        raise TypeError(f"{spec} is not callable")
    return factory


@contextlib.contextmanager
def _stdout_to_stderr() -> Generator[TextIO, None, None]:
    """
    Send everything written to file descriptor 1 to stderr, and yield a stream to the real stdout.

    Native code and spawned workers write to the descriptor directly, so redirecting `sys.stdout`
    alone would let their output corrupt the result line.
    """
    sys.stdout.flush()
    saved = os.dup(1)
    os.dup2(2, 1)
    with os.fdopen(saved, "w", closefd=True) as result_stream:
        yield result_stream


if __name__ == "__main__":
    sys.exit(main())
