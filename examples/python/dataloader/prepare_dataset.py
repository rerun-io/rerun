"""Download a LeRobot dataset from HuggingFace Hub and prepare it for the dataloader.

This script:
1. Downloads a LeRobot dataset from HuggingFace Hub.
2. Loads it into Rerun via the built-in LeRobot importer (`log_file_from_path`).
3. Splits the resulting archive into one optimized RRD per episode, deriving video keyframe markers.
4. Writes the dataset-wide metadata (feature shapes, normalization stats) to its own static RRD.
5. Registers the per-episode RRDs to a Rerun DB server instance, and the metadata RRD as an asset shared by all of them.

"""

from __future__ import annotations

import argparse
import re
from dataclasses import replace
from pathlib import Path

from huggingface_hub import snapshot_download

import rerun as rr
from rerun.chunk import ChunkStore
from rerun.experimental import LeRobotReader

DEFAULT_REPO_ID = "rerun/so101-pick-and-place"
DEFAULT_OUTPUT_DIR = Path(__file__).resolve().parent / "data"
APPLICATION_ID = "lerobot"
METADATA_RECORDING_ID = "lerobot_metadata"

_EPISODE_RE = re.compile(r"^(episode_)(\d+)$")


def _zero_pad_episode_id(rec_id: str, width: int = 5) -> str:
    """Turn `episode_1` into `episode_00001` so segments sort lexicographically.

    Parameters
    ----------
    rec_id:
        Recording ID, e.g. `episode_1`. Returned unchanged if it does not match the episode pattern.
    width:
        Number of digits to pad the episode number to.
    """
    m = _EPISODE_RE.match(rec_id)
    if m:
        return f"{m.group(1)}{int(m.group(2)):0{width}d}"
    return rec_id


def download_dataset(repo_id: str, dest: Path) -> Path:
    """Download a LeRobot dataset from HuggingFace Hub into *dest* and return its path.

    Parameters
    ----------
    repo_id:
        HuggingFace Hub repository ID of the dataset.
    dest:
        Local directory to download into.
    """
    print(f"Downloading {repo_id} to {dest} …")
    local_dir = snapshot_download(repo_id=repo_id, repo_type="dataset", local_dir=dest)
    return Path(local_dir)


def lerobot_to_combined_rrd(dataset_dir: Path, combined_rrd: Path) -> None:
    """Use Rerun's built-in LeRobot importer to turn the dataset into a single RRD.

    Parameters
    ----------
    dataset_dir:
        Local LeRobot dataset directory.
    combined_rrd:
        Path of the RRD file to write.
    """
    print(f"Converting {dataset_dir} -> {combined_rrd}")
    with rr.RecordingStream(APPLICATION_ID) as rec:
        rec.save(str(combined_rrd))
        rec.log_file_from_path(str(dataset_dir))


def split_into_episode_rrds(combined_rrd: Path, rrd_dir: Path) -> list[Path]:
    """Split and optimize a combined RRD archive into one RRD per episode.

    Optimization derives the sparse `VideoStream:is_keyframe` markers required
    by `VideoFrameDecoder` and prepares chunks for catalog-backed access.
    Returns the paths of the written per-episode RRDs.

    Parameters
    ----------
    combined_rrd:
        Path of the combined RRD archive.
    rrd_dir:
        Directory to write the per-episode RRDs into. Created if missing.
    """
    rrd_dir.mkdir(parents=True, exist_ok=True)

    profile = replace(rr.chunk.OptimizationProfile.OBJECT_STORE, fix_keyframe=True)
    reader = rr.chunk.RrdReader(str(combined_rrd))
    recordings = reader.recordings()
    print(f"Archive contains {len(recordings)} recordings")

    episode_paths: list[Path] = []
    for entry in recordings:
        store = reader.store(store=entry)
        # Skip metadata-only recordings (e.g. the "root" recording that only carries properties).
        if not store.schema().entity_paths():
            continue

        episode_id = _zero_pad_episode_id(entry.recording_id)
        rrd_path = rrd_dir / f"{episode_id}.rrd"

        optimized_store = store.stream().collect(optimize=profile)
        optimized_store.write_rrd(
            rrd_path,
            application_id=APPLICATION_ID,
            recording_id=episode_id,
        )
        episode_paths.append(rrd_path)
        print(f"  wrote {rrd_path} ({rrd_path.stat().st_size / (1024 * 1024):.1f} MiB)")

    return episode_paths


