"""Query recordings on a Rerun DB server and convert the results."""

from __future__ import annotations

import os
import tempfile
from inspect import getsource, signature
from pathlib import Path
from runpy import run_path
from unittest.mock import ANY, patch

import numpy as np

import rerun as rr
import rerun.blueprint as rrb

NUM_FRAMES = 150


def write_recording(path: Path, recording_id: str) -> None:
    """Write a robot recording on a `frame_nr` timeline.

    Parameters
    ----------
    path:
        Where to save the `.rrd` file.
    recording_id:
        Recording ID to give the recording.
    """
    with rr.RecordingStream(
        "rerun_example_get_data_out", recording_id=recording_id
    ) as recording:
        recording.save(path)
        frame_nr = rr.TimeColumn("frame_nr", sequence=range(NUM_FRAMES))
        positions = np.linspace(0.0, 1.0, NUM_FRAMES * 3).reshape(-1, 3)
        for entity in ("/world/robot", "/world/robot/arm"):
            recording.send_columns(
                entity,
                indexes=[frame_nr],
                columns=rr.Points3D.columns(positions=positions),
            )
        recording.send_columns(
            "/world/robot/debug",
            indexes=[frame_nr],
            columns=rr.TextLog.columns(text=["ok"] * NUM_FRAMES),
        )
        for entity in ("/sensors/imu", "/robot/gripper/force"):
            recording.send_columns(
                entity,
                indexes=[frame_nr],
                columns=rr.Scalars.columns(
                    scalars=np.sin(np.arange(NUM_FRAMES) / 10.0)
                ),
            )


def main() -> None:
    previous_dir = Path.cwd()
    with (
        tempfile.TemporaryDirectory() as directory,
        tempfile.TemporaryDirectory() as uploads,
    ):
        os.chdir(directory)
        try:
            write_recording(Path("recording.rrd"), "recording_001")
            write_recording(Path("recording1.rrd"), "recording_001")
            write_recording(Path("recording2.rrd"), "recording_002")
            Path("recordings_dir").mkdir()
            write_recording(
                Path("recordings_dir") / "recording3.rrd", "recording_003"
            )
            register_recordings()
            server_options = signature(rr.server.Server).bind(host="127.0.0.1")
            if "storage" in server_options.signature.parameters:
                server_options.arguments["storage"] = {
                    "default": Path(uploads),
                    "robots": Path(directory),
                }
            with rr.server.Server(**server_options.kwargs) as server:
                check_object_storage_examples(server)
            run_queries()
            convert_to_arrow()
            convert_to_pandas()
            convert_to_polars()
            read_without_server()
        finally:
            os.chdir(previous_dir)


def register_recordings() -> None:
    # region: register_recording
    from pathlib import Path

    import rerun as rr

    server = rr.server.Server(host="127.0.0.1")
    dataset = server.client().create_dataset("robot_runs")
    dataset.register([Path("recording1.rrd").resolve().as_uri()]).wait()
    # endregion: register_recording

    try:
        # region: inspect_registration
        segments = dataset.segment_table().select(
            "rerun_segment_id", "rerun_size_bytes", "rerun_num_chunks"
        )
        segments.limit(5).show()
        # endregion: inspect_registration

        # A pre-existing segment makes just one URL in the batch fail.
        duplicate = Path("recording2.rrd").resolve().as_uri()
        dataset.register([duplicate]).wait()

        # region: register_batch
        urls = [
            Path("recording2.rrd").resolve().as_uri(),
            Path("recordings_dir/recording3.rrd").resolve().as_uri(),
        ]
        failed = []
        for result in dataset.register(urls).iter_results():
            if result.is_error:
                failed.append(result.uri)
                print(result.uri, result.error)
            else:
                print(result.uri, result.segment_id)
        # endregion: register_batch

        assert failed == [duplicate], failed
        dataset.unregister(
            segments_to_drop=["recording_002"], layers_to_drop=["base"]
        ).wait()

        # region: retry_failed
        if failed:
            dataset.register(failed).wait()
        # endregion: retry_failed

        assert sorted(dataset.segment_ids()) == [
            "recording_001",
            "recording_002",
            "recording_003",
        ]
    finally:
        server.shutdown()


