#!/usr/bin/env python3

"""
Export the MSVC developer environment for an architecture to later GitHub Actions steps.

Runs Visual Studio's `vcvarsall.bat`, and writes every variable it adds or changes to
`$GITHUB_ENV`, and every directory it adds to `PATH` to `$GITHUB_PATH`.

We use this for the Windows ARM64 C++ job, which can't use the `cpp` pixi environment:
that environment's `vs2022_win-64` package sets up an x64 compiler.

Usage:
    python scripts/ci/export_msvc_env.py --arch arm64
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

VSWHERE = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / (
    r"Microsoft Visual Studio\Installer\vswhere.exe"
)

# vcvarsall.bat argument -> the Visual Studio component with that compiler.
VC_TOOLS_COMPONENTS = {
    "x64": "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
    "arm64": "Microsoft.VisualStudio.Component.VC.Tools.ARM64",
}


def find_vcvarsall(arch: str) -> Path:
    if not VSWHERE.exists():
        raise SystemExit(f"vswhere not found, is Visual Studio installed?\nExpected path: {VSWHERE}")

    installation_path = subprocess.run(
        [
            str(VSWHERE),
            "-latest",
            "-products",
            "*",
            "-requires",
            VC_TOOLS_COMPONENTS[arch],
            "-property",
            "installationPath",
        ],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    if not installation_path:
        raise SystemExit(f"No Visual Studio installation has the {arch} C++ tools ({VC_TOOLS_COMPONENTS[arch]}).")

    vcvarsall = Path(installation_path) / "VC" / "Auxiliary" / "Build" / "vcvarsall.bat"
    if not vcvarsall.exists():
        raise SystemExit(f"vcvarsall.bat not found.\nExpected path: {vcvarsall}")
    return vcvarsall


def read_env(command: str) -> dict[str, str]:
    """Run `command` in cmd.exe and return the environment it leaves behind."""
    # `set` prints `NAME=value` lines. A unique marker separates them from vcvarsall's own output.
    marker = "----- rerun export_msvc_env -----"
    # Passing a string (not a list) hands the command line to cmd.exe unchanged;
    # `/s` makes cmd.exe strip only the outer quotes.
    output = subprocess.run(
        f'cmd.exe /d /s /c "{command} && echo {marker} && set"',
        check=True,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    ).stdout
    env = {}
    for line in output.split(marker, 1)[1].splitlines():
        name, sep, value = line.partition("=")
        if sep and name:
            env[name] = value
    return env


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--arch", required=True, choices=sorted(VC_TOOLS_COMPONENTS), help="Target architecture")
    args = parser.parse_args()

    if sys.platform != "win32":
        raise SystemExit("This script only works on Windows.")

    github_env = os.environ.get("GITHUB_ENV")
    github_path = os.environ.get("GITHUB_PATH")
    if not github_env or not github_path:
        raise SystemExit("GITHUB_ENV and GITHUB_PATH must be set (this script is meant for GitHub Actions).")

    vcvarsall = find_vcvarsall(args.arch)
    print(f"Using {vcvarsall} {args.arch}")

    # Environment names are case-insensitive on Windows.
    before = {name.upper(): value for name, value in read_env("ver >nul").items()}
    after = read_env(f'call "{vcvarsall}" {args.arch}')

    old_path = {entry.lower() for entry in before.get("PATH", "").split(";") if entry}
    new_path_entries = []
    changed = {}
    for name, value in after.items():
        if name.upper() == "PATH":
            new_path_entries = [entry for entry in value.split(";") if entry and entry.lower() not in old_path]
        elif before.get(name.upper()) != value:
            changed[name] = value

    if "VCTOOLSINSTALLDIR" not in {name.upper() for name in changed}:
        raise SystemExit("vcvarsall.bat did not set VCToolsInstallDir; the MSVC environment was not set up.")

    with open(github_env, "a", encoding="utf-8") as f:
        for name, value in changed.items():
            print(f"{name}={value}")
            f.write(f"{name}={value}\n")

    # `GITHUB_PATH` entries are prepended, and later lines take precedence: write them in reverse,
    # so the first entry vcvarsall added ends up first on `PATH`.
    with open(github_path, "a", encoding="utf-8") as f:
        f.writelines(f"{entry}\n" for entry in reversed(new_path_entries))
    print(f"Added {len(new_path_entries)} entries to PATH:")
    for entry in new_path_entries:
        print(f"  {entry}")


if __name__ == "__main__":
    main()
