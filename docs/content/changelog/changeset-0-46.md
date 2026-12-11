---
title: "0.46"
order: 910
---

## New features

### Sharper viewer icons

Redesigned icons give the viewer a more consistent look and appear much crisper on standard-DPI screens.

Example:

![View picker before and after: Graph and Transforms now have distinct icons, and Audio’s speaker has become a waveform.](https://static.rerun.io/viewer-view-icons/f7ceedd62a1125ca71ba8c9cbfa440ab5a3c7cf3/full.png)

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
Pass `optimize=False` to upload the file unchanged.

Writes need Rerun DB 0.20 or Rerun DB Local 0.45 or later.
Choosing a `storage_location` needs Rerun DB 0.21, and passing `segment_id` for a file needs Rerun DB 0.21 or Rerun DB Local 0.44.

See [Write data to a dataset](../manage/write-data.md) and [the Chunk Processing API](../convert/chunk-processing-api.md#writing).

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

### Transforms for multi-DOF joints of MJCF and URDF models

In the Python SDK, `MjcfJoint` and `UrdfJoint` can now compute transforms for joints with several degrees of freedom: MJCF `ball` and `free` joints, and URDF `floating`, `planar` and `spherical` joints.
`compute_transform()` takes the joint's values as a sequence, and `compute_transform_columns()` as an array with one row per time step.
MJCF joints take their slice of MuJoCo's `qpos` as it is.
See [Ball and free joints](../convert/mjcf.md#ball-and-free-joints) and [Floating, planar and spherical joints](../convert/urdf.md#floating-planar-and-spherical-joints).

**Breaking:** passing a single value to one of these joints in `compute_transform()` or `compute_transform_columns()` now raises `ValueError` instead of `NotImplementedError`.
If you caught `NotImplementedError` to skip these joints, pass the joint's values instead:

```python
# Before
try:
    rec.log("transforms", joint.compute_transform(data.joint(joint.name).qpos[0]))
except NotImplementedError:
    pass  # ball or free joint

# After
rec.log("transforms", joint.compute_transform(data.joint(joint.name).qpos))
```

Joints with a single degree of freedom are unaffected.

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
- **Native AV1 decoding on Linux ARM64**: The native viewer on Linux ARM64 now includes the [AV1 software decoder](../log/media.md#av1).
- **Web view asks before loading pages**: Web views no longer load a page until you trust their blueprint. Trust lasts until the Viewer restarts, and is asked for again whenever a different blueprint becomes active. Like the rest of the [web view](changeset-0-45.md#experimental-web-view), it is experimental and may change.
- **Looser Python dependency requirements**: `rerun-sdk` now requires psutil 5.9 or newer (instead of 7.0 or newer). The `catalog` and `all` extras accept any DataFusion 54 release (instead of only 54.0.0).
- **Writes land under `__files__` in the storage location (0.46.1)**: `write_segments()`, `write_asset()`, and `write_blueprint()` now store uploaded files under `__files__/` in the storage location, so `storage_prefix="robot-01"` writes to `__files__/robot-01/<id>.rrd`. Data you stage with `client.stage()` keeps the exact key you pass. See [Storage locations](../manage/storage-locations.md#choose-where-to-write).

## Breaking changes

### A busy gRPC port is an error, except in Python where Rerun picks a free port

Before, when the gRPC port (9876 by default) was already in use, `serve_grpc` only logged an error, and all logged data was lost.
Now `serve_grpc` returns an error in Rust and C++, and so does `set_sinks` with a `GrpcServerSink` in Python and C++.

In Python, `rr.serve_grpc()` and `rr.serve_web_viewer()` without a port use a free port instead of 9876 and 9090, and log a warning.
With an explicit port, a busy port raises a `RuntimeError`.
Connect to the URI that `rr.serve_grpc()` returns, not to a fixed port:

```python
# Before
rr.serve_grpc()
rr.serve_web_viewer(connect_to="rerun+http://localhost:9876/proxy")

# After
server_uri = rr.serve_grpc()
rr.serve_web_viewer(connect_to=server_uri)
```

In Rust, the new `rerun::IfPortInUse` sets what a server does if its port is busy:

```rust
// Before
let sink = GrpcServerSink::new("0.0.0.0", 9876, ServerOptions::default())?;

// After
let sink = GrpcServerSink::new(
    "0.0.0.0",
    9876,
    IfPortInUse::Fail, // or `IfPortInUse::UseFreePort`
    ServerOptions::default(),
)?;
let uri = sink.uri(); // Has the port that the server listens on.
```

Other changes in Rust:

* `GrpcServerSink::new` returns a `GrpcServerSinkError`.
* `RecordingStreamError::InvalidAddress` is replaced by `RecordingStreamError::GrpcServerSink`, and `WebViewerSinkError::InvalidAddress` by `WebViewerSinkError::GrpcServer`.
* `rerun::web_viewer::new_sink` returns an error if the gRPC port is busy.
* `WebViewerConfig` has a new field, `if_port_in_use`.
  Use `..Default::default()` when you build a `WebViewerConfig`.
* `WebViewerServer::with_archive`, `WebViewerServer::with_data`, and `re_grpc_server::ServerListener::bind` take an `IfPortInUse`.
* `WebViewerServerError::CreateServerFailed::address` is a `SocketAddr`.

### Static clears now apply in dataframe queries

A [`Clear`](../reference/types/archetypes/clear.md) logged as static now hides data in dataframe queries the same way it does in the viewer.
This affects `dataset.reader()`, the dataframe view, and every other dataframe query.

Before, a static `Clear` on an entity had no effect on the temporal data of that entity in a dataframe: the rows still showed their values.
Now that data is gone from the dataframe, and so are the static values logged before the `Clear`.
The cells are null, and the cleared data adds no rows: an index value that only the cleared entity logged at is no longer in the output.
Static data logged after the `Clear` still shows.

For example:

```python
rr.set_time("frame", sequence=1)
rr.log("points", rr.Points2D([[1, 1]]))
rr.log("boxes", rr.Boxes2D(sizes=[[2, 2]]))
rr.set_time("frame", sequence=2)
rr.log("points", rr.Points2D([[3, 3]]))
rr.log("points", rr.Clear(recursive=False), static=True)
```

```
# before
frame  /boxes:Boxes2D:half_sizes  /points:Points2D:positions
1      [[1.0, 1.0]]               [[1.0, 1.0]]
2      null                       [[3.0, 3.0]]

# after
frame  /boxes:Boxes2D:half_sizes  /points:Points2D:positions
1      [[1.0, 1.0]]               null
```

If you read data back from under a static `Clear`, log the `Clear` on a timeline instead, or stop logging it.

### `oss_server` feature and Rerun DB env vars renamed

The `oss_server` Cargo feature of the `rerun` and `rerun-cli` crates is now called `db_local`.

Set your Rerun DB token in `RERUN_DB_TOKEN`.
The old name `REDAP_TOKEN` still works when `RERUN_DB_TOKEN` is unset, but logs a deprecation warning.

The client env vars `RERUN_REDAP_CONNECTION_POOL_SIZE` and `RERUN_REDAP_LOCAL_CERT_PATH` are now called `RERUN_DB_CONNECTION_POOL_SIZE` and `RERUN_DB_LOCAL_CERT_PATH`, with no fallback to the old names.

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

### Deprecated `CatalogClient.register_table()` and the `url` argument of `create_table()`

In Python, `CatalogClient.register_table()` and the `url` argument of `CatalogClient.create_table()` still work, but now emit a `DeprecationWarning` and will be removed in a future release.
In Rust, `re_catalog_client::CatalogClient::register_table` is deprecated as well.
They have no replacement yet: if you depend on one of them, please reach out to us.

The experimental `SpanTable.create()` no longer takes a `url` argument:

```python
# Before
spans = SpanTable.create(dataset, "frame", url=table_url)

# After
spans = SpanTable.create(dataset, "frame")
```

### `DataloaderMetrics` renamed to `DataLoaderMetrics`

`rerun.experimental.dataloader.DataloaderMetrics` is now `DataLoaderMetrics`, matching PyTorch's `DataLoader`.

### Token verification returns verified claims

`re_auth::RedapProvider::verify` now returns `VerifiedClaims` instead of `Claims`.
If you previously matched on or serialized the returned `claims`, match on or serialize `&*claims` instead.
Token formats and verification rules are unchanged.

---

Looking for an older release? See the [migration guides for 0.33 and earlier](../reference/migration.md).