def register_from_object_storage() -> None:
    # region: rerun_db_onboarding
    import rerun as rr

    rr.login()
    client = rr.catalog.CatalogClient("rerun://api.example.cloud.rerun.io")
    dataset = client.create_dataset("first_recordings")
    dataset.register(["s3://your-bucket/recordings/first.rrd"]).wait()
    print(dataset.info())
    # endregion: rerun_db_onboarding

    # region: register_storage_location
    dataset.register(
        ["s3://fleet/run-01.rrd"],
        storage_location="robots",
    ).wait()
    # endregion: register_storage_location

    # region: register_recording_blueprint
    dataset.register_blueprint(
        "s3://your-bucket/blueprints/inspection.rbl",
        "inspection",
    )
    # endregion: register_recording_blueprint


def upload_local_rrd(
    deployment_url: str, dataset_name: str, rrd_path: Path, object_key: str
) -> None:
    # region: open_upload_dataset
    from rerun.catalog import CatalogClient

    client = CatalogClient(deployment_url)
    dataset = client.get_dataset(dataset_name)
    # endregion: open_upload_dataset

    if hasattr(dataset, "write_segments") and callable(dataset.write_segments):
        # region: write_local_rrd
        dataset.write_segments(rrd_path).wait()
        # endregion: write_local_rrd
    else:
        # region: stage_recording
        url = client.stage(rrd_path, key=object_key)
        assert isinstance(url, str)
        dataset.register([url]).wait()
        # endregion: stage_recording


def connect_job(url: str, token: str | None) -> rr.catalog.CatalogClient:
    # region: job_token
    from rerun.catalog import CatalogClient

    client = CatalogClient(url, token=token)
    # endregion: job_token

    return client


def check_object_storage_examples(server: rr.server.Server) -> None:
    """Run the storage examples against a local catalog and real files."""
    blueprint_path = Path("inspection.rbl").resolve()
    rrb.Blueprint(auto_views=True).save(
        "rerun_example_get_data_out", blueprint_path
    )
    example = getsource(register_from_object_storage)
    first_url = Path("recording.rrd").resolve().as_uri()
    named_store_url = Path("recording2.rrd").resolve().as_uri()
    local_urls = {
        "rerun://api.example.cloud.rerun.io": server.url(),
        "s3://your-bucket/recordings/first.rrd": first_url,
        "s3://fleet/run-01.rrd": named_store_url,
        "s3://your-bucket/blueprints/inspection.rbl": blueprint_path.as_uri(),
    }
    for placeholder, url in local_urls.items():
        assert placeholder in example, f"Missing URL in example: {placeholder}"
        example = example.replace(placeholder, url)

    example_path = Path("register_from_object_storage.py")
    example_path.write_text(example, encoding="utf-8")
    register = run_path(str(example_path))[
        register_from_object_storage.__name__
    ]
    with (
        patch("rerun.auth.init_login_flow", return_value=None) as login,
        patch.object(
            rr.catalog.DatasetEntry,
            "register",
            autospec=True,
            side_effect=rr.catalog.DatasetEntry.register,
        ) as register_urls,
    ):
        register()
        login.assert_called_once_with()
        register_urls.assert_any_call(
            ANY, [named_store_url], storage_location="robots"
        )

    dataset = connect_job(server.url(), token=None).get_dataset(
        "first_recordings"
    )
    assert sorted(dataset.segment_ids()) == ["recording_001", "recording_002"]
    default = dataset.default_blueprint()
    assert default is not None and default.name == "inspection"

    destination = server.client().create_dataset("uploads")
    rrd_path = Path("inspection.rrd")
    write_recording(rrd_path, "uploaded_recording")
    upload_local_rrd(
        server.url(), destination.name, rrd_path, "robot-01/inspection.rrd"
    )
    assert destination.segment_ids() == ["uploaded_recording"]

    with patch.object(rr.catalog, "CatalogClient", autospec=True) as connect:
        connect_job(server.url(), "token-from-secret-store")
        connect.assert_called_once_with(
            server.url(), token="token-from-secret-store"
        )


