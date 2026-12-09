---
title: "Partial blueprint edits with `Viewer.set_blueprint`"
type: misc
---

`rerun.Viewer.set_blueprint` takes `mode="partial"`, which writes only the fields it is given and leaves the rest of the blueprint as it is.
The default, `mode="full"`, still replaces the whole blueprint.
See [Drive a running Viewer from Python](../visualize/extend.md#drive-a-running-viewer-from-python).
