---
title: Send data
order: 200
description: How log calls become chunks, and how to send whole columns, dataframes, and chunks
---

The [`log` API](tutorial.md) sends data to Rerun one row at a time, as your code produces it.
This page shows what happens to those rows, and which call to use when your data is in another shape.

| Your data | Call | Languages |
| --- | --- | --- |
| Live data, one sample at a time as your code runs | [`log`](#log-one-row-at-a-time) | Python, Rust, C++ |
| Whole columns spanning many time points | [`send_columns`](#send-entire-columns-at-once) | Python, Rust, C++ |
| A dataframe to log as a table in the recording | [`send_dataframe`](#send-dataframes-to-a-recording) | Python |
| Chunks from a loaded recording or a processing pipeline | [`send_chunks`](#send-chunks) | Python, Rust |

To import a file of a supported type, use `log_file_from_path` (Python, Rust, C++), see [Importing files](../convert/open-any-file.md#logging-file-contents-from-the-sdk).
To open a table in a Viewer without logging it, use `ViewerClient.send_table` (Python), see [Browse datasets and tables](../visualize/browse-datasets.md#bring-a-table-into-the-viewer).

## Log one row at a time

Rerun stores all data in [chunks](../data-model/chunks.md): Arrow tables that hold some rows of one entity.
The `log` API ([Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.log), [Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.log), [C++](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#abdd6ccd15ce0228cf5ccd9e49a8220af)) builds them for you, one row per call:

snippet: archetypes/scalars_row_updates

Before logging data, you can use `rr.set_time` to update the SDK's time context with timestamps for custom [timelines](../data-model/timelines.md), as `rr.set_time("step", sequence=step)` does above.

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

Together these make up a row.
The row is passed to a batcher, which appends its values to the current chunk for the entity path.

<picture>
  <img src="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/full.png" alt="A diagram showing how a chunk gets created in Rerun">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/1200w.png">
</picture>

The current chunk is sent to its destination periodically, or as soon as it crosses a size threshold.
This trades a small amount of latency and memory use for more efficient transfer and ingestion, see [Micro-batching](logging-controls.md#micro-batching) for how to configure the batcher.

`send_columns`, `send_dataframe`, and `send_chunks` bypass the time context and the batcher.
The data they send has only the timelines you pass with it.
Values set with `rr.set_time` are ignored, and `log_time` and `log_tick` are not added.

To log [static data](../data-model/timelines.md#static-data), pass `static=True` to `log`, or leave out the index columns in `send_columns`.

## Send entire columns at once

If your data is already stored in columns, `send_columns` ([Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_columns), [Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.send_columns), [C++](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#addc516744c330c5021352266fdc2bf92)) sends it to Rerun in that form.
One call updates an entity over time, with several [index and component columns](../data-model/chunks.md#what-a-chunk-holds) at once.
Each `log` call has a fixed overhead, so for many small rows (for example a scalar at 1 kHz, or a long history of poses) `send_columns` is much faster.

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
  The others keep their latest value, or their default, see [Partial updates](../data-model/query-semantics.md#partial-updates).
- **Log constant fields once.**
  If a field does not change over time (for example the format of an image, or the color of a point cloud), log it once with `rr.log(…, static=True)` and send only the changing fields with `send_columns`.
- **Images:** each row is one flattened `uint8` image buffer, see the example on the [`Image`](../reference/types/archetypes/image.md) page.

### Columns examples

The `log` loop at the top of this page, as a single `send_columns` call:

snippet: archetypes/scalars_column_updates

<picture data-inline-viewer="snippets/archetypes/scalars_column_updates">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/1200w.png">
  <img src="https://static.rerun.io/transform3d_column_updates/2b7ccfd29349b2b107fcf7eb8a1291a92cf1cafc/full.png" alt="Time series view showing one full period of a sine wave of scalars plotted along the step timeline">
</picture>

The [`Points3D`](../reference/types/archetypes/points3d.md), [`Arrows3D`](../reference/types/archetypes/arrows3d.md), [`Transform3D`](../reference/types/archetypes/transform3d.md), and [`Image`](../reference/types/archetypes/image.md) pages have the same pair of examples, and so does [custom data](custom-data.md#updating-custom-user-defined-values-over-time-in-a-single-operation).

## Send dataframes to a recording

In Python, [`rr.send_dataframe`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_dataframe) logs a table into the active recording, so it's saved with the rest of your data and can be shown next to your other views.

It accepts:
- a pyarrow `Table`, `RecordBatch`, or `RecordBatchReader`,
- a datafusion `DataFrame`,
- any other object that implements the Arrow C stream interface (`__arrow_c_stream__`).
  Recent versions of pandas and polars implement it, so you can pass their dataframes directly.
  With older versions, convert first, e.g. with `pa.Table.from_pandas(df)` or `df.to_arrow()` (polars).

Pass the timeline columns as `index` and the desired entity path for the remaining columns as `entity_path`:

snippet: howto/send_dataframe

Each remaining column becomes a component of that entity, which you can display in a [`DataframeView`](../reference/types/views/dataframe_view.md).
[`rr.send_record_batch`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_record_batch) does the same for a single pyarrow `RecordBatch`.

To control component types, or to spread columns across several entities, leave out `index` and `entity_path` and tag each column with the `rerun:*` [metadata of a chunk](../data-model/chunks.md#how-a-chunk-maps-to-arrow) instead.
Dataframes returned by [dataframe queries](../process/dataframe-queries.md) already carry this metadata and can be sent back as they are, see [Build chunks by hand](../convert/chunk-processing-api.md#build-chunks-by-hand) for a table built by hand.

## Send chunks

`send_chunks` ([Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_chunks), [Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.send_chunks)) forwards existing [chunks](../data-model/chunks.md) to a recording stream as they are.
For example, to forward every chunk of an existing RRD into a new recording stream:

snippet: concepts/send_chunks

In Python, `send_chunks` accepts a single [`Chunk`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk), an iterable of chunks, or a [`LazyChunkStream`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyChunkStream), [`ChunkStore`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.ChunkStore), or [`LazyStore`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyStore).

See the [Chunk Processing API](../convert/chunk-processing-api.md) for where chunks come from: readers, pipelines, and chunks you [build by hand](../convert/chunk-processing-api.md#build-chunks-by-hand).
