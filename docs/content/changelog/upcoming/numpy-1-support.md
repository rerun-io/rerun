---
title: The Python logging APIs support Numpy 1.26
hidden: true
type: misc
---

### The Python logging APIs support Numpy 1.26

The logging and chunk processing APIs of `rerun-sdk` now work with NumPy 1.26 or newer, so `rerun-sdk` installs alongside ROS 2 Jazzy and Kilted and other packages that still require NumPy 1, without `pip install --no-deps`.
With NumPy 1, run `pip install 'rerun-sdk[numpy1]'`, which also picks a pyarrow that works with NumPy 1.
A plain `pip install rerun-sdk` no longer upgrades an existing NumPy 1 to NumPy 2, so it can now pair NumPy 1 with an incompatible pyarrow; `import rerun` then explains how to fix it.
The catalog and dataloader APIs still require NumPy 2 or newer, so the `catalog`, `dataloader` and `all` extras that install them do too.
See [Python installation](../getting-started/install-rerun/python.md#requirements).
