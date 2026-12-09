---
title: "Python: `ViewerClient` is now `rerun.Viewer` and no longer marked experimental"
type: feature
---

### Python: `ViewerClient` is now `rerun.Viewer` and no longer marked experimental

The Python API for [controlling a running Viewer](../visualize/extend.md#drive-a-running-viewer-from-python) is no longer experimental.
Replace `rerun.experimental.ViewerClient` with `rerun.Viewer`, the methods are unchanged.
The old name still refers to the same class, but accessing it emits a `DeprecationWarning` and it will be removed in a future release.
