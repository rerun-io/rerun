---
title: Send data
order: 200
description: How log calls become chunks, and how to log columns, partial updates, static data, dataframes, chunks, tables, and your own types, and clear data you logged
---

The [`log` API](tutorial.md) sends data to Rerun one row at a time, as your code produces it.
This page covers what happens to those rows, and the other ways to send data: whole columns at once, partial updates, static data, dataframes, chunks and tables, your own data types, and clearing data that is no longer valid.

## From log calls to chunks

Rerun stores all data in [chunks](../data-model/chunks.md): Arrow tables that hold some rows of one entity.
The `log` API builds them for you, one row per call:

snippet: archetypes/scalars_row_updates

Before logging data, you can use `rr.set_time` to update the SDK's time context with timestamps for custom [timelines](../data-model/timelines.md).
For example, `rr.set_time("frame", sequence=42)` sets the current value of the `frame` timeline to 42 in the time context.

When you later call `rr.log`, the SDK generates a row ID and a value for the built-in `log_time` timeline (enabled by default), as well as `log_tick` if you have opted in to it.
It also takes the current values of any custom timelines from the time context.
Any data passed to `rr.log` becomes component batches.

<picture>
  <img src="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/full.png" alt="A diagram showing how a row gets created in Rerun">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/1200w.png">
</picture>

The row ID, timestamps, and logged component batches are grouped together to make up a row.
That row is passed to a batcher, which takes the individual rows and appends their values to the current chunk for the entity path.

<picture>
  <img src="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/full.png" alt="A diagram showing how a chunk gets created in Rerun">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/1200w.png">
</picture>

