---
name: rerun-time-aligned-layer
description: "Build a time-aligned training layer, so that the Rerun dataloader (rerun.experimental.dataloader) can read it with TimeAlignedSampling: every field on one integer frame grid, video re-encoded with a keyframe every K frames, cameras chunked together and scalars in larger chunks, checked, and registered next to the base. Use when the user chose time-aligned sampling but their data does not meet its requirements (for example while tuning with rerun-dataloader-tuning), plans to train a policy at a fixed frame rate on recordings whose sensors are not on one frame grid, asks how to chunk or re-encode training data for the dataloader, or sees samples skipped under TimeAlignedSampling. Loader settings such as workers, fetch blocks, shuffling, and decoders belong to rerun-dataloader-tuning."
user_invocable: true
allowed-tools: Read, Grep, Bash, WebFetch
---

# Time-aligned training layer

`TimeAlignedSampling(keyframe_interval=K)` reads every field at exact frame numbers on an integer timeline, and starts decoding video frame `i` at frame `i // K * K` without looking up keyframes.
The data must meet the five requirements in the dataloader guide's [video decoding section](https://rerun.com/docs/train/dataloader#video-decoding-is-gop-aware), and raw recordings rarely do: sensors run at different rates and start at different times, cameras have long or irregular GOPs, and timelines hold timestamps.
This skill builds a layer that meets them, next to the untouched base, and lays out its chunks for the random reads of training.

Once per session, before you start, check the Rerun version with the `rerun-update` skill.

| Skill                                                                                            | When to read it                                                                        |
| ------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------- |
| `rerun-dataloader-tuning`                                                                        | Choosing the loader's settings, and measuring which chunk layout is faster on the data |
| `rerun-catalog-queries`                                                                          | Inspecting the dataset's columns, timelines, and segments                              |
| `rerun-dataset-conversion`, with `references/post-processing.md` and `references/registering.md` | Deriving the layer from data already in Rerun, and registering it                      |
| `rerun-mp4`                                                                                      | When the video comes from mp4 files                                                    |
| `rerun-chunk-processing`                                                                         | Stream and chunk mechanics                                                             |

## Before you build

Building the layer is the user's decision.
It costs a processing pass over every segment and a second copy of the video, usually re-encoded, and it fixes the frame rate, the alignment, and `K` in the data: changing one means building the layer again.
It pays off most when video frames are read at random positions from long GOPs, and when the same data is trained on many times.
`rerun-dataloader-tuning` asks for this decision while tuning, and `rerun-dataset-conversion` raises it during a conversion.
If the user has not decided yet, explain the cost and wait.

Check first whether the data already qualifies:

- The timeline: `dataset.get_index_ranges()` shows each segment's range on each timeline; `dataloader_inspect` tells whether the index is an integer timeline.
- The rates: query one segment's index values for the fields the model reads.
- The keyframes: query one segment's `VideoStream:is_keyframe` column, or call `Mp4Reader(path).info()` on an mp4 source (see `rerun-mp4`).

If the data qualifies, use `TimeAlignedSampling` on it directly, without a new layer.

## Design the layer

Fill in this table with the user and get their sign-off before writing code:

| Sample key | Source column                          | Rule onto the grid                   | Layer column                                | Window      |
| ---------- | -------------------------------------- | ------------------------------------ | ------------------------------------------- | ----------- |
| `top`      | `/camera/top:VideoStream:sample`       | frame `i` of the 30 Hz camera        | `/training_gop10_v1/top:VideoStream:sample` | —           |
| `state`    | `/robot/joints:Scalars:scalars` 100 Hz | latest at or before frame `i`'s time | `/training_gop10_v1/state:Scalars:scalars`  | —           |
| `action`   | `/robot/command:Scalars:scalars`       | latest at or before frame `i`'s time | `/training_gop10_v1/action:Scalars:scalars` | `range(30)` |

The decisions behind it:

1. **The grid.**
   Frame `i` is one instant, shared by every field.
   It is usually a camera's frames, at the rate the policy runs.
   A faster signal needs a rule onto the grid: the latest value at or before the frame's time, the nearest one, or an interpolation; [Time-align and resample data](https://rerun.com/docs/process/time_alignment) shows the queries.
   A slower or event-like signal needs a hold rule, or stays out of the layer.
   Resampling is a derived choice, so it belongs in this layer and never in the base (see `rerun-data-model`).
   Write the rules down in the layer's documentation.
2. **The range.**
   Every field needs a value at every frame from 0 to `N-1`.
   Start the grid where the last field starts, end it where the first field ends, and number the frames from 0.
   Ask the user how to handle gaps in the middle: fill them by the same rule, or leave the episode out.
   Splitting an episode is not an option here, because the parts would be new segments that no longer stack on the base.
