---
title: "Registering an RRD with several recordings registers only the first one"
hidden: true
type: breaking
---

### Registering an RRD with several recordings registers only the first one

An RRD file can hold several recordings.
When such a file is registered with a dataset, the open-source server (`rerun server`, `rr.server.Server`) now registers only the first recording written to the file, as Rerun Hub already does.
It used to register every recording, each as its own segment.
The server logs a warning when it leaves recordings out.
For a file written by `rerun rrd merge`, which recording comes first is unspecified.

A file with no recording at all is now refused, instead of registering nothing.

The Viewer is unaffected: opening an RRD with several recordings still loads all of them.
So are the datasets that the server loads when it starts, with `rerun server --dataset <dir>` or `rr.server.Server(datasets=…)`.

#### Migration

Before, registering `recordings.rrd` added one segment per recording it holds:

```python
dataset.register(["file:///data/recordings.rrd"]).wait()
```

After, write each recording to its own file, and register these files:

```python
from rerun.chunk import RrdReader

reader = RrdReader("/data/recordings.rrd")
uris = []
for recording in reader.recordings():
    path = f"/data/{recording.recording_id}.rrd"
    reader.stream(store=recording).write_rrd(
        path,
        application_id=recording.application_id,
        recording_id=recording.recording_id,
    )
    uris.append(f"file://{path}")

dataset.register(uris).wait()
```
