#!/usr/bin/env python3

"""
Build and upload wheels to GCS.

Install dependencies:
    python3 -m pip install google-cloud-storage==2.9.0

Use the script:
    python3 scripts/ci/release.py --help
"""

from __future__ import annotations

import argparse
import os
import platform
import subprocess
import tomllib
from enum import Enum
from pathlib import Path

from google.cloud.storage import Bucket
from google.cloud.storage import Client as Gcs

CARGO_CONFIG = Path(__file__).parents[2] / ".cargo" / "config.toml"


def run(
    cmd: str,
    *,
    cwd: str | None = None,
    env: dict[str, str] | None = None,
) -> None:
    print(f"{cwd or ''}> {cmd}")
    subprocess.check_output(cmd.split(), cwd=cwd, env=env)


def detect_target() -> str:
    arch = platform.machine()
    if arch in {"x86_64", "aarch64"}:
        pass  # leave it as is
    elif arch == "arm64":
        arch = "aarch64"
    else:
        raise Exception(f"unknown architecture: {arch}")

    os = platform.system()
    if os == "Linux":
        os = "unknown-linux-gnu"
    elif os == "Darwin":
        os = "apple-darwin"
    elif os == "Windows":
        os = "pc-windows-msvc"
    else:
        raise Exception(f"unknown platform: {os}")

    return f"{arch}-{os}"


class BuildMode(Enum):
    PYPI = "pypi"
    PR = "pr"
    EXTRA = "extra"

    def __str__(self) -> str:
        return self.value


def build_and_upload(
    bucket: Bucket | None,
    mode: BuildMode,
    gcs_dir: str,
    target: str,
    compatibility: str | None,
    *,
    use_zig: bool,
) -> None:
    # pypi / extra builds require a web build
    if mode in (BuildMode.PYPI, BuildMode.EXTRA):
        run("pixi run rerun-build-web-release")

    # Grep for these feature names before changing them.
    if mode is BuildMode.PYPI:
        maturin_feature_flags = "--no-default-features --features perf_telemetry,pypi"
    elif mode is BuildMode.PR:
        maturin_feature_flags = "--no-default-features --features perf_telemetry,extension-module"
    elif mode is BuildMode.EXTRA:
        maturin_feature_flags = "--no-default-features --features perf_telemetry,pypi,extra"

    run("pixi run third-party-notices rerun_py/rerun_sdk/rerun_cli/THIRD_PARTY_NOTICES.md")
    run("pixi run py-third-party-notices")

    dist = f"dist/{target}"

    compatibility = f"--compatibility {compatibility}" if compatibility is not None else ""
    zig = "--zig" if use_zig else ""

    env = dict(os.environ)
    if target.endswith("-apple-darwin"):
        # maturin ignores `.cargo/config.toml`, and passes its own default to cargo.
        with CARGO_CONFIG.open("rb") as f:
            env.setdefault("MACOSX_DEPLOYMENT_TARGET", tomllib.load(f)["env"]["MACOSX_DEPLOYMENT_TARGET"])

    run(
        "maturin build "
        f"{compatibility} "
        f"{zig} "
        "--manifest-path rerun_py/Cargo.toml "
        "--release "
        f"--target {target} "
        f"{maturin_feature_flags} "
        f"--out {dist}",
        env=env,
    )

    pkg = os.listdir(dist)[0]

    if bucket is not None:
        # Upload to GCS
        print("Uploading to GCS…")
        bucket.blob(f"{gcs_dir}/{pkg}").upload_from_filename(f"{dist}/{pkg}")


def upload_only(bucket: Bucket, gcs_dir: str, wheel_path: str) -> None:
    """
    Upload an existing wheel to GCS without building.

    Parameters
    ----------
    bucket:
        The GCS bucket to upload to.
    gcs_dir:
        Directory in the bucket to upload into.
    wheel_path:
        Path to the wheel to upload. Must exist.
    """
    import os

    if not os.path.exists(wheel_path):
        raise FileNotFoundError(f"Wheel file not found: {wheel_path}")

    wheel_name = os.path.basename(wheel_path)
    print(f"Uploading {wheel_name} to GCS…")
    bucket.blob(f"{gcs_dir}/{wheel_name}").upload_from_filename(wheel_path)
    print(f"Uploaded {wheel_name} to gs://rerun-builds/{gcs_dir}/{wheel_name}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Build and upload wheels to GCS")
    parser.add_argument(
        "--mode",
        default=BuildMode.PR,
        type=BuildMode,
        choices=list(BuildMode),
        help="What to build for",
    )
    parser.add_argument("--dir", required=True, help="Upload the wheel to the given directory in GCS")
    parser.add_argument("--target", help="Target to build for")
    parser.add_argument(
        "--compat",
        type=str,
        help='The platform tag for linux, e.g. "manylinux_2_28"',
    )
    parser.add_argument("--zig", action="store_true", help="Use Zig to target the requested manylinux version")
    parser.add_argument("--upload-gcs", action="store_true", default=False, help="Upload the wheel to GCS")
    parser.add_argument(
        "--upload-only",
        type=str,
        help="Upload an existing wheel file without building. Provide path to the wheel file.",
    )
    args = parser.parse_args()

    if args.upload_gcs:
        bucket = Gcs("rerun-open").bucket("rerun-builds")
    else:
        bucket = None

    if args.upload_only:
        if not bucket:
            raise ValueError("--upload-only requires --upload-gcs to be set")
        upload_only(bucket, args.dir, args.upload_only)
    else:
        build_and_upload(
            bucket,
            args.mode,
            args.dir,
            args.target or detect_target(),
            args.compat,
            use_zig=args.zig,
        )


if __name__ == "__main__":
    main()
