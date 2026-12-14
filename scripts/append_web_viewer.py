#!/usr/bin/env python3
"""
Append web viewer assets to a CLI binary built with __trailing_web_viewer feature.

This script accepts either a web viewer directory or a pre-built `.zip` archive.
If given a directory, the script creates a zip archive in memory.
The script appends the zip archive to the binary along with metadata needed to
locate and extract the assets at runtime.

Format of trailing data:
    [Original Binary] [ZIP Archive] [ZIP Offset: 8 bytes LE] [Magic: "RERUNWEB"]

Usage:
    python3 scripts/append_web_viewer.py <binary_path> <web_viewer_dir_or_zip>

Example:
    python3 scripts/append_web_viewer.py target/release/rerun rerun/crates/top/re_web_viewer_server/web_viewer
"""

from __future__ import annotations

import argparse
import struct
import sys
import zipfile
from pathlib import Path

from create_web_viewer_zip import create_web_viewer_zip

MAGIC = b"RERUNWEB"
MAGIC_LEN = 8
OFFSET_LEN = 8


def append_web_viewer_to_binary(binary_path: Path, web_viewer: Path) -> None:
    """
    Append web viewer assets (directory or pre-built zip) to a binary.

    Parameters
    ----------
    binary_path:
        The binary to append to. Must exist.
    web_viewer:
        Directory of web viewer assets to zip, or an already-built zip archive.
    """
    if not binary_path.exists():
        raise FileNotFoundError(f"Binary not found: {binary_path}")

    if web_viewer.is_file():
        if not zipfile.is_zipfile(web_viewer):
            raise ValueError(f"Not a valid zip archive: {web_viewer}")
        print(f"Reading zip archive {web_viewer}…")
        zip_data = web_viewer.read_bytes()
        print(f"Read zip archive ({len(zip_data)} bytes)")
    else:
        print(f"Creating zip archive from {web_viewer}…")
        zip_data = create_web_viewer_zip(web_viewer)
        print(f"Created zip archive ({len(zip_data)} bytes)")

    # Get the current size of the binary (this is where the zip will start)
    binary_size = binary_path.stat().st_size
    zip_offset = binary_size

    print(f"Appending to binary {binary_path} (current size: {binary_size} bytes)…")

    # Append the zip data, offset, and magic to the binary
    with open(binary_path, "ab") as f:
        # Write the zip archive
        f.write(zip_data)

        # Write the zip offset (8 bytes, little-endian)
        f.write(struct.pack("<Q", zip_offset))

        # Write the magic marker
        f.write(MAGIC)

    new_size = binary_path.stat().st_size
    print(f"Done! New binary size: {new_size} bytes (+{new_size - binary_size} bytes)")
    print()
    print("The binary can now be run and will serve the web viewer from the appended assets.")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Append web viewer assets to a CLI binary.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=__doc__,
    )
    parser.add_argument(
        "binary_path",
        type=Path,
        help="Path to the CLI binary (must be built with __trailing_web_viewer feature)",
    )
    parser.add_argument(
        "web_viewer",
        type=Path,
        help="Path to the web viewer directory or a pre-built web_viewer.zip archive",
    )

    args = parser.parse_args()

    try:
        append_web_viewer_to_binary(args.binary_path, args.web_viewer)
        return 0
    except Exception as e:
        print(f"Error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
