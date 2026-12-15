---
title: Choose which recording of a file a dataset write uploads
type: misc
---

`DatasetEntry.write_segments()`, `write_blueprint()`, `write_asset()`, and `Segment.write_layer()` take a `store` argument to choose which recording of a file to upload, instead of the first one.
See [Files that hold several recordings](../manage/write-data.md#files-that-hold-several-recordings).
