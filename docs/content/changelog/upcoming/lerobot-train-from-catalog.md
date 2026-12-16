---
title: "Train with `lerobot-train` from a Rerun catalog"
hidden: true
type: feature
---

### Train with `lerobot-train` from a Rerun catalog

The dataloader example can now also train with LeRobot's own `lerobot-train`, straight from a catalog dataset, with no export to a LeRobot dataset.
Its `describe_dataset.py` records which columns of a dataset are the LeRobot features, and `lerobot_rerun`, a LeRobot storage backend built on the experimental `RerunMapDataset`, reads them.
This is experimental example code.

Docs: ../train/lerobot_train.md
Example: https://github.com/rerun-io/rerun/tree/main/examples/python/dataloader
