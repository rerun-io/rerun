---
title: Chunks
order: 233
description: What a chunk is, how it maps to an Arrow record batch, what row IDs do, and what makes data static
---

A chunk is the unit in which Rerun logs, stores, and queries data.
It is an [Apache Arrow](https://arrow.apache.org/) record batch that holds some of the rows and columns of one [entity](entities.md).

Robotics data comes in very different shapes: a point cloud or an image is large and arrives a few times per second, while a joint angle is a few bytes and can arrive a thousand times per second.
A chunk can hold one large row or thousands of small ones, so one storage model handles both, see [Why chunks](#why-chunks).

Although it is [possible to do so](../convert/chunk-processing-api.md#build-chunks-by-hand), you rarely build chunks by hand: the [logging APIs](../log/send-data.md) and the [importers](../convert/open-any-file.md) build them for you, and the [Chunk Processing API](../convert/chunk-processing-api.md) lets you create and transform them directly.

## What a chunk holds

<picture>
  <img src="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/full.png" alt="A Rerun Chunk">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/a_chunk/c3536f34028a9cc4976fa428d98c802fe3ac07a4/1200w.png">
</picture>

A chunk is a table with:

- **One entity path.**
  All rows of a chunk belong to the same [entity](entities.md).
- **A row ID column.**
  Each row has a unique [row ID](#rows-and-row-ids).
- **Zero or more index columns.**
  Each one holds the position of every row on one [timeline](timelines.md).
- **One or more component columns.**
  Each one holds the values of one [component](components-and-archetypes.md).
  A cell is a batch: a list of values, which can be empty (`[]`) or missing (`null`).

A recording is made of many chunks, see [Recordings](recordings.md).

## How a chunk maps to Arrow

A chunk is a plain Arrow record batch with conventions on top: nothing in it is specific to Rerun except how its columns are laid out and what its schema metadata says.
Rerun's concepts are carried by that metadata:

| Where | Metadata key | Meaning |
| --- | --- | --- |
| Record batch | `rerun:id` | The chunk ID. |
| Record batch | `rerun:entity_path` | The [entity](entities.md) the chunk belongs to. |
| Column | `rerun:kind` | `control` for the row ID column, `index` for an index column, `data` for a component column. |
| Index column | `rerun:index_name` | The name of the timeline. |
| Component column | `rerun:component` | The name of the [component](components-and-archetypes.md#components), such as `Points3D:positions`. |
| Component column | `rerun:archetype` | The [archetype](components-and-archetypes.md#what-the-archetype-name-does) the component belongs to, if any. |
| Component column | `rerun:component_type` | The type of the component, such as `Position3D`, if any. |

- The row ID column is a fixed-size binary column of 16 bytes.
- An index column is a 64-bit integer, timestamp, or duration column, depending on the [type of the timeline](timelines.md#index-types).
- A component column is an Arrow [list array](https://arrow.apache.org/docs/format/Columnar.html#variable-size-list-layout): each row is a list, and that list is the batch.
  This is why the length of a batch can differ from one row to the next.

This layout is part of Sorbet, the specification of how Rerun data maps onto Arrow.
[RRD format](rrd-format.md#chunks-arrowmsg-payload) shows a complete chunk with its schema, and says what is stable.

Dataframes returned by [queries](../process/dataframe-queries.md) carry the same column metadata.
Their component columns are therefore always lists, even when every row holds a single value.

## Rows and row IDs

A row is what one `log` call produces: one batch for each component that was logged, at one position on each timeline it is assigned to.

Row IDs are generated when the data is logged.
They are unique, and they increase in logging order.

When several rows of an entity hold the same component at the same time, queries use the row with the highest row ID, which is the one logged last.
The earlier rows stay in the recording.

## Static data

A chunk without any index column is static.
Static data is valid on every timeline, at every time.

A chunk is either static or temporal as a whole, since all of its rows share the same columns.

[Timelines and static data](timelines.md#static-data) explains static data in more detail, [Query semantics](query-semantics.md#static-data) describes how static and temporal data combine, and [Log static data](../log/send-data.md#log-static-data) shows how and when to log it.

## Chunk size

A chunk can be tall or wide.
High-frequency signals with small values make chunks with many rows, and large data such as point clouds or images make chunks with few rows, sometimes one.
This keeps chunks within a target size range whatever the data is.

<picture>
  <img src="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/full.png" alt="Diagram comparing a tall chunk of small high-frequency components with a wide chunk holding a single large component">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/weird_chunks/ce98d89bfefbe59a816ae4650e634573d59cf34a/1200w.png">
</picture>

How rows are split into chunks affects performance, not what the data means.
The SDK, the Viewer, and the `rerun rrd optimize` command all merge small chunks into larger ones, see [Optimize chunk count](../convert/optimize-chunks.md).
The one case where chunk boundaries follow the content is [video](conventions.md#video-streams).

## Why chunks

Compared with storing rows one by one, chunks have these benefits:

- **The index stays small.**
  Rerun indexes chunks, not rows.
  A chunk can hold thousands of rows, so a long recording of small values costs little to index, in time and in memory.
- **Ingestion is cheap.**
  A chunk that is large enough is stored as it arrives, and indexed from its metadata alone, without looking at its rows.
- **Queries read only what they need.**
  A chunk covers one entity, some of its components, and a range of time, so a query can skip every chunk outside the entities, columns, and time range it asks for.
  Within a chunk, rows are usually sorted by time, which makes them fast to search.
- **Columns suit time series.**
  The values of one component are stored together in one Arrow array, which is compact and fast to scan.
  A sorted column of scalars can be plotted as it is.
- **One unit from end to end.**
  The SDK, `.rrd` files, the chunk store, and the Viewer all exchange chunks, so data is not converted between a logging format, a storage format, and a query format.
