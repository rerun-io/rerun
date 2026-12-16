---
title: Train with lerobot-train
order: 250
description: Train a LeRobot policy with LeRobot's own training script, reading from a Rerun catalog
---

LeRobot's own `lerobot-train` can train a policy from a dataset in a Rerun [catalog](../manage/catalog-object-model.md#catalog), with no export to a LeRobot dataset.
The [dataloader example](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader) includes `lerobot_rerun`, a LeRobot storage backend built on the [dataloader](dataloader.md)'s `RerunMapDataset`.
It trains from any dataset in which each segment is one episode.

> [!NOTE]
> **Experimental.** The backend is example code, and the dataloader API it builds on is provisional.
>
> `lerobot-train` reads a storage backend by index, so the backend uses the map-style `RerunMapDataset`.
> That works with LeRobot's own sampler, but it fetches one batch at a time and loads slower than `RerunIterableDataset`, most of all from [Rerun DB](../rerun-db/overview.md).
> See [Choosing a dataset style](dataloader.md#choosing-a-dataset-style) for the trade-offs, and use `RerunIterableDataset` in your own training loop when loading speed matters.

## Set up

Follow steps 1 to 4 of the [dataloader tutorial](tutorial.md) to install the example, start Rerun DB Local, and register the sample dataset.

## Describe the dataset

Tell LeRobot which columns of the dataset are its features.
`describe_dataset.py` stores that with the dataset, together with the frames to train on and the normalization statistics it computes:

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

`--index` is the timeline to sample frames on, and each `--feature` names a LeRobot feature and the column to read it from.
Cameras must be `VideoStream` or `EncodedImage` columns, and every other feature must hold numbers.
The [example README](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader#5-train-with-lerobot-train-experimental) explains each option.

## Train

```bash
uv run python -m lerobot.scripts.lerobot_train \
    --dataset.discover_packages_path=lerobot_rerun \
    --dataset.root=rerun+http://127.0.0.1:51234 \
    --dataset.repo_id=rerun_so101-pick-and-place \
    --policy.type=act \
    --policy.push_to_hub=false
```

`--dataset.root` is the catalog URL and `--dataset.repo_id` is the name of the dataset in the catalog.
`lerobot-train` saves its checkpoints under `outputs/train/`.

To train from your own recordings, register them to a dataset and describe them in the same way.
