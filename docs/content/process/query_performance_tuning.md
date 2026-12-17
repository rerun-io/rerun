---
title: Query performance tuning
order: 1500
description: Considerations for keeping dataset queries fast as your data grows
---

This page lists ways to keep queries on Rerun datasets fast.
Since Rerun depends on [DataFusion](https://datafusion.apache.org/), some of these approaches are observations from our own usage.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).

The [Rerun skill for catalog queries](../agents/skills.md) teaches a coding agent these patterns.

## Where a query runs

`reader()` returns a DataFusion dataframe backed by a Rerun table provider.
DataFusion plans the query and asks the provider which filters it can push to the server.
The provider pushes segment, entity, and time filters.
The server uses the chunk index to return the chunks that can match, and DataFusion runs the rest of the plan on those chunks, on the client.

If Rerun DB reports that your query needs unindexed data, see [how to read data outside the dataset index](../rerun-db/tiered-indexing.md#what-happens-when-you-query-outside-the-index).

The server applies these filters:

| Filter | How to write it |
| --- | --- |
| Segment | `filter_segments()`, or `rerun_segment_id` with `==` or `IN` |
| Entity | `filter_contents()`, and the selected columns when `fill_latest_at` is off |
| Time | `using_index_values`, or the index column against a literal with `=`, `<`, `<=`, `>`, `>=`, `BETWEEN`, or `IN` |

The server filters whole chunks, so the chunks it returns can hold rows outside the filter.
DataFusion filters the rows again, so the result is exact.

The server compares only the bare index column with a literal.
`col("time").cast(pa.int64()) >= t0` is not pushed: the client fetches every chunk of the selected entities and compares the rows.

`is_not_null()` on a component column makes the reader produce only the rows on which that column is not null.
With `fill_latest_at=True` that includes the rows on which the column is filled.
It does not reduce the chunks fetched.

Everything else runs in DataFusion on the fetched rows: filters on data columns, aggregates, joins, and sorts.
`LIMIT` stops the fetch early but does not reach the server.
With `fill_latest_at=True` the selected columns no longer narrow entities, because the other entities' timestamps still produce filled rows.
Use `filter_contents()` instead.

`segment_table()` reads the index and fetches no chunks.
Use it for per-segment facts such as duration, counts, and property values.
`get_index_ranges()` reads the same table and returns each segment's start and end on every timeline.
`manifest()` has the same facts for each layer of each segment, and fetches no chunks either.
Both send their column selection to the server, and `==` and `IN` filters on `rerun_segment_id`, so select the columns you need before collecting.
`manifest()` also sends such filters on `rerun_layer_name`.
A finer question, such as when one entity first has data, needs a query on that entity, which fetches its chunks with their payload.

## Leverage sparsity to minimize scans

If data is written once and read many times, a sparse extra column is a cheap way to find the rows you need.
Read the sparse column on its own first, which fetches only its chunks, then query the heavy data at its timestamps with `using_index_values`.
For example, `Mp4Reader` logs `VideoStream:is_keyframe` with only `true` rows, so on Rerun DB selecting just that column finds the keyframes without fetching any video samples.

The example starts from a dataframe of image columns:

snippet: howto/dataframe_performance[get_df]

It adds a sparse marker as a layer, then reads the images only at the marker's timestamps:

snippet: howto/dataframe_performance[sparsity]

## Cache a result you reuse

A DataFusion `DataFrame` is a query plan, so every operation on it runs the query again and fetches the same data again.
`cache()` runs the query once and keeps the result in memory as a `DataFrame`.
Operations on the cached `DataFrame` don't fetch the data again.
Filter first, so that the cached result fits in memory.

snippet: howto/dataframe_performance[cache]