def write_metadata_rrd(dataset_dir: Path, metadata_rrd: Path) -> None:
    """Write the dataset-wide LeRobot metadata as a static chunk at `/__lerobot`.

    Parameters
    ----------
    dataset_dir:
        Local LeRobot dataset directory.
    metadata_rrd:
        Path of the RRD file to write.
    """
    print(f"Writing dataset metadata to {metadata_rrd}")
    ChunkStore.from_chunks([LeRobotReader(dataset_dir).metadata()]).write_rrd(
        metadata_rrd,
        application_id=APPLICATION_ID,
        recording_id=METADATA_RECORDING_ID,
    )


def register_to_catalog(
    rrd_paths: list[Path],
    metadata_rrd: Path,
    *,
    catalog_url: str,
    dataset_name: str,
) -> None:
    """Register per-episode RRDs to a Rerun DB server instance, with the metadata as a dataset asset.

    Uses absolute file:// URIs so the catalog can read the RRDs directly from the local filesystem.

    Parameters
    ----------
    rrd_paths:
        Per-episode RRDs to register.
    metadata_rrd:
        Metadata RRD, registered as a dataset asset.
    catalog_url:
        URL of the Rerun DB server.
    dataset_name:
        Name of the dataset to register into. Created if it does not exist.
    """
    print(f"\nRegistering {len(rrd_paths)} episodes to {catalog_url} as dataset '{dataset_name}' …")
    client = rr.catalog.CatalogClient(catalog_url)
    dataset = client.create_dataset(dataset_name, exist_ok=True)

    uris = [f"file://{p.resolve()}" for p in rrd_paths]
    on_duplicate = rr.catalog.OnDuplicateSegmentLayer(rr.catalog.OnDuplicateSegmentLayer.REPLACE)
    dataset.register(uris, on_duplicate=on_duplicate).wait()
    dataset.register_asset(f"file://{metadata_rrd.resolve()}")
    print("  registration done")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--repo-id",
        default=DEFAULT_REPO_ID,
        help=f"HuggingFace dataset repo id (default: {DEFAULT_REPO_ID}).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=DEFAULT_OUTPUT_DIR,
        help=f"Directory to store downloaded dataset and output RRDs (default: {DEFAULT_OUTPUT_DIR}).",
    )
    parser.add_argument(
        "--catalog-url",
        default="rerun+http://127.0.0.1:51234",
        help="Rerun catalog URL to register episodes with. Pass an empty string to skip registration.",
    )
    parser.add_argument(
        "--dataset-name",
        default=None,
        help="Name of the dataset to create/use in the catalog (default: derived from --repo-id).",
    )
    parser.add_argument(
        "--keep-combined",
        action="store_true",
        help="Keep the intermediate combined RRD after splitting (useful for debugging).",
    )
    args = parser.parse_args()

    output_dir = args.output_dir
    repo_slug = args.repo_id.replace("/", "_")
    dataset_dir = output_dir / "lerobot" / repo_slug
    rrd_dir = output_dir / "rrds" / repo_slug
    combined_rrd = output_dir / f"{repo_slug}_combined.rrd"
    metadata_rrd = output_dir / f"{repo_slug}_metadata.rrd"

    download_dataset(args.repo_id, dataset_dir)
    lerobot_to_combined_rrd(dataset_dir, combined_rrd)
    episode_paths = split_into_episode_rrds(combined_rrd, rrd_dir)
    write_metadata_rrd(dataset_dir, metadata_rrd)

    if not args.keep_combined:
        combined_rrd.unlink()

    print(f"\nWrote {len(episode_paths)} per-episode RRDs to {rrd_dir}")

    if args.catalog_url:
        dataset_name = args.dataset_name or repo_slug
        register_to_catalog(episode_paths, metadata_rrd, catalog_url=args.catalog_url, dataset_name=dataset_name)


if __name__ == "__main__":
    main()
