#!/usr/bin/env python3

"""
Check that a built `rerun-sdk` wheel does not break LeRobot's Rerun integration.

Clones LeRobot, installs the dependency versions it locks, replaces its `rerun-sdk` with the wheel, and runs
`lerobot_smoke.py` there.
The wheel is installed over LeRobot's own `rerun-sdk` requirement, whose upper bound usually excludes it.

The smoke test first runs with the `rerun-sdk` LeRobot locks.
If that fails, or LeRobot cannot be installed, the wheel is not what broke: the check is skipped and exits successfully.
Only a failure with the wheel, after LeRobot worked without it, fails the check.

Example:
-------
```
pixi run py-test-lerobot --dir wheels
```

"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from uv_install_wheel import find_wheel, path_to_file_url  # type: ignore[import-not-found]

LEROBOT_REPO = "https://github.com/huggingface/lerobot.git"
SMOKE_SCRIPT = Path(__file__).resolve().parent / "lerobot_smoke.py"

# The oldest Python LeRobot supports. Without a pin uv takes the newest one on the machine,
# which the packages LeRobot locks may not have wheels for yet.
PYTHON_VERSION = "3.12"


def run(cmd: list[str], env: dict[str, str] | None = None) -> None:
    print(f"Running: {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, check=True, env=env)


def baseline(lerobot: Path, python: Path, out_dir: Path, lerobot_ref: str, env: dict[str, str]) -> str | None:
    """Set up LeRobot and run the smoke test with the `rerun-sdk` it locks; returns what failed, if anything."""
    steps: list[tuple[str, list[str], dict[str, str]]] = [
        (
            "could not be cloned",
            ["git", "clone", "--depth=1", f"--branch={lerobot_ref}", LEROBOT_REPO, str(lerobot)],
            {**env, "GIT_LFS_SKIP_SMUDGE": "1"},
        ),
        ("has no commit to show", ["git", "-C", str(lerobot), "log", "-1", "--format=LeRobot %H (%cs)"], env),
        (
            "could not be installed",
            [
                "uv",
                "sync",
                f"--project={lerobot}",
                f"--python={PYTHON_VERSION}",
                "--locked",
                "--extra=dataset",
                "--extra=viz",
            ],
            env,
        ),
        (
            "fails with the `rerun-sdk` it locks",
            [str(python), str(SMOKE_SCRIPT), f"--out-dir={out_dir}"],
            env,
        ),
    ]
    for failure, cmd, step_env in steps:
        try:
            run(cmd, env=step_env)
        except subprocess.CalledProcessError as err:
            return f"LeRobot `{lerobot_ref}` {failure} (`{Path(cmd[0]).name}` exited with {err.returncode})"
    return None


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    parser.add_argument("--dir", required=True, help="Directory that contains the built rerun-sdk wheel")
    parser.add_argument("--lerobot-ref", default="main", help="LeRobot branch or tag to test against")
    parser.add_argument(
        "--report",
        type=Path,
        help="Write a markdown note to this file when the check was skipped or LeRobot uses deprecated Rerun APIs",
    )
    args = parser.parse_args()

    wheel = find_wheel(args.dir, "rerun-sdk").resolve()

    with tempfile.TemporaryDirectory(prefix="rerun-lerobot-") as tmp:
        lerobot = Path(tmp) / "lerobot"
        python = lerobot / ".venv" / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
        # uv would otherwise install into the environment this script was started from.
        env = {key: value for key, value in os.environ.items() if key not in ("VIRTUAL_ENV", "UV_PROJECT_ENVIRONMENT")}
        # Without it the SDK logs most errors as warnings and carries on.
        env["RERUN_STRICT"] = "1"

        skipped = baseline(lerobot, python, Path(tmp) / "baseline", args.lerobot_ref, env)
        if skipped is not None:
            print(f"Skipping, since this is not caused by the wheel: {skipped}", flush=True)
            if args.report is not None:
                args.report.write_text(f"#### LeRobot check skipped\n\n{skipped}\n", encoding="utf-8")
            return

        deprecations = Path(tmp) / "deprecations.txt"
        run(
            ["uv", "pip", "install", "--no-config", "--python", str(python), f"rerun-sdk @ {path_to_file_url(wheel)}"],
            env=env,
        )
        version = wheel.name.split("-")[1]
        run([
            str(python),
            "-c",
            f"from importlib.metadata import version; assert version('rerun-sdk') == '{version}', version('rerun-sdk')",
        ])
        run(
            [str(python), str(SMOKE_SCRIPT), f"--out-dir={Path(tmp) / 'out'}", f"--deprecations={deprecations}"],
            env=env,
        )
        if args.report is not None and deprecations.read_text(encoding="utf-8"):
            args.report.write_text(
                f"#### LeRobot uses deprecated Rerun APIs\n\n```\n{deprecations.read_text(encoding='utf-8')}```\n",
                encoding="utf-8",
            )


if __name__ == "__main__":
    main()