3. **The timeline name.**
   Share the name only with layers on the same grid, such as `training_sample_index` for every candidate layout of one grid.
   The loader takes each segment's frame range from the segment table, which spans every layer.
   A layer with the same timeline name and a different range, such as the base, or a layer built at another rate or trim, makes the loader request frames this layer does not have.
   So when the grid changes, version the timeline name along with the root.
4. **The keyframe interval `K`.**
   With `SampleShuffle`, a frame at a random position decodes about `(K+1)/2` frames on average, and a window over video decodes from the keyframe before its earliest offset.
   A smaller `K` decodes less and makes the video larger.
   Every camera of every segment uses the same `K`.
   The [ABC-DiT example](https://github.com/rerun-io/rerun/tree/main/examples/python/abc_dit_dataloader) uses 10.
5. **The video.**
   Keyframes fall exactly on `0, K, 2K, …`, and there are no B-frames, which `VideoStream` does not support.
    - Re-encode when the grid selects or trims frames, or when the source's keyframes are not exactly every `K` frames from the first grid frame.
      With libx264, set `keyint=K:min-keyint=K:scenecut=0:bframes=0`, and assert each packet's keyframe flag as you write it, as the example's converter does.
      For an mp4 that maps one to one onto the grid, `Mp4Reader` with `Mp4TranscodeOptions(gop_size=K)` re-encodes it.
      Its chunks are on the video's presentation times, so re-stamp them with frame numbers on the training timeline, as `rerun-mp4` shows for capture times.
    - Copy the packets unchanged only when the source already has keyframes at every multiple of `K` from the first grid frame, and its frames map one to one onto the grid.
    - Write `VideoStream:is_keyframe` with the samples.
      Without the column, the loader refuses to start; with it, the loader checks it at each decode start it computes, and skips the sample when that row is missing or false.
    - Choose the codec with the decoder in mind; the guide's [decoder comparison](https://rerun.com/docs/train/dataloader#choosing-the-right-decoder) covers CPU and GPU decoding by codec and resolution.
6. **The entity layout.**
   Put every field under one root entity of its own, named after the layer's parameters, such as `/training_gop10_v1/…`.
   A segment's layers are merged when it is read, so a column written on one of the base's entity paths holds the base's rows and the layer's rows together, on every timeline the two share.
   A new root for each parameter set also lets a rebuilt layer, or another chunk layout, sit next to the old one.
7. **The recording ID.**
   Write each file with its base segment's ID as `recording_id`, so that it stacks onto that segment.
   Optionally, also stamp each frame on the base's clock with a second, timestamp timeline, so that the Viewer plays the layer in sync with the base; the example does this with `message_log_time`.

## Chunk the layer

Chunking does not change what the loader returns, so it is not required, but it can make the loader faster.
Storage is read a whole chunk at a time, and on Rerun DB the loader merges reads of chunks that sit next to each other in the file into one request; it reports this as `fetch_request_merge_factor`.
So chunk the layer around what the loader fetches together:

- **All cameras together.**
  The loader fetches every camera of a sample at the same frames, and with one `K` for every camera, their GOPs line up and have the same length.
  Give every camera's chunks the same frame boundaries, and write the cameras' chunks for the same frames next to each other, so that one request fetches all the views of a sample.
- **Video in whole GOPs.**
  Start each video chunk at a keyframe, so that no GOP is split across two chunks.
  With `SampleShuffle`, the samples of a fetch block are scattered over the dataset and each one reads its own chunks, so keep a video chunk to one or a few GOPs.
  With `BlockShuffle`, a block reads `fetch_block_size` consecutive frames of one segment, so chunks up to that length are each read once per block.
- **Scalars in larger chunks.**
  A GOP's worth of a scalar signal is tiny next to a GOP of video, so chunking scalars at the video's boundaries would make many tiny chunks, each its own read.
  Give them chunks many GOPs long; the example's converter uses 1,000 frames against a GOP of 10.
  Write the scalars the model reads together, such as state and action, next to each other.

There are two ways to produce this layout:

1. Build the chunks yourself in that order, as the [example's converter](https://github.com/rerun-io/rerun/blob/main/examples/python/abc_dit_dataloader/prepare_training_layer.py) does, and write them with `LazyChunkStream.from_iter(chunks).write_rrd(path, application_id=…, recording_id=…)`, which keeps their order and boundaries.
   Prefer this: it is the only way to set the cameras' and the scalars' chunk lengths separately.
2. Write the layer any way, then run `rerun rrd optimize --max-size <S> --fix-keyframe layer.rrd -o chunked.rrd`, with `S` about the size of the GOPs you want in one video chunk.
   It cuts the video at keyframes, orders the cameras' chunks by time, and derives `is_keyframe` from the encoded samples.
   Without `--fix-keyframe`, a layer that flags every row, `false` included, as the example's converter does, gets only a warning: its video is cut by size alone, and chunks can start mid-GOP.
   `S` caps every chunk, scalars included, so their chunks cannot be set longer on their own, and with small video they can come out shorter than the video's.
   Without `--max-size`, it merges GOPs up to a budget meant for streaming whole recordings, which can put a whole episode of a small video in one chunk.

Keep the layout when registering: use `dataset.segment(segment_id).write_layer(layer_name, path, optimize=False)`, or `register` with a URI the server can read.
`write_layer` and `write_segments` re-chunk with the default profile unless told not to.
This is the one place where `rerun-chunk-processing`'s rule to optimize for object storage does not apply.

When it is unclear which layout is faster on this data, measure instead of guessing.
Build each candidate as its own layer, under its own root, on the same set of segments, large enough for trials.
Have the loader factory take the root from `settings.extra` and restrict its `DataSource` to those segments, then compare the candidates with repeated `dataloader_run_trial` calls (see `rerun-dataloader-tuning`).

## Build it

- Derive the layer from the base already in Rerun, one segment at a time: a dataframe query for the signals, and GOP-by-GOP decoding for the video.
  `rerun-dataset-conversion`'s `references/post-processing.md` covers both.
  Build it from the source files only as part of a conversion, as the example's converter does.
- Turn the results into chunks: `Chunk.from_dataframe` for resampled query results, and `Chunk.from_columns` with the archetypes' `columns(…)` helpers for re-encoded video.
  Re-encoding and resampling need other samples, which a lens never sees; `references/post-processing.md` explains this exception to `rerun-chunk-processing`'s rule that readers and lenses produce the chunks.
- Write a local RRD for each segment, then register it under a new layer name (`references/registering.md`).

## Check it as you build

The loader does not scan the data for the requirements, and checking a finished dataset would mean reading all of it.
So make each segment's build job assert them on the data it is writing, as the example's converter does:

- every field has exactly one value at each frame from 0 to `N-1`, with the same `N` for every field
- the encoder returns one packet per frame, flagged as a keyframe exactly at the multiples of `K`
- the file's recording ID is its base segment's ID

Have the job report `N` for its segment.
After registering, `dataset.get_index_ranges()` reads only the segment table, so it can confirm that every segment's training timeline runs from 0 to the `N-1` its job reported.
That frame `i` is the same instant in every field follows from the grid's rules; the samples you show the user (see below) confirm it.

## Hand it to the loader

```python
from rerun.experimental import dataloader as rdl

root = "/training_gop10_v1"
fields = {
    "top": rdl.Field(
        f"{root}/top:VideoStream:sample",
        decode=rdl.VideoFrameDecoder(codec="h264", output_format="yuv420p"),
    ),
    "state": rdl.Field(f"{root}/state:Scalars:scalars", decode=rdl.NumericDecoder()),
    "action": rdl.Field(f"{root}/action:Scalars:scalars", decode=rdl.NumericDecoder(), window=tuple(range(30))),
}
dataset = rdl.RerunIterableDataset(
    rdl.DataSource(catalog_dataset),
    index="training_sample_index",
    fields=fields,
    timeline_sampling=rdl.TimeAlignedSampling(keyframe_interval=10),
    max_consecutive_skipped_samples=0,
)
for _ in zip(range(500), dataset):
    pass
```

- Pass the `K` the layer was encoded with.
  With any value that is not a multiple of it, the computed decode starts miss the keyframes and video samples are skipped.
- Without a curation, a sample is only drawn where its whole window fits in the segment, so a 30-step action window leaves out the last 29 frames of each segment.
  A curation's intervals are not trimmed for windows: samples whose window runs past the end of the segment are skipped, so run the check above without one.
- With `max_consecutive_skipped_samples=0`, the first sample with an unresolved field raises `TooManySkippedSamplesError`, naming the field.
  When it names a video field, check the keyframes and the `K` passed to the loader.
  When it names a windowed field near the end of a segment, the segment's frame range is longer than the layer, often because a layer on another grid uses the same timeline name.
- Show the user a few samples next to the base at the same instants, to confirm the alignment rules do what was agreed.

Then tune the loader with `rerun-dataloader-tuning`: the layer's `K` is its `time_aligned_keyframe_interval` setting, and the factory reads the layer's root and timeline.

## References

- [Train PyTorch models with Rerun](https://rerun.com/docs/train/dataloader)
- [Training the ABC-DiT policy with the Rerun dataloader](https://github.com/rerun-io/rerun/tree/main/examples/python/abc_dit_dataloader): the converter that writes a training layer, and the loader that reads it
- [Layers](https://rerun.com/docs/manage/layers)
