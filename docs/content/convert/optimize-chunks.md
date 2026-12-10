---
title: Optimize chunk count
order: 750
description: Reduce chunk count to improve ingest and query performance
---

This page shows how to tell whether a recording has too many chunks, and how to merge them into fewer, larger ones.

## Understanding chunks and their impact on performance

Rerun stores all its data in [Chunks](../data-model/chunks.md) — Arrow-encoded tables of data.

Chunks are the atomic unit of work in Rerun: the performance cost of logging, ingesting, storing, querying, and visualizing data (including memory overhead to some extent) scales roughly linearly with the number of chunks in the system (ignoring caching and indexing optimizations). Many small chunks cause significantly more overhead than fewer, larger ones. Larger chunks reduce index pressure and per-chunk overhead, improving write and query throughput.

Rerun provides several online and offline systems to track and reduce chunk count.

The process of merging smaller chunks into fewer, larger ones is called compaction. It occurs at multiple points across the data’s lifecycle, each with different constraints. Earlier compaction reduces the work needed later in the pipeline.

Each of these stages is defined by constraints such as:
* Where it runs (e.g. client-side, server-side, standalone?)
* What data it can access (e.g. partial data or full recording? streaming data or random access possible?)
* What compute resources it can use (e.g. soft real-time or offline?)


## SDK micro-batching

Micro-batching is an online compaction mechanism on the SDK side that compacts small log calls into larger chunks before sending. A background thread flushes these batches either at fixed intervals or when they reach a size threshold.

This reduces metadata overhead (fewer chunks), which improves network and CPU efficiency. By default, the SDK flushes:
* every ~200 ms when logging to file,
* every ~8 ms when logging to the Rerun Viewer directly, or
* when the batch reaches ~2 MiB.

