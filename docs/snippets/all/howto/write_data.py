"""Write recordings, layers, assets, and blueprints to a dataset."""

from __future__ import annotations

from contextlib import chdir
from tempfile import TemporaryDirectory

import rerun as rr


def write_data(
    dataset: rr.catalog.DatasetEntry, client: rr.catalog.CatalogClient
) -> None:
    # region: write
    import rerun as rr

    with rr.RecordingStream(
        "rerun_example_write_data", recording_id="episode-001"
    ) as recording:
        recording.save("episode.rrd")
        for frame, temperature in enumerate([20.0, 21.0]):
            recording.set_time("frame", sequence=frame)
            recording.log("sensor/temperature", rr.Scalars(temperature))

    dataset.write_segments("episode.rrd").wait()
    result = dataset.filter_segments("episode-001").reader(index="frame")
    result.show()
    # endregion: write

    values = result.select("/sensor/temperature:Scalars:scalars").to_pydict()
    assert sorted(values["/sensor/temperature:Scalars:scalars"]) == [
        [20.0],
        [21.0],
    ]

    # region: layer
    segment = dataset.segment("episode-001")
    scores = rr.chunk.Chunk.from_columns(
        "/prediction",
        indexes=[rr.TimeColumn("frame", sequence=[0, 1])],
        columns=rr.Scalars.columns(scalars=[0.2, 0.9]),
    )
    segment.write_layer("scores", scores).wait()
    # endregion: layer

    assert segment.layers() == {"base", "scores"}

    # region: asset
    with rr.RecordingStream(
        "rerun_example_write_data", recording_id="gripper"
    ) as recording:
        recording.save("gripper.rrd")
        recording.log("gripper", rr.Points3D([[3, 2, 0]]), static=True)

    dataset.write_asset(
        "gripper.rrd", "gripper", mode="opt_in", segments=["episode-001"]
    ).wait()
    # endregion: asset

    assert dataset.assets_for_segment("episode-001") == ["gripper"]

    # region: blueprint
    import rerun.blueprint as rrb

    blueprint = rrb.Blueprint(rrb.Spatial3DView(origin="/gripper"))
    blueprint.save("rerun_example_write_data", "dashboard.rbl")
    dataset.write_blueprint(
        "dashboard.rbl", name="Diagnostics", set_default=True
    ).wait()
    # endregion: blueprint

    # region: stage
    from uuid import uuid4

    with rr.RecordingStream(
        "rerun_example_write_data", recording_id="episode-001"
    ) as recording:
        recording.save("calibration.rrd")
        recording.log("sensor", rr.AnyValues(offset_celsius=-0.5), static=True)

    uri, alias = client.stage("calibration.rrd", key=f"staged/{uuid4()}.rrd")
    dataset.register(
        [uri], layer_name="calibration", storage_location=alias
    ).wait()
    # endregion: stage

    assert segment.layers() == {"base", "scores", "calibration"}


if __name__ == "__main__":
    with (
        TemporaryDirectory() as tmp,
        chdir(tmp),
        rr.server.Server(host="127.0.0.1", temporary=True) as server,
    ):
        client = server.client()
        dataset = client.create_dataset("sessions", exist_ok=True)
        write_data(dataset, client)
