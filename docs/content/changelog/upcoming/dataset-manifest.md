---
title: "`DatasetEntry.manifest()` is public again"
type: feature
---

### `DatasetEntry.manifest()` is public again

[`DatasetEntry.manifest()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.manifest), removed in 0.45, is back as a supported API.
It returns one row for each layer of each segment, where `segment_table()` returns one row per segment.
Use it to see what each layer contributes to a segment: its storage URL and storage location, size, properties, timeline ranges, and schema hash.

```python
from datafusion import col

dataset.manifest().filter(col("rerun_layer_name") == "base").select("rerun_segment_id", "rerun_schema_sha256")
```

See [Segment table and manifest](../manage/catalog-object-model.md#segment-table-and-manifest) for an example.

Compared to the method removed in 0.45, it has no `include_diagnostic_data` parameter and no `rerun_layer_type` column.
