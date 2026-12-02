---
title: Chunks
order: 900
description: Chunks, the Arrow-backed unit Rerun uses to log, store, and query data, and how the chunk store compacts them
---

A *Chunk* is the core datastructure at the heart of Rerun: it dictates how data gets logged, ingested, stored, and queried.
A basic understanding of chunks is important in order to understand why and how Rerun and its APIs work the way they work.


## How Rerun stores data

All the data you send into Rerun is stored in chunks, always.

A chunk is an [Arrow](https://arrow.apache.org/)-encoded, column-oriented table of binary data:

<picture>
  <img src="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/full.png" alt="A Rerun Chunk">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/1200w.png">
</picture>

A *Component Column* contains one or more [*Component Batches*](batches.md), which in turn contain one or more instances (that is, a component is *always* an array). Each component batch corresponds to a single *Row ID* and one [time point per timeline](timelines.md).

This design allows for keeping chunks within a target size range, even for recordings that combine low frequency but large data like point clouds or tensors (wide columns), with high frequency but small signals (tall columns).

<picture>
  <img src="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/full.png" alt="Diagram comparing a tall chunk of small high-frequency components with a wide chunk holding a single large component">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/1200w.png">
</picture>


Here's an excerpt from a real-world chunk (taken from the [Helix example](https://app.rerun.io/?url=https%3A%2F%2Fapp.rerun.io%2Fversion%2Flatest%2Fexamples%2Fdna.rrd)) (you might want to open [this image](https://static.rerun.io/a_real_chunk/2c4c16303dd1a04ba8ad8962ed85386a6568773e/full.png) in a new tab):

<picture>
  <img src="https://static.rerun.io/a_real_chunk/2c4c16303dd1a04ba8ad8962ed85386a6568773e/full.png" alt="A real-world Rerun chunk">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/a_real_chunk/2c4c16303dd1a04ba8ad8962ed85386a6568773e/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/a_real_chunk/2c4c16303dd1a04ba8ad8962ed85386a6568773e/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/a_real_chunk/2c4c16303dd1a04ba8ad8962ed85386a6568773e/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/a_real_chunk/2c4c16303dd1a04ba8ad8962ed85386a6568773e/1200w.png">
</picture>

You can see that this matches very closely the diagram above:
* A single *control* column, that contains the unique row IDs.
* Multiple *time*/*index* columns (`log_tick`, `log_time`, `stable_time`).
* Multiple component columns (`Points3D:colors`, `Points3D:positions`, `Points3D:radii`).

Within each row of each component column, the individual cells are [*Component Batches*](batches.md). Component batches are the atomic unit of data in Rerun.

The data in this specific chunk was logged with the following code:

snippet: concepts/how_helix_was_logged

You can learn more about chunks and how they came to be in [this blog post](https://rerun.io/blog/column-chunks#storage-is-based-around-chunks-of-component-columns).


## Getting chunks into Rerun

You rarely build chunks by hand: each of the logging APIs below builds them for you from a different shape of input.


### The row-oriented logging: `log`

The `log` API is [what we show in the getting-started guides](../log/tutorial.md#logging-our-first-points) since it's the easiest to use:

snippet: archetypes/scalars_row_updates

The `log` API sends data into Rerun row by row.
This row-oriented interface makes it easy to integrate into an existing codebase and log data as it is produced.

Reference:
* [🐍 Python `log`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.log)
* [🦀 Rust `log`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.log)
* [🌊 C++ `log`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#abdd6ccd15ce0228cf5ccd9e49a8220af)

#### How are these rows turned into columns?

Before logging data, you can use `rr.set_time` to update the SDK's time context with timestamps for custom timelines.
For example, `rr.set_time("frame", sequence=42)` will set the "frame" timeline's current value to 42 in the time context.

When you later call `rr.log`, the SDK will generate a row id and a value for the built-in `log_time` timeline (enabled by default), as well as `log_tick` if you have opted in to it.
It will also grab the current values for any custom timelines from the time context.
Any data passed to `rr.log` becomes component batches.

<picture>
  <img src="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/full.png" alt="A diagram showing how a row gets created in Rerun">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/build-row/c617d2b5c233c36ae78f723528c9e0cc3acf1bb0/1200w.png">
</picture>

The row id, timestamps, and logged component batches are then encoded as Apache Arrow arrays and together make up a row.
That row is then passed to a batcher, which appends the values from the row to the current chunk for the entity path.

<picture>
  <img src="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/full.png" alt="A diagram showing how a chunk gets created in Rerun">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/build-chunk/b5a7e1c15a814add0a42c9d77e82f2a44aba585c/1200w.png">
</picture>

The current chunk is then sent to its destination, either periodically or as soon as it crosses a size threshold.
Building up small column chunks before sending from the SDK trades off a small amount of latency and memory use in favor of more efficient transfer and ingestion.
You can read about how to configure the batcher [here](../log/logging-controls.md#micro-batching).

### The column-oriented logging: `send_columns`

The `log` API showcased above is designed to extract data from your running code as it's being generated. It is, by nature, *row-oriented*.
If you already have data stored in something more *column-oriented*, it can be both a lot easier and more efficient to send it to Rerun in that form directly.

This is what the `send_columns` API is for: it lets you efficiently update the state of an entity over time, sending data for multiple index and component columns in a single operation.

> [!NOTE]
> `send_columns` API bypasses the time context and [micro-batcher](../log/logging-controls.md#micro-batching).
>
> In contrast to the `log` API, `send_columns` does NOT add any other timelines to the data. Neither the built-in timelines `log_time` and `log_tick`, nor any [user timelines](timelines.md). Only the timelines explicitly included in the call to `send_columns` will be included.

snippet: archetypes/scalars_column_updates

Reference:
* [🐍 Python `send_columns`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_columns)
* [🦀 Rust `send_columns`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.send_columns)
* [🌊 C++ `send_columns`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#addc516744c330c5021352266fdc2bf92)


### Sending actual chunks: `send_chunks`

The `Chunk` data structure described above is also exposed as a Python class.
You can build a chunk from, e.g., time/component columns, inspect or transform existing chunks, and forward chunks to a recording stream with `send_chunks`:

snippet: concepts/build_chunk

Alternatively, chunks can be created from an existing Arrow [`RecordBatch`](https://arrow.apache.org/docs/python/generated/pyarrow.RecordBatch.html) using [`Chunk.from_record_batch`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk.from_record_batch):

snippet: concepts/build_chunk_from_record_batch[body]

`send_chunks` also accepts iterables of chunks, as well as instances of [`LazyChunkStream`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyChunkStream), [`ChunkStore`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.ChunkStore), and [`LazyStore`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.LazyStore).
For example, to forward every chunk of an existing RRD into a new recording stream:

snippet: concepts/send_chunks

Like `send_columns`, this path bypasses the time context and the [micro-batcher](../log/logging-controls.md#micro-batching): chunks are forwarded as-is, with whatever timelines they were built with.
See the [Chunk Processing API](../convert/chunk-processing-api.md) for building ingestion, transformation, and conversion pipelines out of these primitives.

Reference:
* [🐍 Python `Chunk`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk)
* [🐍 Python `Chunk.from_columns`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk.from_columns)
* [🐍 Python `Chunk.from_record_batch`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk.from_record_batch)
* [🐍 Python `send_chunks`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_chunks)


### Dataframe logging: `Chunk.from_dataframe` and `send_dataframe`

[`rr.send_dataframe`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_dataframe) and the related [`Chunk.from_dataframe`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk.from_dataframe) extend the single record batch equivalent and accept a full PyArrow [`Table`](https://arrow.apache.org/docs/python/generated/pyarrow.Table.html) (or a [`RecordBatchReader`](https://arrow.apache.org/docs/python/generated/pyarrow.RecordBatchReader.html), or any Arrow-C-stream object such as a `datafusion.DataFrame`) carrying any number of entities, and yields the chunks of each record batch in turn.

To map columns of the dataframe to Rerun timelines and components, either pass `index` and `entity_path` (see [Send dataframes to a recording](../log/send-data.md)), or have the dataframe carry the same `rerun:*` metadata as above.
For example, here we hand-craft a dataframe containing a Points3D entity:

snippet: concepts/send_dataframe[build_table]

`Chunk.from_dataframe` then interprets that metadata and yields one chunk per entity path:

snippet: concepts/send_dataframe[from_dataframe]

`rr.send_dataframe` is a thin logging convenience wrapper over `Chunk.from_dataframe`: it builds those same chunks and forwards them to the active recording stream in one call.

snippet: concepts/send_dataframe[send_dataframe]

Like `send_columns`, it bypasses the time context and the [micro-batcher](../log/logging-controls.md#micro-batching) — only timelines explicitly present in the table are added.

Manually crafting this metadata is inconvenient.
It is instead meant to come from [dataframe queries](../process/dataframe-queries.md), which produce dataframes already populated with metadata derived from the originally queried data.

Reference:
* [🐍 Python `Chunk.from_dataframe`](https://ref.rerun.io/docs/python/stable/chunk#rerun.chunk.Chunk.from_dataframe)
* [🐍 Python `send_dataframe`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_dataframe)
* [🐍 Python `send_record_batch`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_record_batch)


## Chunk store compaction

The Rerun chunk store continuously compacts data as it comes in, in order to find a sweet spot between ingestion speed, query performance and memory overhead.

The compaction is triggered by both number of rows and number of bytes thresholds, whichever happens to trigger first.

This is very similar to, and has many parallels with, the [micro-batching mechanism running on the SDK side](../log/logging-controls.md#micro-batching).

### Configuration

You can configure these thresholds using the following environment variables:

#### RERUN_CHUNK_MAX_BYTES

Sets the threshold, in bytes, after which a `Chunk` cannot be compacted any further.

Defaults to `RERUN_CHUNK_MAX_BYTES=393216` (384KiB).

#### RERUN_CHUNK_MAX_ROWS

Sets the threshold, in rows, after which a `Chunk` cannot be compacted any further.

Defaults to `RERUN_CHUNK_MAX_ROWS=4096`.

#### RERUN_CHUNK_MAX_ROWS_IF_UNSORTED

Sets the threshold, in rows, after which a `Chunk` cannot be compacted any further.
Applies specifically to _non_ time-sorted chunks, which can be slower to query.

Defaults to `RERUN_CHUNK_MAX_ROWS_IF_UNSORTED=1024`.
