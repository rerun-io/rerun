---
title: Appending data
order: 400
description: Append data to existing dataset segments by writing named layers
---

In the [catalog object model](catalog-object-model.md#datasets), a dataset is a collection of segments, and each segment is a collection of named layers.
Together, layers form one logical segment.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).

See [Recordings on Rerun DB](../data-model/recordings.md#recordings-on-rerun-db) for how segments and layers relate to recordings.

## Why use layers?

The initial recording is rarely the final form of a segment.
For example, you may want to augment it with additional data like annotations or model predictions that weren't part of the live recording, or do incremental edits like resizing images.

Layers provide a way to organize and maintain this progression in a structured and composable way.
You can write the original recording as one base layer of a segment and augment it in a modular way through additional layers.

Consider a simple scenario:

- You record live camera images, robot joint states, and motion-tracking data.
- Later, you compute a tracking-error metric for each segment so that you can query for high-quality segments.
- You also have URDF files describing the robot and scene, along with camera calibration data.
  Using these assets together with the recorded joint states, you can reconstruct the robot's full 3D trajectory.

The outputs from each of these stages can be written as separate layers — for example, `"base"`, `"tracking_error"`, and `"urdf"`.
For static data shared across segments, [assets](catalog-object-model.md#assets) avoid duplicating it and can be restricted to selected segments.

A layer is immutable once created, but a segment can be enriched over time by writing additional layers under the same segment ID and a different layer name.

Rerun's visualization and query systems understand layers.
Viewing or querying a segment automatically includes all its layers, making it work as a single logical unit.

---

This how-to page provides examples of two ways to add data to existing datasets using layers.

## Adding data to existing segments using layers

When you write a recording to a dataset, it goes into the `"base"` layer by default.

This example starts a local server with a few recordings from the [DROID](https://droid-dataset.github.io/) dataset (included in the Rerun repository for testing):

snippet: howto/layers[setup]

Output:

```
┌───────────────────────────────────────┬───────────────────┐
│ rerun_segment_id                      ┆ rerun_layer_names │
│ ---                                   ┆ ---               │
│ type: Utf8                            ┆ type: List[Utf8]  │
╞═══════════════════════════════════════╪═══════════════════╡
│ ILIAD_50aee79f_2023_07_12_20h_55m_08s ┆ [base]            │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_20_10h_40m_10s ┆ [base]            │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_28_11h_25m_26s ┆ [base]            │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_j807b3f8_2023_06_15_13h_42m_56s ┆ [base]            │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_sbd7d2c6_2023_12_24_16h_20m_37s ┆ [base]            │
└───────────────────────────────────────┴───────────────────┘
```

To add metrics or embeddings, pass the derived chunks to `segment.write_layer(layer_name, chunks)`.
The segment handle supplies the recording ID; you do not need to create a recording or manage a local file.
A derived `.rrd` that is already in storage can be [registered](register-recordings.md) as a layer instead, with `layer_name` set on `register()`.

As an example, we use the dataset from above and compute the tracking error (L2 norm between commanded and actual joint positions) of the robotic arm:

snippet: howto/layers[add_tracking_error]

The key steps are:
1. Query action (commanded) and observation (actual) joint positions from the dataset
2. For each segment, compute the L2 norm of the difference as tracking error
3. Build a chunk with the original timestamps so the metric aligns with the joint positions
4. Write it to the segment's `"tracking_error"` layer and wait for registration

The `"rerun_layer_names"` column of the segment table confirms the new layer was added:

snippet: howto/layers[check_layer_names]

Output:

```
┌───────────────────────────────────────┬────────────────────────┐
│ rerun_segment_id                      ┆ rerun_layer_names      │
│ ---                                   ┆ ---                    │
│ type: Utf8                            ┆ type: List[Utf8]       │
╞═══════════════════════════════════════╪════════════════════════╡
│ ILIAD_50aee79f_2023_07_12_20h_55m_08s ┆ [base, tracking_error] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_20_10h_40m_10s ┆ [base, tracking_error] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_28_11h_25m_26s ┆ [base, tracking_error] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_j807b3f8_2023_06_15_13h_42m_56s ┆ [base, tracking_error] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_sbd7d2c6_2023_12_24_16h_20m_37s ┆ [base, tracking_error] │
└───────────────────────────────────────┴────────────────────────┘
```

For another example of computing derived data, see the [Query images and video](../process/query_videos.md#adding-keyframe-information-as-a-layer) page.

## Adding properties to segments using layers

In addition to regular Rerun data, layers can be used to add [properties](properties-and-segments.md) to segments.
This is useful for tagging segments with derived metadata based on their content.
A [catalog table](catalog-tables.md) keyed by segment ID is the other way to do this, and suits values that change or get edited: see [Adding metadata to registered segments](properties-and-segments.md#adding-metadata-to-registered-segments).

In this example, we query the tracking error computed in the previous section, calculate the mean error per segment, and create a `tracking_good` boolean property based on a threshold:

snippet: howto/layers[add_quality_property]

The key steps are:
1. Query the derived tracking error data we just added
2. Use DataFusion's `aggregate()` to compute the mean error per segment
3. Threshold the mean to create a boolean `tracking_good` property
4. Create new `.rrd` files with `send_property()` to log the property
5. Write each recording under a separate `"quality"` layer

The property now appears in the segment table:

snippet: howto/layers[verify]

Output:

```
┌───────────────────────────────────────┬─────────────────────────────────┬────────────────────────────────────┐
│ rerun_segment_id                      ┆ rerun_layer_names               ┆ property:quality:tracking_good     │
│ ---                                   ┆ ---                             ┆ ---                                │
│ type: Utf8                            ┆ type: List[Utf8]                ┆ type: nullable List[nullable bool] │
│                                       ┆                                 ┆ component: tracking_good           │
│                                       ┆                                 ┆ entity_path: /__properties/quality │
│                                       ┆                                 ┆ kind: data                         │
╞═══════════════════════════════════════╪═════════════════════════════════╪════════════════════════════════════╡
│ ILIAD_50aee79f_2023_07_12_20h_55m_08s ┆ [base, tracking_error, quality] ┆ [false]                            │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_20_10h_40m_10s ┆ [base, tracking_error, quality] ┆ [false]                            │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_28_11h_25m_26s ┆ [base, tracking_error, quality] ┆ [true]                             │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_j807b3f8_2023_06_15_13h_42m_56s ┆ [base, tracking_error, quality] ┆ [true]                             │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_sbd7d2c6_2023_12_24_16h_20m_37s ┆ [base, tracking_error, quality] ┆ [true]                             │
└───────────────────────────────────────┴─────────────────────────────────┴────────────────────────────────────┘
```

See [this page](properties-and-segments.md) for a deep dive into properties and segment tables.

## FAQ

### Can I modify a layer after it has been registered?

No.
Layers are immutable.

### What happens if I write to an existing layer name?

By default, writing to a layer that already exists fails and leaves the existing layer untouched.
Call `wait()` to see the error.

### How can I replace an existing layer?

Pass `on_duplicate=rr.catalog.OnDuplicateSegmentLayer.REPLACE` to `write_layer()`, `write_segments()`, `register()`, or `register_prefix()`.
This replaces the whole layer on that segment; it does not append chunks, overwrite the old storage object, or affect other layers or segments.
With `SKIP`, the existing layer stays registered, but `write_layer()` can still stage a new object before registration checks for duplicates.

### How can I register a recording under another segment ID?

By default, a recording is registered as the segment named after its recording ID.
To register it as another segment, pass one segment ID per URI:

```python
dataset.register(
    [patch_uri, patch_uri, patch_uri],
    layer_name="calibration_fix",
    segment_id=["segment_a", "segment_b", "segment_c"],
)
```

This adds a layer to existing segments without rewriting the recording ID of the `.rrd` file.
The same recording can be registered as a layer of several segments, as in the example above.
Setting `segment_id` requires a server running Rerun 0.44 or Rerun DB 0.21 or later.
Once a dataset has such a segment, the server refuses to serve its data to SDKs and viewers older than 0.44.

### How can I register a file that holds several recordings?

By default, only the first recording of an `.rrd` file is registered.
To register another one, pass `store`, with one item per URI.
To register all of them, list the recordings of the file, and repeat its URI once per recording:

```python
from rerun.chunk import RrdReader

recordings = RrdReader("/data/recordings.rrd").recordings()
dataset.register(
    ["file:///data/recordings.rrd"] * len(recordings),
    store=recordings,
)
```

Each recording becomes the segment named after its recording ID.
Recordings that share a recording ID need distinct segment IDs, which `segment_id` sets.
An item of `store` can also be an `(application_id, recording_id)` tuple, for a file that `RrdReader` cannot open from where the script runs.
If a file does not hold the recording named for it, its registration fails with `ValueError`.
Setting `store` requires Rerun DB Local 0.45 or Rerun DB 0.21 or later.
Once a store is named in a registration to a dataset, even one that fails, Rerun DB refuses to serve that dataset's data to SDKs and viewers older than 0.44.

`write_segments()`, `write_blueprint()`, `write_asset()`, and `Segment.write_layer()`, which upload a local file and register it, take a single `store`: see [Files that hold several recordings](write-data.md#files-that-hold-several-recordings).
With `optimize=True`, they upload that store alone, so the two requirements above do not apply.
With `optimize=False`, which is the default of `write_blueprint()` only, they upload the whole file and the server picks the store, so both apply.

### Can I query a single layer with the dataframe query?

No.
Segments are considered an aggregation of all their layers.
There is currently no way to query data from a single layer only.

### Must layers be registered to all segments in a dataset?

No.
Each segment can have its own set of layers.
Some segments may have additional layers that others do not.

### What is the default layer name?

When you write a recording without specifying a `layer_name`, it is assigned to the `"base"` layer.

### Is it possible to obtain a dataframe with a list of all layers in a dataset?

Yes.
The [`DatasetEntry.segment_table()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.segment_table) method returns a DataFusion DataFrame with one row per segment and a `rerun_layer_names` column listing the layers of each segment:

snippet: howto/layers[list_layers]

Output:

```
┌───────────────────────────────────────┬─────────────────────────────────┐
│ rerun_segment_id                      ┆ rerun_layer_names               │
│ ---                                   ┆ ---                             │
│ type: Utf8                            ┆ type: List[Utf8]                │
╞═══════════════════════════════════════╪═════════════════════════════════╡
│ ILIAD_50aee79f_2023_07_12_20h_55m_08s ┆ [base, tracking_error, quality] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_20_10h_40m_10s ┆ [base, tracking_error, quality] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_5e938e3b_2023_07_28_11h_25m_26s ┆ [base, tracking_error, quality] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_j807b3f8_2023_06_15_13h_42m_56s ┆ [base, tracking_error, quality] │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ILIAD_sbd7d2c6_2023_12_24_16h_20m_37s ┆ [base, tracking_error, quality] │
└───────────────────────────────────────┴─────────────────────────────────┘
```

For one row for each layer of each segment instead, use [`DatasetEntry.manifest()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.manifest): see [Segment table and manifest](catalog-object-model.md#segment-table-and-manifest).

### How many segments contain each layer?

[`DatasetEntry.info()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.info) counts the distinct segments of each layer:

```python
>>> {layer.name: layer.num_segments for layer in dataset.info().layers}
{'base': 3, 'predictions': 2}
```

A segment with several layers counts once for each of them, so the counts can add up to more than the number of segments.

### How much data does each layer hold?

The [dataset manifest](catalog-object-model.md#segment-table-and-manifest) has the size of each layer of each segment.
Add the sizes up by layer name.
A file registered as a layer of several segments counts once for each of them.

snippet: howto/layers[layer_sizes]

Output:

```
┌─────────────────────┬──────────────────┐
│ rerun_layer_name    ┆ total_size_bytes │
│ ---                 ┆ ---              │
│ type: non-null Utf8 ┆ type: UInt64     │
╞═════════════════════╪══════════════════╡
│ base                ┆ 160950534        │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ quality             ┆ 9588             │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ tracking_error      ┆ 48845            │
└─────────────────────┴──────────────────┘
```

### How can I tell whether layers have the same schema?

The `rerun_schema_sha256` column of the [dataset manifest](catalog-object-model.md#segment-table-and-manifest) is a hash of the layer's [schema](catalog-object-model.md#schema).
Two layers with the same hash have the same schema.
Group by the hash to count the distinct schemas of a layer across the dataset:

snippet: howto/layers[layer_schemas]

Output:

```
┌──────────────────────────────────────────────────────────────────┬──────────────────────┐
│ rerun_schema_sha256                                              ┆ num_segments         │
│ ---                                                              ┆ ---                  │
│ type: FixedSizeBinary(32)                                        ┆ type: non-null Int64 │
╞══════════════════════════════════════════════════════════════════╪══════════════════════╡
│ 027684dd29578e72e6fb15ba6e878958c15e57284d8e87d0763387f5909c428d ┆ 5                    │
└──────────────────────────────────────────────────────────────────┴──────────────────────┘
```

All five `base` layers have the same schema.

### How can I find the segments containing a layer?

Use [`DatasetEntry.layer()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.layer) to get a handle to an existing named layer across the dataset.
Its `segment_ids()` method fetches the segments that currently contain that layer:

snippet: howto/layers[inspect_layer]

Looking up an unknown layer raises `ValueError` and lists the available layers.
An existing handle returns an empty list if the layer is later removed from every segment.

### How can I inspect one segment's layers?

Use [`DatasetEntry.segment()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.segment) to get a segment handle.
Its `layers()` method reads the current layer names:

snippet: howto/layers[inspect_segment]

For more than the names, filter the [dataset manifest](catalog-object-model.md#segment-table-and-manifest) on the segment, which leaves one row per layer:

snippet: howto/layers[inspect_segment_manifest]

Output:

```
┌─────────────────────┬──────────────────┬──────────────────┐
│ rerun_layer_name    ┆ rerun_size_bytes ┆ rerun_num_chunks │
│ ---                 ┆ ---              ┆ ---              │
│ type: non-null Utf8 ┆ type: UInt64     ┆ type: UInt64     │
╞═════════════════════╪══════════════════╪══════════════════╡
│ base                ┆ 19647661         ┆ 441              │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ quality             ┆ 1914             ┆ 2                │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ tracking_error      ┆ 5326             ┆ 1                │
└─────────────────────┴──────────────────┴──────────────────┘
```

### How can I remove one layer from a segment?

Call `delete_layer()` on the segment handle and wait for completion:

snippet: howto/layers[delete_layer]

Other segments and layers are unchanged.
Use [`DatasetEntry.unregister()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.unregister) to unregister multiple segments or layers at once.