The current chunk is sent to its destination, either periodically or as soon as it crosses a size threshold.
Building up small chunks before sending trades a small amount of latency and memory use for more efficient transfer and ingestion.
See [Micro-batching](logging-controls.md#micro-batching) for how to configure the batcher.

### Log reference

* [🐍 Python `log`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.log)
* [🦀 Rust `log`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.log)
* [🌊 C++ `log`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#abdd6ccd15ce0228cf5ccd9e49a8220af)

## Send entire columns at once

The [`log` API](tutorial.md#logging-our-first-data) is designed to extract data from your running code as it's being generated. It is, by nature, *row-oriented*.
If you already have data stored in something more *column-oriented*, it can be both a lot easier and more efficient to send it to Rerun in that form directly.

This is what the `send_columns` API is for: it lets you efficiently update the state of an entity over time, sending data for multiple index and component columns in a single operation.

> [!NOTE]
> `send_columns` API bypasses the time context and [micro-batcher](logging-controls.md#micro-batching).
>
> In contrast to the `log` API, `send_columns` does NOT add any other timelines to the data. Neither the built-in timelines `log_time` and `log_tick`, nor any [user timelines](../data-model/timelines.md). Only the timelines explicitly included in the call to `send_columns` will be included.

To learn more about the columns these APIs fill, see [Chunks](../data-model/chunks.md).


### Choosing `log` vs `send_columns`

Each `log` call has a fixed overhead per call.
For many small rows (for example a scalar at 1 kHz, or a long history of poses), this per-call overhead dominates, and `send_columns` is much faster.

- Use `send_columns` (or [`send_dataframe`](#send-dataframes-to-a-recording)) for bulk or historical data that you already have in arrays or tables.
- Use `log` for live data that is produced one sample at a time.
  The [micro-batcher](logging-controls.md#micro-batching) groups these rows into chunks in the background.

### How columns are formed

In Python, `Archetype.columns(**fields)` builds one column per field you pass.
This section uses Python.
In Rust and C++, you set the fields with the builder methods and pass the row lengths to `.columns(lengths)` (or use `columns_of_unit_batches()` in Rust and `.columns()` in C++ for one element per row).

- **One row per element by default.**
  `rr.Scalars.columns(scalars=[1.0, 2.0, 3.0])` gives three rows, one value each.
  The number of rows must match the length of the index columns.
- **Several instances per row:** use `.partition(lengths)`.
  `rr.Points3D.columns(positions=positions).partition(lengths=[2, 4, 3])` gives three rows with 2, 4, and 3 points.
  The lengths must sum to the total number of elements.
- **Send only some fields.**
  You don't need to pass every field: only the components you pass are sent.
  The others keep their latest value, or their default.
- **Log constant fields once.**
  If a field does not change over time (for example the format of an image, or the color of a point cloud), log it once with `rr.log(…, static=True)` and send only the changing fields with `send_columns`.
- **Images:** reshape the image stack to `(N, -1)` with a `uint8` view, so each row is one image buffer: `rr.Image.columns(buffer=images.view(np.uint8).reshape(len(times), -1))`.
  Log the image format once as static, as in the [image example](#updating-an-image-over-time-in-a-single-operation) below.

### Columns reference

* [🌊 C++](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#addc516744c330c5021352266fdc2bf92)
* [🐍 Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_columns)
* [🦀 Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.send_columns)


### Columns examples


#### Updating a scalar over time, in a single operation

Consider this snippet, using the row-oriented `log` API:

snippet: archetypes/scalars_row_updates

which can be translated to the column-oriented `send_columns` API as such:

snippet: archetypes/scalars_column_updates

<picture data-inline-viewer="snippets/archetypes/scalars_column_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/1200w.png">
  <img src="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/full.png" alt="Time series view showing one full period of a sine wave of scalars plotted along the step timeline">
</picture>


#### Updating a point cloud over time, in a single operation

Consider this snippet, using the row-oriented `log` API:

snippet: archetypes/points3d_row_updates

which can be translated to the column-oriented `send_columns` API as such:

snippet: archetypes/points3d_column_updates

<picture data-inline-viewer="snippets/archetypes/points3d_column_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/points3d_row_updates/fba056871b1ec3fc6978ab605d9a63e44ef1f6de/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/points3d_row_updates/fba056871b1ec3fc6978ab605d9a63e44ef1f6de/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/points3d_row_updates/fba056871b1ec3fc6978ab605d9a63e44ef1f6de/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/points3d_row_updates/fba056871b1ec3fc6978ab605d9a63e44ef1f6de/1200w.png">
  <img src="https://static.rerun.io/points3d_row_updates/fba056871b1ec3fc6978ab605d9a63e44ef1f6de/full.png" alt="3D view of four cyan points hovering at different heights above the ground grid, at the end of the time timeline">
</picture>


Each row in the component column can be a batch of data, e.g. a batch of positions.
This lets you log the evolution of a point cloud over time efficiently.

#### Updating a fixed number of arrows over time, in a single operation

Consider this snippet, using the row-oriented `log` API:

snippet: archetypes/arrows3d_row_updates

which can be translated to the column-oriented `send_columns` API as such:

snippet: archetypes/arrows3d_column_updates

<picture data-inline-viewer="snippets/archetypes/arrows3d_column_updates">
  <img src="https://static.rerun.io/arrows3d_column_updates/3e14b35aac709e3f1352426bd905c635b1e13879/full.png" alt="3D view of cyan arrows of increasing length rising from the ground grid, at the end of the time timeline">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/arrows3d_column_updates/3e14b35aac709e3f1352426bd905c635b1e13879/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/arrows3d_column_updates/3e14b35aac709e3f1352426bd905c635b1e13879/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/arrows3d_column_updates/3e14b35aac709e3f1352426bd905c635b1e13879/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/arrows3d_column_updates/3e14b35aac709e3f1352426bd905c635b1e13879/1200w.png">
</picture>


#### Updating a transform over time, in a single operation

Consider this snippet, using the row-oriented `log` API:

snippet: archetypes/transform3d_row_updates

which can be translated to the column-oriented `send_columns` API as such:

snippet: archetypes/transform3d_column_updates

<picture data-inline-viewer="snippets/archetypes/transform3d_column_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/transform3d_column_updates/80634e1c7c7a505387e975f25ea8b6bc1d4eb9db/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/transform3d_column_updates/80634e1c7c7a505387e975f25ea8b6bc1d4eb9db/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/transform3d_column_updates/80634e1c7c7a505387e975f25ea8b6bc1d4eb9db/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/transform3d_column_updates/80634e1c7c7a505387e975f25ea8b6bc1d4eb9db/1200w.png">
  <img src="https://static.rerun.io/transform3d_column_updates/80634e1c7c7a505387e975f25ea8b6bc1d4eb9db/full.png" alt="3D view of a rotated magenta box with red, green and blue axis arrows at its origin, at tick 79 of the timeline">
</picture>


#### Updating an image over time, in a single operation

Consider this snippet, using the row-oriented `log` API:

snippet: archetypes/image_row_updates

which can be translated to the column-oriented `send_columns` API as such:

snippet: archetypes/image_column_updates

<picture data-inline-viewer="snippets/archetypes/image_column_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/image_column_updates/8edcdc512f7b97402f03c24d7dcbe01b3651f86d/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/image_column_updates/8edcdc512f7b97402f03c24d7dcbe01b3651f86d/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/image_column_updates/8edcdc512f7b97402f03c24d7dcbe01b3651f86d/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/image_column_updates/8edcdc512f7b97402f03c24d7dcbe01b3651f86d/1200w.png">
  <img src="https://static.rerun.io/image_column_updates/8edcdc512f7b97402f03c24d7dcbe01b3651f86d/full.png" alt="2D view of a solid blue image with a cyan square on its right side, at the last step of the timeline">
</picture>


#### Updating custom user-defined values over time, in a single operation

[User-defined data](#send-custom-data) can also benefit from the column-oriented APIs.

Consider this snippet, using the row-oriented `log` API:

snippet: howto/any_values_row_updates

which can be translated to the column-oriented `send_columns` API as such:

snippet: howto/any_values_column_updates


## Send partial updates over time

Rerun allows you to log only the data that has changed in-between frames (or whatever atomic unit [your timeline](../data-model/timelines.md) is using), i.e. you can think of this as a sort of diffs or delta encodings.

This is a natural consequence of how Rerun [ingests, stores](../data-model/chunks.md) and finally [queries](../data-model/query-semantics.md) data: every log call is a partial update.
Consider this simple snippet:

snippet: archetypes/points3d_simple

Here, only the positions of the points have been specified but, looking at the [complete definition for Points3D](../reference/types/archetypes/points3d.md), we can see that it has quite a few more [components](../data-model/components-and-archetypes.md) available:
> **Required**: [`Position3D`](../reference/types/components/position3d.md)
>
> **Recommended** & **Optional**: [`Radius`](../reference/types/components/radius.md), [`Color`](../reference/types/components/color.md), [`Text`](../reference/types/components/text.md), [`ShowLabels`](../reference/types/components/show_labels.md), [`PointShading`](../reference/types/components/point_shading.md), [`ClassId`](../reference/types/components/class_id.md), [`KeypointId`](../reference/types/components/keypoint_id.md)


### Log only what changed

The SDK does not deduplicate: if you log the same value again, it is stored again.
To save bandwidth and memory, skip values that did not change yourself.
The Viewer uses [latest-at semantics](../data-model/query-semantics.md): each component keeps its last logged value until you log a new one, so values you skip carry forward.

```python
if not np.array_equal(colors, last_colors):
    rr.log("points", rr.Points3D.from_fields(colors=colors))
    last_colors = colors.copy()  # Copy, in case `colors` is updated in place.
rr.log("points", rr.Points3D.from_fields(positions=positions))
```

The Python, Rust, and C++ SDKs all let you choose which components of an archetype are logged, and when, as the examples below show.


### Partial update examples


#### Update specific properties of a point cloud over time

snippet: archetypes/points3d_partial_updates

<picture data-inline-viewer="snippets/archetypes/points3d_partial_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/points3d_partial_updates/d8bec9c3388d2bd0fe59dff01ab8cde0bdda135e/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/points3d_partial_updates/d8bec9c3388d2bd0fe59dff01ab8cde0bdda135e/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/points3d_partial_updates/d8bec9c3388d2bd0fe59dff01ab8cde0bdda135e/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/points3d_partial_updates/d8bec9c3388d2bd0fe59dff01ab8cde0bdda135e/1200w.png">
  <img src="https://static.rerun.io/points3d_partial_updates/d8bec9c3388d2bd0fe59dff01ab8cde0bdda135e/full.png" alt="3D view of a row of ten points above the ground grid, the first six large and green, the last four small and red">
</picture>


#### Update specific properties of a transform over time

snippet: archetypes/transform3d_partial_updates

<picture data-inline-viewer="snippets/archetypes/transform3d_partial_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/transform3d_partial_updates/11815bebc69ae400847896372b496cdd3e9b19fb/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/transform3d_partial_updates/11815bebc69ae400847896372b496cdd3e9b19fb/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/transform3d_partial_updates/11815bebc69ae400847896372b496cdd3e9b19fb/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/transform3d_partial_updates/11815bebc69ae400847896372b496cdd3e9b19fb/1200w.png">
  <img src="https://static.rerun.io/transform3d_partial_updates/11815bebc69ae400847896372b496cdd3e9b19fb/full.png" alt="3D view of a tilted magenta box with red, green and blue axis arrows through it, paused midway on the log_time timeline">
</picture>


#### Update specific parts of a 3D mesh over time

snippet: archetypes/mesh3d_partial_updates

<picture data-inline-viewer="snippets/archetypes/mesh3d_partial_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/mesh3d_partial_updates/79b8a83294ef2c1eb7f9ae7dea7267a17da464ae/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/mesh3d_partial_updates/79b8a83294ef2c1eb7f9ae7dea7267a17da464ae/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/mesh3d_partial_updates/79b8a83294ef2c1eb7f9ae7dea7267a17da464ae/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/mesh3d_partial_updates/79b8a83294ef2c1eb7f9ae7dea7267a17da464ae/1200w.png">
  <img src="https://static.rerun.io/mesh3d_partial_updates/79b8a83294ef2c1eb7f9ae7dea7267a17da464ae/full.png" alt="3D view of a triangle mesh with red, green and blue vertex colors, with a hover tooltip for /triangle listing its components">
</picture>


## Log static data

[Static data](../data-model/chunks.md#static-data) has no timeline: it is valid on every timeline, at every time.
The `log` family of methods has a `static` flag for it:

snippet: concepts/static/log_static

With `send_columns`, leaving out the index columns has the same effect:

snippet: concepts/static/send_static

Static data takes precedence over temporal data of the same component on the same entity, see [Query semantics](../data-model/query-semantics.md#static-data).
Logging a static component again does not delete the previous value: queries return the last one logged, and the earlier ones stay in the recording, see [Static data](../data-model/timelines.md#static-data).

### When to use static data

**To set the scene.**
Some data is not part of what was captured, but sets the scene for it, such as a street mesh under the cars you log.
Logged as static, it is there on every timeline, including timelines that do not exist yet when you log it.
[Coordinate frames](../data-model/transforms.md) and [annotation contexts](../reference/types/archetypes/annotation_context.md) are typically static too.

**To log large data once, and move it many times.**
Log a mesh, a point cloud, or an image once as static, and log only its pose over time:

```python
rr.log("robot/body", rr.Asset3D(path="robot.glb"), static=True)

for t, pose in enumerate(poses):
    rr.set_time("frame", sequence=t)
    rr.log("robot/body", rr.Transform3D(translation=pose.translation, quaternion=pose.quaternion))
```

To draw several copies of the mesh within one entity, use [instancing](../data-model/transforms.md#instancing): log [`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md) with one pose per copy.
Sharing one logged mesh between _different_ entities is [not supported yet](../development/roadmap.md#missing-features): log it on each entity that needs it.


## Send dataframes to a recording

If your data is already in a table, you can log the whole table in a single call instead of logging it row by row or column by column.
In Python, `rr.send_dataframe` logs a table into the active recording, so it's saved with the rest of your data and can be shown next to your other views.

It accepts:
- a pyarrow `Table`, `RecordBatch`, or `RecordBatchReader`,
- a datafusion `DataFrame`,
- any other object that implements the Arrow C stream interface (`__arrow_c_stream__`).
  Recent versions of pandas and polars implement it, so you can pass their dataframes directly.
  With older versions, convert first, e.g. with `pa.Table.from_pandas(df)` or `df.to_arrow()` (polars).

Pass the timeline columns as `index` and the desired entity path for the remaining columns as `entity_path`:

snippet: howto/send_dataframe

Each remaining column becomes a component of that entity, which you can display in a [`DataframeView`](../reference/types/views/dataframe_view.md).

Like [`send_columns`](#send-entire-columns-at-once), this ignores any timeline values set with `rr.set_time` and bypasses the [micro-batcher](logging-controls.md#micro-batching): only the timelines in the table are added.

To control component types, or to spread columns across several entities, leave out `index` and `entity_path` and tag each column with the `rerun:*` [metadata of a chunk](../data-model/chunks.md#how-a-chunk-maps-to-arrow) instead.
Dataframes returned by [dataframe queries](../process/dataframe-queries.md) already carry this metadata, so they can be sent back as they are.
See [Build chunks by hand](../convert/chunk-processing-api.md#build-chunks-by-hand) for how the table below is built:

snippet: concepts/send_dataframe[send_dataframe]

### Dataframe reference

* [🐍 Python `send_dataframe`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_dataframe)
* [🐍 Python `send_record_batch`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_record_batch)


## Send chunks

`send_chunks` forwards existing [chunks](../data-model/chunks.md) to a recording stream as they are.
For example, to forward every chunk of an existing RRD into a new recording stream:

snippet: concepts/send_chunks

In Python, `send_chunks` accepts a single [`Chunk`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk), an iterable of chunks, or a [`LazyChunkStream`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyChunkStream), [`ChunkStore`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.ChunkStore), or [`LazyStore`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyStore).
Like `send_columns`, it bypasses the time context and the [micro-batcher](logging-controls.md#micro-batching): chunks keep the timelines they were built with.

See the [Chunk Processing API](../convert/chunk-processing-api.md) for where chunks come from: readers, pipelines, and chunks you [build by hand](../convert/chunk-processing-api.md#build-chunks-by-hand).

### Chunks reference

* [🐍 Python `send_chunks`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_chunks)


## Send tables to Rerun

> [!NOTE]
> The `send_table` API is currently experimental and may change in future releases.

This section shows how to send tabular data (dataframes encoded as Arrow record batches) to the Rerun Viewer, where you can view and interact with it.
These tables are listed in the Sources panel, next to your recordings.
To persist a table on a Rerun DB server instead, see [Catalog tables](../manage/catalog-tables.md).
To log a table as part of a recording, use [`rr.send_dataframe`](#send-dataframes-to-a-recording).

### Overview

The `send_table` API sends tabular data to the Rerun Viewer.
This is useful for:

- Debugging data processing pipelines
- Presenting structured data in a readable format
- Sorting and filtering tables interactively

### Prerequisites

- Rerun SDK (Python)
- PyArrow library
- Pandas
- NumPy

Which can be installed via:

```sh
pip install rerun-sdk[notebook] pyarrow pandas numpy
```

### Basic usage

#### Connecting to the Viewer

snippet: howto/send_table[connect]

#### Sending a simple table

snippet: howto/send_table[simple_table]

#### Using with Pandas dataframes

You can also send Pandas dataframes by converting them to a record batch:

snippet: howto/send_table[pandas]

### Using in Jupyter notebooks

Rerun provides special support for Jupyter notebooks, see [Embed Rerun in notebooks](../integrations/embed-notebooks.md).
Note that this API makes use of `rr.notebook.Viewer`:

```python
import os

import pyarrow as pa
import rerun as rr

# Embed the widget JavaScript directly in the notebook instead of fetching it from app.rerun.io
os.environ["RERUN_NOTEBOOK_ASSET"] = "inline"

# Create and display the viewer
viewer = rr.notebook.Viewer(width="auto", height="auto")
viewer.display()

# Send table directly to the inline viewer
viewer.send_table(
    "My Table",
    pa.RecordBatch.from_pydict({"Column A": [1, 2, 3], "Column B": ["https://www.rerun.io", "Hello", "World"]}),
)
```

### Current limitations

As this is an experimental API, there are several limitations to be aware of:

- Multiple record batches (or a DataFusion DataFrame) can be passed, but they are merged into a single record batch before sending
- Tables can't be saved to or loaded from files (unlike `.rrd` files for recordings)
- Only the Python SDK can send tables; the Rust and C++ SDKs cannot

### Table references

For complete examples of using `send_table`, please refer to:

- [🐍 Jupyter Notebook](https://github.com/rerun-io/rerun/blob/main/examples/notebook/notebook/send_table.ipynb)
- [🐍 Python SDK](https://github.com/rerun-io/rerun/blob/main/docs/snippets/all/howto/send_table.py)


## Send custom data

Rerun comes with many pre-built [Types](../reference/types.md) that you can use out of the box. As long as your own data can be decomposed into Rerun [components](../reference/types/components.md) or can be serialized with [Apache Arrow](https://arrow.apache.org/), you can log it directly without needing to recompile Rerun.

For Python and Rust we have helpers for this, called `AnyValues`, allowing you to easily attach custom values to any entity.
For C++ a similar thing can be accomplished without the helpers.
You find the documentation for these helpers here:

-   [`AnyValues` in Python](https://ref.rerun.io/docs/python/main/rerun/#rerun.AnyValues)
-   [`AnyValues` in Rust](https://docs.rs/rerun/latest/rerun/struct.AnyValues.html)

snippet: tutorials/any_values

If your values should be grouped together and that grouping isn't referred to from many places that need to stay aligned we have a helper for this called `DynamicArchetype`, which adds some structural grouping to multiple values.
`DynamicArchetype` stores the values under an [archetype](../data-model/components-and-archetypes.md) name of your choice.
The `confidence` field of `MyArchetype` becomes the column `MyArchetype:confidence`.
`AnyValues` stores no archetype name, so the same field becomes the column `confidence`.

You find the documentation for these helpers here:

-   [`DynamicArchetype` in Python](https://ref.rerun.io/docs/python/main/rerun/#rerun.DynamicArchetype)
-   [`DynamicArchetype` in Rust](https://docs.rs/rerun/latest/rerun/struct.DynamicArchetype.html)

snippet: tutorials/dynamic_archetype

You can also make your own type loggable by implementing the `AsComponents` [Python protocol](https://ref.rerun.io/docs/python/stable/rerun/#rerun.AsComponents) or [Rust trait](https://docs.rs/rerun/latest/rerun/trait.AsComponents.html), which means implementing the function, `as_component_batches()`.

### Logging custom data

Use `DynamicArchetype` to send data with custom component names alongside regular Rerun data.
Flat arrays and Arrow `StructArray`s are both supported.

The example below logs scalar and nested data to an entity named `/plot`.
This is how its components appear in the Viewer:

<picture style="zoom: 0.5">
  <img src="https://static.rerun.io/component-mapping-data-overview/e42dc535b06c41e193b7b29f2e88aadd6506cafc/full.png" alt="Data overview for the /plot entity showing scalar, custom, and nested components">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/component-mapping-data-overview/e42dc535b06c41e193b7b29f2e88aadd6506cafc/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/component-mapping-data-overview/e42dc535b06c41e193b7b29f2e88aadd6506cafc/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/component-mapping-data-overview/e42dc535b06c41e193b7b29f2e88aadd6506cafc/1024w.png">
</picture>

snippet: howto/component_mapping[custom_data]

### Remapping to a Rerun archetype

Let's start with a simple example where you have your own point cloud class that is perfectly representable as a Rerun archetype.

```python
@dataclass
class LabeledPoints:
    points: np.ndarray
    labels: list[str]
```

If you implement `as_component_batches()` on `LabeledPoints`, you can pass it directly to `rr.log`. The simplest possible way is to use the matching Rerun archetype’s `as_component_batches` method.

snippet: tutorials/remap_to_archetype[labeled_points]

Then pass it to `rr.log` like any archetype:

snippet: tutorials/remap_to_archetype[log]

### Custom archetypes and components

You can also define and log your own custom archetypes and components completely from user code, without rebuilding Rerun.

In this example we extend the Rerun Points3D archetype with a custom confidence component and user-defined archetype.

This is what it looks like in the dataframe view:

snippet: tutorials/custom_data

<picture>
  <img src="https://static.rerun.io/custom_data_dataframe/16d49401a8c9ed40d948623a8f4188104e4bfb64/full.png" alt="Dataframe view with Points3D positions and user.CustomPoints3D confidences columns for two custom point cloud entities">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/custom_data_dataframe/16d49401a8c9ed40d948623a8f4188104e4bfb64/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/custom_data_dataframe/16d49401a8c9ed40d948623a8f4188104e4bfb64/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/custom_data_dataframe/16d49401a8c9ed40d948623a8f4188104e4bfb64/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/custom_data_dataframe/16d49401a8c9ed40d948623a8f4188104e4bfb64/1200w.png">
</picture>

The point clouds still show up in a 3D view, because `CustomPoints3D` also logs the components of the built-in `Points3D`.


### Creating/augmenting visualizations from custom data

All components can be mapped to arbitrary slots of visualizers.
For general information on component mapping see [component mappings](../visualize/component-mappings.md),
for the common case of plotting see [plot any scalar](../reference/types/views/time_series_view.md#plot-any-scalar)

> [!NOTE]
> The Viewer does not support complex mappings, e.g. from scalars to colors.
> To reshape data like this, apply [Lenses](../convert/lenses.md) in the SDK before the data reaches the Viewer.


## Log custom C++ types without copying

In C++, every archetype field takes a [`rerun::Collection`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1Collection.html).
A collection either _borrows_ your data (no copy) or _owns_ it (a copy in an internal `std::vector`).

### Borrowed vs owned data

- **Borrowed:** the collection only stores a pointer and a length.
  The data must stay alive and unchanged for as long as the collection (or the archetype that holds it) exists.
  When you create the archetype inside the `log` call, this means until `log` returns.
- **Owned:** the data is moved or copied into the collection, so it can outlive your source.

The built-in adapters follow this rule for `std::vector<T>` of a Rerun type:
an lvalue is borrowed, a temporary (or `std::move`d vector) is owned.
Containers of other types are converted with a copy.

```cpp
std::vector<rerun::Position3D> points = make_points();
rec.log("borrowed", rerun::Points3D(points));            // No copy: `points` outlives the call.
rec.log("owned", rerun::Points3D(std::move(points)));    // Moved into the collection.
```

You can also be explicit with `rerun::Collection<T>::borrow(ptr, count)` (or the shorthand `rerun::borrow(ptr, count)`) and `rerun::Collection<T>::take_ownership(std::move(vec))`.

### OpenCV images

Borrow the pixel buffer of a `cv::Mat` directly:

```cpp
cv::Mat img = cv::imread("image.png", cv::IMREAD_COLOR);  // 8-bit BGR

rec.log(
    "image",
    rerun::Image(
        rerun::borrow(img.data, img.total() * img.elemSize()),
        rerun::WidthHeight(static_cast<uint32_t>(img.cols), static_cast<uint32_t>(img.rows)),
        rerun::ColorModel::BGR
    )
);
```

The `cv::Mat` must be continuous in memory (`img.isContinuous()`).
Clone it first if it is a view into a larger image.

### Eigen

`Eigen::Vector3f` has the same memory layout as `rerun::Position3D` (three `float`s), so you can borrow it.
A `3×N` column-major `Eigen::Matrix3Xf` stores its points the same way:

```cpp
Eigen::Matrix3Xf points = …;  // One point per column.

rec.log(
    "points",
    rerun::Points3D(rerun::Collection<rerun::Position3D>::borrow(
        static_cast<const void*>(points.data()),
        static_cast<size_t>(points.cols())
    ))
);
```

The `void*` overload skips the compile-time layout checks, so only use it when you know the layout matches.

For transforms, `rerun::Vec3D` and `rerun::Mat3x3` (column-major, like Eigen) can be built from a pointer:

```cpp
Eigen::Vector3f translation = …;
Eigen::Matrix3f rotation = …;
rec.log("camera", rerun::Transform3D(rerun::Vec3D(translation.data()), rerun::Mat3x3(rotation.data())));
```

### Your own types: `CollectionAdapter`

To log your own container type directly, specialize `rerun::CollectionAdapter<TElement, TContainer>`.
Borrow when the input is an lvalue, and copy when it is a temporary:

```cpp
template <>
struct rerun::CollectionAdapter<rerun::Position3D, MyContainer<MyVec3>> {
    // Non-temporary: borrow binary-compatible data, no copy.
    Collection<rerun::Position3D> operator()(const MyContainer<MyVec3>& container) {
        return Collection<rerun::Position3D>::borrow(container.data, container.size);
    }

    // Temporary: the pointer would dangle, so copy.
    Collection<rerun::Position3D> operator()(MyContainer<MyVec3>&& container) {
        std::vector<rerun::Position3D> components(container.size);
        for (size_t i = 0; i < container.size; ++i) {
            components[i] = rerun::Position3D(container.data[i].x, container.data[i].y, container.data[i].z);
        }
        return Collection<rerun::Position3D>::take_ownership(std::move(components));
    }
};

// Now this works:
rec.log("my_points", rerun::Points3D(my_points));
```

Always implement the `&&` overload.
Without it, a temporary can bind to the `const&` overload, and the collection borrows memory that is freed before it is used.

`Collection::borrow(const T*, …)` checks at compile time that `T` has the same size as the Rerun type and no stricter alignment.

### C++ type adapter examples

- [Custom collection adapter](https://github.com/rerun-io/rerun/tree/latest/examples/cpp/custom_collection_adapter)
- [Eigen and OpenCV](https://github.com/rerun-io/cpp-example-opencv-eigen)
- [🌊 C++ `CollectionAdapter` reference](https://ref.rerun.io/docs/cpp/stable/structrerun_1_1CollectionAdapter.html)


## Clear out data using tombstones

In order to create coherent views of streaming data, the Rerun Viewer shows the latest values for each visible entity at the current timepoint. But some data may not be valid for the entire recording even if there are no updated values. This section shows how to tell Rerun that something you've logged should no longer be shown.

### Log entities as cleared
The most straight forward option is to explicitly log that an entity has been cleared. Rerun allows you to do this by logging a special `Clear` to any path. The timepoint at which the `Clear` is logged is the time point after which that entity will no longer be visible in your views.

For example, if you have an object tracking application, your code might look something like this:

snippet: howto/clears[tracker]

### Clarify data meaning
In some cases, the best approach may be to rethink how you log data to better express what is actually happening. Take the following example where update frequencies don't match:

snippet: howto/clears[mismatched_frequency]

You could fix this example by logging `rr.Clear`, but in this case it makes more sense to change what you log to better express what is happening. Re-logging the image to another namespace on only the frames where the detection runs makes it explicit which frame was used as the input to the detector. This will create a second view in the Viewer that always allows you to see the frame that was used for the current detection input.

Here is an example fix, where `DetectorModel` stands in for your detection model:

snippet: howto/clears[detector_fix]

### Log data with spans instead of timepoints
In some cases you already know how long a piece of data will be valid at the time of logging.
Rerun does **not support** associating logged data with spans like `(from_timepoint, to_timepoint)` or `(timepoint, time-to-live)` ([#3008](https://github.com/rerun-io/rerun/issues/3008)).

#### Workaround by manually clearing entities
The workaround is to manually clear data when it is no longer valid.

snippet: howto/clears[manual_clear]

### Deleting data

A `Clear` does not delete anything.
It is a tombstone: new data that hides older data from that time on.
The cleared data stays in the recording, can still be seen at earlier times, and still uses memory.

There is no API to delete the data of a single entity from a recording.
Instead, you can:

- **Close a whole recording** in the Viewer, from the Sources panel.
  From code, use the experimental `rerun.experimental.ViewerClient.close(…)` on a running Viewer, e.g. `ViewerClient.connect().close("current")`.
- **Drop entities from a file** with the Rerun CLI:

  ```sh
  rerun rrd filter --drop-entity /camera/raw input.rrd > output.rrd
  ```

- **Limit memory use** of the Viewer with `--memory-limit`: when the limit is reached, the Viewer drops the oldest data.
