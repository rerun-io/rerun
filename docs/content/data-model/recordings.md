---
title: Recordings
order: 266
description: What a recording is, how recording IDs and application IDs identify it, and how chunks from several sources form one recording
---

A recording is a set of [chunks](chunks.md) that share an application ID and a recording ID.
Typically, it holds what one program [logged](../log/send-data.md) in one run, [saved to a `.rrd` file or streamed to the Viewer](../log/sinks-and-modes.md).
This page covers what being a set of chunks implies, how recordings are identified, and how a recording relates to files, streams, and stores.

## A set of chunks

A recording has no structure beyond the chunks it holds:

- **It has no declared schema.**
  Its entities, timelines, and components are those that appear in its chunks.
  The schema follows from the data, and grows when a chunk brings something new.
- **It is never complete.**
  More chunks can be added at any time, from the same process or from another source.
- **It has no semantics of its own.**
  A file or a stream holds every chunk that was logged, including data that later data replaces.
  What a query returns is decided when the chunks are loaded, see [Query semantics](query-semantics.md), and [Static data](timelines.md#static-data) for an example.

## Recording IDs

The recording ID identifies one recording among those of the same kind: one episode, one run, one session.
By default, a random recording ID is generated each time you initialize the SDK.
Separate logging sessions therefore produce separate recordings.

You can set the recording ID when initializing the SDK or a recording stream:

snippet: tutorials/custom-recording-id

## Application IDs

A recording also has an _application ID_: a string you choose when initializing the SDK.
It identifies a kind of recording, such as the application or the process that produces them, and is typically shared by many recordings.

snippet: tutorials/custom-application-id

Application IDs follow the same naming rules as [catalog entry names](../manage/catalog-object-model.md#catalog): non-empty, at most 180 ASCII characters, using only letters, digits, underscores, hyphens, dots, spaces, brackets, and colons.
In application IDs, dots and other unsupported characters are replaced with hyphens, and an ID that had to be changed or shortened gets a short hash suffix, so the ID `my.app` becomes `my-app` followed directly by four hex digits.

The Viewer uses the application ID of recordings it opens directly:

- It groups recordings by application ID.
- It stores [blueprints](../visualize/inspect-recordings.md#recording-layout-and-blueprints) per application ID, so recordings with the same application ID share a blueprint.

See the API reference for SDK initialization:
- [🐍 Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.init)
- [🦀 Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStreamBuilder.html#method.new)
- [🌊 C++](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#a5fcc5c8fbf051c148165eb3e0464a4c5)

## Recordings in the Viewer

When loaded in the Viewer, chunks with the same application ID and recording ID belong to the same logical recording, wherever they come from.
Several files, streams, or processes can each provide a part of it:

```
part1.rrd   ─┐
part2.rrd   ─┼─ one recording, if the IDs match
live stream ─┘
```

When the Viewer receives these parts, it shows them as a single recording.
This is what makes distributed logging possible: several processes or machines log with the same IDs, and their data is viewed and queried together.
See [Multiple processes and recordings](../log/shared-recordings.md).

For the Viewer, a `.rrd` file is therefore not the same thing as a recording: one file can hold several recordings, and one recording can be spread over several files.
`rerun rrd merge` writes several files into one, and `rerun rrd route` changes the IDs of existing files so that they form one recording, see [Merge files](../convert/rrd-cli.md#merge-files).

## Recordings on Rerun DB

Rerun DB does not merge files by their IDs.
Each `.rrd` file is [registered](../manage/catalog-object-model.md#datasets) explicitly to a dataset, where it becomes a _segment_, or a part of one:

- **The recording ID becomes the segment ID** by default.
  A file can also be registered under another segment ID, see [How can I register a recording under another segment ID?](../manage/layers.md#how-can-i-register-a-recording-under-another-segment-id).
- **The application ID is ignored.**
  It is the dataset that groups segments.
- **Files are combined as layers.**
  Several `.rrd` files registered under the same segment ID, each with its own layer name, form one segment that is viewed and queried as a whole, see [Appending data](../manage/layers.md).
- **One recording per file.**
  Only the first recording of a file is registered.

See [Catalog object model](../manage/catalog-object-model.md) for datasets, segments, and layers.

## Blueprints

A [blueprint](../visualize/inspect-recordings.md#recording-layout-and-blueprints) is stored exactly like a recording: it is a set of chunks, with Viewer layout in place of logged data.
Recordings and blueprints are the two kinds of _store_, told apart by a flag, and blueprints are by convention saved with the `.rbl` extension.
See [Stores](rrd-format.md#stores).
