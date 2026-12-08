#!/usr/bin/env python3

"""
Run the Python unit tests against a built `rerun-sdk` wheel with the oldest supported numpy and an old psutil.

The wheel goes into a fresh venv with only its core dependencies and the `numpy1` extra, so this covers what
`pip install 'rerun-sdk[numpy1]'` gives a numpy 1 user.
uv runs with `--no-config`, so the workspace's own dependency constraints do not hide what users would resolve.
Tests that need the `catalog` or `dataloader` extras are left out, since those extras require numpy 2.

Example:
-------
```
pixi run py-test-numpy1 --dir wheels
```

"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from uv_install_wheel import find_wheel, path_to_file_url  # type: ignore[import-not-found]

REPO_ROOT = Path(__file__).resolve().parents[2]

# Must match the lower bound of `numpy` in `rerun_py/pyproject.toml`.
NUMPY_VERSION = "1.26.4"

# The psutil that Ubuntu 24.04 ships. Keep its major.minor equal to the lower bound of `psutil` in
# `rerun_py/pyproject.toml`, so that this check catches uses of newer psutil APIs.
PSUTIL_VERSION = "5.9.8"

# Ubuntu 24.04, and therefore ROS 2 Jazzy and Kilted, ships this Python with `NUMPY_VERSION`.
PYTHON_VERSION = "3.12"

# Test dependencies that require numpy 2, or that only the `catalog` and `dataloader` extras use.
EXCLUDED_TEST_DEPS = {"av", "datafusion", "opencv-python", "pandas", "polars", "torchcodec", "torchvision"}


def test_dependencies() -> list[str]:
    """
    The `tests` extra minus `EXCLUDED_TEST_DEPS`, pinned to the versions in `uv.lock`.

    Unlike the rerun-sdk runtime dependencies, these are not what users get, so a new upstream release of one of them
    must not turn this check red.
    """
    pyproject = tomllib.loads((REPO_ROOT / "rerun_py" / "pyproject.toml").read_text(encoding="utf-8"))
    lock = tomllib.loads((REPO_ROOT / "uv.lock").read_text(encoding="utf-8"))

    deps = []
    for dep in pyproject["project"]["optional-dependencies"]["tests"]:
        name = re.split(r"[\s<>=!~\[;]", dep, maxsplit=1)[0]
        if name in EXCLUDED_TEST_DEPS:
            continue
        locked = {package["version"] for package in lock["package"] if package["name"] == name}
        if len(locked) != 1:
            raise RuntimeError(f"Expected exactly one locked version of {name} in uv.lock, found {sorted(locked)}")
        deps.append(f"{name}=={locked.pop()}")
    return deps


def run(cmd: list[str], env: dict[str, str] | None = None) -> None:
    print(f"Running: {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, check=True, cwd=REPO_ROOT, env=env)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    parser.add_argument("--dir", required=True, help="Directory that contains the built rerun-sdk wheel")
    args = parser.parse_args()

    wheel = find_wheel(args.dir, "rerun-sdk").resolve()

    with tempfile.TemporaryDirectory(prefix="rerun-numpy1-") as venv:
        python = Path(venv) / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")

        run(["uv", "venv", "--no-config", "--no-project", "--python", PYTHON_VERSION, venv])
        run([
            "uv",
            "pip",
            "install",
            "--no-config",
            "--python",
            str(python),
            "--torch-backend",
            "cpu",
            f"rerun-sdk[numpy1] @ {path_to_file_url(wheel)}",
            f"numpy=={NUMPY_VERSION}",
            f"psutil=={PSUTIL_VERSION}",
            *test_dependencies(),
        ])
        run([str(python), "-c", f"import numpy; assert numpy.__version__ == '{NUMPY_VERSION}', numpy.__version__"])
        run([str(python), "-c", f"import psutil; assert psutil.__version__ == '{PSUTIL_VERSION}', psutil.__version__"])
        run(
            [str(python), "-m", "pytest", "-vv", "rerun_py/tests/unit"],
            # Some tests run the `rerun` CLI that the wheel installs into the venv.
            env={
                **os.environ,
                "RERUN_TEST_CORE_DEPS_ONLY": "1",
                "PATH": f"{python.parent}{os.pathsep}{os.environ['PATH']}",
            },
        )


if __name__ == "__main__":
    main()
