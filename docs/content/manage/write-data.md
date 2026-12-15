---
title: Write data to a dataset
order: 250
description: Write recordings, derived data, assets, and blueprints to a dataset
---

A [dataset](catalog-object-model.md#datasets) holds [segments](../data-model/recordings.md#recordings-on-rerun-db), and each segment is a set of named [layers](layers.md).
Writing a [recording](../data-model/recordings.md) to a dataset uploads it and registers it as the `base` layer of a segment, so you can query it with the catalog APIs.
This page covers the Python SDK.

## Write and query data

This example logs two measurements to a local recording, writes it as a segment, and queries it back.
To follow along, first [start Rerun DB Local](rerun-db-local.md#starting-the-server) or [connect to Rerun DB](../rerun-db/onboarding.md#connect-to-rerun-db).
Then create or open a dataset with `dataset = client.create_dataset("sessions", exist_ok=True)`.

snippet: howto/write_data[write]

Call `wait()` to make sure the write finishes before querying the dataset.
The [recording ID](../data-model/recordings.md#recording-ids) becomes the segment ID, unless you pass `segment_id` to `write_segments()`.
[Chunks](../data-model/chunks.md) carry no recording ID, so writing them requires a `segment_id`.

By default, `write_segments()` [optimizes the recording's chunks for object storage](../convert/optimize-chunks.md) before uploading.
For large recordings, see the memory and disk requirements [below](#large-recordings).

## How writes work

`write_segments()` uploads the recording to a [storage location](storage-locations.md): a bucket in object storage, or a directory on the Rerun DB Local server.
This upload is called **staging**.
Rerun DB needs permission to write to that location, on top of the read access that registration needs; see [Upload a local RRD with the SDK](../rerun-db/object-stores.md#upload-a-local-rrd-with-the-sdk) for the bucket permissions.
Rerun then **registers** the recording with the dataset, indexing it so its data is available to query as a segment.
Writing assets and blueprints follows the same steps.
Each write uploads a new copy to storage.
Files already in storage can be [registered](#register-files-already-in-storage) without another upload.

> [!NOTE]
> If your data is in a format other than RRD, you can use Rerun's [file importers](../convert/open-any-file.md) to create an RRD file, or use a [reader from the Chunk Processing API](../convert/chunk-processing-api.md#readers) to produce a chunk stream.
> `write_segments()` accepts either the RRD file or the chunk stream.
>
> If you have tabular data, you can write it to a [catalog table](catalog-tables.md) instead.

## Register files already in storage

If your files are already in object storage that Rerun DB can access, or on the Rerun DB Local server's filesystem, register them without uploading another copy.
For example, to register an object in S3:

```python
dataset.register(["s3://my-bucket/recordings/episode-001.rrd"]).wait()
```

Registration indexes the existing file without changing or optimizing it.
For efficient queries, [optimize the recording](../convert/optimize-chunks.md) before registering it.

Rerun DB needs permission to read the bucket; see [Object stores](../rerun-db/object-stores.md).
For Rerun DB Local, use a `file://` URI that points to a file on the server's filesystem.
See [Registering files on the server's file system](rerun-db-local.md#registering-files-on-the-servers-file-system) for an example, or the [`DatasetEntry.register()` reference](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.register) for more options.

## Add a layer to an existing segment

A segment handle writes a new [layer](layers.md) of that segment, so predictions or annotations sit next to the base recording without changing it.
Use the same timeline and index values as the original data so they align:

snippet: howto/write_data[layer]

See [Appending data](layers.md) for replacing a layer and more examples.

## Write assets and blueprints

[Assets](catalog-object-model.md#assets) and [blueprints](catalog-object-model.md#blueprints) live in their own datasets next to the segments.
This example writes a gripper model as an asset that applies to one segment:

snippet: howto/write_data[asset]

For a file the server can already read, [`register_asset()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.register_asset) avoids the upload.
If an asset with that name exists, `write_asset()` fails by default.
Pass `on_duplicate=rr.catalog.OnDuplicateSegmentLayer.REPLACE` to replace its data; coverage is kept unless you pass `mode` or `segments`.

To write a recording blueprint and make it the dataset's default:

snippet: howto/write_data[blueprint]

A [table blueprint](../visualize/browse-datasets.md#configure-table-layouts-and-segment-previews) is [staged](#stage-a-file-before-registering-it) first, then passed to `dataset.register_table_blueprint()` by URL and location.

## Large recordings

Log to a local RRD file and pass its path to `write_segments()`; keep the file unchanged until the write completes.
Chunk sources, including a `LazyChunkStream`, are encoded in memory before uploading, so the whole recording must fit in RAM.

Optimization needs temporary disk space and an [RRD footer](../data-model/rrd-format.md#footer).
If an older file has no footer, run `rerun rrd migrate <path>` first.
For a file already optimized with [`rerun rrd optimize`](../convert/optimize-chunks.md), pass `optimize=False` so it is uploaded unchanged.

## Files that hold several recordings

An `.rrd` file can hold [several stores](../data-model/rrd-format.md#stores), such as more than one recording or an embedded blueprint, but a segment layer is [one recording](../data-model/recordings.md#recordings-on-rerun-db).
`write_segments()` writes the file's first recording, unless `store` names another one.
To write every recording of a file, write it once per recording:

```python
from rerun.chunk import RrdReader

for recording in RrdReader("session.rrd").recordings():
    dataset.write_segments("session.rrd", store=recording).wait()
```

Each recording becomes the segment named after its recording ID.
`store` can also be an `(application_id, recording_id)` tuple.
`write_asset()`, `write_blueprint()`, and `Segment.write_layer()` take `store` too; for `write_blueprint()`, it names a blueprint of the file.

With optimization on, a write uploads that one recording, without the file's other stores.
With `optimize=False`, which is the default of `write_blueprint()`, it uploads the entire file and the server picks the recording, as `register()` does for a file already in storage.
Naming a `store` then has server and SDK version requirements: see [How can I register a file that holds several recordings?](layers.md#how-can-i-register-a-file-that-holds-several-recordings).

## Stage a file before registering it

Use `client.stage()` if you need to choose the exact file name or register it later.
This example stages a calibration recording and registers it as a layer of the segment that shares its recording ID:

snippet: howto/write_data[stage]

Existing objects cannot be overwritten, so use a unique key for each upload.
Staging uploads the file unchanged and does not validate it.
If registration fails, the uploaded file remains in storage.
To register one upload in several datasets, register its URI and location in each of them.
For Rerun DB, see [bucket configuration](../rerun-db/object-stores.md#incomplete-multipart-uploads) for cleaning up incomplete multipart uploads.
