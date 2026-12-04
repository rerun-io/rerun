---
title: Query images and video
order: 1300
description: Query images and video streams from a Rerun DB server and decode the frames
---

This page shows how to query [images](#images) and [video streams](#video-streams) from a Rerun DB server and decode them into frames.
To decode frames for training, use the [dataloader](../train/dataloader.md), which decodes images and compressed video on the fly.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/overview.md#run-the-examples-on-rerun-db)).

The dependencies in these examples require `rerun-sdk[all]`, and `av` for video decoding.

## Images

Simplified setup to launch the local server for demonstration.
In practice you'll connect to your Rerun DB server, such as Rerun DB.

snippet: howto/query_images[setup]

### Compressed image

Compressed images are just stored as a string of bytes, so you can query them directly and transform back into a raw image.

snippet: howto/query_images[compressed_image]

### Raw image

Raw images are stored in a flattened layout, so we need to reshape them.
These format details are written to the RRD when images are logged.

snippet: howto/query_images[raw_image]

## Video streams

Video streams use inter-frame encoding: most frames store only the changes from earlier frames.
Decoding a single frame therefore needs the preceding frames back to the last keyframe, which takes special handling when querying data back from a Rerun DB server.
For more details about the different video types we support see our [video reference](../log/media.md#video).

This section covers querying [`VideoStream`](../reference/types/archetypes/video_stream.md) data from a Rerun DB server, including how to decode individual frames and how to export entire streams to MP4 files.

The setup is the same as for images, with the video stream selected:

snippet: howto/query_videos[setup]

### Understanding video stream data

Video streams are logged using the [`VideoStream`](../reference/types/archetypes/video_stream.md) archetype,
which stores encoded video samples (frames) along with codec information.

Key columns you'll work with:

- `VideoStream:codec` - The video codec used (e.g., H.264)
- `VideoStream:sample` - The encoded video frame data (in Annex B format for H.264)

### Checking the video codec

Before processing video data, verify the codec matches what you expect:

snippet: howto/query_videos[check_codec]

### Decoding a specific frame

To decode a specific frame, you must decode from the beginning of the stream (or from the most recent keyframe) and iterate forward.
`av` handles keyframe detection internally during decoding.

snippet: howto/query_videos[decode_frame]

### Efficient random access with keyframe information

The example above queries all samples from the start of the stream, which can be inefficient for long videos.
For efficient random access to specific frames, you need keyframe indicators.
[`VideoStream`](../reference/types/archetypes/video_stream.md) has an optional `is_keyframe` component for this, which is queryable as the `VideoStream:is_keyframe` column.

There are several ways to get it:

- Log it at recording time.
- Import MP4 files with `rerun.experimental.Mp4Reader`, which logs it when it imports a file as a video stream.
  Its `info()` method lists a file's keyframes from the container metadata, without decoding the video.
- Run [`rerun rrd optimize`](../reference/cli.md#rerun-rrd-optimize) on the recordings before registering them, which is the simplest way for existing recordings.
  It adds the column, derived from the encoded samples.
- Add it as a layer, as described next.

#### Adding keyframe information as a layer

If you cannot rewrite the recordings, analyze the video once to identify keyframes and register them as a separate [layer](../manage/layers.md):

snippet: howto/query_video_keyframes[add_keyframe_column]

This preprocessing approach:

- Decodes the video once to detect which packets are keyframes using `packet.is_keyframe`
- Creates sparse data containing only keyframe timestamps
- Writes the keyframe data to a separate RRD file
- Registers it as a layer on the dataset

Once registered, the layer data appears as additional columns when querying the dataset (see [catalog object model](../manage/catalog-object-model.md#datasets) for details on datasets and layers).

#### Querying with keyframe information

With the keyframe layer registered, you can query only the samples between the nearest keyframe and your target frame,
significantly reducing the amount of data to fetch and decode:

snippet: howto/query_video_keyframes[query_with_keyframes]

Reading a sparse column first and then the heavy data at its timestamps is a general technique.
See [Leverage sparsity to minimize scans](query_performance_tuning.md#leverage-sparsity-to-minimize-scans).

### Exporting to MP4 (remuxing)

You can export video stream data to an MP4 file without re-encoding.
This is called "remuxing", the encoded samples are simply repackaged into a container format.

snippet: howto/query_videos[export_mp4]

### Important considerations

#### Timestamp handling

Video timestamps in Rerun are typically stored in nanoseconds.
When using PyAV for decoding or muxing, ensure you set the correct `time_base` (typically `Fraction(1, 1_000_000_000)`).

#### B-frames

Currently, Rerun's [`VideoStream`](../reference/types/archetypes/video_stream.md) does not support B-frames,
so `dts` (decode timestamp) equals `pts` (presentation timestamp).
