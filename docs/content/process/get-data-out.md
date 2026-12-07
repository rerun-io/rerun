---
title: Query data out of Rerun
order: 500
description: Query Rerun data from code and load it into Pandas, Polars, or DuckDB
---

This page gives an overview of the API for getting data out of Rerun from code.
It also has recipes to load the data in packages such as [Pandas](https://pandas.pydata.org), [Polars](https://pola.rs), and [DuckDB](https://duckdb.org).

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).

To read an `.rrd` file in Python, you can either load it into Rerun DB Local (described first on this page), or [read it without a server](#reading-an-rrd-file-without-a-server).
To read it from Rust, see [Querying from Rust](#querying-from-rust).

## Getting a dataset

The query APIs need the `catalog` extra, `pip install "rerun-sdk[catalog]"`.
Queries run on a dataset in a [catalog](../manage/catalog-object-model.md).
To follow along with an `.rrd` file, start Rerun DB Local with a dataset that contains it:

snippet: howto/get_data_out[start_server]

[Rerun DB Local](../manage/rerun-db-local.md) covers serving several datasets or a directory, connecting from another process, registering more recordings and connecting a Viewer.

## Getting an overview

Before querying, `info()` summarizes what a dataset holds: its segments, layers, timeline ranges, contents and property columns.
It reads only the segment table and the schema, so it stays fast on large datasets.

```python
>>> dataset.info()
DatasetInfo(robot_episodes: 3 segments, 41.1 KiB)
  contents: 3 entities, 3 component columns
  properties: property:RecordingInfo:start_time, property:episode:operator, property:episode:success
  layers:
    base: in 3 segments
    predictions: in 2 segments
  timelines:
    capture_time: timestamp, 2026-03-01 09:00:00Z … 2026-03-01 11:02:19Z, in 3 segments
    frame: sequence, #0 … #139, in 3 segments
```

The same information is available as fields, e.g. `{layer.name: layer.num_segments for layer in dataset.info().layers}`.
See [`DatasetInfo`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetInfo) for the full list.

A selection has the same method, e.g. `dataset.filter_segments(segment_ids).filter_contents("/camera/**").info()`.

## Inspecting the schema

The content of a dataset can be inspected using the `schema()` method:

```python
schema = dataset.schema()
schema.index_columns()  # list of all index columns (timelines)
schema.component_columns()  # list of all component columns
schema.column_names()  # list of all column names
schema.to_arrow()  # convert to a PyArrow schema
```

To inspect one segment's schema, use:

```python
segment_schema = dataset.segment(segment_id).schema()
```

Referenced assets are excluded from the segment's schema.

Component column names follow the pattern `$entity_path:$Archetype:$field`, e.g. `/robot/gripper/force:Scalars:scalars`.
Data logged without an archetype, such as with `rr.AnyValues`, omits the `$Archetype` part, e.g. `/robot/meta:mode`.

## Querying a dataset using `reader`

The primary means of querying data is the `reader()` method. In its simplest form, it is used as follows:

```python
df = dataset.reader(index="frame_nr")

print(df)
```

Printing a DataFrame, whether with `print(df)` or `df.show()`, prints every byte of blob columns such as images and video.
Exclude blob columns with `filter_contents()` or `select()` before printing.

The returned object is a [`datafusion.DataFrame`](https://datafusion.apache.org/python/autoapi/datafusion/dataframe/index.html#datafusion.dataframe.DataFrame).
Rerun's query APIs rely on [DataFusion](https://datafusion.apache.org) for data filtering, manipulation, and conversion.

When calling `reader()`, an index column must be specified.
It can be any of the recording's timelines.
Each row holds one value of the index in one segment.
By default the result covers every segment of the dataset, and a `rerun_segment_id` column says which segment a row belongs to.
[How dataframe queries work](dataframe-queries.md) explains how rows are produced.

`log_time` is added automatically by `rr.log()` and records when each log call was made.
`send_columns()` does not add it, so querying that data with `index="log_time"` returns no rows.

Two other `reader()` arguments come up often:

- `index=None` returns only the [static data](dataframe-queries.md#how-is-static-data-queried), one row per segment.
- `fill_latest_at=True` fills all `null` data with a latest-at value, similarly to how the Viewer works.
  Every entity in the selection is then fetched, even if you don't select its columns, so restrict the selection with `filter_contents()` (see [Where a query runs](query_performance_tuning.md#where-a-query-runs)).

## Querying a subset of a dataset

Datasets can be arbitrarily large, and it is often useful to query only a subset of it.
This is achieved using `DatasetSelection` objects:

snippet: howto/get_data_out[filter_selection]

`filter_contents()` takes [entity path filter](../data-model/entities.md#entity-path-filters) expressions.

Chained filters narrow the selection: an entity or segment is kept only if every call selects it.
To combine several subtrees, or includes with excludes, pass all the expressions to a single `filter_contents()` call.
To exclude entities from an existing selection, start from everything and exclude from there.

snippet: howto/get_data_out[filter_semantics]

`DatasetSelection` instances have the exact same `reader()` method as the original dataset:

```python
df = selection.reader(index="frame_nr")

print(df)
```

`filter_segments()` also accepts a dataframe with a `rerun_segment_id` column.
To select segments by their properties, filter the [segment table](../manage/properties-and-segments.md#querying-the-segment-table) and pass the result.

## Streaming Arrow batches

To process a dataset as one table of component columns aligned on a timeline, call `read_arrow()` to directly stream PyArrow record batches.
Rows are ordered by segment ID, then by index within each segment; equal keys have no guaranteed order.

For example, select one segment and process each batch as it arrives:

```python
selection = dataset.filter_segments("my_segment_id").filter_contents("/world/robot/**")

for batch in selection.read_arrow(index="frame_nr"):
    print(batch.num_rows)
```

`read_arrow()` returns a PyArrow `RecordBatchReader` that you can iterate over.
Calling `read_all()` on the reader collects all remaining batches in memory.
Streaming can still download all matching chunks, so restrict segments and entities or use `reader()` for component projection and time filtering.

## Filtering with DataFusion

`reader()` returns a DataFusion dataframe, so everything DataFusion supports works on it, including filters, projections, aggregates, joins, window functions and [full SQL](#querying-with-sql).
This page shows only a few simple examples.
The [DataFusion Python documentation](https://datafusion.apache.org/python/) is the reference, and the [Rerun and DataFusion skills](../agents/skills.md) teach a coding agent to write these queries.
[Where a query runs](query_performance_tuning.md#where-a-query-runs) lists the filters that the server applies.

snippet: howto/get_data_out[datafusion_filter]

## Querying with SQL

The dataframes returned by `reader()` belong to the client's DataFusion session, `client.ctx`.
To query one with SQL, register it as a view:

```python
ctx = client.ctx
ctx.register_view("robot", dataset.filter_contents("/robot/**").reader(index="frame_nr"))

df = ctx.sql('SELECT rerun_segment_id, frame_nr, "/robot/gripper/force:Scalars:scalars"[1] AS force FROM robot')
```

Column names must be double-quoted.
Component columns are [lists](dataframe-queries.md#why-are-component-columns-lists), and SQL list indices start at 1.
Catalog tables can be queried by name without registering them, e.g. `SELECT * FROM "my_table"`.

### Query across datasets

Dataframes from different datasets on the same server share `client.ctx`, so you can register each one as a view and combine them in one SQL query:

snippet: howto/get_data_out[cross_datasets]

`UNION ALL` needs the same columns on both sides, so select them explicitly.
You can also `JOIN` the views, for example on `rerun_segment_id` and the index column.

## Converting to other formats

DataFusion can also convert a dataframe to other formats.
Converting executes the query and loads the full result into memory.
Filter and aggregate [in DataFusion](#filtering-with-datafusion) first, so that only the rows you need are converted.
To keep a result on the server instead, see [Storing query results in a catalog table](../manage/store-query-results.md).

### Load data to a PyArrow `Table`

snippet: howto/get_data_out[to_arrow]

### Load data to a Pandas dataframe

snippet: howto/get_data_out[to_pandas]

Each cell of a component column is an array, since component columns are [lists](dataframe-queries.md#why-are-component-columns-lists).
To get one value per row, call `explode()` on the column, for example `df["/robot/gripper/force:Scalars:scalars"].explode().astype(float)`.

### Load data to a Polars dataframe

snippet: howto/get_data_out[to_polars]

### Load data to a DuckDB relation

```python
import rerun as rr
import duckdb

with rr.server.Server(datasets={"my_dataset": ["recording.rrd"]}) as server:
    dataset = server.client().get_dataset("my_dataset")
    table = dataset.reader(index="frame_nr").to_arrow_table()
    rel = duckdb.arrow(table)
```

### Export to CSV

Convert to Pandas, then use its `to_csv()` method:

```python
dataset.reader(index="frame_nr").to_pandas().to_csv("recording.csv", index=False)
```

Component columns are [lists](dataframe-queries.md#why-are-component-columns-lists), which CSV has no type for, so they are written as text.
To get one value per cell, select the list elements first, for example with SQL as shown in [Querying with SQL](#querying-with-sql).
Exclude image and video columns, since their blobs can be very large.

## Reading an `.rrd` file without a server

The [Chunk Processing API](../convert/chunk-processing-api.md) can read an `.rrd` file directly with `RrdReader`.
Collect its chunks into a `ChunkStore`, and query that with the same `reader()` method as a dataset:

snippet: howto/get_data_out[rrd_reader]

`collect()` loads the whole recording into memory.
The result has no `rerun_segment_id` column, since there is only one recording.
If the file holds several recordings, pick one with `RrdReader(…).recordings()` and the `store` argument of `stream()`.

## Querying from Rust

The Rust SDK can load an `.rrd` file and query it with `QueryEngine`, in the `rerun::dataframe` module (enabled by the default `dataframe` feature):

snippet: howto/query_rrd_file[query]

`from_rrd_filepath` returns one engine per store in the file, including blueprints, which is why the loop skips everything but recordings.
For a complete program, see the [`dataframe_query` example](https://github.com/rerun-io/rerun/tree/main/examples/rust/dataframe_query).
