"""Create, edit, and query annotated time spans."""

from __future__ import annotations

import tempfile
from pathlib import Path

import rerun as rr


def main() -> None:
    with tempfile.TemporaryDirectory() as directory:
        # Gripper opening as a fraction, from 0 (closed) to 1 (fully open).
        gripper_signals = {
            "episode_1": ([0.0, 1.0, 3.0, 10.0], [1.0, 0.0, 1.0, 1.0]),
            "episode_2": (
                [0.0, 0.5, 1.0, 3.0, 9.0, 10.0],
                [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            ),
        }
        paths = []
        for segment_id, (times, opening) in gripper_signals.items():
            path = Path(directory) / f"{segment_id}.rrd"
            with rr.RecordingStream(
                "rerun_example_spans", recording_id=segment_id
            ) as recording:
                recording.save(path)
                recording.send_columns(
                    "/gripper",
                    indexes=[rr.TimeColumn("time", duration=times)],
                    columns=rr.Scalars.columns(scalars=opening),
                )
            paths.append(path)

        with rr.server.Server(
            temporary=True,
            host="127.0.0.1",
            datasets={"robot_recordings": paths},
        ) as server:
            catalog = server.client()
            # On Rerun DB, connect to your deployment instead:
            # catalog = rr.catalog.CatalogClient("rerun://api.<stack>.cloud.rerun.io")

            # region: create
            import pyarrow as pa

            from rerun.experimental.spans import SpanTable

            dataset = catalog.get_dataset("robot_recordings")
            annotations = SpanTable.create(
                dataset,
                index="time",
                schema=pa.schema([
                    ("state", pa.string()),
                    ("score", pa.float32()),
                ]),
            )
            # endregion: create

            assert SpanTable.open(dataset).table.id == annotations.table.id

            # region: add_or_edit
            from datetime import timedelta

            annotations = SpanTable.open(dataset)

            span_id = annotations.append(
                segment_id="episode_1",
                start=timedelta(seconds=1),
                end=timedelta(seconds=3),
                data={"state": "grasp", "score": 0.92},
            )

            annotations.upsert(
                segment_id="episode_1",
                span_id=span_id,
                start=timedelta(seconds=1),
                end=timedelta(seconds=3),
                data={"state": "grasp", "score": 0.97},
            )
            # endregion: add_or_edit

            rows = annotations.table.reader().to_arrow_table()
            assert rows["rerun_span_id"].to_pylist() == [span_id]
            assert rows["state"].to_pylist() == ["grasp"]
            assert round(rows["score"][0].as_py(), 2) == 0.97
            assert rows["time:start"].cast(pa.int64()).to_pylist() == [
                1_000_000_000
            ]
            assert rows["time:end"].cast(pa.int64()).to_pylist() == [
                3_000_000_000
            ]

            annotations.append(
                segment_id="episode_2",
                start=timedelta(seconds=1),
                end=timedelta(seconds=3),
                data={"state": "grasp"},
            )

            # region: from_signal
            from datafusion import col
            from datafusion import functions as F

            closed = col("/gripper:Scalars:scalars")[0] < 0.5
            changes = (
                dataset
                .filter_contents("/gripper")
                .reader(index="time")
                .with_column("closed", closed)
                .with_column(
                    "was_closed",
                    F.lag(
                        col("closed"),
                        partition_by=[col("rerun_segment_id")],
                        order_by=[col("time")],
                    ),
                )
                .filter(col("closed") != col("was_closed"))
            )
            grasp_spans = (
                changes
                .with_column(
                    "next_change",
                    F.lead(
                        col("time"),
                        partition_by=[col("rerun_segment_id")],
                        order_by=[col("time")],
                    ),
                )
                .filter(col("closed") & col("next_change").is_not_null())
                .select(
                    "rerun_segment_id",
                    col("time").alias("time:start"),
                    col("next_change").alias("time:end"),
                )
            )

            detected = SpanTable.create(
                dataset, index="time", name="detected_grasps"
            )
            detected.write(grasp_spans.to_arrow_table())
            # endregion: from_signal

            detected_rows = (
                detected.reader().sort("rerun_segment_id").to_arrow_table()
            )
            assert detected_rows["rerun_segment_id"].to_pylist() == [
                "episode_1",
                "episode_2",
            ]
            assert detected_rows["time:start"].cast(pa.int64()).to_pylist() == [
                1_000_000_000,
                1_000_000_000,
            ]
            assert detected_rows["time:end"].cast(pa.int64()).to_pylist() == [
                3_000_000_000,
                3_000_000_000,
            ]

            # region: query
            from datafusion import col

            annotations = SpanTable.open(dataset)
            selected = annotations.reader().filter(
                (col("state") != "failure") & (col("score") >= 0.7)
            )
            curated = selected.to_arrow_table()
            # endregion: query

            assert curated["rerun_span_id"].to_pylist() == [span_id]

            # region: filter_segment
            annotations = SpanTable.open(dataset)
            episode_spans = annotations.reader().filter(
                col("rerun_segment_id") == "episode_1"
            )
            # endregion: filter_segment

            assert episode_spans.to_arrow_table()[
                "rerun_span_id"
            ].to_pylist() == [span_id]
            assert annotations.reader().count() == 2

            # region: hierarchy
            annotations = SpanTable.open(dataset)

            annotations.append(
                segment_id="episode_1",
                start=timedelta(seconds=0),
                end=timedelta(seconds=5),
                data={"state": "pick_and_place"},
            )

            spans = annotations.reader()
            grasps = spans.filter(col("state") == "grasp").alias("grasp")
            tasks = spans.filter(col("state") == "pick_and_place").alias("task")

            nested_grasps = grasps.join_on(
                tasks,
                grasps.col("rerun_segment_id") == tasks.col("rerun_segment_id"),
                grasps.col("time:start") >= tasks.col("time:start"),
                grasps.col("time:end") <= tasks.col("time:end"),
                how="semi",
            ).to_arrow_table()
            # endregion: hierarchy

            assert nested_grasps["rerun_span_id"].to_pylist() == [span_id]

            annotations.append(
                segment_id="episode_1",
                start=timedelta(seconds=4),
                end=timedelta(seconds=5),
                data={"state": "idle"},
            )

            # region: curation
            from rerun.experimental.spans import Curation

            ctx = dataset.catalog.ctx
            ctx.register_view("training_recordings", dataset.segment_table())
            recordings = ctx.sql(
                "SELECT rerun_segment_id FROM training_recordings"
                " WHERE rerun_segment_id = 'episode_1'"
            )
            spans = annotations.reader()
            tasks = spans.filter(col("state") == "pick_and_place")
            view = dataset.filter_segments(recordings).filter_segments(tasks)
            curation = (
                Curation
                .from_source(view, index="time")
                .filter_spans(tasks)
                .exclude_spans(spans.filter(col("state") == "idle"))
            )
            # endregion: curation

            coordinates = curation.to_arrow()
            assert coordinates["segment_id"].to_pylist() == ["episode_1"]
            assert coordinates["start"].cast(pa.int64()).to_pylist() == [0]
            ends = coordinates["end"].cast(pa.int64()).to_pylist()
            assert ends == [3_999_999_999]

            # region: delete
            annotations = SpanTable.open(dataset)
            annotations.delete()
            # endregion: delete

            assert catalog.get_dataset("robot_recordings").id == dataset.id
            assert sorted(dataset.segment_ids()) == ["episode_1", "episode_2"]
            assert all(path.is_file() for path in paths)
            try:
                SpanTable.open(dataset)
            except LookupError:
                pass
            else:
                raise AssertionError(
                    "Deleting annotations must remove their span table"
                )


if __name__ == "__main__":
    main()