These defaults aim to balance latency and throughput. To adjust them, see the [micro-batching documentation](../log/logging-controls.md#micro-batching).
To measure how much latency each step of the pipeline actually adds, see [Diagnose latency and performance](../visualize/performance.md#diagnose-latency-and-performance).

Micro-batching is lightweight to compute, but it operates with minimal context — all it sees is a small rolling window of logs — so compaction is far from optimal.

Constraints:
* Runs: client-side, in the SDK
* Data access: only a short rolling window of recent logs
* Operational limits: minimal CPU and memory usage to avoid impacting the host process


## In-viewer compaction

On the server side, the Rerun Viewer performs continuous, online compaction in the Chunk Store. As data arrives, smaller chunks are merged until they reach target sizes, preventing an explosion of tiny chunks. Triggers are based on row count and byte thresholds, similar to SDK micro-batching.

By default, chunks compact up to ~384 KiB, or ~4096 rows (or 1024 for unsorted time chunks).
These settings balance ingestion speed, query performance, and memory use.
You can configure them with environment variables, see [Compaction thresholds](#compaction-thresholds).

Viewer-side compaction is more expensive than SDK-side micro-batching but has access to full context, enabling much more effective decisions. Micro-batching upstream keeps this cost low: the better the batching in the SDK, the less work the Viewer has to do.
Files compacted ahead of time with the CLI (see below) need almost none.

Constraints:
* Runs: server-side, in the Viewer
* Data access: the full in-memory dataset (although older data may have been [garbage collected](../visualize/performance.md#limit-the-viewers-memory-usage))
* Operational limits: must remain lightweight and responsive, as it shares CPU with other real-time viewer workloads. Runs as a streaming process — compaction happens as data arrives.

### Compaction thresholds

Compaction is triggered by a row threshold and a byte threshold, whichever is reached first.
Set them with these environment variables:

#### RERUN_CHUNK_MAX_BYTES

Sets the threshold, in bytes, after which a chunk cannot be compacted any further.

Defaults to `RERUN_CHUNK_MAX_BYTES=393216` (384KiB).

#### RERUN_CHUNK_MAX_ROWS

Sets the threshold, in rows, after which a chunk cannot be compacted any further.

Defaults to `RERUN_CHUNK_MAX_ROWS=4096`.

#### RERUN_CHUNK_MAX_ROWS_IF_UNSORTED

Sets the threshold, in rows, after which a chunk cannot be compacted any further.
Applies specifically to chunks that are not sorted by time, which can be slower to query.

Defaults to `RERUN_CHUNK_MAX_ROWS_IF_UNSORTED=1024`.


## Inspecting and compacting chunks with the Rerun CLI

Rerun offers CLI tools to inspect and optimize .rrd recordings or streamed data files.

Use [`rerun rrd stats`](../reference/cli.md#rerun-rrd-stats) to view stats like chunk counts, sizes, and row distributions. This helps you determine if compaction is needed. For example:
```sh
$ rerun rrd stats <(curl 'https://app.rerun.io/version/latest/examples/nuscenes_dataset.rrd')

Overview
----------
num_chunks = 576
num_entity_paths = 52
num_chunks_without_components = 0 (0.000%)
num_rows = 1 563
num_rows_min = 1
num_rows_max = 101
num_rows_avg = 2.714
num_static = 46
num_indexes_min = 0
num_indexes_max = 3
num_indexes_avg = 2.760
num_components_min = 1
num_components_max = 10
num_components_avg = 1.988

Size (schema + data, uncompressed)
----------------------------------
ipc_size_bytes_total = 112 MiB
ipc_size_bytes_min = 1.4 KiB
ipc_size_bytes_max = 568 KiB
ipc_size_bytes_avg = 200 KiB
ipc_size_bytes_p50 = 161 KiB
ipc_size_bytes_p90 = 567 KiB
ipc_size_bytes_p95 = 567 KiB
ipc_size_bytes_p99 = 568 KiB
ipc_size_bytes_p999 = 568 KiB

# … truncated …
```

When the recording carries a chunk index (any recent SDK writes one; run [`rerun rrd migrate`](../reference/cli.md#rerun-rrd-migrate) to add one to older files), the stats end with a `Chunk index analysis` section that answers the question directly:

```
Chunk index analysis
--------------------

Store StoreId(Recording, "rerun_example_nuscenes", "0c5e8853cb07475c8d0caf3a9cb2688b")
chunk index columns: 144

Optimization check based on a 2.0 MiB chunk size target (`--profile object-store`)
  - theoretical lower bound:  67 chunks
  - effective:               463 chunks (6.9×)
  - excess:                  396 chunks

⚠️ This recording may be unoptimized — consider running `rerun rrd optimize`
```

The `theoretical lower bound` is the fewest temporal chunks that merging could possibly produce under the target chunk size, and `effective` is how many the recording actually has.
The multiplier and the `excess` count are how far apart the two are.
When both cross a threshold, a warning is printed, as is the case above.
Note that this check currently ignores other optimizations such as GoP batching, etc.

As suggested by the warning, if a file contains many small chunks, run [`rerun rrd optimize`](../reference/cli.md#rerun-rrd-optimize) to rewrite it with fewer, larger chunks.
For example:
```sh
$ rerun rrd optimize --max-size 2MiB -o nuscenes_compacted.rrd <(curl 'https://app.rerun.io/version/latest/examples/nuscenes_dataset.rrd')
merge/compaction finished srcs=["/dev/fd/63"] time=2.51217062s num_chunks_before=576 num_chunks_after=217 num_chunks_reduction="-62.326%" srcs_size_bytes=90.0 MiB dst_size_bytes=89.6 MiB size_reduction="-0.474%"

$ rerun rrd stats nuscenes_compacted.rrd
Overview
----------
num_chunks = 278
num_entity_paths = 52
num_chunks_without_components = 0 (0.000%)
num_rows = 1 084
num_rows_min = 1
num_rows_max = 101
num_rows_avg = 3.899
num_static = 23
num_indexes_min = 0
num_indexes_max = 3
num_indexes_avg = 2.752
num_components_min = 1
num_components_max = 10
num_components_avg = 2.133

Size (schema + data, uncompressed)
----------------------------------
ipc_size_bytes_total = 111 MiB
ipc_size_bytes_min = 1.7 KiB
ipc_size_bytes_max = 1.0 MiB
ipc_size_bytes_avg = 410 KiB
ipc_size_bytes_p50 = 567 KiB
ipc_size_bytes_p90 = 670 KiB
ipc_size_bytes_p95 = 713 KiB
ipc_size_bytes_p99 = 838 KiB
ipc_size_bytes_p999 = 1.0 MiB

# … truncated …
```

This produces a new file where chunks have been merged up to the size and row thresholds of the selected optimization profile (see below) (further capped by `--max-size 2MiB` in the example above). This significantly reduces viewer-side load and improves performance for future queries and visualization.

Because it runs offline, the CLI compactor has full access to the dataset and no real-time constraints, making it the most effective tool for optimal compaction. It's a good idea to compact files ahead of time if they’ll be queried or visualized repeatedly.

> [!NOTE]
> `rerun rrd optimize` will automatically migrate the data to the latest version of the RRD protocol, if needed.

`rerun rrd optimize` ships two preset profiles, selected with `--profile`:

* `object-store` *(default)* — large chunks, tuned for object-store-backed datasets stored on Rerun DB servers, where query throughput and network streaming matter most.
* `live` — small chunks, tuned for the live-Viewer workflow where the time panel benefits from finer-grained resolution.

The [CLI reference](../reference/cli.md#rerun-rrd-optimize) lists the row and size limits of each profile.

Per-knob flags (`--max-rows`, `--max-size`, …) and the `RERUN_CHUNK_MAX_*` environment variables override the profile's values.

Constraints:
* Runs: standalone CLI tool
* Data access: full dataset (must fit in memory)
* Operational limits: none -- runs fully offline

### Test chunk optimization on one recording

Before optimizing a collection, choose a recording with a typical duration and mix of sensors.
Write an optimized copy with `rerun rrd optimize -o optimized.rrd recording.rrd`.

Run `rerun rrd stats` on both files to compare their chunk counts.
Then time a read your application performs regularly, such as loading the same ten seconds from one camera in each file.
If the optimized copy is faster for that read, use the same settings for the remaining recordings.


### Video streams

Compressed video needs chunk boundaries that follow its content: a video sample can only be decoded starting from the previous keyframe, see [Video streams](../data-model/conventions.md#video-streams).

After compaction, `rerun rrd optimize` rebatches the chunks of each video stream on keyframes, so that every chunk holds one or more complete groups of pictures (GoPs).
A reader can then decode the frames of a chunk without fetching the chunks before it.

- A GoP is never split across chunks.
  A stream with long keyframe intervals, such as ten seconds or more between keyframes, can therefore produce chunks much larger than `--max-size`.
- Pass `--no-rebatch-videos` to turn rebatching off.
- The command also checks the `VideoStream:is_keyframe` labels of the stream against the encoded samples, and stops with an error if they disagree.
  Pass `--fix-keyframe` to drop the existing labels and derive them again from the samples.

See the [CLI reference](../reference/cli.md#rerun-rrd-optimize) for these options.


## Optimizing data for a dataset

[`dataset.write_segments()`](../manage/write-data.md) optimizes recordings and chunk sources by default before uploading, so those writes need no separate optimization step.
For a file you already optimized, pass `optimize=False` to upload it unchanged.
See [Large recordings](../manage/write-data.md#large-recordings) for the memory and disk requirements.

## Compacting chunks with the chunk processing API

The same compaction logic that powers `rerun rrd optimize` is exposed in the [Chunk Processing API](chunk-processing-api.md), so you can fold optimization into a Python ingestion or conversion pipeline rather than running it as a separate CLI step:

snippet: howto/optimize_chunks[optimize]

[`LazyChunkStream.collect()`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyChunkStream) materializes the pipeline into a `ChunkStore`; passing an `OptimizationProfile` runs extra compaction passes tuned for a specific target. The two presets mirror the CLI's `--profile` values:

* `OptimizationProfile.OBJECT_STORE` (corresponds to `--profile object-store`, the CLI default) — large chunks for object-store-backed datasets;
* `OptimizationProfile.LIVE` (corresponds to `--profile live`) — small chunks for the live-Viewer workflow.

> [!NOTE]
> `collect()` materializes the entire pipeline into an in-memory `ChunkStore` before writing, so the full recording must fit in RAM.

