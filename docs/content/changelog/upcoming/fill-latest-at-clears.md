---
title: Latest-at fill no longer brings back cleared data
hidden: true
type: misc
---

### Latest-at fill no longer brings back cleared data

A dataframe query with `fill_latest_at=True` ignored a `Clear` logged on an entity, and showed the value from before the `Clear` again on every later row.
This affected `dataset.reader()` and `ChunkStore.reader()`.
Those cells are now null until a new value is logged, which is also what the viewer shows.
