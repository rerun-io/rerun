---
title: Choose which recording of an RRD to register
hidden: true
type: feature
---

### Choose which recording of an RRD to register

`DatasetEntry.register()` takes an optional `store` list, one item per URI, to choose which recording of each RRD is registered, instead of the first one.
Repeat a URI once per recording to register every recording of a file:

```python
from rerun.chunk import RrdReader

recordings = RrdReader("/data/recordings.rrd").recordings()
dataset.register(
    ["file:///data/recordings.rrd"] * len(recordings),
    store=recordings,
).wait()
```

`DatasetEntry.write_segments()`, `write_blueprint()`, `write_asset()` and `Segment.write_layer()`, which upload a local file and register it, take a single `store` too: see [Files that hold several recordings](../manage/write-data.md#files-that-hold-several-recordings).

It requires Rerun DB Local 0.45 or Rerun DB 0.21 or later.
See [How can I register a file that holds several recordings?](../manage/layers.md#how-can-i-register-a-file-that-holds-several-recordings) for the details, including which older SDKs and Viewers can still read the dataset.
