"""Run Python linting tasks in parallel.

Isolated examples use their own `.venv`, so they run concurrently with the root
`.venv` sync and linters. Root linters share one `.venv`, so the sync tasks run
first and the linters then run concurrently with `UV_NO_SYNC=1`.
"""

from __future__ import annotations

import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

SYNC_TASKS = ("py-sync-examples", "py-sync-snippets")
ROOT_LINT_TASKS = ("py-lint-rerun-ty", "py-lint-non-sdk", "py-lint-rerun")
ISOLATED_LINT_TASK = "py-lint-isolated-examples"


def _run_task(task: str, *, skip_deps: bool = False, no_sync: bool = False) -> tuple[str, int, str]:
    cmd = ["pixi", "run", "--as-is"]
    if skip_deps:
        cmd.append("--skip-deps")
    cmd.append(task)

    env = os.environ.copy()
    if no_sync:
        env["UV_NO_SYNC"] = "1"

    proc = subprocess.run(
        cmd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    return task, proc.returncode, proc.stdout


def _report(task: str, returncode: int, output: str) -> None:
    status = "ok" if returncode == 0 else f"FAILED (exit {returncode})"
    print(f"\n=== {task} ({status}) ===", flush=True)
    if output:
        print(output, end="" if output.endswith("\n") else "\n", flush=True)


def main() -> int:
    exit_code = 0

    with ThreadPoolExecutor(max_workers=len(ROOT_LINT_TASKS) + 1) as executor:
        isolated_future = executor.submit(_run_task, ISOLATED_LINT_TASK)

        sync_failed = False
        for task in SYNC_TASKS:
            name, returncode, output = _run_task(task)
            _report(name, returncode, output)
            if returncode != 0:
                exit_code = returncode
                sync_failed = True
                break

        lint_futures = (
            []
            if sync_failed
            else [executor.submit(_run_task, task, skip_deps=True, no_sync=True) for task in ROOT_LINT_TASKS]
        )

        for future in [*lint_futures, isolated_future]:
            name, returncode, output = future.result()
            _report(name, returncode, output)
            if returncode != 0 and exit_code == 0:
                exit_code = returncode

    return exit_code


if __name__ == "__main__":
    sys.exit(main())
