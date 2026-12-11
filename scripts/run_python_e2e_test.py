#!/usr/bin/env python3

"""
Run some of our python examples, piping their log stream to the rerun process.

This is an end-to-end test for testing:
* Our Python API
* LogMsg encoding/decoding
* Arrow encoding/decoding
* gRPC connection
* Data store ingestion
"""

from __future__ import annotations

import argparse
import os
import socket
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

BASE_PORT = 9752


def main() -> None:
    parser = argparse.ArgumentParser(description="Runs end-to-end tests of select python example.")
    parser.add_argument("--no-build", action="store_true", help="Skip building rerun-sdk")
    parser.add_argument("--no-install", action="store_true", help="Skip installing the examples")

    if parser.parse_args().no_build:
        print("Skipping building rerun-sdk - assuming it is already built and up-to-date!")
    else:
        build_env = os.environ.copy()
        if "RUST_LOG" in build_env:
            del build_env["RUST_LOG"]  # The user likely only meant it for the actual tests; not the setup

        print("----------------------------------------------------------")
        print("Building rerun-sdk…")
        start_time = time.time()
        subprocess.Popen(["pixi", "run", "py-build"], env=build_env).wait()
        elapsed = time.time() - start_time
        print(f"rerun-sdk built in {elapsed:.1f} seconds")
        print()

    examples = [
        # Trivial examples that don't require weird dependencies, or downloading data
        "minimal_options",
        "multithreading",
        "plots",
    ]

    if not parser.parse_args().no_install:
        print("----------------------------------------------------------")
        print("Installing examples…")
        start_time = time.time()
        # It's important we use --inexact and --no-install-package here to avoid
        # reinstalling rerun-sdk and potentially messing up the. Environment
        # This script is sometimes used in CI where rerun-sdk is already installed
        # from wheel, using the `--no-build` option above.
        args = ["uv", "sync", "--inexact", "--no-install-package", "rerun-sdk"]
        for example in examples:
            # install in editable mode so `__file__` relative paths work
            args.extend(["--package", example])
        subprocess.run(args, check=True)
        elapsed = time.time() - start_time
        print(f"uv sync in {elapsed:.1f} seconds")
        print()

    print("----------------------------------------------------------")
    print(f"Testing {', '.join(examples)}…\n")
    start_time = time.time()
    with ThreadPoolExecutor(max_workers=len(examples)) as pool:
        futures = [
            pool.submit(run_example, Path(example).name, [], BASE_PORT + i) for i, example in enumerate(examples)
        ]
        for future in futures:
            future.result()
    elapsed = time.time() - start_time
    print(f"Examples done in {elapsed:.1f} seconds")
    print()

    print()
    print("All tests passed successfully!")


def wait_for_server(process: subprocess.Popen[bytes], port: int, timeout: float = 30.0) -> None:
    deadline = time.monotonic() + timeout
    while True:
        assert process.poll() is None, f"the rerun server on port {port} exited with code {process.returncode}"
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=1.0):
                return
        except OSError:
            assert time.monotonic() < deadline, f"the rerun server on port {port} did not start within {timeout}s"
            time.sleep(0.1)


def run_example(example: str, extra_args: list[str], port: int) -> None:
    env = os.environ.copy()

    # raise exception on warnings, e.g. when using a @deprecated function:
    env["PYTHONWARNINGS"] = "error"

    env["RERUN_STRICT"] = "1"
    env["RERUN_PANIC_ON_WARN"] = "1"

    cmd = ["uvpy", "-m", "rerun", "--port", str(port), "--test-receive"]
    rerun_process = subprocess.Popen(cmd, env=env)
    wait_for_server(rerun_process, port)

    cmd = ["uvpy", "-m", example, "--connect", "--url", f"rerun+http://127.0.0.1:{port}/proxy", *extra_args]
    python_process = subprocess.Popen(cmd, env=env)

    print(f"Waiting for {example} to finish…")
    returncode = python_process.wait(timeout=30)
    assert returncode == 0, f"{example} exited with error code {returncode}"

    print(f"Waiting for the rerun process of {example} to finish…")
    returncode = rerun_process.wait(timeout=30)
    assert returncode == 0, f"the rerun process of {example} exited with error code {returncode}"


if __name__ == "__main__":
    main()
