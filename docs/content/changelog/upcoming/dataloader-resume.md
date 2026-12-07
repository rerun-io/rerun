---
title: Resume the dataloader mid-epoch
hidden: true
type: feature
---

### Resume the dataloader mid-epoch

`RerunDataLoader` is a new `DataLoader` for `RerunIterableDataset` and `RerunMapDataset` that supports `state_dict()` and `load_state_dict()`, so an interrupted training run can [resume mid-epoch](../train/dataloader.md#resume-an-interrupted-epoch).
Like the rest of `rerun.experimental.dataloader`, it is experimental and may change.
`set_epoch()` now also reaches `DataLoader` workers that are already running, e.g. with `persistent_workers=True`.
