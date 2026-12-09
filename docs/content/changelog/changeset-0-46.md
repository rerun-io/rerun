---
title: "0.46"
order: 910
---

## New features

### Python: `ViewerClient` is now `rerun.Viewer` and no longer marked experimental

The Python API for [controlling a running Viewer](../visualize/extend.md#drive-a-running-viewer-from-python) is no longer experimental.
Replace `rerun.experimental.ViewerClient` with `rerun.Viewer`, the methods are unchanged.
The old name still refers to the same class, but accessing it emits a `DeprecationWarning` and it will be removed in a future release.

### Read component values for a view

The web Viewer API can read an entity’s component values with a view’s blueprint defaults, at the cursor or at an explicit time, without moving the cursor.

```js
const view = viewer.viewContext(viewId);
const { components, awaitingData } = await view.latestAt("/lidar/points", ["Points3D:colors"]);
if (!awaitingData) console.log(components["Points3D:colors"]?.[0]);
```

See the [usage guide](../integrations/embed-web.md#reading-component-values-for-a-view) and the [runnable view color demo](https://github.com/rerun-io/rerun/tree/main/examples/js/viewer_control).

With a connected Viewer, the [Rerun MCP server](../agents/mcp.md) exposes the same query as `viewer_query_view_latest_at`.

This API works with external Viewer instrumentation today and will soon be available in [experimental web views](changeset-0-45.md#experimental-web-view) inside the Viewer!

### Choose which recording of an RRD to register

`DatasetEntry.register()` takes an optional `store` list, one item per URI, to choose which recording of each RRD is registered, instead of the first one.
Repeat a URI once per recording to register every recording of a file:

```python
from rerun.chunk import RrdReader

recordings = RrdReader("/data/recordings.rrd").recordings()
dataset.register(
    ["file:///data/recordings.rrd"] * len(recordings),
    store=recordings,
).wait()
```

It requires Rerun DB Local 0.45 or Rerun DB 0.21 or later.
See [How can I register a file that holds several recordings?](../manage/layers.md#how-can-i-register-a-file-that-holds-several-recordings) for the details, including which older SDKs and Viewers can still read the dataset.

### Read-only storage for Rerun DB Local

Use `--read-only-storage ALIAS=PATH`, or `rr.server.Server(read_only_storage={…})`, for existing directories the server reads from but never writes to.
Storage directories must be distinct and cannot contain one another, including the default directory.
See the [CLI manual](../reference/cli.md#rerun-server) for the full list of `rerun server` arguments.

### Resume the dataloader mid-epoch

`RerunDataLoader` is a new `DataLoader` for `RerunIterableDataset` and `RerunMapDataset` that supports `state_dict()` and `load_state_dict()`, so an interrupted training run can [resume mid-epoch](../train/dataloader.md#resume-an-interrupted-epoch).
Like the rest of `rerun.experimental.dataloader`, it is experimental and may change.
`set_epoch()` now also reaches `DataLoader` workers that are already running, e.g. with `persistent_workers=True`.

### Decode dataloader video with TorchCodec

`VideoFrameDecoder(backend="torchcodec")` decodes `VideoStream` samples with [TorchCodec](https://meta-pytorch.org/torchcodec/) instead of PyAV, and with `device="cuda"` on the GPU's NVDEC decoder, which pays off for large frames and costly codecs such as AV1 and HEVC.
It needs `torchcodec` and FFmpeg's shared libraries, and its `yuv420p` output supports only 8-bit 4:2:0 video.
Like the rest of the [dataloader](../train/dataloader.md), it is experimental and may change; see [choosing the right decoder](../train/dataloader.md#choosing-the-right-decoder) for when the GPU pays off.

## Other

- **Python 3.10 is supported again**: `rerun-sdk` supports Python 3.10 again, so it installs on Ubuntu 22.04 and ROS 2 Humble without a newer Python. The TorchCodec video backend of the experimental dataloader still needs Python 3.11, because TorchCodec 1.0 does. See the [supported Python versions table](https://ref.rerun.io/docs/python/main/common#supported-python-versions).
- **New logging tutorial**: The rewritten [logging tutorial](../log/tutorial.md) streams the robot arm from the Rerun homepage into the Viewer, plots its joints, and animates its URDF model, in Python, Rust, and C++.
- **Post-quantum TLS key exchange by default**: The Viewer, CLI and SDKs now offer the hybrid post-quantum key exchange `X25519MLKEM768` on every TLS connection, and fall back to `X25519` when the server does not support it. The TLS crypto library is now `aws-lc-rs` instead of `ring`, so building Rerun from source needs a C compiler. Rust applications that install their own `rustls` crypto provider keep it; applications that relied on `ring` being picked automatically must now install a provider at startup.
- **Partial blueprint edits with `Viewer.set_blueprint`**: `rerun.Viewer.set_blueprint` takes `mode="partial"`, which writes only the fields it is given and leaves the rest of the blueprint as it is. The default, `mode="full"`, still replaces the whole blueprint. See [Drive a running Viewer from Python](../visualize/extend.md#drive-a-running-viewer-from-python).
- **`rerun.Viewer.spawn` passes extra arguments to the Viewer**: `rerun.Viewer.spawn` takes `extra_args`, a list of command-line arguments for the Viewer it starts, for example `["--window-size", "1200x800"]` for headless screenshots.
- **Dataloader decodes images on several threads**: The experimental dataloader's `ImageDecoder` now decodes the images of a fetch block concurrently. By default each `DataLoader` worker uses an equal share of the available CPUs, up to 8 threads; pass `ImageDecoder(thread_count=…)` to choose the number of threads, or `thread_count=1` to decode on the calling thread as before. Images are decoded with [TorchCodec](https://github.com/meta-pytorch/torchcodec), which the `dataloader` extra now requires: upgrade with `pip install --upgrade 'rerun-sdk[dataloader]'`. Images that carry an EXIF orientation are now rotated accordingly, and palette PNGs decode to RGB. See the [dataloader guide](../train/dataloader.md).
- **Looser Python dependency requirements**: `rerun-sdk` now requires psutil 5.9 or newer (instead of 7.0 or newer). The `catalog` and `all` extras accept any DataFusion 54 release (instead of only 54.0.0).

## Breaking changes

### `oss_server` feature renamed to `db_local`, and the token is now `RERUN_DB_TOKEN`

The `oss_server` Cargo feature of the `rerun` and `rerun-cli` crates is now called `db_local`.

Set your Rerun DB token in `RERUN_DB_TOKEN`.
The old name `REDAP_TOKEN` still works when `RERUN_DB_TOKEN` is unset.

### Python: removed the deprecated `rerun.experimental` chunk API aliases

The chunk API and readers moved out of `rerun.experimental` in 0.38, and the deprecated aliases are now gone.
Import them from `rerun.chunk` instead, and use `rerun.send_chunks` instead of `rerun.experimental.send_chunks`.

```python
# Before
from rerun.experimental import Chunk, RrdReader

# After
from rerun.chunk import Chunk, RrdReader
```

### `Curation.from_source(spans=…)` and `SpanTable.to_curation_arrow()` removed

`Curation.from_source()` no longer takes `spans`, and `SpanTable.to_curation_arrow()` is removed; narrow the curation instead.
The experimental `Curation` has `filter_spans()` and `exclude_spans()` methods that keep or remove time spans, such as rows of a filtered `SpanTable.reader()`, so selections from several span tables combine into one training manifest.

Before:

```python
chosen = annotations.reader().filter(col("state") == "grasp")
coordinates = annotations.to_curation_arrow(chosen.to_arrow_table(), index="time")
curation = Curation.from_source(view, index="time", spans=coordinates)
curation = Curation.from_source(view, index="time", spans=other_curation)
```

After:

```python
chosen = annotations.reader().filter(col("state") == "grasp")
curation = Curation.from_source(view.filter_segments(chosen), index="time").filter_spans(chosen)
curation = Curation.from_source(view, index="time").filter_spans(other_curation)
```

Narrowing the view to the spans' segments first keeps `from_source` from reading the range of every other segment.

Wrap previously exported coordinates with `Curation.from_arrow(dataset, coordinates)` before passing them.
Overlapping and adjacent intervals are now merged, so `num_spans()` and the exported rows can differ from curations built with `spans`.
See [Select spans for training](../train/spans.md#select-spans-for-training).

### `DataloaderMetrics` renamed to `DataLoaderMetrics`

`rerun.experimental.dataloader.DataloaderMetrics` is now `DataLoaderMetrics`, matching PyTorch's `DataLoader`.

---

Looking for an older release? See the [migration guides for 0.33 and earlier](../reference/migration.md).
