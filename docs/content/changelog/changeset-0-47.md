---
title: "0.47"
order: 900
---

## New features

### Build interactive web views with WebViewerClient

You can now show a dashboard or an HTML report alongside your recording in both the native and web Viewers without a custom build.
Add a [`WebView`](https://ref.rerun.io/docs/python/stable/blueprint_views#rerun.blueprint.views.WebView) to your blueprint and give it a URL or [embed HTML directly](https://github.com/rerun-io/rerun/blob/main/docs/snippets/all/views/web.py).

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/1200w.png">
  <img src="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/full.png" alt="An xkcd comic displayed in a custom web view in Rerun">
</picture>

The new [`WebViewerClient`](../agents/mcp.md#viewer-tools) JavaScript API lets you read recording data and control the Viewer from embedded HTML.
For example, you can build a chart that moves the time cursor when you click a point.
The chart can also follow the time cursor or selection without polling.
Use `const unsubscribe = client.on("time_update", callback)` to follow playback, or `client.once("time_update", callback)` for just the next update.
Call `unsubscribe()` or `client.off("time_update", callback)` to remove the listener.

In the agent panel, you can ask the agent to build a custom visualization for your recording.

The new [custom web view example](https://github.com/rerun-io/rerun/tree/main/examples/python/web_view_latest_at) subscribes to `time_update` events and calls `client.view.latestAt(…)` to show nearby objects on a radar as you scrub through a nuScenes recording.
By listening for `selection_change` events it even highlights objects you select in other views!

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/0ead8006e3375a251a54a58f1d39960d667176c5_custom-view.mp4" type="video/mp4" />
</video>

The Viewer asks you to trust the blueprint before loading its pages. Note that currently only embedded HTML can access the API.

Web views are experimental and may change.
On macOS and Windows, the native Viewer shows pages with the system's webview (`WKWebView`, `WebView2`).
On Linux, it offers to download Chromium (CEF) if needed and runs it without Chromium’s sandbox.
Only load pages you trust.

### Table view layout

A table blueprint can now visualize tables using [views](../reference/types/views.md).
The table's columns can for example be used as positions and colors of points.

<picture>
  <img src="https://static.rerun.io/table_view_layout_segments/9a825eac292f8b695151bd312da6f5d36c614ae1/full.png" alt="Segment table of a dataset with 130 703 segments, shown as one point per segment in a 2D view">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/table_view_layout_segments/9a825eac292f8b695151bd312da6f5d36c614ae1/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/table_view_layout_segments/9a825eac292f8b695151bd312da6f5d36c614ae1/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/table_view_layout_segments/9a825eac292f8b695151bd312da6f5d36c614ae1/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/table_view_layout_segments/9a825eac292f8b695151bd312da6f5d36c614ae1/1200w.png">
</picture>

See [Showing rows in a view](../visualize/browse-datasets.md#showing-rows-in-a-view).

### Stretch the 2D view

The [2D view](../reference/types/views/spatial2d_view.md) can now stretch its visual bounds over the whole view with `visual_bounds=rrb.VisualBounds2D(fit="stretch")`, scaling X and Y independently.

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/e5bebd4cb075c29dd2a1f39d1a2bf3fa46dfd92e_stretch_2d_view.mp4" type="video/mp4" />
</video>

### DirectX 12 is the default graphics backend on Windows

The native Viewer now renders with DirectX 12 on Windows, instead of Vulkan.
It now also runs on Windows virtual machines that only have a DirectX 12 driver.
Vulkan and OpenGL remain as fallbacks when DirectX 12 is not available.

If you see graphics problems on Windows, you can switch back to Vulkan:

```powershell
rerun --renderer=vulkan
```

or, also for a Viewer spawned from the SDK, set the `WGPU_BACKEND` environment variable:

```powershell
$env:WGPU_BACKEND = "vulkan"
```

See [Graphics issues](../getting-started/install-rerun.md#graphics-issues) for details.

### Let your coding agent control a web Viewer

`rerun mcp` has a new tool, `viewer_open_web`, which gives you a link to the web Viewer.
Open it in a browser on the same machine, and the agent controls that web Viewer, like it controls a native Viewer.
This is experimental and may change.
See [MCP server](../agents/mcp.md).

### The dataloader says what it skipped

`dataset.metrics.issues()` now lists [everything a dataset recovered from](../train/dataloader.md#measure-pipeline-performance), by reason and field, such as the samples it skipped because a field had no value.

`RerunIterableDataset` now reports a skipped sample through the `rerun.experimental.dataloader` logger instead of `warnings.warn`.
The first skip for each field names the segment and index value, and later ones are logged at the 10th, 100th, and so on.
A warning filter such as `-W error::RuntimeWarning` therefore no longer fails a run that skips a sample; pass `max_consecutive_skipped_samples=0` to raise on the first skipped sample.

Exceeding `max_consecutive_skipped_samples` now raises `TooManySkippedSamplesError`, a `DataLoaderError`: the base class of the errors a dataset raises when it gives up on its own.
Other failures, such as a rejected token, still propagate as the error they are.
Like the rest of `rerun.experimental.dataloader`, this is experimental and may change.

## Other

- **2D views fit all content and labels by default**: Without a pinhole at the origin, the default bounds of 2D views now fit all 2D content, including outliers and labels.
- **Asterisk on edited recording blueprints**: The blueprint dropdown shows an asterisk on a recording blueprint with local changes, and **Revert changes** is disabled while a dataset recording blueprint has no changes. See [Select a recording blueprint for a dataset](../visualize/inspect-recordings.md#select-a-recording-blueprint-for-a-dataset).
- **Choose which recording of a file a dataset write uploads**: `DatasetEntry.write_segments()`, `write_blueprint()`, `write_asset()`, and `Segment.write_layer()` take a `store` argument to choose which recording of a file to upload, instead of the first one. See [Files that hold several recordings](../manage/write-data.md#files-that-hold-several-recordings).
- **Index into fixed-size lists in lens selectors**: [Lens selectors](../convert/lenses.md#selectors) now accept `[N]` on fixed-size lists, for example `.position[0]`. An index past the fixed length emits an error.
- **Latest-at fill no longer brings back cleared data**: A dataframe query with `fill_latest_at=True` ignored a `Clear` logged on an entity, and showed the value from before the `Clear` again on every later row. This affected `dataset.reader()` and `ChunkStore.reader()`. Those cells are now null until a new value is logged, which is also what the viewer shows.
- **`python -m rerun_cli` returns the CLI's exit code**: `python -m rerun_cli` exited 0 even when the CLI failed, so a script could not tell a failed `rrd verify` or `rrd merge` from a successful one. It now exits with the CLI's own exit code, like the `rerun` binary and `python -m rerun` already do.

## Breaking changes

### Servers listen on 127.0.0.1 by default

Rerun servers now listen on `127.0.0.1` instead of `0.0.0.0` by default, so only the same machine can connect to them.
This applies to the Viewer, `rerun --serve-relay`, `rerun --serve-web`, `rerun server`, `--serve` and `--bind` in the Rust examples, and these SDK functions:
- Python: `rr.serve_relay`, `rr.serve_web_viewer`, `rr.start_web_viewer_server`, `rr.RelayServerSink`, and `rr.server.Server`.
- Rust: `serve_relay` and `WebViewerConfig`.
- C++: `serve_relay` and `RelayServerSink`.

SSH tunnels still work.
These connections now need the server to listen on `0.0.0.0`:
- From other machines.
- From the host into a container, through published ports.
- From a container, WSL2, or a VM to a Viewer on the host.

```sh
# Before
rerun --serve-web
rerun server

# After
rerun --serve-web --bind 0.0.0.0
rerun server --host 0.0.0.0
```

```python
# Before
rr.serve_grpc()
rr.serve_web_viewer()
rr.server.Server()

# After
rr.serve_relay(bind_ip="0.0.0.0")
rr.serve_web_viewer(bind_ip="0.0.0.0")
rr.server.Server(host="0.0.0.0")
```

In Rust, pass `"0.0.0.0"` as the `bind_ip` of `serve_relay_opts` or `WebViewerConfig`.
In C++, pass `"0.0.0.0"` as the `bind_ip` of `RecordingStream::serve_relay` or `RelayServerSink`.

See [Remote viewing](../log/remote-viewing.md) for details.

### The message proxy is now the Rerun Relay

The server that buffers log data from SDKs and relays it to Viewers is now called the Rerun Relay.

- gRPC: `MessageProxyService` is now `MessageRelayService`.
  Servers serve both names, and the SDKs and the Viewer still call `MessageProxyService`, so that they work with older servers.
  A gRPC client of your own keeps working, but should switch to `MessageRelayService`.
- URLs: `rerun+http://…/proxy` is now `rerun+http://…/relay`.
  `serve_relay()` and the URLs that the SDKs and the CLI print now end in `/relay`, so code that looks for `/proxy` in them must change.
  `/proxy` still works, so old links and scripts keep working.
  Viewers older than 0.47 cannot open `/relay` URLs: change `/relay` to `/proxy`, or give the port to `rerun --connect`.
- CLI: `rerun --serve-grpc` is now `rerun --serve-relay`.
  `--serve-grpc` still works, but logs a deprecation warning.
- SDKs: `serve_grpc()` is now `serve_relay()` in Python, Rust, and C++, and `GrpcServerSink` is now `RelayServerSink`.
  In Rust, `serve_grpc_opts` is now `serve_relay_opts`, and the `grpc_server` module is now `relay_server`, with `RelayServerSink` and `RelayServerSinkError`.
  The old names still work, but using them gives a deprecation warning.
  These have no deprecated alias: `RecordingStreamError::GrpcServerSink` is now `RecordingStreamError::RelayServerSink`, and `rerun.sinks.GrpcServerSink` is gone (use `rerun.RelayServerSink`).
- Rust: the crates `re_grpc_server` and `re_grpc_client` are now `re_relay_server` and `re_relay_client`, and `MessageProxy` and `MessageProxyHandle` are now `MessageRelay` and `MessageRelayHandle`.
  In `re_uri`, `ProxyUri` is now `RelayUri`, `DEFAULT_PROXY_PORT` is now `DEFAULT_RELAY_PORT`, and `RedapUri::Proxy` is now `RedapUri::Relay`.
  In `re_sdk`, `RecordingStreamError::NotAProxyEndpoint` is now `NotARelayEndpoint`.
  `rerun::external::re_grpc_server`, `rerun::external::re_grpc_client`, `ProxyUri`, and `DEFAULT_PROXY_PORT` still work.
  Using `ProxyUri` or `DEFAULT_PROXY_PORT`, or importing one of the old crate modules, gives a deprecation warning.
  A direct dependency on `re_grpc_server` or `re_grpc_client` needs the new crate name:

```toml
# Before
re_grpc_server = "0.46"

# After
re_relay_server = "0.47"
```

```rust
// Before
use rerun::external::re_grpc_server;

// After
use rerun::external::re_relay_server;
```

In the SDKs, rename `serve_grpc` to `serve_relay`:

```python
# Before
rr.serve_grpc()

# After
rr.serve_relay()
```

### Python `bool` parameters are keyword-only

The `bool` parameters of these Python functions can no longer be passed by position.
Parameters that come after them are keyword-only too.
This stops a value from landing in a `bool` parameter by mistake, as in `rr.AnyValues("some_name")`.

- `rr.AnyValues` and `rr.AnyValues.columns`: `drop_untyped_nones`.
- `rr.DynamicArchetype` and `rr.DynamicArchetype.columns`: `drop_untyped_nones` and `components`.
- `rr.AnyBatchValue.column`: `drop_untyped_nones`.
- `rr.encodings.TensorData.numpy`: `force`.
- Every component and encoding batch, such as `rr.components.ColorBatch`: `strict`.
- `rr.urdf.UrdfJoint.compute_transform` and `rr.mjcf.MjcfJoint.compute_transform`: `clamp`.
- `rr.catalog.DatasetEntry.do_maintenance`: all parameters.
- `rr.notebook.Viewer.display`: `block_until_ready`.
- `rr.utilities.datafusion.collect_to_string_list`: `remove_nulls`.

A positional argument in one of these places now raises `TypeError`, also when strict mode is off.

```python
# Before
rr.DynamicArchetype("my_archetype", True, {"confidence": 0.5})
dataset.do_maintenance(True)

# After
rr.DynamicArchetype("my_archetype", drop_untyped_nones=True, components={"confidence": 0.5})
dataset.do_maintenance(optimize_indexes=True)
```

### A cleared cell is now null in dataframe queries

A [`Clear`](../reference/types/archetypes/clear.md) logged on a timeline now shows as null in dataframe queries, on the row at which it was logged.
This affects `dataset.reader()`, the dataframe view, and every other dataframe query.

Before, that one row showed an empty list, and every later row showed null.
Now a cleared cell is always null, and an empty list only means that an empty batch was logged.
The row of the `Clear` is still in the output.

This only changes the `Clear` archetype.
A component that was cleared by logging an empty batch to it, for example with `rr.Points2D.cleared()`, still shows as an empty list.

For example:

```python
rr.set_time("frame", sequence=1)
rr.log("points", rr.Points2D([[1, 1]]))
rr.set_time("frame", sequence=2)
rr.log("points", rr.Clear())
rr.set_time("frame", sequence=3)
rr.log("other", rr.Scalars(1.0))
```

```
# before
frame  /other:Scalars:scalars  /points:Points2D:positions
1      null                    [[1.0, 1.0]]
2      null                    []
3      [1.0]                   null

# after
frame  /other:Scalars:scalars  /points:Points2D:positions
1      null                    [[1.0, 1.0]]
2      null                    null
3      [1.0]                   null
```

Two things to check in code that reads cleared data:

- A filter that keeps the rows where a column is not null no longer returns the row of the `Clear`.
- A forward fill done after the query, such as pandas `ffill`, used to stop at the empty list.
  It now carries the old value past the `Clear`.
  Query with `fill_latest_at=True` instead, which stops at a `Clear`.

To tell a cleared cell from one where nothing was logged, query with `include_tombstone_columns=True`.
Without `fill_latest_at`, the `Clear:is_recursive` column of an entity has a value only on the rows at which a `Clear` was logged on that entity.

### `rerun rrd migrate` rewrites recursive clears

Recursive clears were deprecated in 0.45, and this release adds the tool that converts existing recordings.
The only change in this release is that `rerun rrd migrate` rewrites recursive clears by default.
Two things will change in future releases:

- The SDKs stop offering recursive clears: `rr.Clear(recursive=True)`, `rr.Clear.recursive()`, `Clear::recursive()` and `Clear::RECURSIVE` are removed, and logging a recursive `Clear` is an error.
- After that, the Viewer and dataframe queries treat a recursive `Clear` as a flat one.
  From then on, a recording that still holds recursive clears shows the data of the descendants again.

To prepare, change the code that logs recursive clears, and convert the recordings you want to keep.

#### Code that logs a recursive clear

Log a flat [`Clear`](../reference/types/archetypes/clear.md) on every entity that you logged data to.
No API does this in one call, because the SDK does not know which entities exist below a path.

```python
# before
rr.log("tracked", rr.Clear(recursive=True))

# after
for path in ["tracked", "tracked/box", "tracked/center"]:
    rr.log(path, rr.Clear())
```

In Rust the flat clear is `rerun::Clear::flat()`, and in C++ it is `rerun::Clear::FLAT`.

Not every way to log a recursive clear warns.
Python `rr.Clear.from_fields(is_recursive=True)` and `rr.Clear.columns(is_recursive=…)`, Rust `Clear::new(true)`, C++ `Clear(true)`, and `with_is_recursive(true)` in Rust and C++ log one without a warning, so search your code for these too.

If the set of entities changes over time, keep track of the paths you logged to, and clear the ones that are gone.
The [face tracking example](https://github.com/rerun-io/rerun/tree/main/examples/python/face_tracking) does this for the faces it detects.

#### Recordings in `.rrd` files

`rerun rrd migrate` now rewrites recursive clears as flat ones:

```sh
rerun rrd migrate recording.rrd
```

This keeps the old file as `recording.backup.rrd`.
Each recursive `Clear` becomes a flat `Clear` on its entity, plus a flat `Clear` at the same time on every descendant that has data in that file.
Files that an earlier version already migrated are rewritten too.
If `recording.backup.rrd` already exists, the file is rewritten in place and no new backup is made, so copy it first if you want to keep its recursive clears.
Pass `--keep-recursive-clears` to leave them as they are.

The command takes any number of files, and reads each one as a stream.
Its memory use grows with the number of entities and clears, not with the size of the data.

The Viewer shows the same data before and after, with two exceptions:

- A recursive `Clear` followed by a later flat `Clear` on the same entity used to [stop applying to the descendants](https://github.com/rerun-io/rerun/issues/7631).
  After the rewrite it keeps applying, and `rerun rrd migrate` prints a warning for each file where this happens.
- A recursive `Clear` on `/` no longer clears the recording properties.

See the [CLI reference](../reference/cli.md#rerun-rrd-migrate).

#### Recordings registered to a dataset

You don't need the original `.rrd` files for these.
Instead, add a [layer](../manage/layers.md) to each segment that holds the flat clears that `rerun rrd migrate` would add.
The recursive clears stay where they are, and nothing else is uploaded again.

snippet: migration/recursive_clears_layer[flat_clears_layer]

The script only downloads the chunks that hold a `Clear`.
Each added `Clear` keeps the row ID and index values of the recursive `Clear` it comes from, so data logged at the same time as the recursive `Clear` is cleared or kept exactly as before.
It looks at the entities of every layer of the segment, so it also clears descendants whose data is in another layer than the recursive `Clear`.
Running it again replaces the `flat_clears` layer.
If you add a layer with new entities later, run the script again.

The same two exceptions as for `rerun rrd migrate` apply.

If you have the `.rrd` files, you can instead convert them as above and register them again in place of the old ones:

```python
dataset.register(uri, on_duplicate=rr.catalog.OnDuplicateSegmentLayer.REPLACE)
```

Pass `layer_name` as well if the recording was not registered to the default layer.
This uploads the whole recording again, and the rewrite only looks at one file.
If a segment has several layers, a recursive `Clear` in one layer is not expanded to the descendants whose data is in another layer.
Once the converted file is registered, those descendants show their data again, unless you log a flat `Clear` on each of them.

Dataset queries do not apply recursive clears reliably today.
A recursive `Clear` on an ancestor only applies when that ancestor is part of the queried contents, and `fill_latest_at=True` can carry a value past it.
Converted recordings, and segments with the `flat_clears` layer, do not have these problems.

### `TensorViewFit` is replaced

The blueprint archetype `TensorViewFit` and the component `ViewFit` are removed.
The `VisualBounds2D` of the [tensor](../reference/types/views/tensor_view.md) and 2D views now has a `fit` field.
The tensor view always starts out showing the whole slice.

| Before | After |
|---|---|
| `view_fit="fill"` | `visual_bounds=rrb.VisualBounds2D(fit="stretch")` |
| `view_fit="fillkeepaspectratio"` | the default |
| `view_fit="original"` | no replacement |

Before:

```python
rrb.TensorView(view_fit="fill")
```

After:

```python
rrb.TensorView(visual_bounds=rrb.VisualBounds2D(fit="stretch"))
```

### Storage locations report separate defaults for files and tables

[`CatalogClient.get_storage_locations()`](../manage/storage-locations.md) now returns a default for files (such as recordings) and a default for tables.
In Python, `StorageLocations.default_alias` still works, but emits a `DeprecationWarning` and will be removed in a future release:

```python
locations = client.get_storage_locations()

# Before
locations.default_alias

# After
locations.file_default_alias
locations.table_default_alias
```

In Rust, the `default_alias` field of `re_catalog_client::StorageLocations` is replaced by `file_default_alias` and `table_default_alias`.

### 64-bit integers in viewer-control JSON are decimal strings

Viewer-control JSON responses, including MCP tool results, now return protobuf 64-bit integers as decimal strings: for example, `"sequence": "7"` instead of `"sequence": 7`.
Parse these fields with an exact integer type such as JavaScript's `BigInt` before doing arithmetic.
The JavaScript web viewer accepts a safe integer `number`, a `bigint`, or a decimal string for timeline times and log cursors, and still returns `bigint` values for these fields.
Typed Python viewer APIs still return `int` values.
Raw viewer-control JSON requests, including [MCP tool calls](../agents/mcp.md), still accept numbers as well as decimal strings.

### C++ timestamps only take `std::chrono::system_clock`

`RecordingStream::set_time_timestamp` and `TimeColumn::from_time_points` now only take time points of `std::chrono::system_clock`, at any precision, such as `std::chrono::sys_seconds`.
They used to take a time point of any clock (at that clock's default precision), but only `system_clock` counts from the Unix epoch, so a `steady_clock` time point showed up as a date in 1970.
Passing another clock is now a compile error.
This includes `std::chrono::high_resolution_clock` with libc++ and MSVC, where it is an alias of `steady_clock`.

Before:

```cpp
rec.set_time_timestamp("time", std::chrono::steady_clock::now());
```

After, log the time since a start point as a duration:

```cpp
const auto start = std::chrono::steady_clock::now();
// …
rec.set_time_duration("time", std::chrono::steady_clock::now() - start);
```

This makes `time` a duration timeline instead of a timestamp timeline.
If your own clock counts from the Unix epoch, pass its time with `set_time_timestamp_nanos_since_epoch`.

### Custom Rust viewers serve `ViewerControlService` themselves

`re_relay_server::spawn_with_recv` no longer serves `ViewerControlService`, so `rerun mcp` and `rr.Viewer` cannot drive a custom Rust viewer that only calls it.
The service now lives in `re_viewer` as `ViewerControlHandler`.
`spawn_with_recv_and_services` is now `spawn_with_services`: it takes the sender of the viewer's log channel, and returns only the server handle.

To keep viewer control in a custom viewer:

```rust
let listener = re_relay_server::ServerListener::bind(addr, re_relay_server::IfPortInUse::Fail)?;
let (log_tx, log_rx) = re_log_channel::log_channel(listener.log_source());

let mut loopback_services = re_relay_server::LoopbackServices::default();
loopback_services.add_service(re_viewer::ViewerControlHandler::grpc_service(log_tx.clone()));

let _server_handle = re_relay_server::spawn_with_services(
    listener,
    Default::default(),
    re_relay_server::shutdown::never(),
    loopback_services,
    log_tx,
);
// Give `log_rx` to the viewer, as before.
```

### Rust viewer event callbacks borrow events

For `StartupOptions::on_event`, replace `Rc::new(|event: ViewerEvent| …)` with `Arc::new(|event: &ViewerEvent| …)`.
The callback must implement `Send + Sync`.

---

Looking for an older release? See the [migration guides for 0.33 and earlier](../reference/migration.md).
