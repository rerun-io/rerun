"""Inspect segment layers, schemas, and assets of a catalog dataset."""

from __future__ import annotations

import tempfile
from pathlib import Path

import rerun as rr


def write_rrd(path: Path, recording_id: str, entity: str) -> Path:
    with rr.RecordingStream(
        "rerun_example_catalog_object_model", recording_id=recording_id
    ) as recording:
        recording.save(path)
        recording.send_columns(
            entity,
            indexes=[rr.TimeColumn("frame", sequence=[0, 1, 2])],
            columns=rr.Scalars.columns(scalars=[0.0, 0.5, 1.0]),
        )
    return path


def write_static_rrd(path: Path, recording_id: str) -> str:
    with rr.RecordingStream(
        "rerun_example_catalog_object_model", recording_id=recording_id
    ) as recording:
        recording.save(path)
        recording.log(
            "/world/robot/mesh",
            rr.Points3D([[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]),
            static=True,
        )
    return path.resolve().as_uri()


def main() -> None:
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        base_a = write_rrd(tmp / "a_base.rrd", "segment_a", "/robot/joint")
        predictions_a = write_rrd(
            tmp / "a_predictions.rrd", "segment_a", "/robot/prediction"
        )
        base_b = write_rrd(tmp / "b_base.rrd", "segment_b", "/robot/joint")
        robot_mesh_path = tmp / "robot_mesh.rrd"
        gripper_mesh_path = tmp / "gripper_mesh.rrd"
        robot_mesh_uri = write_static_rrd(robot_mesh_path, "robot_mesh")
        write_static_rrd(gripper_mesh_path, "gripper_mesh")

        with rr.server.Server(temporary=True) as server:
            client = rr.catalog.CatalogClient(server.url())
            dataset = client.create_dataset("my_dataset")
            dataset.write_segments(base_a).wait()
            dataset.write_segments(base_b).wait()
            dataset.segment("segment_a").write_layer(
                "predictions", predictions_a
            ).wait()
            segment_id = "segment_a"

            # region: schema
            segment_schema = dataset.segment(segment_id).schema()
            print(segment_schema)
            print(dataset.layer("base").schema())
            print(dataset.schema())
            print(dataset.schema().to_arrow())
            # endregion: schema

            # region: manifest
            manifest = dataset.manifest().select(
                "rerun_segment_id",
                "rerun_layer_name",
                "rerun_size_bytes",
                "rerun_num_chunks",
            )
            print(manifest.sort("rerun_segment_id", "rerun_layer_name"))
            # endregion: manifest

            # region: schema_hash
            schema_hashes = dataset.manifest().select(
                "rerun_segment_id",
                "rerun_layer_name",
                "rerun_schema_sha256",
            )
            print(schema_hashes.sort("rerun_segment_id", "rerun_layer_name"))
            # endregion: schema_hash

            # region: segment_layers
            segment = dataset.segment(segment_id)
            print(segment.layers())
            print(segment.url)

            unregistration = segment.delete_layer("predictions")
            unregistration.wait()
            # endregion: segment_layers

            assert set(dataset.segment(segment_id).layers()) == {"base"}

            # region: asset_coverage
            dataset.write_asset(
                robot_mesh_path,
                "robot_mesh",
                mode="opt_in",
                segments=["segment_a"],
            ).wait()
            dataset.write_asset(
                gripper_mesh_path,
                "gripper_mesh",
                mode="opt_in",
                segments=["segment_b"],
            ).wait()

            dataset.add_segments_to_asset("gripper_mesh", ["segment_a"])
            dataset.remove_segments_from_asset("robot_mesh", ["segment_a"])
            print(dataset.assets_for_segment("segment_a"))  # ["gripper_mesh"]
            # endregion: asset_coverage

            assert dataset.assets_for_segment("segment_a") == ["gripper_mesh"]
            assert dataset.assets_for_segment("segment_b") == ["gripper_mesh"]
            dataset.unregister_asset("robot_mesh")
            dataset.unregister_asset("gripper_mesh")
            dataset.register_asset(robot_mesh_uri)

            # region: segment_store
            segment_id = dataset.segment_ids()[0]

            # Covers the chunks of both the segment and the dataset's assets.
            store = dataset.segment_store(segment_id)
            for chunk in store.stream().to_chunks():
                print(chunk.entity_path)

            # Covers only the segment, and no asset RRD manifests are fetched.
            segment_only = dataset.segment_store(
                segment_id, include_assets=False
            )
            # endregion: segment_store

            assert segment_only is not None

            # region: asset_dataset
            asset_dataset = dataset.asset_dataset()
            assert asset_dataset is not None

            print(asset_dataset.schema())

            # Assets only hold static data, so there is no index to read along.
            df = asset_dataset.reader(index=None)
            # endregion: asset_dataset

            assert df.count() == 1


if __name__ == "__main__":
    main()
