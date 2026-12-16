"""The LeRobot view of a Rerun catalog dataset, stored as an asset of that dataset."""

from __future__ import annotations

import json
from dataclasses import asdict, dataclass
from typing import TYPE_CHECKING, Any

from datafusion import col

import rerun as rr
from rerun.chunk import Chunk, ChunkStore

if TYPE_CHECKING:
    from pathlib import Path

    from rerun.catalog import DatasetEntry

APPLICATION_ID = "lerobot"
METADATA_ASSET = "lerobot_metadata"
METADATA_ENTITY = "/__lerobot"


@dataclass(frozen=True)
class CatalogLayout:
    """Where the LeRobot features are in the catalog dataset."""

    index: str
    """
    The timeline that frames are sampled on.

    A sequence timeline has one frame per index.
    A timestamp or duration timeline is sampled at the dataset's fps, taking the latest value of every feature.
    """

    columns: dict[str, str]
    """The `entity_path:Archetype:component` column of each feature."""

    curation_tag: str | None
    """
    The tag of the saved curation that says which frames of each segment are its episode.

    Without it, every segment is one episode, from its first index to its last.
    """


@dataclass(frozen=True)
class LeRobotMetadata:
    """What LeRobot needs to know about a catalog dataset to train from it."""

    info: dict[str, Any]
    """LeRobot's `meta/info.json`. The episode and frame counts in it are ignored."""

    stats: dict[str, Any]
    """LeRobot's `meta/stats.json`."""

    tasks: list[str]
    """The one task that every episode has."""

    layout: CatalogLayout

    def write_rrd(self, path: Path) -> None:
        """Write the metadata to an RRD that can be registered as an asset of the dataset."""
        components = rr.AnyValues.columns(
            info=[json.dumps(self.info)],
            stats=[json.dumps(self.stats)],
            tasks=[json.dumps(self.tasks)],
            layout=[json.dumps(asdict(self.layout))],
        )
        chunk = Chunk.from_columns(METADATA_ENTITY, indexes=[], columns=components)
        ChunkStore.from_chunks([chunk]).write_rrd(path, application_id=APPLICATION_ID, recording_id=METADATA_ASSET)

    @classmethod
    def read(cls, dataset: DatasetEntry) -> LeRobotMetadata:
        """Read the metadata from its asset."""
        asset_dataset = dataset.asset_dataset()
        if asset_dataset is None or METADATA_ASSET not in asset_dataset.segment_ids():
            raise LookupError(
                f"Dataset {dataset.name!r} has no {METADATA_ASSET!r} asset, write one with describe_dataset.py"
            )
        [row] = asset_dataset.reader(index=None).filter(col("rerun_segment_id") == METADATA_ASSET).to_pylist()
        if row.get(f"{METADATA_ENTITY}:layout") is None:
            raise LookupError(
                f"The {METADATA_ASSET!r} asset of {dataset.name!r} has no layout, write it with describe_dataset.py"
            )
        info, stats, tasks, layout = (
            json.loads(row[f"{METADATA_ENTITY}:{name}"][0]) for name in ("info", "stats", "tasks", "layout")
        )
        return cls(info=info, stats=stats, tasks=tasks, layout=CatalogLayout(**layout))
