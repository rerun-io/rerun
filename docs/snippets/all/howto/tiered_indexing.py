"""Choose which entity paths and timelines to index in a catalog dataset."""

from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

import rerun as rr


def index_dataset(
    client: rr.catalog.CatalogClient, dataset_name: str, segment_id: str
) -> None:
    # region: inspect
    dataset = client.get_dataset(dataset_name)
    schema = dataset.schema()
    for timeline in schema.index_columns():
        print(timeline.name)
    print(schema.entity_paths())
    # endregion: inspect

    # region: apply
    from rerun.catalog import ChunkIndexingPolicy

    policy = ChunkIndexingPolicy(
        entity_paths=["/camera/front", "/robot/joints"],
        timelines=["capture_time"],
    )
    dataset.set_chunk_indexing_policy(policy).wait()
    # endregion: apply

    # region: indexed
    from rerun.catalog import DatasetQueryScope

    dataset = client.get_dataset(dataset_name)
    schema = dataset.schema(scope=DatasetQueryScope.INDEXED)
    print(schema.entity_paths())
    print([timeline.name for timeline in schema.index_columns()])

    samples = dataset.reader(
        index="capture_time",
        scope=DatasetQueryScope.INDEXED,
    )
    samples.limit(5).show()
    # endregion: indexed

    assert "/camera/front" in schema.entity_paths()
    assert "capture_time" in {
        timeline.name for timeline in schema.index_columns()
    }

    # region: fallback
    from rerun import catalog

    segment = dataset.filter_segments(segment_id)
    camera = segment.filter_contents("/camera/front")
    try:
        samples = camera.reader(
            index="processing_time",
            scope=catalog.DatasetQueryScope.INDEXED,
        )
    except catalog.ChunkNotIndexedError:
        samples = camera.reader(
            index="processing_time",
            scope=catalog.DatasetQueryScope.FULL,
        )
    samples.show()
    # endregion: fallback

    # region: segment
    segment = dataset.filter_segments(segment_id)
    diagnostics = segment.filter_contents("/diagnostics")
    events = diagnostics.reader(index="processing_time")
    events.limit(5).show()
    # endregion: segment

    # region: widen
    wider = ChunkIndexingPolicy(
        entity_paths=policy.entity_paths,
        timelines=["capture_time", "processing_time"],
    )
    dataset.set_chunk_indexing_policy(wider).wait()
    # endregion: widen

    # region: diagnostics
    monitoring = ChunkIndexingPolicy(
        entity_paths=[
            "/camera/front",
            "/robot/joints",
            "/diagnostics",
        ],
        timelines=wider.timelines,
    )
    dataset.set_chunk_indexing_policy(monitoring).wait()
    # endregion: diagnostics

    # region: subtree
    rules = ChunkIndexingPolicy(
        entity_paths=[
            "/camera/**",
            "-/camera/debug/**",
            "/robot/joints",
        ],
        timelines=["capture_time"],
    )
    matched = rules.match(dataset.schema())
    dataset.set_chunk_indexing_policy(matched).wait()
    # endregion: subtree

    # region: restore
    dataset.set_chunk_indexing_policy(None).wait()
    # endregion: restore


def create_unindexed_dataset(client: rr.catalog.CatalogClient) -> None:
    # region: create_empty_index
    from rerun.catalog import ChunkIndexingPolicy

    empty = ChunkIndexingPolicy(entity_paths=[], timelines=[])
    dataset = client.create_dataset(
        "new_recordings", chunk_indexing_policy=empty
    )
    # endregion: create_empty_index

    assert dataset.chunk_indexing_policy == empty


def write_recording(path: Path) -> None:
    """Write two interleaved, two-row chunks per entity."""
    start = np.datetime64("2025-01-01T12:00:00", "ms")
    chunks = [
        ("/camera/front", [0, 40], [8, 49], {"exposure_ms": [3.0, 3.1]}),
        ("/robot/joints", [0, 20], [3, 23], {"angle_rad": [0.40, 0.42]}),
        ("/diagnostics", [0, 50], [5, 56], {"voltage": [24.5, 24.4]}),
        ("/camera/front", [80, 120], [109, 153], {"exposure_ms": [3.1, 3.2]}),
        ("/robot/joints", [40, 60], [45, 68], {"angle_rad": [0.44, 0.46]}),
        ("/diagnostics", [100, 150], [112, 162], {"voltage": [24.1, 23.8]}),
    ]
    with rr.RecordingStream(
        "rerun_example_tiered_indexing", recording_id=path.stem
    ) as recording:
        recording.save(path)
        for entity, capture_ms, processing_ms, components in chunks:
            recording.send_columns(
                entity,
                indexes=[
                    rr.TimeColumn(
                        "capture_time", timestamp=start + np.array(capture_ms)
                    ),
                    rr.TimeColumn(
                        "processing_time",
                        timestamp=start + np.array(processing_ms),
                    ),
                ],
                columns=rr.AnyValues.columns(
                    drop_untyped_nones=True, **components
                ),
            )


def main() -> None:
    """Run on Rerun DB Local, which always indexes everything."""
    with TemporaryDirectory() as directory:
        path = Path(directory) / "sensors.rrd"
        write_recording(path)
        dataset_name = "recordings"
        with rr.server.Server(
            host="127.0.0.1", datasets={dataset_name: [path]}
        ) as server:
            client = server.client()
            index_dataset(client, dataset_name, segment_id=path.stem)
            create_unindexed_dataset(client)


if __name__ == "__main__":
    main()
