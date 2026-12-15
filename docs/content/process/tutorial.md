---
title: "Tutorial: query your first dataset"
order: 100
description: Count the grasps in every episode of a robot dataset with one dataframe query
---

At its core, Rerun is a database. <!-- TODO(RR-6462): update this Rerun description to the new branding -->

In this guide, we explore a query workflow by implementing a "grasp counter" on top of recordings of `re`robot, the six-axis robot on the [Rerun homepage](https://rerun.com).
It has three steps:

1. [Explore an episode in the Viewer](#explore-an-episode-in-the-viewer)
2. [Query the dataset](#query-the-dataset)
3. [Analyze the data and send back the results](#analyze-the-data-and-send-back-the-results)

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).

If you just want to see the final result, the complete script is [`rerobot_query.py`](https://github.com/rerun-io/rerun/tree/latest/docs/snippets/all/tutorials/rerobot_query.py) in the Rerun source tree.
That file serves its own copy of the episodes, so it runs without the download and server steps below.

## Explore an episode in the Viewer

### Get the episodes

Install the SDK with the `catalog` extra, which adds [DataFusion](https://datafusion.apache.org/python/) and [pandas](https://pandas.pydata.org).

```sh
pip install "rerun-sdk[catalog]"
```

Then download the three episodes into an `episodes` folder.

```sh
curl -fL --create-dirs --output-dir episodes \
  -O https://github.com/rerun-io/rerun/raw/latest/tests/assets/rrd/rerobot/episode_1.rrd \
  -O https://github.com/rerun-io/rerun/raw/latest/tests/assets/rrd/rerobot/episode_2.rrd \
  -O https://github.com/rerun-io/rerun/raw/latest/tests/assets/rrd/rerobot/episode_3.rrd
```

Each file is one recording of `re`robot following the cursor, poking, and grabbing for 30 to 60 seconds.
You can also use your own.
Save a few runs of the [logging tutorial](../log/tutorial.md) to `.rrd` files and put them in the same folder.

### Look at an episode

Serve the folder as a dataset named `rerobot` with [Rerun DB Local](../manage/rerun-db-local.md), and keep it running.

```sh
rerun server -d rerobot=episodes
```

In a second terminal, open the server's catalog in the Viewer.

```sh
rerun rerun+http://127.0.0.1:51234
```

Select the `rerobot` dataset and click one of its segments.
A [segment](../manage/catalog-object-model.md#datasets) is one recording in a dataset, so here it is one episode.

<picture>
  <img src="https://static.rerun.io/process_tutorial_episode/e6fcd2e58aff62c89a7c4fa298213666b51fad84/full.png" alt="Rerun Viewer showing one episode with the robot in a 3D view next to plots of the gripper and the joints, and the time cursor on a grasp">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/process_tutorial_episode/e6fcd2e58aff62c89a7c4fa298213666b51fad84/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/process_tutorial_episode/e6fcd2e58aff62c89a7c4fa298213666b51fad84/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/process_tutorial_episode/e6fcd2e58aff62c89a7c4fa298213666b51fad84/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/process_tutorial_episode/e6fcd2e58aff62c89a7c4fa298213666b51fad84/1200w.png">
</picture>

The `/gripper/grip` plot tells us when `re`robot grabs something.
The signal sits around `0.5` while the arm rests or follows the cursor, rises toward `1.0` when the jaws open wide, and drops to `0` when they close.
It also dips to about `0.3` for a light poke.
So the gripper is closed whenever `grip` is below `0.25`, and a grasp starts wherever it goes from open to closed.

## Query the dataset

A query reads many recordings at once into a dataframe, with one row per timestamp in each recording and one column per signal, ready for analysis or training.

### Load the dataset

Create a Python script that connects to the server.

```python
import rerun as rr

client = rr.catalog.CatalogClient("rerun+http://127.0.0.1:51234")
```

Open the dataset and print an overview of what it holds.

snippet: tutorials/rerobot_query[info]

```
DatasetInfo(rerobot: 3 segments, 8.6 MiB)
  contents: 23 entities, 109 component columns
  properties: property:RecordingInfo:start_time
  layers:
    base: in 3 segments
  timelines:
    log_time: timestamp, 2026-12-03 20:48:34.858 257Z … 2026-12-03 20:51:13.349 755Z, in 3 segments
    robot_time: duration, +0.037 300s … +61.446 900s, in 3 segments
```

There are three segments, and every one has the `robot_time` timeline that `re`robot logs its data on.
Each episode starts near zero on that timeline, and the longest runs for a minute.

### Query the gripper and the arm

snippet: tutorials/rerobot_query[query]

```
+------------------+------------+-------------------------------+
| rerun_segment_id | robot_time | /gripper/grip:Scalars:scalars |
+------------------+------------+-------------------------------+
| episode_2        | PT0.0373S  | [0.5]                         |
| episode_2        | PT0.0454S  | [0.5]                         |
| episode_2        | PT0.0535S  | [0.5]                         |
| episode_2        | PT0.062S   | [0.5]                         |
| episode_2        | PT0.0699S  | [0.5]                         |
+------------------+------------+-------------------------------+
```

`filter_contents()` narrows the dataset to the gripper and the joints of the arm, and `reader()` turns them into a dataframe with one row for each `robot_time` value in each segment.
`show(5)` prints the first five rows.
The rows come back in no fixed order, so yours may start with another episode.
The query covers every segment of the dataset, and the `rerun_segment_id` column says which episode a row comes from.

The result is a [DataFusion dataframe](https://datafusion.apache.org/python/), which is lazy.
Nothing is fetched until we print or collect it, so we can keep building on `df`.
Each value of the component column is a list such as `[0.5]`, because [component columns are lists](dataframe-queries.md#why-are-component-columns-lists).
A component column is named after its entity path, archetype, and field, see [Inspecting the schema](get-data-out.md#inspecting-the-schema).

The Viewer can show these rows too.
Add a [dataframe view](../reference/types/views/dataframe_view.md) to an open episode, and it displays the result of a query on that episode as a table.

## Analyze the data and send back the results

Finally, we find every grasp, link to each one, write the counts back to the dataset, and select episodes by them.

### Find the grasps

A grasp starts on a row where the gripper is closed and was open on the row before.

snippet: tutorials/rerobot_query[find_grasps]

```
+------------------+------------+-----------------------------------------------------------------------------------------------------------------+
| rerun_segment_id | robot_time | /joints:Scalars:scalars                                                                                         |
+------------------+------------+-----------------------------------------------------------------------------------------------------------------+
| episode_1        | PT8.0131S  | [0.37689200198041833, -0.6144887334763447, -0.8350584601705631, 0.0, -0.22913362986307617, 0.17757660255287938] |
| episode_1        | PT10.7475S | [0.3540162369014799, -0.487901276219474, -2.0115769596306485, 0.0, -0.06308357352215044, -0.0372800018440968]   |
| episode_1        | PT18.6215S | [-0.18943900316071466, -0.7359253287525586, -0.644818098350309, 0.0, -0.2674340492898296, -0.09420004946520541] |
+------------------+------------+-----------------------------------------------------------------------------------------------------------------+
```

The `closed` column compares the first element of each list with the threshold.
`lag()` is a window function that reads the previous row's value.
Partitioning it by `rerun_segment_id` and ordering it by `robot_time` keeps it inside one episode, so the last row of an episode never leaks into the next.
The filter then keeps only the rows where a grasp starts.

Each grasp row also holds `/joints`, the six joint angles of the arm at that moment.
`re`robot logs every signal at the same rate, so every row holds all of them.
For signals at different rates, see [Time-align and resample data](time_alignment.md), and for camera frames, see [Query images and video](query_videos.md).

The same pattern finds any event that is a change in a signal, such as a contact, a mode switch, or the start of a sub-episode.

`cache()` runs the query once and keeps the result in memory, because the next two steps both use it.
Now count the grasps in each episode, and convert that small result to pandas to print it.

snippet: tutorials/rerobot_query[count_grasps]

<!-- NOLINT_START -->

```
  rerun_segment_id  grasps
0        episode_3       9
1        episode_2       6
2        episode_1       4
```

<!-- NOLINT_END -->

All of the work ran in DataFusion, across every episode at once, and only three rows were converted.
The script needs no changes for a larger dataset, but it reads every gripper and joints row, so its cost grows with the data.
[Query performance tuning](query_performance_tuning.md) explains which parts the server filters and which run on the client.

### Jump to each grasp

[`segment_url`](segment_url.md) builds a link that opens an episode in the Viewer at a point in time, so we can make one for every grasp.

snippet: tutorials/rerobot_query[grasp_links]

```
rerun+http://127.0.0.1:51234/dataset/<DATASET_ID>?segment_id=episode_1#when=robot_time@+8.0131s
rerun+http://127.0.0.1:51234/dataset/<DATASET_ID>?segment_id=episode_1#when=robot_time@+10.7475s
rerun+http://127.0.0.1:51234/dataset/<DATASET_ID>?segment_id=episode_1#when=robot_time@+18.6215s
…
```

There is one link for each of the 19 grasps.
In the Viewer, open the Rerun menu, choose `File`, then `Open from URL…`, and paste one of yours.
The Viewer opens that episode with the time cursor on the grasp.

### Write the result back

The counts exist only inside this script.
To keep them with the data, we add them to the dataset as a [layer](../manage/layers.md).
A layer is a recording with the same recording ID as a segment, registered next to it under a name.
Ours holds a single property for each episode, the number of grasps.

snippet: tutorials/rerobot_query[write_layer]

```
+------------------+-------------------+-------------------------+
| rerun_segment_id | rerun_layer_names | property:episode:grasps |
+------------------+-------------------+-------------------------+
| episode_1        | [base, grasps]    | [4]                     |
| episode_2        | [base, grasps]    | [6]                     |
| episode_3        | [base, grasps]    | [9]                     |
+------------------+-------------------+-------------------------+
```

Every episode now has a `grasps` layer on top of its `base` layer, and the original files are untouched.
`send_properties=False` leaves out the [built-in properties](../manage/properties-and-segments.md#can-the-built-in-properties-be-omitted-from-recordings), so the layer does not replace the start time of its episode.
`REPLACE` overwrites the layer when the script runs again.
The count is a column of the segment table, so the Viewer shows it next to each segment.

<picture>
  <img src="https://static.rerun.io/process_tutorial_grasp_counts/6574167b09d5fcc47838b0a5db12ea605d0b1742/full.png" alt="Rerun Viewer showing the rerobot dataset as a table with a Grasps column next to each episode">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/process_tutorial_grasp_counts/6574167b09d5fcc47838b0a5db12ea605d0b1742/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/process_tutorial_grasp_counts/6574167b09d5fcc47838b0a5db12ea605d0b1742/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/process_tutorial_grasp_counts/6574167b09d5fcc47838b0a5db12ea605d0b1742/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/process_tutorial_grasp_counts/6574167b09d5fcc47838b0a5db12ea605d0b1742/1200w.png">
</picture>

Rerun DB Local [keeps its catalog in memory](../manage/rerun-db-local.md#the-catalog-is-in-memory), so after a restart the layer files are still on disk but no longer registered.
Start the server with the same command, then register the `grasps` layer files again with `dataset.register()` to see the grasp counts.

### Select episodes by their grasps

With the count stored, a query can select episodes by it, for example to train only on the episodes with the most grasps.

snippet: tutorials/rerobot_query[select_episodes]

```
['episode_2', 'episode_3']
```

`segment_table()` reads no recording data, so selecting this way stays cheap on a large dataset.
The selection has the same `reader()` as the dataset, and the [dataloader](../train/dataloader.md) takes it as a source.

## Next steps

- [Query a dataset](get-data-out.md) covers inspecting, selecting, and filtering a dataset, along with SQL and conversion to pandas, Polars, and DuckDB.
- The [Rerun and DataFusion skills](../agents/skills.md) teach a coding agent to write queries like these.
- [How dataframe queries work](dataframe-queries.md) explains how rows are produced, and what happens to static and sparse data.
- [Time-align and resample data](time_alignment.md) queries rows at the timestamps you choose.
- [Query images and video](query_videos.md) decodes frames from a query.
- [Generate segment URLs](segment_url.md) covers the other things a link can select.
- [Query performance tuning](query_performance_tuning.md) explains what runs on the server, for when a dataset gets large.

To annotate time ranges inside an episode, such as sub-episodes, and train from them, see [Curating and training from annotated time spans](../train/spans.md).
To train a model from a dataset, continue with [Tutorial: train with the dataloader](../train/tutorial.md).
