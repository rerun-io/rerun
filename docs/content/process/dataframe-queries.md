---
title: How dataframe queries work
order: 600
description: How the index, segments, static data, and fill shape a query's rows
---

Robotic and sensor data is inherently messy:
- Sensors operate at different rates: multiple unaligned data streams
- Data is sparse: not every component has a value at every timestamp
- Multiple timelines coexist: wall clock time, frame numbers, sensor ticks, etc.

Machine learning workloads, on the other hand, rely on aligned rows where each row represents one sample, with a consistent schema and a single index.

Dataframe queries are designed to bridge this gap. They allow you to query arbitrary Rerun data and produce a dataframe as output.

## Where can dataframe queries be used?

Dataframe queries can be used in three contexts:

- **Interactively in the Viewer**: The [dataframe view](../reference/types/views/dataframe_view.md) displays query results as a table, useful for inspecting raw values and debugging.
- **Programmatically using the Catalog SDK**: The [`DatasetEntry`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry) object provides API to filter and query datasets and turn them into dataframes.
- **On a single recording, without a server**: [`ChunkStore.reader()`](../convert/chunk-processing-api.md) runs the same query over a recording loaded from an `.rrd` file.


## Understanding dataframe queries

First, create a sample recording.

snippet: concepts/query-and-transform/dataframe_query_example[setup]

