#!/usr/bin/env python3

"""
Run the Python unit tests against a built `rerun-sdk` wheel with one of its extras.

The wheel goes into a fresh venv with only its core dependencies and the chosen extra, so this covers what
`pip install 'rerun-sdk[<extra>]'` gives a user.
uv runs with `--no-config`, so the workspace's own dependency constraints do not hide what users would resolve.

- `--extra numpy1` tests with the oldest supported numpy and the psutil that Ubuntu 24.04 ships.
  Tests that need the `catalog` or `dataloader` extras are left out, since those extras require numpy 2.
- `--extra catalog` tests the `catalog` extra. Tests that need the `dataloader` extra are left out.

With `--python 3.10`, this also covers the oldest supported Python, which `uv.lock` does not.

Example:
-------
```
pixi run py-test-wheel-extra --dir wheels --extra numpy1
pixi run py-test-wheel-extra --dir wheels --extra numpy1 --python 3.10
pixi run py-test-wheel-extra --dir wheels --extra catalog --python 3.10
```

"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from packaging.requirements import Requirement
from packaging.specifiers import SpecifierSet
from uv_install_wheel import find_wheel, path_to_file_url  # type: ignore[import-not-found]

REPO_ROOT = Path(__file__).resolve().parents[2]

# Must match the lower bound of `numpy` in `rerun_py/pyproject.toml`.
NUMPY_VERSION = "1.26.4"

# The psutil that Ubuntu 24.04 ships. Keep its major.minor equal to the lower bound of `psutil` in
# `rerun_py/pyproject.toml`, so that this check catches uses of newer psutil APIs.
PSUTIL_VERSION = "5.9.8"

# Ubuntu 24.04, and therefore ROS 2 Jazzy and Kilted, ships this Python with `NUMPY_VERSION`.
DEFAULT_PYTHON_VERSION = "3.12"

# Test dependencies that only the `dataloader` tests use, and `opencv-python`, which no unit test imports.
# `torch` is not here, because many core unit tests import it.
DATALOADER_TEST_DEPS = {"av", "opencv-python", "torchcodec", "torchvision"}

# Test dependencies that only the `catalog` tests use.
CATALOG_TEST_DEPS = {"datafusion", "pandas", "polars"}


def test_dependencies(excluded: set[str], python_version: str) -> list[str]:
    """
    The `tests` extra minus `excluded`, with versions pinned where possible.

    Unlike the rerun-sdk runtime dependencies, these are not what users get, so a new upstream release of one of them
    should not turn this check red.
    Exact pins in the extra are used as they are, and every other dependency is pinned to its version in `uv.lock`.
    Environment markers are kept, so uv evaluates them for the venv's Python.

    `uv.lock` only covers the workspace's Python versions, which do not include 3.10.
    A pinned version that does not support `python_version` is unpinned instead, so uv picks the newest version that does.
    That is less reproducible than a pin, because a new release can change what gets tested.
    For Python 3.10, which most packages have dropped, such releases are rare.
    For a fixed version, give the extra an exact pin with a `python_version < '3.11'` marker, like syrupy has.
    """
    pyproject = tomllib.loads((REPO_ROOT / "rerun_py" / "pyproject.toml").read_text(encoding="utf-8"))
    lock = tomllib.loads((REPO_ROOT / "uv.lock").read_text(encoding="utf-8"))

    deps = []
    for dep in pyproject["project"]["optional-dependencies"]["tests"]:
        requirement = Requirement(dep)
        if requirement.name in excluded:
            continue
        if all(specifier.operator != "==" for specifier in requirement.specifier):
            locked = {package["version"] for package in lock["package"] if package["name"] == requirement.name}
            if len(locked) != 1:
                raise RuntimeError(
                    f"Expected exactly one locked version of {requirement.name} in uv.lock, found {sorted(locked)}"
                )
            requirement.specifier = SpecifierSet(f"=={locked.pop()}")
        if not supports_python(requirement, python_version):
            print(f"{requirement} does not support Python {python_version}, so uv picks a version", flush=True)
            requirement.specifier = SpecifierSet()
        deps.append(str(requirement))
    return deps


def supports_python(requirement: Requirement, python_version: str) -> bool:
    """
    Whether some release that `requirement` allows supports `python_version`, ignoring its dependencies.

    Any other resolution failure, such as a network error, also returns `False`.
    That is fine, since the install that follows reports it.
    """
    result = subprocess.run(
        ["uv", "pip", "compile", "--no-config", "--no-deps", "--quiet", "--python-version", python_version, "-"],
        input=str(requirement),
        capture_output=True,
        text=True,
        cwd=REPO_ROOT,
        check=False,
    )
    return result.returncode == 0


def run(cmd: list[str], env: dict[str, str] | None = None) -> None:
    print(f"Running: {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, check=True, cwd=REPO_ROOT, env=env)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    parser.add_argument("--dir", required=True, help="Directory that contains the built rerun-sdk wheel")
    parser.add_argument("--extra", required=True, choices=["numpy1", "catalog"], help="The rerun-sdk extra to test")
    parser.add_argument("--python", default=DEFAULT_PYTHON_VERSION, help="Python version of the test venv")
    args = parser.parse_args()

    if args.extra == "numpy1":
        excluded_test_deps = DATALOADER_TEST_DEPS | CATALOG_TEST_DEPS
        extra_requirements = [f"numpy=={NUMPY_VERSION}", f"psutil=={PSUTIL_VERSION}"]
        environment_check = (
            "import numpy, psutil; "
            f"assert numpy.__version__ == '{NUMPY_VERSION}', numpy.__version__; "
            f"assert psutil.__version__ == '{PSUTIL_VERSION}', psutil.__version__"
        )
    else:
        excluded_test_deps = DATALOADER_TEST_DEPS
        extra_requirements = []
        # The catalog tests are skipped, not failed, when `datafusion` is missing.
        environment_check = "import datafusion"

    wheel = find_wheel(args.dir, "rerun-sdk").resolve()

    with tempfile.TemporaryDirectory(prefix=f"rerun-{args.extra}-") as venv:
        python = Path(venv) / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")

        run(["uv", "venv", "--no-config", "--no-project", "--python", args.python, venv])
        run([
            "uv",
            "pip",
            "install",
            "--no-config",
            "--python",
            str(python),
            "--torch-backend",
            "cpu",
            f"rerun-sdk[{args.extra}] @ {path_to_file_url(wheel)}",
            *extra_requirements,
            *test_dependencies(excluded_test_deps, args.python),
        ])
        run([str(python), "-c", environment_check])
        run(
            [str(python), "-m", "pytest", "-vv", "-n", "auto", "rerun_py/tests/unit"],
            # Some tests run the `rerun` CLI that the wheel installs into the venv.
            env={
                **os.environ,
                "RERUN_TEST_SKIP_MISSING_EXTRAS": "1",
                "PATH": f"{python.parent}{os.pathsep}{os.environ['PATH']}",
            },
        )


if __name__ == "__main__":
    main()
