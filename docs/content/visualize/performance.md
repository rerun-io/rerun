---
title: Performance and troubleshooting
order: 600
description: Diagnose latency, limit memory use, and find missing data
---

This page covers how to find what makes the Viewer slow, limit its memory use, and track down data that is not shown.

## Diagnose latency and performance

This section shows how to find the cause of slow frames and latency in the Viewer and during live streaming.

### Show performance metrics

Start by opening the settings (`Cmd`/`Ctrl` + `,`) and enabling "Show performance metrics".
This adds the following to the top bar of the Viewer:

* the RAM used by the Viewer
* the CPU time the Viewer spends per frame, in milliseconds
* the frame rate, in frames per second
* the end-to-end latency of any live data
* the round-trip time to any Rerun server you are browsing (missing from the screenshot below)

Hover any of them for details.
The numbers only tell you *that* something is slow, so the rest of this section is about finding out *why*.

<picture>
  <img src="https://static.rerun.io/performance_metrics/507ce97b0a0da3af0ffb0cd0b413380224bd8516/full.png" alt="performance metrics in the top bar">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/performance_metrics/507ce97b0a0da3af0ffb0cd0b413380224bd8516/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/performance_metrics/507ce97b0a0da3af0ffb0cd0b413380224bd8516/768w.png">
</picture>

### Built-in profiler

