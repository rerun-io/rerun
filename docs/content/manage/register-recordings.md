---
title: Register recordings
order: 175
description: Register RRDs in a catalog dataset, inspect the resulting segments, and retry failed registrations
---

Register recordings that are already in storage to query them together in one dataset.
To upload a recording from your machine, [write it to the dataset](write-data.md) instead: a write stages the file, registers it in one call, and optimizes its chunks for object storage on the way.
Registration indexes a file as it is, so [optimize its chunks](../convert/optimize-chunks.md) first for efficient queries.
Keep one recording per RRD file.
By default, the catalog uses the recording ID as the [segment](catalog-object-model.md#datasets) ID and registers it in the `base` layer.

## Register your first recording

This example starts [Rerun DB Local](rerun-db-local.md) and registers an RRD from your current directory.
Replace the sample filenames with paths to your recordings.

snippet: howto/get_data_out[register_recording]

On [Rerun DB](../rerun-db/onboarding.md#run-the-examples-on-rerun-db), upload the RRD to your bucket first and register its object URL, such as `s3://my-bucket/recordings/recording1.rrd`.
Keep the file readable and unchanged at that URL for as long as it is registered.

### Inspect the registered segments

The segment table lets you check what was indexed without opening the recordings.
This query lists the IDs, sizes, and chunk counts for up to five segments.

snippet: howto/get_data_out[inspect_registration]

You can also [filter segments by a property](properties-and-segments.md#querying-the-segment-table) such as capture location.
To check which URL each segment and layer was registered from, read the `rerun_storage_url` column of the [dataset manifest](catalog-object-model.md#segment-table-and-manifest).

## Register a batch and retry failures

Pass several URLs to `register()` in one call to share the request overhead.
For a large backlog, time a representative batch first.
Registration time depends on both the number of recordings and the number of [chunks in each file](../convert/optimize-chunks.md#test-chunk-optimization-on-one-recording).

Use `.wait()` when the next step requires the whole batch to succeed.
Iterating over the results lets you collect failed URLs as each registration finishes.

snippet: howto/get_data_out[register_batch]

After correcting the reported errors, retry only the failed URLs.

snippet: howto/get_data_out[retry_failed]

If `register()` itself rejects the request, for example because a local file does not exist, correct the request and submit the batch again.
A duplicate segment ID and layer name is an error by default.
If the new file contains derived data such as tracking predictions, [register it as a named layer of the same segment](layers.md#adding-data-to-existing-segments-using-layers) to view the results alongside the original recording.
To replace a registered recording, [unregister its layer and register the replacement](catalog-object-model.md#managing-segment-layers-with-the-python-catalog-api).
