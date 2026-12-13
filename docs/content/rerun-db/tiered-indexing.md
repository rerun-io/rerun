---
title: Tiered indexing
order: 850
description: Choose which entity paths and timelines Rerun DB indexes across a dataset, and read the rest from individual recordings
---

Tiered indexing lets you choose which [entity paths](../data-model/entities.md) and [timelines](../data-model/timelines.md) Rerun DB indexes for queries across recordings.
An RRD stores samples in [chunks](../data-model/chunks.md), each holding component data for one entity path.
For each chunk it indexes, Rerun DB records its location in the file and the time range it covers on each selected timeline it contains.

Every recorded sample stays in [your object store](object-stores.md) as you change the index.
When you select a particular recording, Rerun DB can also look up its chunks in the RRD's footer.

<a id="what-does-the-hub-index-by-default"></a>

## What does Rerun DB index by default?

By default, Rerun DB indexes **every recorded entity path and timeline**, including new ones that appear in later recordings.
The diagrams follow one example RRD that supplies the `base` [layer](../manage/layers.md) of a segment.
Its six temporal chunks interleave camera exposures, joint angles, and diagnostics.
Each sample has [two timestamps](../data-model/timelines.md#several-timelines-at-once) on the same clock.
`capture_time` tells you when the sensor took the measurement, so you can align readings from different sensors.
`processing_time` tells you when the robot finished processing that measurement, so you can investigate delays.

Read the chunks from top to bottom in file order.
Each table shows two rows from the RRD, and outlines each timeline whose range is in the dataset index.
For example, chunk 1 holds two camera exposures, 3.0 and 3.1 ms.
Rerun DB can locate that chunk by its capture range of 0–40 ms or its processing range of 8–49 ms.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem"><strong>Default index</strong><br><span>6 of 6 temporal chunks indexed</span></figcaption>
<img class="diagram" src="https://static.rerun.io/28d0255e965b1fdcb8d3beb1ae3a9b4314bbcc20_diagram-index-default.svg" alt="Example RRD, segment layer base, with its temporal chunks in file order and two rows of each. Times are milliseconds after 12:00:00 UTC. Chunk 1, /camera/front, indexed on capture_time and processing_time: captured at 0 ms, processed at 8 ms, exposure_ms [3.0]; captured at 40 ms, processed at 49 ms, exposure_ms [3.1]. Chunk 2, /robot/joints, indexed on capture_time and processing_time: captured at 0 ms, processed at 3 ms, angle_rad [0.40]; captured at 20 ms, processed at 23 ms, angle_rad [0.42]. Chunk 3, /diagnostics, indexed on capture_time and processing_time: captured at 0 ms, processed at 5 ms, voltage [24.5]; captured at 50 ms, processed at 56 ms, voltage [24.4]. Chunk 4, /camera/front, indexed on capture_time and processing_time: captured at 80 ms, processed at 109 ms, exposure_ms [3.1]; captured at 120 ms, processed at 153 ms, exposure_ms [3.2]. Chunk 5, /robot/joints, indexed on capture_time and processing_time: captured at 40 ms, processed at 45 ms, angle_rad [0.44]; captured at 60 ms, processed at 68 ms, angle_rad [0.46]. Chunk 6, /diagnostics, indexed on capture_time and processing_time: captured at 100 ms, processed at 112 ms, voltage [24.1]; captured at 150 ms, processed at 162 ms, voltage [23.8].">
</figure>

## Which data do you need across recordings?

Suppose you align camera exposures with joint readings for every recording session in a dataset.
You check voltage only when investigating a single session.
For this workload, index only the `capture_time` timeline and the two entity paths `/camera/front` and `/robot/joints`.

To change a dataset's indexing policy, you need [write access](users-and-access.md) and Rerun Python SDK [0.43.0](https://github.com/rerun-io/rerun/releases/tag/0.43.0) or later.
Connect a [Rerun DB client](onboarding.md#run-the-examples-on-rerun-db) and use your dataset's name for `dataset_name`.
Inspect the dataset's full schema to find the path and timeline names in your recordings.

snippet: howto/tiered_indexing[inspect]

Set `entity_paths` and `timelines` together in a `ChunkIndexingPolicy`.
Rerun DB indexes each selected path on each selected timeline that its chunks contain.

snippet: howto/tiered_indexing[apply]

Rerun DB reindexes existing recordings in the background and uses the new policy for subsequent registrations.
During the update, dataset-wide indexed queries can use the paths and timelines the two policies share.
When `wait()` returns, the new index is ready.

The index now covers camera chunks 1 and 4 and joint chunks 2 and 5, with one time range each.
The two diagnostics chunks and the `processing_time` column are gray because they are outside the index.
Storing fewer chunk locations and time ranges can lower your deployment cost.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem"><strong>Align sensors on <code>capture_time</code></strong><br><span>4 of 6 temporal chunks indexed</span></figcaption>
<img class="diagram" src="https://static.rerun.io/1d20f2df12059a110a66f5ce56e3d15783ef9e47_diagram-index-capture.svg" alt="Example RRD, segment layer base, with its temporal chunks in file order and two rows of each. Times are milliseconds after 12:00:00 UTC. Chunk 1, /camera/front, indexed on capture_time: captured at 0 ms, processed at 8 ms, exposure_ms [3.0]; captured at 40 ms, processed at 49 ms, exposure_ms [3.1]. Chunk 2, /robot/joints, indexed on capture_time: captured at 0 ms, processed at 3 ms, angle_rad [0.40]; captured at 20 ms, processed at 23 ms, angle_rad [0.42]. Chunk 3, /diagnostics, outside the index: captured at 0 ms, processed at 5 ms, voltage [24.5]; captured at 50 ms, processed at 56 ms, voltage [24.4]. Chunk 4, /camera/front, indexed on capture_time: captured at 80 ms, processed at 109 ms, exposure_ms [3.1]; captured at 120 ms, processed at 153 ms, exposure_ms [3.2]. Chunk 5, /robot/joints, indexed on capture_time: captured at 40 ms, processed at 45 ms, angle_rad [0.44]; captured at 60 ms, processed at 68 ms, angle_rad [0.46]. Chunk 6, /diagnostics, outside the index: captured at 100 ms, processed at 112 ms, voltage [24.1]; captured at 150 ms, processed at 162 ms, voltage [23.8].">
</figure>

## What happens when you query outside the index?

### Query scopes

`INDEXED` exposes the indexed paths and timelines.
`FULL` exposes the full recorded schema and still uses the index when it covers the query.
To read unindexed data with `FULL`, select the segments you need.
Rerun DB then looks up chunks in those recordings’ footers, which can make the query slower.

### In the Viewer

**Opening one recording.**
Open a recording from the dataset’s [**Segments** tab](../visualize/browse-datasets.md#find-and-compare-segments).
Even if the dataset index excludes both `/diagnostics` and `processing_time`, you can select that timeline, play or scrub through the recording, and see the voltage readings.

**Querying the whole dataset from the Agent panel.**
In Viewer 0.44 or later, the [**Agent panel**](../agents/agent-panel.md) shows an error inline in the conversation if a query across the whole dataset needs an unindexed path or timeline.
Expand the tool call marked with a red dot to see which paths or timelines are outside the index.
You can keep using the open recording while you inspect the error.
Ask the agent to retry with specific segment IDs, or [widen the index](#when-should-you-widen-the-index) to run the query across all recordings.

### In the Python SDK

Open your dataset and inspect its indexed schema to see which paths and timelines you can query across recordings.
This example lists both, then reads up to five samples on `capture_time`.

snippet: howto/tiered_indexing[indexed]

- **Excluded timeline.** Asking for a recorded timeline outside the index raises `ChunkNotIndexedError` when you create an indexed reader.
- **Excluded entity path.** On an indexed timeline, asking for an excluded path alone can raise a DataFusion execution error when you collect the rows, for example with `.to_arrow_table()`.
  If you ask for a mix of indexed and excluded paths, the reader can return just the indexed columns.

For a particular recording, set `segment_id` to its `rerun_segment_id` from the [segment table](../manage/properties-and-segments.md#querying-the-segment-table).
The example below reads `/camera/front` on a recorded timeline named `processing_time`.
If the timeline is outside the index, the `FULL` retry reads the camera samples from that same recording.
If both the path and timeline are indexed, the first call succeeds.

snippet: howto/tiered_indexing[fallback]

If you already know the data is outside the index, select the segment and use the reader's default scope, `FULL`.
For example, you can read a recording's `/diagnostics` data on `processing_time` even when both are excluded.

snippet: howto/tiered_indexing[segment]

For data outside the index, a full-scope request across the whole dataset fails at execution and asks for specific segments.
Pass one or more IDs to `filter_segments()`.
A [row limit](../process/query_performance_tuning.md#where-a-query-runs) such as `.limit(5)` only caps the output.
If the number or combined size of the RRD footers exceeds your deployment's read limit, request fewer segments at a time.
If one segment still exceeds the limit, or you need to search the whole dataset for these samples, [add their path and timeline to the index](#when-should-you-widen-the-index) or [restore full indexing](#reindex-the-whole-dataset).

## When should you widen the index?

### Investigate processing delays

Suppose you want to search the whole dataset for camera samples that finished processing between 100 and 110 ms.
In the example recording, chunk 4 contains a sample captured at 80 ms that finished processing at 109 ms.
To find it by completion time, add `processing_time`.
Each policy update replaces the previous selection, so keep the two sensor paths and `capture_time`.

snippet: howto/tiered_indexing[widen]

The same four chunks now have two indexed ranges each.
Chunk 4's processing range of 109–153 ms overlaps the query window, and the client can read the exposure at 109 ms.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem"><strong>Add <code>processing_time</code></strong><br><span>4 of 6 temporal chunks indexed</span></figcaption>
<img class="diagram" src="https://static.rerun.io/ab4e8df3da105364442f61f4bf70f5738ace5958_diagram-index-processing.svg" alt="Example RRD, segment layer base, with its temporal chunks in file order and two rows of each. Times are milliseconds after 12:00:00 UTC. Chunk 1, /camera/front, indexed on capture_time and processing_time: captured at 0 ms, processed at 8 ms, exposure_ms [3.0]; captured at 40 ms, processed at 49 ms, exposure_ms [3.1]. Chunk 2, /robot/joints, indexed on capture_time and processing_time: captured at 0 ms, processed at 3 ms, angle_rad [0.40]; captured at 20 ms, processed at 23 ms, angle_rad [0.42]. Chunk 3, /diagnostics, outside the index: captured at 0 ms, processed at 5 ms, voltage [24.5]; captured at 50 ms, processed at 56 ms, voltage [24.4]. Chunk 4, /camera/front, indexed on capture_time and processing_time: captured at 80 ms, processed at 109 ms, exposure_ms [3.1]; captured at 120 ms, processed at 153 ms, exposure_ms [3.2]. Chunk 5, /robot/joints, indexed on capture_time and processing_time: captured at 40 ms, processed at 45 ms, angle_rad [0.44]; captured at 60 ms, processed at 68 ms, angle_rad [0.46]. Chunk 6, /diagnostics, outside the index: captured at 100 ms, processed at 112 ms, voltage [24.1]; captured at 150 ms, processed at 162 ms, voltage [23.8].">
</figure>

### Monitor diagnostics across recording sessions

If you start checking voltage regularly across the dataset, add `/diagnostics` to the two sensor paths and keep both timelines.

snippet: howto/tiered_indexing[diagnostics]

Chunks 3 and 6 are now in the dataset index on both timelines.
All six temporal chunks in this file are covered, and future recordings use the three paths named in the policy.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem"><strong>Include <code>/diagnostics</code></strong><br><span>6 of 6 temporal chunks indexed</span></figcaption>
<img class="diagram" src="https://static.rerun.io/28d0255e965b1fdcb8d3beb1ae3a9b4314bbcc20_diagram-index-restored.svg" alt="Example RRD, segment layer base, with its temporal chunks in file order and two rows of each. Times are milliseconds after 12:00:00 UTC. Chunk 1, /camera/front, indexed on capture_time and processing_time: captured at 0 ms, processed at 8 ms, exposure_ms [3.0]; captured at 40 ms, processed at 49 ms, exposure_ms [3.1]. Chunk 2, /robot/joints, indexed on capture_time and processing_time: captured at 0 ms, processed at 3 ms, angle_rad [0.40]; captured at 20 ms, processed at 23 ms, angle_rad [0.42]. Chunk 3, /diagnostics, indexed on capture_time and processing_time: captured at 0 ms, processed at 5 ms, voltage [24.5]; captured at 50 ms, processed at 56 ms, voltage [24.4]. Chunk 4, /camera/front, indexed on capture_time and processing_time: captured at 80 ms, processed at 109 ms, exposure_ms [3.1]; captured at 120 ms, processed at 153 ms, exposure_ms [3.2]. Chunk 5, /robot/joints, indexed on capture_time and processing_time: captured at 40 ms, processed at 45 ms, angle_rad [0.44]; captured at 60 ms, processed at 68 ms, angle_rad [0.46]. Chunk 6, /diagnostics, indexed on capture_time and processing_time: captured at 100 ms, processed at 112 ms, voltage [24.1]; captured at 150 ms, processed at 162 ms, voltage [23.8].">
</figure>

## Choose a policy for your dataset

Start with the timeline you use to align samples and the paths you regularly query across recordings.
For a whole subtree, match path rules against the dataset's full schema.
This example includes the cameras and robot joints on `capture_time` and skips the debug cameras.

snippet: howto/tiered_indexing[subtree]

`match()` expands the rules to the paths present when you call it.
If you add a new camera, match the rules again and apply the result.

To set the starting policy, pass it when you create the dataset.
This example creates a dataset with an empty chunk index.

snippet: howto/tiered_indexing[create_empty_index]

To include new paths or timelines automatically as recordings arrive, use `"all"` for the corresponding selector.

[Rerun DB Local](../manage/rerun-db-local.md) accepts the same API calls and always indexes every entity path and timeline.
If your deployment reports that it only supports indexing everything, contact Rerun about enabling partial indexing.

As data volume grows, a focused index may still take longer to build or serve than your workload allows.
Additional writers handle more incoming recordings, and additional queriers serve more concurrent reads.
See [Scaling and performance](scaling.md) for deployment options.

## Reindex the whole dataset

Open the dataset with a [Rerun DB client](onboarding.md#run-the-examples-on-rerun-db) that has write access.
Pass `None` to restore the default policy, which indexes every recorded entity path and timeline.

snippet: howto/tiered_indexing[restore]

Rerun DB rebuilds the index from the RRDs you already registered.
When `wait()` returns, you can query the previously excluded data across the dataset.
Future registrations also get full coverage, including any new entity paths or timelines they introduce.
