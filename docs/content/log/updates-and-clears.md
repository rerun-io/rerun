---
title: Update and clear data
order: 220
description: Update only some components of an entity, and clear data that is no longer valid
---

This page shows how to update only some components of an entity, and how to clear data that is no longer valid.

## Send partial updates over time

A log call can carry any subset of an archetype's [components](../data-model/components-and-archetypes.md), with `from_fields` (Python) or `update_fields` (Rust, C++).
The components you leave out keep their last logged value, see [Partial updates](../data-model/query-semantics.md#partial-updates).

### Log only what changed

The SDK does not deduplicate.
If you log the same value again, it is stored again.
To save bandwidth and memory, skip values that did not change yourself.

```python
if not np.array_equal(colors, last_colors):
    rr.log("points", rr.Points3D.from_fields(colors=colors))
    last_colors = colors.copy()  # Copy, in case `colors` is updated in place.
rr.log("points", rr.Points3D.from_fields(positions=positions))
```

### Partial update examples

Update specific properties of a point cloud over time:

snippet: archetypes/points3d_partial_updates

<picture data-inline-viewer="snippets/archetypes/points3d_partial_updates">
  <img src="https://static.rerun.io/points3d_partial_updates/a461ecee2d5288a72b028882ae1bacdcc3610d75/full.png" alt="3D view of a row of ten points above the ground grid, the first six large and green, the last four small and red">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/points3d_partial_updates/a461ecee2d5288a72b028882ae1bacdcc3610d75/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/points3d_partial_updates/a461ecee2d5288a72b028882ae1bacdcc3610d75/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/points3d_partial_updates/a461ecee2d5288a72b028882ae1bacdcc3610d75/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/points3d_partial_updates/a461ecee2d5288a72b028882ae1bacdcc3610d75/1200w.png">
</picture>

The [`Transform3D`](../reference/types/archetypes/transform3d.md) and [`Mesh3D`](../reference/types/archetypes/mesh3d.md) pages show the same for a transform and for a 3D mesh.

## Clear out data using tombstones

A value stays visible until a new one is logged, even when it is no longer valid, see [Latest-at queries](../data-model/query-semantics.md#latest-at-queries).
This section shows how to tell Rerun that something you've logged should no longer be shown.

### Log entities as cleared

The most straightforward option is to log a [`Clear`](../reference/types/archetypes/clear.md) to the entity.
From that time on the entity has no data, see [Clear](../data-model/conventions.md#clear) for how queries treat it.

For example, if you have an object tracking application, your code might look something like this:

snippet: howto/clears[tracker]

A `Clear` applies to one entity, and to everything logged to it.
The tracker above logs to an entity and to a child of it, so it clears both.

Log the `Clear` at the time the data stops being valid.
A `Clear` logged as static hides the entity at all times and cannot be undone, see [Static clear](../data-model/conventions.md#static-clear).

### Clear a single component

To clear one component and keep the rest of the entity, log an empty batch to that component:

```python
rr.log("points", rr.Points3D.from_fields(colors=[]))
```

`rr.Points3D.cleared()` does this for every component of the archetype.
Unlike a `Clear`, it does not affect the other archetypes logged to the same entity.

In a [dataframe query](../process/dataframe-queries.md#how-do-clears-show-up-in-dataframe-queries) the two look different: a component cleared with an empty batch is an empty list, and an entity cleared with a `Clear` is null.

### Clarify data meaning

In some cases, the best approach may be to rethink how you log data to better express what is actually happening.
Take the following example where update frequencies don't match:

snippet: howto/clears[mismatched_frequency]

You could fix this example by logging `rr.Clear`.
Here it is better to log the image again under another entity path, only on the frames where the detection runs.
That makes it explicit which frame was the input to the detector, and gives you a second view in the Viewer that always shows it.

Here is an example fix, where `DetectorModel` stands in for your detection model:

snippet: howto/clears[detector_fix]

### Log data with spans instead of timepoints

In some cases you already know how long a piece of data will be valid at the time of logging.
Rerun does **not support** associating logged data with spans like `(from_timepoint, to_timepoint)` or `(timepoint, time-to-live)` ([#3008](https://github.com/rerun-io/rerun/issues/3008)).
As a workaround, log the `Clear` yourself at the time the data stops being valid:

snippet: howto/clears[manual_clear]

### Deleting data

A `Clear` does not [delete anything](../data-model/conventions.md#clear), and there is no API to delete the data of a single entity from a recording.
Instead, you can:

- **Close a whole recording** in the Viewer, from the Sources panel, or from code with [`Viewer.close`](../visualize/extend.md#drive-a-running-viewer-from-python).
- **Drop entities from a file** with the Rerun CLI, see [Remove data](../convert/rrd-cli.md#remove-data).
- **Limit memory use** of the Viewer with `--memory-limit`, see [Limit the viewer's memory usage](../visualize/performance.md#limit-the-viewers-memory-usage).
