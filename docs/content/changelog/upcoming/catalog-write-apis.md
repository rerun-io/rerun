---
title: Upload data to catalog datasets from Python
hidden: true
type: feature
---

### Upload data to catalog datasets from Python

`DatasetEntry.write_segments()`, `write_asset()`, and `write_blueprint()` [upload and register recordings, assets, and blueprints](../manage/write-data.md) from your machine, on both Rerun DB and Rerun DB Local.
Besides an RRD file, they now take a `Chunk`, an iterable of chunks, or a `LazyChunkStream` as the source.
Chunk sources need a `segment_id` and are encoded on the client before the upload.

```python
dataset.write_segments("episode.rrd").wait()
```

To add a layer to an existing segment, let the segment handle supply the ID:

```python
dataset.segment("episode-001").write_layer("scores", chunks).wait()
```

By default, `write_segments()` and `write_asset()` merge and split chunks for object storage before uploading, similar to `rerun rrd optimize`.
When given a file, they optimize and upload its first recording, without the other stores.
<!-- TODO(RR-6283): update when `write_*()` take `store=` (https://github.com/rerun-io/reality/pull/5773), so a file source can name the recording to upload. -->
Pass `optimize=False` to upload the file unchanged.

Writes need Rerun DB 0.20 or Rerun DB Local 0.45 or later.
Choosing a `storage_location` needs Rerun DB 0.21, and passing `segment_id` for a file needs Rerun DB 0.21 or Rerun DB Local 0.44.

See [Write data to a dataset](../manage/write-data.md) and [the Chunk Processing API](../convert/chunk-processing-api.md#writing).
