"""Count the grasps in each `re`robot episode of the query tutorial."""

import os
import tempfile
from pathlib import Path

import rerun as rr

# The tutorial downloads the episodes and serves them with `rerun server`.
# This file serves the copies in the repository, so that it runs on its own.
_episodes = Path(__file__).parents[4] / "tests" / "assets" / "rrd" / "rerobot"
_server = rr.server.Server(temporary=True, datasets={"rerobot": _episodes})
client = _server.client()

# The layer files below are written to the working directory.
os.chdir(tempfile.mkdtemp())

# region: info
dataset = client.get_dataset("rerobot")
print(dataset.info())
# endregion: info

# region: query
from datafusion import col

GRIP = "/gripper/grip:Scalars:scalars"
JOINTS = "/joints:Scalars:scalars"

df = dataset.filter_contents(["/gripper/grip", "/joints"]).reader(
    index="robot_time"
)
df.select("rerun_segment_id", "robot_time", GRIP).show(5)
# endregion: query

# region: find_grasps
from datafusion import functions as F

CLOSED_BELOW = 0.25

grasps = (
    df
    .with_column("closed", col(GRIP)[0] < CLOSED_BELOW)
    .with_column(
        "was_closed",
        F.lag(
            col("closed"),
            partition_by=[col("rerun_segment_id")],
            order_by=[col("robot_time")],
        ),
    )
    .filter(col("closed") & ~col("was_closed"))
    .select("rerun_segment_id", "robot_time", JOINTS)
    .cache()
)
grasps.sort("rerun_segment_id", "robot_time").show(3)
# endregion: find_grasps

# region: count_grasps
counts = (
    grasps
    .aggregate(["rerun_segment_id"], [F.count_star().alias("grasps")])
    .sort(col("grasps").sort(ascending=False))
    .to_pandas()
)
print(counts)
# endregion: count_grasps

# region: grasp_links
from rerun.utilities.datafusion import segment_url

links = grasps.with_column("url", segment_url(dataset, timestamp="robot_time"))
for url in links.sort("rerun_segment_id", "robot_time").to_pydict()["url"]:
    print(url)
# endregion: grasp_links


def _start_times() -> dict[str, object]:
    table = dataset.segment_table().select(
        "rerun_segment_id", "property:RecordingInfo:start_time"
    )
    return dict(zip(*table.to_pydict().values()))


start_times_before_layer = _start_times()

# region: write_layer
from pathlib import Path

layer_paths = []
for segment_id, count in zip(counts["rerun_segment_id"], counts["grasps"]):
    path = Path(f"grasps_{segment_id}.rrd").absolute()
    layer_paths.append(path)
    with rr.RecordingStream(
        "rerun_example_rerobot", recording_id=segment_id, send_properties=False
    ) as rec:
        rec.save(path)
        rec.send_property("episode", rr.AnyValues(grasps=int(count)))

dataset.register(
    [path.as_uri() for path in layer_paths],
    layer_name="grasps",
    on_duplicate=rr.catalog.OnDuplicateSegmentLayer.REPLACE,
).wait()
dataset.segment_table().select(
    "rerun_segment_id", "rerun_layer_names", "property:episode:grasps"
).sort("rerun_segment_id").show()
# endregion: write_layer

# The page says `send_properties=False` keeps each episode's start time.
assert _start_times() == start_times_before_layer

# region: select_episodes
busy = dataset.segment_table().filter(col("property:episode:grasps")[0] >= 6)
selection = dataset.filter_segments(busy)
print(sorted(selection.segment_ids()))
# endregion: select_episodes

# The tutorial page prints these counts and this selection.
assert dict(zip(counts["rerun_segment_id"], counts["grasps"])) == {
    "episode_1": 4,
    "episode_2": 6,
    "episode_3": 9,
}
assert sorted(selection.segment_ids()) == ["episode_2", "episode_3"]
