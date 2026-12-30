"""
Compare the approaches in `patches/` against the released SDK.

No Rerun build is needed. From the repo root:

    uv run --isolated --no-project --with 'rerun-sdk==0.47.0' --with pytest python rerun_py/any_values_spike/run.py

Each approach is applied to a temporary copy of the installed `rerun` package.
The working tree is not modified.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import rerun

HERE = Path(__file__).resolve().parent
UNIT_TESTS = HERE.parent / "tests/unit"
TESTS = [
    UNIT_TESTS / f"{name}.py" for name in ("test_any_values", "test_archetype_builder", "test_chunk_from_property")
]


def make_variant(patch: Path | None, out: Path) -> Path:
    assert rerun.__file__ is not None
    shutil.copytree(Path(rerun.__file__).parent, out / "rerun", ignore=shutil.ignore_patterns("__pycache__"))
    if patch is not None:
        subprocess.run(["patch", "-s", "-p3", "-d", str(out), "-i", str(patch)], check=True)
    return out


def run(variant: Path, *command: str) -> str:
    env = {**os.environ, "PYTHONPATH": str(variant), "PYTHONDONTWRITEBYTECODE": "1"}
    result = subprocess.run(
        [sys.executable, *command], env=env, cwd=variant, capture_output=True, text=True, check=False
    )
    return result.stdout if result.stdout.strip() else result.stderr


def check(variant: Path) -> str:
    # An empty config, `--noconftest`, and a temporary `rootdir` keep the repo's own pytest setup out of the way.
    config = variant / "pytest.ini"
    config.write_text("[pytest]\n")
    pytest = ["-m", "pytest", "-q", "--tb=no", "--noconftest", "-p", "no:cacheprovider"]
    where = [f"--rootdir={variant}", "-c", str(config), "--import-mode=importlib"]
    return run(variant, str(HERE / "score.py")) + run(variant, *pytest, *where, *map(str, TESTS))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--bench", action="store_true", help="time rr.log instead of checking correctness")
    parser.add_argument("only", nargs="*", help="letters of the approaches to run, e.g. B F (default: all)")
    args = parser.parse_args()

    patches = [p for p in sorted((HERE / "patches").glob("*.patch")) if not args.only or p.stem[0] in args.only]
    with tempfile.TemporaryDirectory() as tmp:
        variants = [make_variant(None, Path(tmp) / "today")]
        variants += [make_variant(patch, Path(tmp) / patch.stem) for patch in patches]
        if args.bench:
            for variant in variants:  # One at a time, so they don't slow each other down
                print(f"{variant.name:20}{run(variant, str(HERE / 'bench.py')).strip()}")
            return
        with ThreadPoolExecutor() as pool:
            for variant, output in zip(variants, pool.map(check, variants), strict=True):
                print(f"== {variant.name}\n{output}")


if __name__ == "__main__":
    main()
