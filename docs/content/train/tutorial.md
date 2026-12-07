---
title: "Tutorial: train with the dataloader"
order: 50
description: Stream recordings into a PyTorch DataLoader with the LeRobot ACT example
---

A Rerun [catalog](../manage/catalog-object-model.md) can feed training pipelines two ways:

- **Export to a training format.**
  The catalog exposes recordings as queryable DataFrames via [DataFusion](https://datafusion.apache.org/python/).
  Multi-rate sensor streams can be time-aligned and columns of interest extracted, with the result written to whatever format a training pipeline expects.
  See [Export recordings to LeRobot datasets](lerobot_export.md) for a worked example.
- **Train directly from the catalog.**
  The experimental [`rerun.experimental.dataloader`](https://ref.rerun.io/docs/python/stable/experimental_dataloader/) module wraps a catalog as iterable or map-style PyTorch datasets, with no intermediate export step.
  A sample is defined by a data source (a catalog dataset), an index timeline, and a set of fields, each decoded into a tensor.
  Windows over the index express action chunks and observation history.

This page takes the second way: it walks through streaming Rerun recordings directly into a PyTorch `DataLoader`, using the bundled [LeRobot ACT training example](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader) end-to-end.
For an explanation of the dataloader API itself — windowed action chunks, GOP-aware video decoding, DDP partitioning — see [Train PyTorch models with Rerun](dataloader.md).

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md), which offers a higher-performance backend for large-scale training ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).
>
> The `rerun.experimental.dataloader` module is provisional and will change between releases.

## Run the example

The example trains a [LeRobot ACT](https://tonyzhaozh.github.io/aloha/) policy on the [`rerun/so101-pick-and-place`](https://huggingface.co/datasets/rerun/so101-pick-and-place) dataset from HuggingFace.

### 1. Grab the example

Sparse-checkout just the example directory, without the rest of the Rerun repo:

```bash
git clone --filter=blob:none --sparse https://github.com/rerun-io/rerun.git
cd rerun
git sparse-checkout set examples/python/dataloader
cd examples/python/dataloader
```

### 2. Install

The example has its own `uv` project because LeRobot pins an incompatible `rerun-sdk`.
The additional arguments to uv sync allow you to run just this example without the full rerun repo setup.

```bash
uv sync --no-sources --no-dev
```

If you have the full Rerun monorepo checked out and want to develop against your local Rerun build, run instead:

```bash
RERUN_ALLOW_MISSING_BIN=1 uv sync
uv pip install ../../../rerun_py/rerun_dev_fixup
```

### 3. Start Rerun DB Local

In a separate terminal:

```bash
rerun server --temporary
```

### 4. Prepare and register the dataset

Downloads the dataset from HuggingFace, splits it into per-episode RRDs, and registers them with the catalog.
The dataset-wide metadata (feature shapes and normalization statistics) is registered alongside them as an asset of the dataset:

```bash
uv run python prepare_dataset.py
```

### 5. Train

```bash
uv run python train.py
```

The script streams batches from the catalog, trains an ACT policy for a few epochs, and saves a checkpoint to `act_checkpoint/`.

## References

- [Example source](https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader) — `prepare_dataset.py` and `train.py`
- [`rerun/so101-pick-and-place`](https://huggingface.co/datasets/rerun/so101-pick-and-place) — LeRobot dataset on HuggingFace
- [Train PyTorch models with Rerun](dataloader.md) — full how-to: windowing, video decoding, iterable vs. map style, DDP
