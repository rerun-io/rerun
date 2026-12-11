---
title: Writes land under `__files__` in the storage location
type: misc
---

`write_segments()`, `write_asset()`, and `write_blueprint()` now store uploaded files under `__files__/` in the storage location, so `storage_prefix="robot-01"` writes to `__files__/robot-01/<id>.rrd`.
Data you stage with `client.stage()` keeps the exact key you pass.
See [Storage locations](../manage/storage-locations.md#choose-where-to-write).
