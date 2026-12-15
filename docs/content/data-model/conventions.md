---
title: Built-in conventions
order: 800
description: The list of all conventions Rerun builds on its data model, where data gets its meaning from the way queries and the Viewer read it, and the details of Clear, recording properties, and video streams
---

Chunks, timelines, and components carry no meaning beyond their names and types.
Some data gets its meaning from a _convention_: an agreement between what is logged and how queries, the Viewer, or other tools read it.
This page lists all the conventions that are built into Rerun, and covers three of them in detail: `Clear`, recording properties, and video streams.

## All built-in conventions

Data that follows a convention is ordinary data.
It is logged as [components](components-and-archetypes.md), stored in [chunks](chunks.md), and returned by queries like anything else.
What differs is that something reads it in a specific way:

| Convention | Read by | Documented in |
| --- | --- | --- |
| Transforms, coordinate frames, pinholes, view coordinates | The Viewer | [Transforms and coordinate frames](transforms.md) |
| `Clear` | Queries and the Viewer | [Clear](#clear) |
| Recording properties | The Viewer and Rerun DB | [Recording properties](#recording-properties) |
| Video streams | Video decoders, `rerun rrd optimize` | [Video streams](#video-streams) |
| Annotation context | The Viewer | [Annotation context](../reference/types/archetypes/annotation_context.md) |
| Styling of plots: `SeriesLines` and `SeriesPoints` with `Scalars`, `StateConfiguration` with `StateChange` | The Viewer | The pages of these [archetypes](../reference/types/archetypes.md) |
| Video frame references: a `VideoFrameReference` points at an `AssetVideo`, which can be on another entity | The Viewer | [`VideoFrameReference`](../reference/types/archetypes/video_frame_reference.md) |

## Clear

A [`Clear`](../reference/types/archetypes/clear.md) is a tombstone: a row that says an entity has no data from that time on.

- **Latest-at queries** at or after the clear do not return the components that were logged before it.
  Components logged after the clear are not affected.
- **Range queries** still return the values logged before the clear, when their range includes those times.
  Time series plots and state timelines also read the clear itself: the line breaks there, and the current state ends there.
- **In [dataframe queries](../process/dataframe-queries.md)**, a cleared component is null.
  See [How do clears show up in dataframe queries?](../process/dataframe-queries.md#how-do-clears-show-up-in-dataframe-queries).

A clear is a row like any other, so the rules for rows apply to it:

- **A clear only applies on the timelines it was logged with.**
  A query on another [timeline](timelines.md) does not see it.
- **Ties go to the row logged last.**
  When a clear and a value are logged to the same entity at the same time, the one with the highest [row ID](chunks.md#rows-and-row-ids) is used.
- **A clear applies to one entity.**
  The entities below it keep their data.
- **A clear logged on a timeline does not hide static data.**
  Static data takes precedence over temporal data, see [Static data](query-semantics.md#static-data).
  A [static clear](#static-clear) does hide it.

A clear does not delete anything.
The cleared data stays in the recording, can still be queried at the times before the clear, and still uses memory.

See [Clear out data using tombstones](../log/updates-and-clears.md#clear-out-data-using-tombstones) for when and how to log one.

### Static clear

A `Clear` logged as [static](chunks.md#static-data) hides all the data of its entity from latest-at and dataframe queries, on every timeline and at every time.
This includes the temporal data logged after the clear, and the static data logged before it.
These queries only return the static data logged after the clear.
Range queries are not affected: time series plots, state timelines, and views with a visible time range still show the temporal data.

> [!WARNING]
> A static `Clear` cannot be undone.
> No later log call brings the temporal data of the entity back, and no latest-at or dataframe query returns the data that the clear hides.

Use a static clear to hide an entity whose data turned out to be invalid, for example when a sensor is found to be faulty after its data was logged.
In every other case, log the `Clear` on a timeline.

## Recording properties

Properties are metadata about a whole recording, such as its name, its start time, or anything you add: a location, an operator, a software version.

snippet: concepts/recording_properties

Properties are ordinary data with a fixed place:

- They are stored under the [reserved](entities.md#reserved-paths) entity path `/__properties`.
  A property sent as `camera_left` is the entity `/__properties/camera_left`.
- They are [static](chunks.md#static-data), so they do not belong to any timeline, and sending a property again replaces its value.
- The built-in properties are a [`RecordingInfo`](../reference/types/archetypes/recording_info.md) archetype at `/__properties`.
  It holds the recording's name and start time, and is sent when the recording is created.
- Your own properties can be any archetype, or values without one.

Use `send_property()` to send them, not `log()` with the reserved path.

Views and [dataframe queries](../process/dataframe-queries.md) leave properties out by default.
Add `/__properties/**` to the [entity path filter](entities.md#entity-path-filters) to include them.

On a Rerun DB server, the properties of each recording become columns of the dataset's segment table.
A column is named `property:$property_name:$Archetype:$field`, such as `property:camera_left:Points3D:positions`, and the built-in ones have no property name, as in `property:RecordingInfo:name`.
See [Properties and segment tables](../manage/properties-and-segments.md#how-are-property-columns-named) for the details and for how to query them.

## Video streams

A [`VideoStream`](../reference/types/archetypes/video_stream.md) holds compressed video as one encoded sample per row.

### Samples are not self-contained

Video codecs store most frames as changes from earlier frames.
To decode a sample, a decoder needs all the samples before it, back to the previous _keyframe_, which is a sample that can be decoded on its own.
The samples from one keyframe up to the next are called a group of pictures, or GoP.

This is the one place where a single [latest-at](query-semantics.md) value is not the whole state:

- A latest-at query returns one sample, which usually cannot be decoded alone.
  To show a frame, query the range from the previous keyframe to that frame, and decode it in order.
- A sample column that was resampled or forward-filled cannot be decoded, because samples are missing or repeated.

The Viewer and the [dataloader](../train/dataloader.md) do this for you.
To do it yourself, see [Query images and video](../process/query_videos.md#video-streams).

### Keyframes are marked in the data

`VideoStream` has an optional `is_keyframe` component, stored as the `VideoStream:is_keyframe` column next to the samples.
With it, finding the previous keyframe is a query on a small column, without reading or decoding any video.

The column is there when the keyframes were logged with the stream, when the stream was imported from an MP4 file with `Mp4Reader`, or after the recording went through `rerun rrd optimize`, which derives it from the encoded samples.

### Chunks are cut on keyframes

`rerun rrd optimize` splits a video stream into chunks at keyframes, so that each chunk holds one or more complete GoPs.
A reader that fetches one chunk then has everything it needs to decode the frames in it.

This is the one case where [chunk boundaries](chunks.md#chunk-size) follow the content.
See [Video streams](../convert/optimize-chunks.md#video-streams) in Optimize chunk count.

Codecs, containers, and what each platform can decode are covered in [Video and audio](../log/media.md#video).
