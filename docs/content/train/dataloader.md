---
title: Train PyTorch models with Rerun
order: 200
description: Stream Rerun recordings into a PyTorch DataLoader without an export step
---

Train PyTorch models directly from a Rerun server.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).

The experimental [`dataloader`](https://ref.rerun.io/docs/python/stable/experimental_dataloader/) module exposes Rerun recordings as iterable or map-style PyTorch datasets, decoding compressed video (`h264`/`h265`/`av1`), images, and scalars on the fly. Random access, multi-worker prefetching, and [DDP](https://docs.pytorch.org/tutorials/beginner/ddp_series_theory.html) partitioning all work out of the box.

> [!NOTE]
> **Experimental.** The API is provisional and will change between releases.

The full code for this guide lives in [`examples/python/dataloader/`](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader), which trains a [LeRobot ACT](https://tonyzhaozh.github.io/aloha/) policy from a HuggingFace dataset.

<picture>
  <img src="https://static.rerun.io/howto-dataloader/d23e007fba96597889319a9320c2086dc389fcae/full.png" alt="Rerun Viewer showing a robot arm episode with a 3D view, joint and gripper position plots, three camera feeds, and a language instruction">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/howto-dataloader/d23e007fba96597889319a9320c2086dc389fcae/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/howto-dataloader/d23e007fba96597889319a9320c2086dc389fcae/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/howto-dataloader/d23e007fba96597889319a9320c2086dc389fcae/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/howto-dataloader/d23e007fba96597889319a9320c2086dc389fcae/1200w.png">
</picture>

## Training sample construction

A [vision-language-action policy](https://en.wikipedia.org/wiki/Vision-language-action_model) is trained on samples that align several columns of multimodal data at the same instant in time:

<picture>
  <img src="https://rerun.com/blog/data-layer-tax/vla.jpg" alt="A single training sample for a VLA model with camera, task, state, and action columns aligned at the current row">
</picture>

The dataloader assembles those samples on demand from the per-recording [chunks](../data-model/chunks.md) in a Rerun [catalog](../manage/catalog-object-model.md#catalog), while the PyTorch `DataLoader` drives batching, shuffling, and worker parallelism.

## How to use it

Install `rerun-sdk[dataloader]` to include the dataloader's dependencies, including PyTorch 2.11 or newer.

### Add data to a catalog

The dataloader reads from a Rerun catalog, so you must first add [RRDs](../data-model/rrd-format.md).
Start Rerun DB Local in a separate terminal:

```bash
rerun server --temporary
```

Then write your recordings to the dataset.
Each RRD becomes a *segment*, typically one episode or trajectory per RRD:

snippet: howto/dataloader[register]

The example's [`prepare_dataset.py`](https://github.com/rerun-io/rerun/blob/main/examples/python/dataloader/prepare_dataset.py) shows the full flow for converting a HuggingFace LeRobot dataset into per-episode RRDs and registering them.

### Describe a sample

A Rerun dataset is built from three things:

- a `DataSource`: the catalog dataset or filtered selection, with an optional curation
- an `index`: the timeline that defines what "one sample" means (e.g. `"real_time"` or `"frame_index"`)
- a dict of `Field`s: what each sample should contain

snippet: howto/dataloader[describe_sample]

`DataSource` accepts a dataset or a `DatasetSelection` created by filtering it.
Plain loading uses either directly; a curation is optional.
For a whole dataset, a filtered view, or a curation resolved from that view:

snippet: howto/dataloader[data_source]

Resolve segment and interval selections with `Curation.from_source` before saving a training manifest.
Content filters restrict visible fields without narrowing segment-wide ranges and remain loader configuration, alongside `fields`.
An empty curation produces an empty loader.
The loader rejects a curation whose dataset, timeline, or timeline type does not match its source and `index`.

Each `Field.path` is a column name from the dataset's catalog schema.
The decoder turns that column into a training value:

- `NumericDecoder()` for scalar and list-of-scalar columns
- `ImageDecoder()` for encoded image blobs (JPEG/PNG)
- `VideoFrameDecoder(codec=…)` for compressed video (`h264`/`h265`/`av1`), decoded with PyAV, or with [TorchCodec](https://meta-pytorch.org/torchcodec/) if you pass `backend="torchcodec"` (needs Python 3.11 or newer; add `device="cuda"` to decode on the GPU)

The dict keys (`"state"`, `"action"`, …) in `fields` become the keys of each sample dict that the dataset yields.
For timestamp or duration timelines, pass `timeline_sampling=FixedRateSampling(rate_hz=…)` to define the sampling grid.
Each grid point takes the latest value recorded at or before it.
For integer timelines, omit `timeline_sampling`.
The sampling choice must match the timeline type; `shuffle_strategy` controls the order of the resulting samples.
Dataset construction checks the timeline and requested columns against the source's content-filtered schema without reading segment data.

#### Action chunks and history via `window`

`Field(window=(offset, …))` returns one value per explicit offset relative to the current index, instead of a single value.
Integer timelines use integral index-step offsets. Timestamp and duration timelines use seconds.

<picture>
  <img src="https://rerun.com/blog/data-layer-tax/vla-with-history.jpg" alt="Sample with non-uniform history showing the current row plus a windowed slice of preceding rows">
</picture>

snippet: howto/dataloader[window]

The example uses this to feed 50-step action chunks into the ACT policy.
With `VideoFrameDecoder`, a window returns one decoded frame per explicit offset as a `[T, 3, H, W]` tensor.
`VideoFrameDecoder(window_storage="view")` collects decoded RGB frames in a common frame buffer and returns views for contiguous windows.
Overlapping windows share storage, so treat them as read-only until collation.
For GPU training, `VideoFrameDecoder(output_format="yuv420p", window_storage="view")` instead returns compact YUV planes, shares decoded storage across overlapping windows, and defers RGB conversion until after device transfer.
With `ImageDecoder`, a window returns one decoded image per explicit offset as a `[T, C, H, W]` tensor.
`ImageDecoder` decodes the samples of a fetch block on several threads.
By default the CPUs available to the process are shared equally between the `DataLoader` workers, up to 8 threads per worker; pass `ImageDecoder(thread_count=…)` to set the number of threads per worker yourself.
With `NumericDecoder`, every resolved numeric-list row in a window must have the same width, producing a `[T, D]` tensor (including `[T, 1]` for a scalar component).
Variable-width window rows decode to `None` rather than being flattened and losing their time boundaries; the live iterable dataset treats that sample as missing.

Unwindowed variable-sized values such as point clouds remain supported as one tensor per sample.
Batch them with a custom `collate_fn` that pads and returns a mask, samples a fixed number of elements, or concatenates values and returns batch offsets.
Padding belongs in the collator because only it knows the maximum size of the actual training batch.

For CPU tensors, NumPy arrays, numbers, and YUV frames, `rerun.experimental.dataloader.PooledBatchCollator` reuses shared CPU buffers for worker-to-consumer batches on Linux.
It supports nested dictionaries, lists, and tuples with matching structure, shapes, and data types across samples.
Worker pooling requires `multiprocessing_context="spawn"` and PyTorch's `file_descriptor` sharing strategy.
With `num_workers=0`, it batches data without pooling and also works on other platforms.
Buffers are allocated on demand and returned to the pool after the consumer releases them.
Pool limits bound cached buffers per worker; retained batches and uncached fallback allocations can use additional memory.
It works with either dataset style; see the [pooled-batch example](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader_pooled_batches) for usage and ownership constraints.

Set `packed=True` to combine tensor fields into one shared buffer and use one parent-side pinning copy.
With worker processes, unpinned batches are `PackedBatch` dictionaries: a `dict` subclass containing the usual tensor fields and nested values.
When DataLoader performs accelerator pinning, it returns an ordinary dictionary with pinned tensor views.
PyTorch can disable pinning when no supported accelerator is available, even if `pin_memory=True`.
With `num_workers=0`, the collator returns an ordinary dictionary without pooling.
The training loop consumes batches directly in every case:

```python
from torch.utils.data import DataLoader

from rerun.experimental.dataloader import PooledBatchCollator

loader = DataLoader(
    dataset,
    batch_size=32,
    num_workers=4,
    multiprocessing_context="spawn",
    pin_memory=True,
    collate_fn=PooledBatchCollator(packed=True),
)

for batch in loader:
    train_step(batch)
```

Keep source tensors alive until non-blocking device transfers finish.

#### Video decoding is GOP-aware

A `VideoFrameDecoder` looks like a regular field from the outside, but decoding any one frame of compressed video requires running the codec from the previous keyframe forward through the target frame. The chain of frames the codec has to walk through is bounded by the [GOP](https://en.wikipedia.org/wiki/Group_of_pictures) length:

<picture>
  <img src="https://rerun.com/blog/data-layer-tax/sample-construction-with-gops.jpg" alt="Sample construction for a VLA model: each video frame requires decoding from the preceding keyframe forward">
</picture>

snippet: howto/dataloader[video_decoder]

The dataloader handles this transparently by looking up the prior keyframe, fetching the encoded samples from that keyframe through the requested outputs, and decoding them in order.
The video stream must include the sibling `VideoStream:is_keyframe` component.
If your recordings do not have it, run [`rerun rrd optimize`](../reference/cli.md#rerun-rrd-optimize) on them before registering, which derives it from the stream.
Variable GOP lengths are supported.
If no preceding keyframe exists, the video field is unresolved and live iterable loading applies the same `max_consecutive_skipped_samples` policy as other missing values.

For aligned data with known video keyframes, pass `timeline_sampling=TimeAlignedSampling(keyframe_interval=10)` to the dataset.
This uses exact-index reads for all fields instead of latest-at filling and calculates video decode starts using the declared interval.
The data must satisfy:

1. **An integer timeline.** The selected timeline uses integer frame numbers.
2. **Dense, zero-based indices.** Every selected field (scalars, state, actions, video) has one value or frame at each index `0, 1, 2, …`, with no gaps or null values.
3. **Known video keyframes.** Frames `0, K, 2K, …` are valid decode starting points; for `K=10`, frame 27 decodes from frame 20.
4. **A shared frame-number reference.** The same index refers to the same physical instant across fields.
   Every selected video and segment uses the same keyframe interval and origin.
5. **Integer field-window offsets.** Windows use whole-frame steps, such as `(-2, -1, 0)`.

Validate these properties when preparing the data; the loader does not scan the dataset to check them.
It checks each computed decode start's `is_keyframe` marker alongside the requested video data as it loads.
A missing or false marker makes that video field unresolved, so live iterable loading skips the sample under the same `max_consecutive_skipped_samples` policy as other missing values.
The default `timeline_sampling=None` preserves each field's filling behavior and discovers keyframes from the data.

To validate the keyframes of video imported from MP4 with `rerun.experimental.Mp4Reader` and not transcoded, `Mp4Reader.info()` gives the keyframe frame numbers and GOP sizes from the file's metadata, without decoding it.

To avoid CPU RGB conversion and reduce the size of decoded samples, keep video in YUV420 through collation.
`Yuv420Collator` is an optional convenience for applications whose other fields can use PyTorch's default collation:

snippet: howto/dataloader_performance[yuv_collator]

Applications can instead compose YUV handling into their own collator with `Yuv420Frame.stack`:

snippet: howto/dataloader_performance[custom_collate]

Call `to_rgb` in the training process rather than inside a `DataLoader` worker when converting on CUDA.

#### Choosing the right decoder

`VideoFrameDecoder` decodes video on the CPU with PyAV by default.
With `backend="torchcodec", device="cuda"`, it decodes on the GPU's hardware video decoder (NVDEC) instead.
For a sparse history such as `[0, 25, 50, 75, 100]`, NVDEC still decodes the reference frames but can skip copying them into output tensors.
This can make GPU decoding faster even for small frames.

The benchmark below includes the cost of copying every decoded frame, including references.
The table shows the GPU's frame rate divided by the CPU's, with 1 and 8 `DataLoader` workers: above 1× the GPU returns more frames per second.

| Video | Frames read | L4, 1 worker | L4, 8 workers | H100, 1 worker | H100, 8 workers | B200, 1 worker | B200, 8 workers |
|---|---|---|---|---|---|---|---|
| H.264, 400×300 | In order | 1.2× | 1.1× | 1.0× | 0.9× | 1.3× | 1.1× |
| H.264, 400×300 | At random | 1.0× | 0.9× | 0.8× | 0.7× | 1.1× | 0.8× |
| H.264, 1920×1080 | In order | 4.6× | 3.1× | 3.5× | 3.1× | 7.7× | 7.9× |
| H.264, 1920×1080 | At random | 3.3× | 2.2× | 2.4× | 2.2× | 5.7× | 4.9× |
| H.264, 3840×2160 | At random | 4.4× | 2.2× | 2.3× | 2.1× | 7.4× | 6.5× |
| HEVC, 1920×1080 | In order | 8.7× | 6.4× | 4.9× | 4.4× | 5.6× | 4.9× |
| HEVC, 1920×1080 | At random | 7.3× | 5.4× | 3.9× | 3.6× | 4.3× | 4.6× |
| AV1, 1920×1080 | In order | 8.6× | 5.8× | 1.1×¹ | 0.9×¹ | 6.3× | 5.4× |
| AV1, 1920×1080 | At random | 4.6× | 1.9× | 0.9×¹ | 0.9×¹ | 2.8× | 0.8× |
| AV1, 1920×1440, keyframe every 240 frames | At random | 6.7× | 3.8× | 0.8×¹ | 1.0×¹ | 2.3× | 1.4× |

"In order" reads blocks of consecutive frames, as block shuffle does.
"At random" decodes each frame from its keyframe, as sample shuffle and spaced-out frame history do.
Keyframes come every 10 frames at 400×300 and every 30 frames otherwise, unless stated.

¹ The H100's hardware video decoder doesn't support AV1, so torchcodec decodes AV1 on the CPU instead, at CPU speed and without raising an error.

- For small frames, compare both decoders with your observation history and worker count.
- Use the GPU for 1080p and larger, especially with HEVC and AV1.
  It also frees the CPU: with 8 workers it keeps about 2–4 cores busy instead of 7–8.
- Check that your GPU's NVDEC decodes your codec, for example by watching the decoder utilization in `nvidia-smi` while training.
- On the GPU, each `DataLoader` worker decodes in its own CUDA context: use `spawn` workers, `pin_memory=False`, and each rank's own device.

The table measures decoding alone, with nothing else running on the GPU.
When a model trains on the same GPU, GPU decoding can slow training down: the GPU switches between the workers' CUDA contexts and the training process's instead of running them together, so the workers' GPU work and the switches take time from training.
To read frames and transform them with nothing else on the GPU, for example when preprocessing a dataset, the gains above apply.
Before training with `device="cuda"`, compare training throughput with and without it.

These numbers come from torchcodec 1.0 and PyAV 15.1, both using FFmpeg 7.1, decoding synthetic video and converting each frame to RGB.
The CPU numbers use one core per worker on the same machine as the GPU, so they vary with that machine's CPU.

### Train on selected spans

Dataset-level curation chooses segments; span-level curation chooses intervals within them.
Resolve either selection into a `Curation` before sampling, then save its Arrow coordinates as the training manifest.
To curate whole segments, pass a dataset selection without an annotation table:

snippet: howto/dataloader[curate_recordings]

SQL can select segments through the catalog's DataFusion context.
For example, if segments have an `episode.success` property:

snippet: howto/dataloader[curate_sql]

To narrow the curation to annotated intervals, call its `filter_spans` and `exclude_spans` methods; see [Select spans for training](spans.md#select-spans-for-training).
The resulting intervals are the selected segments' ranges, intersected with every `filter_spans` selection and minus every `exclude_spans` selection.
Without them, the curation contains the selected segments' full timeline ranges.

Save the resolved output, then reload it against the full same dataset without reconstructing the recording-selection view:

snippet: howto/dataloader[save_curation]

Resolving a curation reads segment metadata, without fetching or validating training fields.
Intervals select sample anchor times; field windows may read earlier or later data in the same segment.
Content filters remain loader configuration and are not stored in the manifest.
Overlapping selections do not duplicate anchors, and video decoding may also read an earlier keyframe.
For local persistence, use `curation.write_parquet("training.parquet")` and `Curation.from_parquet(dataset_entry, "training.parquet")`.
Both dataset styles accept `DataSource(dataset_or_selection, curation=curation)` through their normal constructors.
Their `from_curation()` methods remain convenience wrappers.
The sampling choice must match the curation's timeline, just as it does for live loading.

The iterable loader computes sample order and rank/worker assignments deterministically from the curation and run settings.
Reproducing them requires unchanged source data, loader version, sampling and shuffle settings, seed, epoch, and rank/worker counts.
Use `set_epoch()` to change the shuffle between epochs.

### Choosing a dataset style

The dataloader provides both PyTorch dataset styles, `RerunIterableDataset` and `RerunMapDataset`.
They take the same `DataSource`, `index`, and `fields`, and produce the same sample dictionaries, apart from how they handle [missing values](#missing-values).

Which one to use depends on the server:

- **[Rerun DB](../rerun-db/overview.md):** use `RerunIterableDataset`.
- **[Rerun DB Local](../manage/rerun-db-local.md):** use `RerunIterableDataset` for faster loading, in particular with [`BlockShuffle`](#shuffling-and-fetch-locality), or `RerunMapDataset` when your `DataLoader` or sampler requires a map-style dataset.

The two differ in who decides which samples are read, and in what order:

- `RerunIterableDataset` decides itself, through its `shuffle_strategy`.
  Because it knows the whole epoch's order in advance, it can fetch in large blocks, fetch ahead of decoding, and keep reads contiguous.
- `RerunMapDataset` is told by the `DataLoader`'s sampler, one batch at a time, and fetches each batch when it is asked for.

To choose which segments and time ranges are sampled, pass a `DataSource` built from a filtered dataset, or a [curation](#train-on-selected-spans) to either dataset.
To change the order, subclass `ShuffleStrategy` and implement `epoch_order()`; the iterable dataset shards that order across workers and DDP ranks as it does for the built-in strategies.

On either server, `RerunMapDataset` also gives you individual samples outside a `DataLoader` (`dataset[i]`), for inspection, debugging, or spot checks.

#### How they differ

|                | `RerunIterableDataset`                                                | `RerunMapDataset`                                |
| -------------- | --------------------------------------------------------------------- | ------------------------------------------------ |
| Sample order   | Chosen by the dataset's `shuffle_strategy`                            | Chosen by the `DataLoader`'s sampler             |
| Fetching       | Blocks of `fetch_block_size` samples, fetched ahead in the background | One batch at a time, when the batch is requested |
| Missing values | The sample is skipped                                                 | The field is `None` in the returned sample       |
| DDP            | Shards across ranks itself; needs `join()` when run to exhaustion     | Uses `DistributedSampler`                        |

#### Why the iterable dataset is usually faster

- **It fetches ahead, in blocks.**
  A block of `fetch_block_size` samples (128 by default) is fetched with one set of queries, while the previous block is still being decoded.
  The map-style dataset issues those queries for every batch, and its worker waits for them before it can decode.
- **It can keep reads contiguous.**
  With [`BlockShuffle`](#shuffling-and-fetch-locality), each fetch typically reads one contiguous span of a segment, so stored data is read about once per epoch and each video GOP is decoded about once.
  A shuffled map-style batch scatters across all segments, so the same data is fetched again batch after batch, and almost every video frame is decoded from its own preceding keyframe.

This matters most on Rerun DB, where every query goes to a remote service and the data is read from object storage.
Consider `BlockShuffle(buffer_size=…)` for video-heavy datasets there.

#### Use either with a `DataLoader`

Wrap either dataset in `torch.utils.data.DataLoader`:

snippet: howto/dataloader[dataloader]

Call `ds.set_epoch(epoch)` on the iterable dataset to reseed its shuffle between epochs.
For DDP, the iterable dataset partitions the index list across ranks automatically.
With the map dataset, swap in `sampler=DistributedSampler(ds)` and call `sampler.set_epoch(epoch)` each epoch.

> [!WARNING]
> When a finite `RerunIterableDataset` is consumed to exhaustion under DDP, wrap the training loop in [`DistributedDataParallel.join()`](https://docs.pytorch.org/docs/stable/generated/torch.nn.parallel.DistributedDataParallel.html#torch.nn.parallel.DistributedDataParallel.join):
>
> ```python
> with model.join():
>     for batch in dataloader:
>         loss = train_step(model, batch)
>         loss.backward()
>         optimizer.step()
>         optimizer.zero_grad()
> ```
>
> Rank shards can differ slightly in size, and missing samples are skipped after sharding, so one rank may finish before another.
> Without `join()`, the remaining rank can wait forever in the next DDP collective.
> This also applies when Ray `TorchTrainer` wraps the model in DDP; see [Ray `TorchTrainer`](#ray-torchtrainer) for checkpointing there.
> `join()` is specific to DDP; FSDP and other distributed strategies need their own uneven-input handling or a training loop that provides the same number of steps to every rank.

### Missing values

`RerunIterableDataset` drops a sample when any decoder returns `None`.
It logs a warning for the first sample a worker skips for each field, naming the segment and index value, and again at the 10th, 100th, and so on.
The warnings go to the `rerun.experimental.dataloader` logger of the standard `logging` module.
`None` is the decoder contract for unresolved data; a valid zero-sized tensor is still yielded.
Null source rows and expected encoded-image or video decode failures are converted to `None`; a corrupt video GOP does not prevent later GOPs in the fetch block from decoding.
Custom decoders should return `None` for recoverable data errors; exceptions still propagate as decoder failures.
Set `max_consecutive_skipped_samples` to bound how many such samples each rank and `DataLoader` worker may skip in a row; a valid sample resets the count, and exceeding the limit raises `TooManySkippedSamplesError` with total and per-field counts.
The default is 1000; pass `None` to apply no limit, or 0 to fail on the first skipped sample.

Samples are partitioned across workers and DDP ranks before decoding, so uneven missing data can make their yielded sample counts differ.
Skipping does not replace samples or redistribute them between workers.
Use the DDP `join()` pattern above when consuming the dataset to exhaustion.

`RerunMapDataset` cannot skip a missing item without changing its stable index mapping, so its sample dictionary may contain `None` for an unresolved field.

`TooManySkippedSamplesError` is a `DataLoaderError`, the base class of the errors a dataset raises when it gives up on its own.
Every other failure, such as a decoder exception or a rejected token, propagates as the error it is.

### Measure pipeline performance

Each Rerun dataset automatically collects cumulative fetch and decode metrics across its `DataLoader` workers.
Use the standard PyTorch `DataLoader` and read the report from the dataset when needed.

snippet: howto/dataloader_performance[metrics]

`summary()` returns the available cumulative metrics as a flat dictionary:

```python
for batch in loader:
    train_step(batch)
print(dataset.metrics.summary())
```

The optional prefix makes the dictionary directly usable with experiment trackers:

```python
mlflow.log_metrics(dataset.metrics.summary(prefix="dataloader."), step=epoch)
wandb_run.log(dataset.metrics.summary(prefix="dataloader/"), step=epoch)
```

```python
before = dataset.metrics.snapshot()
for batch in loader:
    train_step(batch)
after = dataset.metrics.snapshot()

if (measurement := after.delta(before)) is not None:
    report = measurement.summary()
```

The compact report answers:

- `fetch_wait_fraction` and `decode_fraction`: whether the measured worker critical path is fetch- or decode-bound.
- `fetch_requests_per_sample`: merged direct HTTP range requests plus gRPC chunk fetch requests per fetched sample target.
- `fetch_request_merge_factor`: source chunk byte ranges represented by each merged direct HTTP range request.
- `decoded_frames_per_output_frame`: video decode amplification caused by GOP traversal.
- `skipped_samples`: live iterable samples dropped because at least one decoded field was unresolved.

Fetch wait measures only latency that background lookahead did not hide.
The merge factor describes only the direct HTTP path; requests per sample combines direct and gRPC chunk fetches and is omitted when neither path issued a request.
Fetched sample targets are counted when their fetch block completes, so shuffle buffers, DataLoader prefetching, skipped outputs, and early iterator termination do not bias the denominator.
Video decode amplification includes reference frames even when NVDEC skips copying them into output tensors.
Contiguous block fetching should approach `1.0`, while uniformly sampled positions in a GOP of length 10 average approximately `5.5`.
Skipped samples are counted once even when multiple fields are unresolved.

`dataset.metrics.issues()` breaks down what the dataset recovered from, by reason and field:

```python
for issue in dataset.metrics.issues():
    print(issue.reason, issue.outcome, issue.field, issue.count, issue.wait_secs)
# no_value skipped wrist_camera 1204 None
```

`no_value` counts the samples skipped because a field had no value, once for each such field.
Kinds of issue that never happened are left out, so an empty list means a clean run.
`RerunMapDataset` skips nothing, so a `None` in one of its samples is not counted as an issue.

### Shuffling and fetch locality

`RerunIterableDataset` takes a `shuffle_strategy` argument that controls the order samples are *fetched* in:

- `SampleShuffle()` (the default): every sample lands at an independent random position.
  A batch can contain samples from several segments, but separate fetches can read the same chunk or decode frames from the same video [group of pictures (GOP)](https://en.wikipedia.org/wiki/Group_of_pictures) several times.
- `BlockShuffle()`: cuts the sample space into fetch-sized blocks of consecutive samples (never crossing a segment boundary) and shuffles the block order, keeping the sample order within each block.
  Each fetch reads one contiguous span, so neighboring samples can share chunk reads and decoded video frames.
  It is the only strategy that takes a `buffer_size` — see below.
- `NoShuffle()`: natural order, maximal fetch locality, no randomness.

For video-heavy datasets, `BlockShuffle` can speed up epochs by an order of magnitude, because decoding one frame requires fetching its whole GOP: with scattered fetches the same GOP chunks are re-fetched over and over.

The trade-off of `BlockShuffle` is that consecutive samples now come from the same contiguous block, so batches are correlated.
`BlockShuffle(buffer_size=…)` is the second half of that strategy: decoded samples pass through a shuffle buffer of that size and leave it in random order, mixing samples from many blocks (and thus many segments) into each batch without changing which data is fetched when.
Randomization improves smoothly with buffer size: the residual chance that two samples in a batch come from the same block falls off roughly as `fetch_block_size / buffer_size`, so every doubling of the buffer halves the correlation.
A buffer of a few times `fetch_block_size × batch_size` already gets batches close to what a full per-sample shuffle would produce, and returns diminish from there.

The buffer holds *decoded* samples, exactly as your decoders produce them — full-resolution RGB frames or compact YUV planes for video fields, before any resizing you do in a `collate_fn`.
Budget `buffer_size × bytes_per_sample × num_workers`, because every DataLoader worker fills its own buffer: a few thousand video samples per worker runs to tens of gigabytes.
The other cost is startup latency.
Emission starts once `min_fill` samples are buffered, which defaults to half the buffer, so a large buffer delays the first batch by half its size.
Lower `min_fill` to shorten that warm-up; the buffer keeps filling while training runs either way, so steady-state mixing is unaffected.

Only `BlockShuffle` accepts a buffer, because it is the only strategy whose fetch order stays deliberately correlated.
With `SampleShuffle` the fetch order is already fully random, so re-shuffling it on emission would cost memory without any benefit.
With `NoShuffle` the buffer would only jumble nearby samples, which typically means reordering within a single segment, nowhere near the cross-segment mixing training needs.

snippet: howto/dataloader_performance[block_shuffle]

### Train

From there, the training loop is standard PyTorch:

snippet: howto/dataloader[train]

The full [LeRobot ACT example](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader) wires this up against three camera streams plus state and action chunks, and trains the policy end-to-end.

### Resume an interrupted epoch

`RerunDataLoader` is a `torch.utils.data.DataLoader` with `state_dict()` and `load_state_dict()`, so an interrupted run can continue the epoch from its last checkpoint.
It works with both `RerunIterableDataset` and `RerunMapDataset`.
The resumed run yields exactly the batches the interrupted run had not reached yet, in the same order.

Each `DataLoader` worker runs ahead of the training loop, so only the loader can tell how far training got.

```python
import torch
from rerun.experimental.dataloader import RerunDataLoader

loader = RerunDataLoader(ds, batch_size=8, num_workers=4)

start_epoch = 0
if checkpoint is not None:
    start_epoch = checkpoint["epoch"]
    loader.load_state_dict(checkpoint["loader"])

for epoch in range(start_epoch, num_epochs):
    ds.set_epoch(epoch)
    for batch in loader:
        train_step(model, batch)
        torch.save({"epoch": epoch, "loader": loader.state_dict(), …}, checkpoint_path)
```

The loader's state does not set the epoch, so save the epoch next to it and call `set_epoch` before resuming.
Call `load_state_dict` before the loader is first iterated.
`RerunDataLoader` needs the default `in_order=True`, so that batches reach the training loop in the order they were requested.

Always resume in the epoch the checkpoint was saved in, even if it was taken after that epoch's last batch.
The resumed loader then yields whatever is left of that epoch, possibly nothing, and the loop moves on to the next one.

Under DDP, every rank's loader has its own state; see [Train across processes](#train-across-processes).

#### With `RerunIterableDataset`

Samples that were waiting in the shuffle buffer when the checkpoint was taken are fetched again.

The resumed run must use the same setup as the interrupted one:

- the same epoch, set with `set_epoch`
- the same `num_workers` and DDP world size
- the same `fetch_block_size`, `seed`, and `shuffle_strategy`
- the same samples: the same recordings, curation, segment selection, and `timeline_sampling`

A mismatched setting raises an error.
Changes to the recorded data within those samples are not detected and can silently change what the resumed run yields.

A custom `ShuffleStrategy` must be a dataclass or implement `config()` to be resumed; `RerunDataLoader` raises for one that doesn't, so use a plain `DataLoader` for those.

#### With `RerunMapDataset`

The sampler decides the order, so the resumed loader draws the epoch's order from the sampler again and skips the batches the interrupted run had already received, without fetching them.

- A sampler that draws from a `torch.Generator`, such as the `RandomSampler` that `shuffle=True` creates, has that generator's state saved with the loader's.
  If the sampler has no generator, `RerunDataLoader` gives it one when it first draws, seeded from torch's global RNG.
- Any other sampler must draw the same order again for the same epoch.
  For `DistributedSampler`, call `sampler.set_epoch(epoch)` before resuming, as you would before any epoch.

The resumed run must use the same samples, sampler, batch size, and DDP world size; `num_workers` may differ.
If the sampler doesn't draw the same batches again, or the samples differ, resuming raises an error.
Changes to the recorded data within those samples are not detected.

### Train across processes

The same rules apply under DDP and the frameworks built on it:

- Each process builds its own dataset and `RerunDataLoader`.
  Don't hand the loader to the framework's data loader preparation: it would replace the `RerunDataLoader` with a loader that can't resume.
- `RerunIterableDataset` splits the samples across ranks itself.
  With `RerunMapDataset`, pass `sampler=DistributedSampler(ds)` to the loader.
- Each rank's loader is at its own position, so every rank saves and loads its own loader state, next to the framework's checkpoint.
- Resume with the same number of ranks: a loader state only loads on the rank that saved it.

Either way, the samples are split across all ranks of the default process group.
That is data parallelism, including FSDP and DeepSpeed ZeRO; under tensor or pipeline parallelism, the ranks of one model-parallel group would need the same batches, which neither dataset provides.

The examples below use `RerunIterableDataset`.
With `RerunMapDataset`, call `sampler.set_epoch(epoch)` where they call `ds.set_epoch(epoch)`.

A `DistributedSampler` gives every rank the same number of samples, so `RerunMapDataset` needs neither `join()` nor the `in_lockstep` below.
With `RerunIterableDataset`, rank shards can differ slightly in length.
Where the framework has no `join()`, or every rank must checkpoint at the same steps, stop all ranks at the same step instead, dropping the few batches by which the longer shards exceed the shortest one:

```python
import torch
import torch.distributed as dist


def in_lockstep(batches, device):
    """Yield batches until any rank runs out, so every rank takes the same number of steps."""
    it = iter(batches)
    while True:
        batch = next(it, None)
        has_batch = torch.tensor(int(batch is not None), device=device)
        dist.all_reduce(has_batch, op=dist.ReduceOp.MIN)
        if not has_batch:
            return
        yield batch
```

#### `accelerate`

Pass the model and optimizer to `accelerator.prepare`, but not the loader.
`accelerator.save_state` doesn't save a loader that skipped `prepare`, and `register_for_checkpointing` only saves the main process's state, so save each process's loader yourself:

```python
model, optimizer = accelerator.prepare(model, optimizer)
loader = RerunDataLoader(ds, batch_size=8, num_workers=4)
loader_file = f"loader_{accelerator.process_index}.pt"

start_epoch = 0
if resume_dir is not None:
    accelerator.load_state(resume_dir)
    checkpoint = torch.load(os.path.join(resume_dir, loader_file))
    start_epoch = checkpoint["epoch"]
    loader.load_state_dict(checkpoint["loader"])

for epoch in range(start_epoch, num_epochs):
    ds.set_epoch(epoch)
    with accelerator.join_uneven_inputs([model]):
        for batch in loader:
            …  # forward, backward, optimizer step
            if should_checkpoint:
                accelerator.save_state(checkpoint_dir)
                torch.save({"epoch": epoch, "loader": loader.state_dict()}, os.path.join(checkpoint_dir, loader_file))
```

#### DeepSpeed

Don't pass the dataset to `deepspeed.initialize` as `training_data`.
DeepSpeed has no `join()`, so iterate with `in_lockstep`.
`engine.save_checkpoint` keeps `client_state` from one rank only, so save each rank's loader to its own file.
Checkpoint at gradient accumulation boundaries: the loader state covers every micro-batch already received, but the gradients of an unfinished step are not saved.

```python
engine, *_ = deepspeed.initialize(model=model, …)
loader = RerunDataLoader(ds, batch_size=8, num_workers=4)
loader_file = f"loader_{engine.global_rank}.pt"

start_epoch = 0
if resume_dir is not None:
    engine.load_checkpoint(resume_dir, tag=tag)
    checkpoint = torch.load(os.path.join(resume_dir, tag, loader_file))
    start_epoch = checkpoint["epoch"]
    loader.load_state_dict(checkpoint["loader"])

for epoch in range(start_epoch, num_epochs):
    ds.set_epoch(epoch)
    for batch in in_lockstep(loader, engine.device):
        …  # forward, engine.backward, engine.step
        if should_checkpoint:  # at a gradient accumulation boundary
            engine.save_checkpoint(checkpoint_dir, tag=tag)
            torch.save({"epoch": epoch, "loader": loader.state_dict()}, os.path.join(checkpoint_dir, tag, loader_file))
```

#### Ray `TorchTrainer`

`TorchTrainer` runs `train_loop_per_worker` once per GPU, possibly on several machines:

- Build the dataset and loader inside `train_loop_per_worker`, and make sure every machine can reach the catalog.
  Rerun DB Local only accepts connections from its own machine by default, so start it with `rerun server --host 0.0.0.0` or `rr.server.Server(host="0.0.0.0")`.
- Don't pass the loader to `ray.train.torch.prepare_data_loader`.
- Reserve CPUs for the loader's workers through `ScalingConfig(resources_per_worker=…)`.
- Keep the number of Ray workers fixed: elastic training can't resume a loader.
- `ray.train.report` must be called the same number of times on every worker, so iterate with `in_lockstep`.

Every worker writes its loader state to its own file, and Ray merges the workers' directories into one checkpoint:

```python
def train_loop_per_worker(config: dict) -> None:
    ds = RerunIterableDataset(…)
    loader = RerunDataLoader(ds, batch_size=8, num_workers=4)
    loader_file = f"loader_{ray.train.get_context().get_world_rank()}.pt"

    start_epoch = 0
    if (checkpoint := ray.train.get_checkpoint()) is not None:
        with checkpoint.as_directory() as checkpoint_dir:
            state = torch.load(os.path.join(checkpoint_dir, loader_file))
        start_epoch = state["epoch"]
        loader.load_state_dict(state["loader"])

    for epoch in range(start_epoch, num_epochs):
        ds.set_epoch(epoch)
        for batch in in_lockstep(loader, ray.train.torch.get_device()):
            …  # train step
            if should_checkpoint:
                with tempfile.TemporaryDirectory() as checkpoint_dir:
                    torch.save({"epoch": epoch, "loader": loader.state_dict()}, os.path.join(checkpoint_dir, loader_file))
                    …  # model and optimizer, from rank 0
                    ray.train.report(metrics, checkpoint=ray.train.Checkpoint.from_directory(checkpoint_dir))
```

This loads data on the same machines that train.
Decoding on separate CPU-only machines would need [Ray Data](https://docs.ray.io/en/latest/data/data.html), which `RerunIterableDataset` does not integrate with.

## Limitations

For large-scale training (hundreds of recordings, multi-node), consider [Rerun DB](../rerun-db/overview.md), which offers a higher-performance backend than Rerun DB Local. <!-- TODO(RR-6462): update this Rerun DB description to the new branding -->

## References

- [LeRobot ACT training example](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader)
- [Train with `lerobot-train`](lerobot_train.md) (LeRobot's own training script, reading from a catalog)
- [`rerun.experimental.dataloader`](https://ref.rerun.io/docs/python/stable/experimental_dataloader/) API reference
- [The data layer tax in robot learning](https://rerun.com/blog/data-layer-tax) (figures used in this guide)
- [Export recordings to LeRobot datasets](lerobot_export.md) (inverse: Rerun → LeRobot dataset)
- [Comparison with LeRobot](../data-model/lerobot-comparison.md) (how LeRobot datasets map onto the Rerun data model)
