---
title: "Partial blueprint edits with `ViewerClient.set_blueprint`"
type: misc
---

The experimental `ViewerClient.set_blueprint` takes `mode="partial"`, which writes only the fields it is given and leaves the rest of the blueprint as it is.
The default, `mode="full"`, still replaces the whole blueprint.
See [Drive a running Viewer from Python](../visualize/extend.md#drive-a-running-viewer-from-python).
