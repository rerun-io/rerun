---
title: Catalog object model
order: 100
description: How the catalog organizes datasets, segments, and entries
---

This page covers the Rerun DB server's object model, which Rerun DB Local and [Rerun DB](../rerun-db/overview.md) share; the page notes where they differ.
The rest of this section also applies to both servers, apart from the [Rerun DB Local](rerun-db-local.md) page.
For logging and recording basics, see [Recordings](../data-model/recordings.md).
For API details, see the [Catalog SDK reference](https://ref.rerun.io/docs/python/stable/catalog/).


## Catalog

We refer to the contents stored in a given Rerun DB server as the _catalog_.
The catalog contains top-level objects called _entries_.

There are currently two types of entries: **tables** and **datasets**.

Entries share a few common properties:
- **id**: a globally unique identifier
- **name**: a user-provided name, which must be unique within the catalog

### Renaming a catalog entry

The id of a catalog entry is immutable, but the name can be changed provided it remains unique.
In Python, call `set_name()` on an entry to rename it on the Rerun DB server, for example:

```python
client = rr.catalog.CatalogClient(…)
dataset = client.get_dataset("old_name")
dataset.set_name("new_name")
```

### Structuring datasets

When working with larger amounts of data, it can be useful to organize catalog entries in a directory-like structure.
This can be done by using `.` delimiters in the names.
The screenshot below is an example of a dot-delimited dataset name showing up as a directory tree in the viewer's data source browser:

<picture>
  <img src="https://static.rerun.io/catalog_dirs/de5e3fd8158d247e1c9c6219ce56ba9915a80568/full.png" alt="Data source browser with the tree hiw_500, episodes, revision_1, and revision_2 beside a table of the two dataset entries">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/catalog_dirs/de5e3fd8158d247e1c9c6219ce56ba9915a80568/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/catalog_dirs/de5e3fd8158d247e1c9c6219ce56ba9915a80568/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/catalog_dirs/de5e3fd8158d247e1c9c6219ce56ba9915a80568/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/catalog_dirs/de5e3fd8158d247e1c9c6219ce56ba9915a80568/1200w.png">
</picture>

## Table entries

Table entries model a single table of data.
They use the [Arrow data model](https://arrow.apache.org/docs/format/Columnar.html), so a table is logically equivalent to an [Arrow table](https://arrow.apache.org/docs/python/generated/pyarrow.Table.html).
As a result, tables possess an [Arrow schema](https://arrow.apache.org/docs/python/generated/pyarrow.Schema.html).

Through the Catalog SDK, you can append rows to a table, overwrite it, or upsert rows based on an index column.
Thanks to [DataFusion](https://datafusion.apache.org/), tables also support most database operations such as querying, filtering, joining, etc.
See [Catalog tables](catalog-tables.md) for how to create, read, and update them, and [Storing query results in a catalog table](store-query-results.md) for a complete example.

## Datasets

Dataset entries model a collection of Rerun data organized in episodes such as recorded runs of a given robotic task.
These episodes within datasets are called _segments_, which are identified by a segment ID.

Create segments by [writing recordings or chunks to a dataset](write-data.md), or by [registering recordings](register-recordings.md) already in storage.
By default, the recording ID of the `.rrd` file is used as its segment ID.
To use another segment ID, pass `segment_id`: see [How can I register a recording under another segment ID?](layers.md#how-can-i-register-a-recording-under-another-segment-id).
Keep one recording per `.rrd` file.
A file that holds several recordings yields only its first one, unless you pass `store`: see [Files that hold several recordings](write-data.md#files-that-hold-several-recordings).

Each segment contains named layers, which queries and the Viewer combine into one logical segment.
Once written, a layer cannot be changed, but you can add a new layer or replace an existing one.
See [Appending data](layers.md) for examples.

<img class="diagram" src="https://static.rerun.io/2dd28f2d77208125fcec239ae8207bd49972d628_diagram-catalog-object-model.svg" alt="A catalog dataset with segment_a and segment_b, whose base and extra layers each point to an .rrd file in an object store">

### Segment table and manifest

A dataset describes its segments and layers in two [DataFusion](https://datafusion.apache.org/) DataFrames:

- [`DatasetEntry.segment_table()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.segment_table) has one row per segment, which summarizes the segment's layers.
  See [Querying the segment table](properties-and-segments.md#querying-the-segment-table).
- [`DatasetEntry.manifest()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.manifest) has one row for each layer of each segment.
  Each row has the layer's storage URL, [storage location](storage-locations.md), size, chunk count, registration time, properties, timeline ranges, and schema hash.
  Layers whose registration failed are not listed.

Use the manifest when a question is about layers and not whole segments, such as where a layer is stored or how much data it adds:

snippet: concepts/query-and-transform/catalog_object_model[manifest]

Output:

```
┌─────────────────────┬─────────────────────┬──────────────────┬──────────────────┐
│ rerun_segment_id    ┆ rerun_layer_name    ┆ rerun_size_bytes ┆ rerun_num_chunks │
│ ---                 ┆ ---                 ┆ ---              ┆ ---              │
│ type: non-null Utf8 ┆ type: non-null Utf8 ┆ type: UInt64     ┆ type: UInt64     │
╞═════════════════════╪═════════════════════╪══════════════════╪══════════════════╡
│ segment_a           ┆ base                ┆ 2101             ┆ 2                │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ segment_a           ┆ predictions         ┆ 2105             ┆ 2                │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ segment_b           ┆ base                ┆ 2101             ┆ 2                │
└─────────────────────┴─────────────────────┴──────────────────┴──────────────────┘
```

`segment_a` takes two rows, one for each of its layers.
Its row in the segment table has the sum of their sizes and chunk counts.

Both DataFrames send their column selection to the server, so on a large dataset select the columns you need before collecting the result.
See [Where a query runs](../process/query_performance_tuning.md#where-a-query-runs) for the filters that reach the server too.

### Managing segment layers with the Python catalog API

Use `DatasetEntry.segment()` to get a handle to a segment, inspect its current layers, or get its Viewer URL.
Call `delete_layer()` to unregister one layer from that segment, then wait for the returned handle to track completion.
After unregistration completes, you can register a replacement RRD under the same segment ID and layer name.
Unregistering removes catalog references but does not delete the underlying source objects.

snippet: concepts/query-and-transform/catalog_object_model[segment_layers]

To inspect a named layer across the dataset, use `dataset.layer(name).segment_ids()`.
The layer handle reads current membership on each call, including registrations and removals made after the handle was created.
See [finding segments in a layer](layers.md#how-can-i-find-the-segments-containing-a-layer) for an example.

See the [`Segment` API reference](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.Segment) for details.

### Schema

Datasets are based on the Rerun data model, which consists of a collection of [chunks](../data-model/chunks.md) of Arrow data.
These chunks hold data for various [entities and components](../data-model/overview.md) corresponding to various indexes (or [timelines](../data-model/timelines.md)).
A given collection of chunks, say, a dataset segment, defines an Arrow schema.
We refer to this as _schema-on-read_, because the schema proceeds from the data, and not the other way around.
This differs from the table model, where the schema is defined upfront (_schema-on-write_).

In this context, the schema of a dataset is the union of schemas of its segments, which themselves are the union of the schemas of their layers.

Use `segment.schema()` to fetch a snapshot of one segment's schema across its registered layers.
Referenced assets are excluded from the segment's schema.
Use `dataset.layer(name).schema()` to fetch the union of one layer's schemas across the segments that contain it.

snippet: concepts/query-and-transform/catalog_object_model[schema]

<img class="diagram" src="https://static.rerun.io/bc1a17a0fcf2b80955c08e35b7561641540d0ca3_diagram-schema-stack.svg" alt="my_dataset schema stacked on segment_a schema (base and extra layer schemas) and segment_b schema (base schema)">

The `rerun_schema_sha256` column of the [manifest](#segment-table-and-manifest) identifies the schema of each layer.
The hash is computed from the columns of the schema, and not from the file or the data in it.
It is order-independent: the same columns in another order give the same hash.
Two layers with the same hash therefore have the same schema, whichever segment or file they come from:

snippet: concepts/query-and-transform/catalog_object_model[schema_hash]

Output:

```
┌─────────────────────┬─────────────────────┬──────────────────────────────────────────────────────────────────┐
│ rerun_segment_id    ┆ rerun_layer_name    ┆ rerun_schema_sha256                                              │
│ ---                 ┆ ---                 ┆ ---                                                              │
│ type: non-null Utf8 ┆ type: non-null Utf8 ┆ type: FixedSizeBinary(32)                                        │
╞═════════════════════╪═════════════════════╪══════════════════════════════════════════════════════════════════╡
│ segment_a           ┆ base                ┆ 93b243c6c43338fdd34a5dbcbf80dab4cee40ba01f3f608431bc73fa9b456142 │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ segment_a           ┆ predictions         ┆ 71188b3fbadf4985ac643946373375871998d83aa199bf4092aee085e5e58249 │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ segment_b           ┆ base                ┆ 93b243c6c43338fdd34a5dbcbf80dab4cee40ba01f3f608431bc73fa9b456142 │
└─────────────────────┴─────────────────────┴──────────────────────────────────────────────────────────────────┘
```

Both `base` layers have the same columns, so they share a hash.
The `predictions` layer has other columns, and another hash.
Group the manifest by this column to count the distinct schemas of a dataset, or to find the segments whose layer differs from the others: see [this example](layers.md#how-can-i-tell-whether-layers-have-the-same-schema).

<!-- TODO(RR-6763): show how to get the schema behind a hash once `dataset.get_schema(sha)` exists -->

Datasets maintain a minimal level of schema self-consistency.
A write fails if the new data has a column with the same entity, archetype, and component as an existing column, but a different Arrow type.
Such an occurrence is rare, and practically impossible when using standard Rerun archetypes.


### Blueprints

You can [write a recording blueprint](write-data.md#write-assets-and-blueprints) from a local `.rbl` file to a dataset.
You can also [share a default blueprint](../visualize/inspect-recordings.md#share-a-default-recording-layout) that applies to every segment in the dataset.
To use a file already accessible to the server without uploading it, use [`DatasetEntry.register_blueprint()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.register_blueprint).

The registered blueprints show up in the Viewer in a [dropdown in the top bar](../visualize/inspect-recordings.md#select-a-recording-blueprint-for-a-dataset).

A separate **table blueprint** can be used to configure the segment table itself: columns, card layouts, and embedded segment previews.
See [Configure table layouts and segment previews](../visualize/browse-datasets.md#configure-table-layouts-and-segment-previews) for the complete save-and-register workflow.


### Assets

An asset is static data shared by a dataset's segments, such as a robot URDF, a room mesh, or a calibration.
Writing it once as an asset means it does not have to be copied into every recording.
For a file the server can already read, [`register_asset()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.register_asset) registers it without an upload.

Like blueprints, assets live in their own dataset, owned by the dataset they belong to.
Deleting the dataset also deletes its asset dataset and the asset storage.

Asset datasets have some restrictions to keep them light, and the server rejects registrations that:
- contain temporal data, since an asset may only contain static data
- are larger than 300 MiB
- would bring the dataset above 12 assets

Assets can apply to all segments except selected ones (`mode="opt_out"`, the default), or only to selected segments (`mode="opt_in"`).
With an empty segment list, `opt_out` applies to every segment, including future ones, and `opt_in` to none.
For example, [write](write-data.md#write-assets-and-blueprints) two robot models from local `.rrd` files for different segments, then change which one applies to `segment_a`:

snippet: concepts/query-and-transform/catalog_object_model[asset_coverage]

`write_asset()` applies the coverage in `wait()`; until then, a new asset applies to all segments.
[`add_segments_to_asset()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.add_segments_to_asset) and [`remove_segments_from_asset()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.remove_segments_from_asset) change the coverage without changing the mode.
Registering an asset again under the same ID replaces its data and resets its coverage to the `mode` and `segments` you pass.
Unregistering an asset leaves its properties stored; remove them with `dataset.asset_dataset().delete_segment_properties(asset_id)`.

When the Rerun Viewer opens a segment, it loads the assets that apply to it along with the segment's own data.
The asset data is cached, so opening another segment of the same dataset does not download it again.
The assets tab of a dataset lists the registered assets and their coverage, and lets you register and unregister them and edit their coverage in the Viewer.
If the server accepts uploads, the viewer can also upload a `.rrd` from your machine and register it as an asset.

Assets also show up in the [python chunk processing api](../convert/chunk-processing-api.md) if `include_assets` is `True`:

snippet: concepts/query-and-transform/catalog_object_model[segment_store]

Fetching an asset's [RRD manifest](../data-model/rrd-format.md#footer) costs one request per asset, so `include_assets=False` is worth it when you only care about the segment's own data.

The [dataframe query APIs](../process/dataframe-queries.md) are the exception: they stay on the dataset's own segments, so assets never show up there.
[`DatasetEntry.schema()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.schema), [`DatasetEntry.segment_ids()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.segment_ids), [`DatasetEntry.segment_table()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.segment_table), [`DatasetEntry.manifest()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.manifest), and [`DatasetEntry.reader()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.reader) all ignore the asset dataset.
The asset dataset is hidden, so it is also left out of [`CatalogClient.datasets()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.CatalogClient.datasets) unless you pass `include_hidden=True`.

To query asset data, target the asset dataset itself, which is a regular dataset with one segment per registered asset:

snippet: concepts/query-and-transform/catalog_object_model[asset_dataset]
