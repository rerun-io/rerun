Train a [LeRobot](https://github.com/huggingface/lerobot) ACT policy using Rerun's experimental PyTorch dataloader, streaming trajectory data directly from a Rerun catalog.

For an explanation of the dataloader API and how the example fits together, see the [Train PyTorch models with the Rerun dataloader](https://rerun.com/docs/train/dataloader) how-to guide.

## Run the code

### 1. Install dependencies

This example has its own `uv` project, separate from the workspace `.venv`, because LeRobot requires
Python >=3.12 while the workspace supports older versions.

**Standalone** (sparse-checkout of just this directory, no local Rerun build):

```bash
uv sync --no-sources --no-dev
```

**Monorepo dev** (full repo checkout, editable local `rerun-sdk`):

```bash
cd examples/python/dataloader
RERUN_ALLOW_MISSING_BIN=1 uv sync
uv pip install ../../../rerun_py/rerun_dev_fixup
```

Then either `source .venv/bin/activate` or prefix subsequent commands with `uv run`.

### 2. Start a local Rerun server

In a separate terminal:

```bash
rerun server --temporary
```

This serves a Rerun server at `rerun+http://127.0.0.1:51234` (the default used by the scripts).

### 3. Prepare and register the dataset

Downloads a LeRobot dataset from HuggingFace, splits it into per-episode RRDs, and registers them as a dataset in the catalog.
The dataset-wide LeRobot metadata (feature shapes and normalization statistics) is written to a separate static RRD and registered once as an [asset](https://rerun.com/docs/manage/catalog-object-model#assets) of the dataset, rather than being copied into every episode:

```bash
uv run python prepare_dataset.py
```

Pass `--repo-id user/other_lerobot_ds` to use a different dataset, or `--catalog-url ""` to skip registration and only write local RRDs.

### 4. Train

```bash
uv run python train.py
```

The script reads the feature shapes and normalization statistics from the metadata asset, streams batches from the catalog, trains an ACT policy for a few epochs, and saves a checkpoint to `act_checkpoint/`.

It accepts a few CLI flags (run `uv run python train.py --help` for the full list):

```bash
uv run python train.py \
    --catalog-url rerun+http://127.0.0.1:51234 \
    --dataset rerun_so101-pick-and-place \
    --num-segments 3 \
    --epochs 5 \
    --batch-size 8 \
    --num-workers 8 \
    --lr 1e-5 \
    --checkpoint-dir act_checkpoint \
    --dataset-style iterable  # or "map"
```

Pass `--num-segments 0` to train on all segments in the dataset.

### 5. Train with `lerobot-train` (experimental)

LeRobot's own training script can also read a dataset from the catalog, with no export to a LeRobot dataset.
The `lerobot_rerun` package in this directory is a LeRobot storage backend, built on `RerunMapDataset`.
It trains from any dataset in which each segment is one episode, not only from one that was converted from LeRobot.

First describe the dataset: say which column is which LeRobot feature.
`describe_dataset.py` saves the frames to train on as a [curation](https://rerun.com/docs/train/dataloader#train-on-selected-spans), works out the shapes, computes the normalization statistics, and stores it all with the dataset.
For the dataset of step 3:

```bash
uv run python describe_dataset.py \
    --dataset rerun_so101-pick-and-place \
    --index frame_index \
    --fps 30 \
    --feature observation.state=/observation.state:Scalars:scalars \
    --feature action=/action:Scalars:scalars \
    --feature observation.images.laptop=/observation.images.laptop:VideoStream:sample \
    --feature observation.images.phone=/observation.images.phone:VideoStream:sample \
    --feature observation.images.side=/observation.images.side:VideoStream:sample \
    --task "Pick up the tape and put it on top of the ping-pong ball." \
    --curation lerobot-v1
```

- `--index` is the timeline to sample on.
  A timestamp or duration timeline is sampled every `1 / fps` seconds, counted from the timeline's zero, taking the latest value of every feature at that time.
  A frame can therefore hold a state that was logged after its camera image.
  A sequence timeline has one frame per index, and `--fps` must be its rate.
- `--curation` is a new tag for the saved frames.
  Each segment is one episode, from its first frame at which every feature has a value to its last frame.
  A saved curation cannot be replaced, so pass a new tag when you describe the dataset again.
- The features must have the names that LeRobot policies look for: `observation.state`, `action`, and `observation.images.<name>` for cameras.
- A camera is a `VideoStream` or an `EncodedImage` column. Every other column must hold numbers.
- Every episode gets the one `--task`.
- A feature keeps its latest value through later gaps.
  `describe_dataset.py` fails if a feature has no value at a frame, which happens where its value was cleared.
- For recordings of your own, run [`rerun rrd optimize`](https://rerun.com/docs/reference/cli#rerun-rrd-optimize) on them before registering: it compacts their chunks and derives the keyframe markers that video decoding needs.

Then train. LeRobot loads the backend through `--dataset.discover_packages_path`:

```bash
uv run python -m lerobot.scripts.lerobot_train \
    --dataset.discover_packages_path=lerobot_rerun \
    --dataset.root=rerun+http://127.0.0.1:51234 \
    --dataset.repo_id=rerun_so101-pick-and-place \
    --policy.type=act \
    --policy.push_to_hub=false
```

`--dataset.root` is the catalog URL and `--dataset.repo_id` is the name of the dataset in the catalog.
Other `lerobot-train` options work as usual, except `--dataset.streaming=true`, `--dataset.storage_options` and `--dataset.video_decoder_cache_size`, which this backend does not support.
Run it from this directory with `python -m`, so that Python can import `lerobot_rerun`.
This does not work in an environment that has `lancedb` installed: LeRobot asks its Lance backend to open the dataset first, and that backend rejects a catalog URL.

`lerobot-train` asks a storage backend for frames by index, so the backend fetches one batch at a time and loads slower than `train.py`, which uses `RerunIterableDataset`.

`uv run pytest` checks the backend against LeRobot's own reader, using a small LeRobot dataset from the Rerun repository.

### Training with traces

```sh
TELEMETRY_ENABLED=true OTEL_EXPORTER_OTLP_TRACES_ENDPOINT=http://localhost:4317 uv run python train.py
```