Open the recording in Rerun DB Local and query it as a dataframe.
You can run the same query [against a dataset on Rerun DB](../rerun-db/onboarding.md#run-the-examples-on-rerun-db).

snippet: concepts/query-and-transform/dataframe_query_example[query]


This should produce an output similar to:

```
┌──────────────────────────────────┬────────────────────┬───────────────────────────────────┐
│ rerun_segment_id                 ┆ step               ┆ /data:Scalars:scalars             │
│ ---                              ┆ ---                ┆ ---                               │
│ type: Utf8                       ┆ type: nullable i64 ┆ type: nullable List[nullable f64] │
│                                  ┆ index_name: step   ┆ archetype: Scalars                │
│                                  ┆ kind: index        ┆ component: Scalars:scalars        │
│                                  ┆                    ┆ component_type: Scalar            │
│                                  ┆                    ┆ entity_path: /data                │
│                                  ┆                    ┆ kind: data                        │
╞══════════════════════════════════╪════════════════════╪═══════════════════════════════════╡
│ 5712205b356b470e8d1574157e55f65e ┆ 13                 ┆ [0.963558185417193]               │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ 5712205b356b470e8d1574157e55f65e ┆ 14                 ┆ [0.9854497299884601]              │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ 5712205b356b470e8d1574157e55f65e ┆ 15                 ┆ [0.9974949866040544]              │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ 5712205b356b470e8d1574157e55f65e ┆ 16                 ┆ [0.9995736030415051]              │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ 5712205b356b470e8d1574157e55f65e ┆ 17                 ┆ [0.9916648104524686]              │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ 5712205b356b470e8d1574157e55f65e ┆ 18                 ┆ [0.9738476308781951]              │
└──────────────────────────────────┴────────────────────┴───────────────────────────────────┘
```

Let's unpack what happened here:
- **Dataset**: `server.client().get_dataset("dataset")` opens the dataset containing the sample recording.
- **Content filtering**: The `filter_contents()` method restricts the scope of the query to specific entities. This affects which columns are returned, but may also change which rows are returned since rows are only produced where at least one filtered column has data (see [How are rows produced?](#how-are-rows-produced-by-dataframe-queries)).
- **Reader produces a lazy dataframe**: The `reader(index=…)` method returns a [DataFusion](https://datafusion.apache.org/) dataframe. The `index` parameter specifies which timeline drives row generation: a row is produced for each unique value of this index where data exists. The returned dataframe doesn't execute until it is collected.
- **Filtering/aggregation/joining/etc.**: The standard suite of dataframe operations is provided by DataFusion. Here we use `filter()` to filter rows based on the data. Again, these are lazy operations that only build a query plan.
- **Execution**: The `print(df)` implicitly executes the dataframe's query plan and returns the final result. The same would happen when converting to dataframe for other frameworks (Pandas, Polars, PyArrow, etc.).

<img class="diagram" src="https://static.rerun.io/93e8aa2bcdfdd70c7bfdb686535d48ecb3417a61_diagram-dataframe-query.svg" alt="A dataframe query: a Dataset, optionally filtered into a Dataset view, read into a DataFusion DataFrame, then collected into rows">


## FAQ

### How are rows produced by dataframe queries?

A row is produced for each distinct index (or timeline) value for which there is at least one value, or one [`Clear`](../reference/types/archetypes/clear.md), in the filtered content.

For example, if you filter for entities `/camera` and `/lidar`, and `/camera` has data at timestamps [1, 2, 3] while `/lidar` has data at [2, 4], the output will have rows for timestamps [1, 2, 3, 4]. Columns without data at a given timestamp will contain null values (unless sparse fill is enabled).


### Why are component columns lists?

Component columns always have a list datatype, even when a single value was logged per row, because each row contains a [component batch](../data-model/components-and-archetypes.md#batches-and-instances).
For example, `rr.Scalars(0.96)` appears as `[0.96]`, while `rr.Points3D` positions contain one entry per point.
A null cell means that nothing was logged at that index value, or that the entity was [cleared](../reference/types/archetypes/clear.md).
An empty list means that an empty batch was logged, which is how a single component is cleared, for example with `rr.Points3D.cleared()`.

To extract a single value, index into the list:

```python
# DataFusion indices start at 0 (SQL's `array_element()` starts at 1)
df.filter(col("/data:Scalars:scalars")[0] > 0.95)
```


### How do clears show up in dataframe queries?

A [`Clear`](../reference/types/archetypes/clear.md) makes the columns of its entity null, from the row of the clear until the next row where a value is logged.
The clear produces a row of its own, even when nothing else was logged at that index value.

```python
rr.set_time("frame", sequence=1)
rr.log("points", rr.Points2D([[1, 1]]))
rr.set_time("frame", sequence=2)
rr.log("points", rr.Clear())
rr.set_time("frame", sequence=3)
rr.log("other", rr.Scalars(1.0))
rr.set_time("frame", sequence=4)
rr.log("points", rr.Points2D([[2, 2]]))
```

```
frame  /other:Scalars:scalars  /points:Points2D:positions
1      null                    [[1.0, 1.0]]
2      null                    null
3      [1.0]                   null
4      null                    [[2.0, 2.0]]
```

With `fill_latest_at=True`, frames 2 and 3 are still null for `/points`: the fill stops at the clear.

The rules are the same as in the Viewer, see [Clear](../data-model/conventions.md#clear).
In a dataframe they have these consequences:

- **Tombstone columns show where the clears are.**
  A null cell can mean that the entity was cleared, or that nothing was logged to it yet.
  Query with `include_tombstone_columns=True` to get a `Clear:is_recursive` column for each entity that has a `Clear`.
  Without `fill_latest_at`, it has a value only on the rows at which a `Clear` was logged to that entity.
  For a static clear, it has a value on every row.
- **A clear only applies on the timelines it was logged with.**
  A query on another index does not see it.
- **A clear does not hide a static value.**
  The column has the static value on every row, including the row of the clear.
- **A [static clear](../data-model/conventions.md#static-clear) makes the columns null on every row.**
  The data it hides produces no rows.
  Static data logged after the clear still shows.

### What is the difference between dataset's `filter_contents()` and DataFusion's `select()`?

At first glance, both methods control which columns appear in the result. However, they differ in an important way:

- **`filter_contents()`** restricts which entities are considered for row generation. This affects both which columns *and* which rows are returned.
- **`select()`** is a DataFusion operation that filters columns. With `fill_latest_at=True` it does not affect row generation. Without it, rows at other entities' timestamps would be entirely null, so they are not produced.

Building on the previous example, if `/camera` has data at timestamps [1, 2, 3] and `/lidar` has data at [2, 4]:

```python
# Rows at [1, 2, 3] with only /camera columns
dataset.filter_contents("/camera").reader(index="timestamp")

# Rows at [1, 2, 3, 4] with only /camera columns
# (the value at timestamp 4 is filled from timestamp 3)
dataset.filter_contents(["/camera", "/lidar"]).reader(index="timestamp", fill_latest_at=True).select("/camera")
```

### How are segments handled by dataframe queries?

When querying a dataset with multiple [segments](../manage/catalog-object-model.md#datasets), the query is applied on a segment-by-segment basis. This means:

- Latest-at semantics do not cross segment boundaries. Each segment is queried independently.
- The output includes a `rerun_segment_id` column identifying which segment each row comes from.
- Use `filter_segments()` on a dataset or dataset selection to restrict the query to specific segment IDs.

### How is static data queried?

[Static data](../data-model/chunks.md#static-data) has no associated timeline and represents values that don't change over time.
When data is logged as static to a column, it is considered valid for all timelines and for all times, overriding any temporal data otherwise logged to the same column.

The consequence of this is that static data cannot, by itself, generate rows. However, for rows that are generated by other (temporal) data, static data will show up in their respective columns provided they are part of the filtered content.

In practice, this can cause performance and/or memory issues when the same large static data is yielded in every row.
For this reason, it may be preferable to filter static columns out (e.g. using `filter_contents()`) and query the static data separately.

Querying static data only can also be useful for retrieving configuration, calibration data, or other time-invariant information.

This is achieved by setting the index to `None`:

```python
df = dataset.reader(index=None)
```

The returned dataframe contains one row per segment holding all the static data from the filtered content.


### How do dataframe queries achieve resampling?

By default, rows are produced only at index values where data exists. To sample at specific timestamps (even if no data exists there), use the `using_index_values` parameter combined with `fill_latest_at=True`:

```python
# Sample at fixed 10Hz (100ms intervals)
timestamps = np.arange(start_time, end_time, np.timedelta64(100, "ms"))
df = dataset.reader(
    index="timestamp",
    using_index_values=timestamps,
    fill_latest_at=True,
)
```

- `using_index_values` specifies the exact timestamps to sample
- `fill_latest_at=True` fills null values with the most recent data (latest-at/forward fill semantics)

There is no staleness limit: a value fills every later row until the next value is logged.
A `Clear` logged on the entity ends the fill: the rows after it are null until the next value is logged.
A forward fill done after the query, such as pandas `ffill`, cannot see the `Clear` and carries the old value past it, so fill with `fill_latest_at=True` instead.
Time filters restrict which rows are returned, not which values fill them, so a row in a filtered range can be filled from before that range.
The fill applies to all columns at once.

For a complete example, see the [Time-align and resample data](time_alignment.md) how-to.


## Additional resources

- [🐍 Python Catalog SDK reference](https://ref.rerun.io/docs/python/stable/catalog/)
  - [`DatasetEntry`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry)
  - [`DatasetSelection`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetSelection)
  - [`reader()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetSelection.reader)
  - [`filter_contents()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.filter_contents)
  - [`filter_segments()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.filter_segments)
- [Dataframe view](../reference/types/views/dataframe_view.md) for visualizing query results in the Viewer
- [Query semantics](../data-model/query-semantics.md) for understanding latest-at and range queries
