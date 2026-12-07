---
title: Time-align and resample data
order: 900
description: Query rows at the timestamps you choose, at a fixed rate or at another stream's timestamps
---

Real-world data is usually not time-aligned.
Streams are produced at different frequencies, so a row of a query often holds values in some columns and nulls in others.
This page shows how to query rows at the timestamps you choose, with every column filled forward, first [at a fixed rate](#at-a-fixed-rate) and then [at the timestamps of another stream](#at-the-timestamps-of-another-stream).

Both examples pass the timestamps to `reader()` as `using_index_values` and set `fill_latest_at=True`.
See [How do dataframe queries achieve resampling?](dataframe-queries.md#how-do-dataframe-queries-achieve-resampling) for how the two arguments produce rows.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/overview.md#run-the-examples-on-rerun-db)).

The dependencies in these examples require `rerun-sdk[all]`.

## At a fixed rate

This example fills data forward so that you can run compute at a fixed frequency.

Simplified setup to launch the local server for demonstration.
In practice you'll connect to your Rerun DB server, such as Rerun DB.

snippet: howto/time_alignment[setup]

### Extract desired timepoints

Select start and end time of data, downsample to a fixed frequency, and specify those as the desired output timestamps.

snippet: howto/time_alignment[extract_timepoints]

### Query at the desired timepoints

Select the timeline, columns, and episode of interest.
Extract rows at the specified time points, and fill forward to eliminate sparse entries.
Finally, filter out nulls for initial sensor state that cannot be resolved with forward fill.

> [!NOTE]
> Video samples can only be decoded starting from the previous keyframe, so a forward-filled, resampled `VideoStream:sample` column cannot be decoded.
> For video, use the keyframe-aware approach in [Query images and video](query_videos.md#efficient-random-access-with-keyframe-information) or the [dataloader](../train/dataloader.md).

snippet: howto/time_alignment[time_align]

## At the timestamps of another stream

This example resamples a dataset based on the time index of one component within your data.

It uses a small synthetic dataset, so that the tables before and after resampling fit on the page.
First, load the dataset:

snippet: howto/dataset_resampling[get_dataset]

### Investigate time ranges

Optionally, examine the dataset's time ranges with `get_index_ranges()`.
It shows the start and end values for all indexes in your dataset, one per segment.

snippet: howto/dataset_resampling[view_index_ranges]

### Prior to resampling

The sample data has components from three entities, logged at different times.
Before resampling, some columns are null at some timestamps, so analysis would need an aggregation or a window over the time index.

snippet: howto/dataset_resampling[original_data]

### Resampled data

Resampling takes two queries.
The first selects only the segment ID and index value of each row where the component of interest was logged.
The second passes those index values as `using_index_values` and fills the other columns forward.
It returns one row per timestamp at which the component of interest was logged.

snippet: howto/dataset_resampling[resampled_data]