The native Viewer, the SDK, and the command-line tools are instrumented with [puffin](https://github.com/EmbarkStudios/puffin) scopes.

In the web viewer, use the browser's own flame graph instead.

#### Save a trace to a file

To capture a profile, open the command palette (`Cmd`/`Ctrl` + `K`) and pick "Capture profile trace…".
This records five frames and asks you where to save them as a `.puffin` file.
Attach that file to a bug report, or open it later with `puffin_viewer`.

#### Profile a running Viewer

To view the live flame graph of a running Rerun Viewer, first install the `puffin_viewer` tool:

```sh
cargo install puffin_viewer --locked
```

Next, pick "Open profiler" in the Rerun command palette, or press `Ctrl` + `Shift` + `P`.
To profile the Viewer's own startup, start it with `rerun --profile` instead.

In the puffin viewer, each frame of the Rerun Viewer is one bar in the top graph.
Click a slow frame to freeze it, then read the flame graph below.
Scopes named `[WAIT]` mean that the thread is blocked waiting for another thread, so the real work is somewhere else.

#### Profile the SDK instead

If the latency breakdown points at the SDK rather than the Viewer, profile your own process.
For Python, set `RERUN_PUFFIN=1` before importing `rerun`, and the SDK spawns a `puffin_viewer` for you.
For Rust, enable the `server` feature of `re_tracing` and call `re_tracing::Profiler::default().start()`.

### Memory

Slowness is often a memory problem in disguise.
The "Memory flamegraph", "Memory plot", and "Recordings" tabs of the developer panel (`Ctrl` + `Shift` + `M`) break down the Viewer's RAM use per recording and per subsystem.
Clicking the RAM number in the top bar takes you straight to the flame graph.
See [limiting memory use](#limit-the-viewers-memory-usage) for how to cap it.

### Latency indicator

Latency on live data can come from many sources.
To figure out the bottleneck in your application, open the _developer panel_ (via the command palette, or by hitting `Ctrl` + `Shift` + `M`) and pick the "Latency" tab.
You can also just click the latency indicator in the top bar, which is always shown when performance metrics are enabled, and otherwise appears on its own when the latency goes above one second.

<picture style="zoom: 0.5">
  <img src="https://static.rerun.io/latency_dev_panel_tab/ef6adb5c58e37a4df1938274e5fcca69bb7644ef/full.png" alt="the Latency tab of the dev panel">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/latency_dev_panel_tab/ef6adb5c58e37a4df1938274e5fcca69bb7644ef/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/latency_dev_panel_tab/ef6adb5c58e37a4df1938274e5fcca69bb7644ef/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/latency_dev_panel_tab/ef6adb5c58e37a4df1938274e5fcca69bb7644ef/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/latency_dev_panel_tab/ef6adb5c58e37a4df1938274e5fcca69bb7644ef/1200w.png">
</picture>

In the Latency tab, "Duration" is the time spent in each step, and "Since log call" is the total time since the SDK's `log` call.
Both are rolling averages over the last second of incoming data.
Find the step with the longest duration:

| Step | Ends when | How to improve |
| ---- | --------- | -------------- |
| `batch creation` | The SDK batcher closes the chunk containing your data. | Lower the [flush thresholds](../log/logging-controls.md#micro-batching), especially `RERUN_FLUSH_TICK_SECS`. |
| `gRPC sink` | The chunk reaches the SDK's gRPC sink. | Increase the [batch size](../log/logging-controls.md#micro-batching) to send fewer chunks. |
| `encode and transmit` | The SDK hands the Arrow IPC bytes to the network. | Send larger batches to reduce per-chunk overhead. |
| `receive and decode` | The Viewer finishes decoding the received bytes. | Send less data, for example by compressing images. |
| `ingest into viewer` | The chunk enters the Viewer's chunk store. | Hide all views to check whether rendering slows down ingestion. |

#### Caveats

* Only live data has a latency.
* The measurement is clock-based.
  If the SDK and the Viewer run on different machines, any clock skew between them is added to the total.
  Steps that appear to happen before the `log` call are dropped, so a skewed clock also makes rows go missing from the breakdown.
* The last step is bounded by the frame rate of the Viewer.
  The Viewer ingests data as part of its update loop, so a Viewer running at 10 FPS adds up to 100 ms of latency, no matter how fast your network is.

### The Viewer can't keep up with my data

The Viewer spends up to about 10 ms per frame ingesting data, so it ingests less per second when its frame rate drops.
If the [SDK queue fills up](../log/logging-controls.md#backpressure), `log` calls block until there is room.

Check the [frame rate](#show-performance-metrics) and use the [latency breakdown](#latency-indicator) to find the slow step.

* **If logging or transmission is slow:** [Send many time points in one call](../log/send-data.md#send-entire-columns-at-once) to reduce logging overhead, or [compress images](../log/media.md#logging-many-images-efficiently) to send fewer bytes.
* **If the frame rate is low:** Hide views one at a time and watch the frame rate, starting with large point clouds or plots with many series.
  In the slow view, hide entities or series you don't need, or close the view.
  If you build the Viewer from source, use a release build rather than a debug build.
* **If you log thousands of entities:** Each entity adds storage, query, and UI overhead.
  Use a stable entity path per object or sensor and log timestamps on a [timeline](../data-model/timelines.md) instead of creating an entity per message.

### Why does the Viewer use CPU when idle?

The Viewer only redraws when something changes.
Enable "Show performance metrics" (see [above](#show-performance-metrics)) and look at the frame rate while you don't touch the Viewer.
If it keeps redrawing, the most common causes are:

* Data is streaming in.
  Every incoming message wakes the Viewer up, even if the new data is not visible.
* The time cursor is playing.
  Pause playback to stop redrawing.

To see what the Viewer is spending its time on, use the [built-in profiler](#built-in-profiler).

## Limit the viewer's memory usage

This section shows how to cap the Viewer's memory use, and how to open recordings that are larger than RAM.

### `--memory-limit`

The more data you log, the more RAM the Rerun Viewer uses.
When it reaches its memory limit, it drops data to stay under the limit.
The native Viewer defaults to 75% of system RAM.

The web Viewer defaults to about 2.3 GiB and can address at most 4 GiB because it runs as 32-bit WebAssembly.
However, it can still stream [larger recordings on demand](#can-i-open-recordings-that-are-larger-than-ram).

You can set the limit with the `--memory-limit` command-line argument, or the `memory_limit` argument of [`rr.spawn`](https://ref.rerun.io/docs/python/stable/common/initialization_functions/#rerun.spawn).
Both accept an absolute size such as `16GiB`, or a fraction of system RAM such as `50%`.

Alternatively, you can adjust the limit in the Viewer's settings.
This setting is remembered between sessions, but `--memory-limit` overrides it, and `rr.spawn` passes that flag (defaulting to `75%`) when it starts a new Viewer.
If [`rr.spawn` reuses a running Viewer](../log/sinks-and-modes.md#spawn), its limit does not change.

To find out what is using up the memory, see [Diagnose latency and performance](#diagnose-latency-and-performance).

### Why does memory keep growing?

If you serve `.rrd` files with [Rerun DB Local](../manage/rerun-db-local.md#the-catalog-is-in-memory), check which process is growing: the server reads indexed files on demand but loads files without a footer into its own memory in full.

If the Viewer itself uses more memory than you expect, or seems to ignore `--memory-limit`, check the following.

#### Static data is never dropped

Data logged with `static=True` is never garbage-collected.
Logging static data to the same entity again replaces the old value, but static data on many different entity paths (for example a new entity path for every frame) adds up without bound.
Log data that changes over time on a timeline instead.
See [static data](../data-model/chunks.md#static-data).

#### The latest value of each component is kept

For recordings that the Viewer cannot download again (for example data streamed live from the SDK), it always keeps the latest value of every component of every entity, so that the current state stays visible.
If you log many entities, or entities with large components, this floor can be bigger than your memory limit.

#### The gRPC server has its own buffer

The SDK sends data to a gRPC server that runs inside the Viewer process.
That server keeps a copy of the data for Viewers that connect later.
Its size is capped separately with `--server-memory-limit` (default `1GiB`), or the `server_memory_limit` argument of `rr.spawn` and `rr.serve_relay`.
This buffer also counts toward `--memory-limit` when you use the default limit.
With a lower `--memory-limit`, it counts only when the process uses more memory than the default limit.

### Can I open recordings that are larger than RAM?

Yes, as long as the Viewer can read the recording on demand.
The Viewer then keeps only part of the recording in memory, downloads the chunks it needs for the current time, and drops chunks it no longer needs.
This works when you:

* Open a local `.rrd` file with a [footer index](../convert/rrd-cli.md#compact-a-file) in the native or web Viewer.
  Local `.rrd` files are loaded through the Viewer's local Rerun DB instance by default (**Settings** → **Viewer catalog** → **Load files via Viewer catalog**).
* To browse a directory of large `.rrd` files, [serve it with Rerun DB Local](../manage/rerun-db-local.md#starting-the-server) and connect the Viewer.
* Open a recording from [Rerun DB](../rerun-db/overview.md).

It does **not** work for data that streams in live from the SDK, or for `.rrd` files when you have turned off **Load files via Viewer catalog**.
The Viewer loads that data fully into memory, and drops the oldest data when it reaches its memory limit.

## Some of my data is not shown

First, look for the entity in the streams panel at the bottom of the Viewer.
If the entity is missing:

* **Another recording:** Select the intended recording in the **Sources** panel.
  Processes that [share a recording](../log/shared-recordings.md) must use the same application ID and recording ID.
* **Another Viewer window:** If several native Viewers are open, check that the URL passed to [`connect_grpc`](../log/sinks-and-modes.md#connect_grpc) uses the intended Viewer's port.

If the entity is listed but its data is not visible:

* **Wrong timeline:** Select the [timeline](../data-model/timelines.md) you logged on, or try `log_time` if it was enabled.
* **Cursor too early:** Move the cursor to or past the entity's first sample so the Viewer can [show its latest value](../data-model/query-semantics.md#latest-at-queries).
* **Outside the time range:** Check the [visible time range](customize-views.md#visible-time-ranges) for both the view and the entity in the selection panel.
* **No view includes the entity:** Check the view's [entity path filter](customize-views.md#entity-path-filter) in the selection panel, or [add the entity to a view](inspect-recordings.md#change-the-layout).
* **Hidden entity:** Use the [eye icon in the blueprint panel](customize-views.md#hide-or-exclude-an-entity) to show it.
* **Missing labels:** If the shape is visible, check [label visibility](customize-views.md#why-are-my-labels-not-shown).

If you have the opposite problem and an old value stays visible, [log `Clear`](../log/updates-and-clears.md#clear-out-data-using-tombstones) at the time it should disappear.

### The view can't place it in space

In 2D and 3D views, an entity whose transform frame isn't connected to the view's origin can't be drawn.
The view shows an error for it in the selection panel.
See [Debug transform trees](../reference/types/views/transforms_view.md#debug-transform-trees).

Points that are too small to see, or 2D elements hidden behind others, are covered in [Rendering issues](../getting-started/install-rerun.md#rendering-issues).

### Some plot series are missing

When you plot a component that isn't logged as `Scalars` (see [Plot any scalar](../reference/types/views/time_series_view.md#plot-any-scalar)), a time series view shows at most 100 series per entity.
Log the values as `Scalars` to plot more.