def run_queries() -> None:
    # region: start_server
    import rerun as rr

    # Start a server with one or more .rrd files
    with rr.server.Server(
        temporary=True, datasets={"my_dataset": ["recording.rrd"]}
    ) as server:
        client = server.client()
        dataset = client.get_dataset("my_dataset")
    # endregion: start_server

    with rr.server.Server(
        temporary=True,
        datasets={
            # Explicit list of RRD files
            "dataset1": ["recording1.rrd", "recording2.rrd"],
            # Directory containing RRD files
            "dataset2": "recordings_dir",
        },
    ) as server:
        client = server.client()
        # Access each dataset by name
        ds1 = client.get_dataset("dataset1")
        ds2 = client.get_dataset("dataset2")

        assert sorted(ds1.segment_ids()) == ["recording_001", "recording_002"]
        assert ds2.segment_ids() == ["recording_003"]
        dataset = ds1

        # region: filter_selection
        # Filter by entity paths
        selection = dataset.filter_contents(["/world/robot/**", "/sensors/**"])

        # Filter by segment IDs
        selection = dataset.filter_segments(["recording_001", "recording_002"])

        # Chain filters
        selection = dataset.filter_contents(["/world/**"]).filter_segments([
            "recording_001"
        ])
        # endregion: filter_selection

        assert selection.reader(index="frame_nr").count() == NUM_FRAMES

        # region: filter_semantics
        from rerun.catalog import ContentFilter

        # Selects `/world/robot/arm/**` only
        selection = dataset.filter_contents("/world/robot/**").filter_contents(
            "/world/robot/arm/**"
        )

        # Selects nothing, since no entity is in both subtrees
        selection = dataset.filter_contents("/world/robot/**").filter_contents(
            "/sensors/**"
        )

        # Selects both subtrees
        selection = dataset.filter_contents(["/world/robot/**", "/sensors/**"])

        # Selects `/world/robot/**` without `/world/robot/debug/**`
        selection = dataset.filter_contents([
            "/world/robot/**",
            "-/world/robot/debug/**",
        ])

        # Same, but narrowing an existing selection
        robot = dataset.filter_contents("/world/robot/**")
        selection = robot.filter_contents(
            ContentFilter.everything().exclude("/world/robot/debug/**")
        )
        # endregion: filter_semantics

        columns = selection.reader(index="frame_nr").schema().names
        assert "/world/robot/arm:Points3D:positions" in columns
        assert "/world/robot/debug:TextLog:text" not in columns

        # region: datafusion_filter
        from datafusion import col

        df = dataset.reader(index="frame_nr")

        # Filter by index range
        df = df.filter(col("frame_nr") >= 0).filter(col("frame_nr") <= 100)

        # Filter by column not null
        df = df.filter(col("/world/robot:Points3D:positions").is_not_null())

        # Select specific columns
        df = df.select("frame_nr", "/world/robot:Points3D:positions")
        # endregion: datafusion_filter

        assert df.count() == 2 * 101

        for name in ("run_a", "run_b"):
            client.create_dataset(name).register([
                Path("recording1.rrd").resolve().as_uri()
            ]).wait()

        # region: cross_datasets
        ctx = client.ctx
        ctx.register_view(
            "run_a", client.get_dataset("run_a").reader(index="frame_nr")
        )
        ctx.register_view(
            "run_b", client.get_dataset("run_b").reader(index="frame_nr")
        )

        df = ctx.sql("""
            SELECT rerun_segment_id, frame_nr,
                "/robot/gripper/force:Scalars:scalars"[1] AS force
            FROM run_a
            UNION ALL
            SELECT rerun_segment_id, frame_nr,
                "/robot/gripper/force:Scalars:scalars"[1] AS force
            FROM run_b
        """)
        # endregion: cross_datasets

        assert df.count() == 2 * NUM_FRAMES


def convert_to_arrow() -> None:
    # region: to_arrow
    import rerun as rr

    with rr.server.Server(
        temporary=True, datasets={"my_dataset": ["recording.rrd"]}
    ) as server:
        dataset = server.client().get_dataset("my_dataset")
        table = dataset.reader(index="frame_nr").to_arrow_table()
    # endregion: to_arrow

    assert table.num_rows == NUM_FRAMES


def convert_to_pandas() -> None:
    # region: to_pandas
    import rerun as rr

    with rr.server.Server(
        temporary=True, datasets={"my_dataset": ["recording.rrd"]}
    ) as server:
        dataset = server.client().get_dataset("my_dataset")
        df = dataset.reader(index="frame_nr").to_pandas()
    # endregion: to_pandas

    assert len(df) == NUM_FRAMES


def convert_to_polars() -> None:
    # region: to_polars
    import polars as pl

    import rerun as rr

    with rr.server.Server(
        temporary=True, datasets={"my_dataset": ["recording.rrd"]}
    ) as server:
        dataset = server.client().get_dataset("my_dataset")
        df = pl.from_arrow(dataset.reader(index="frame_nr").to_arrow_table())
    # endregion: to_polars

    assert len(df) == NUM_FRAMES


def read_without_server() -> None:
    # region: rrd_reader
    from rerun.chunk import RrdReader

    store = RrdReader("recording.rrd").stream().collect()
    df = store.reader(index="frame_nr")

    print(df.to_pandas())
    # endregion: rrd_reader


if __name__ == "__main__":
    main()
