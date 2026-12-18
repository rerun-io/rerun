---
title: The previous dataset-query pipeline is removed
hidden: true
type: breaking
---

### The previous dataset-query pipeline is removed

The streaming pipeline, the default since 0.41, now runs every dataset query.
The previous ("v1") pipeline and its settings are gone, and setting any of them logs a warning:

```bash
# Before
RERUN_DATAFRAME_PIPELINE=v1
RERUN_PIPELINE_BUDGET_MAX=512MiB

# After
RERUN_DATAFRAME_WINDOW_BYTES=512MiB
```

* `RERUN_DATAFRAME_PIPELINE=v1` runs the streaming pipeline.
* `RERUN_PIPELINE_BUDGET_MIN`, `RERUN_PIPELINE_BUDGET_MAX`, `RERUN_PIPELINE_BUDGET_FRACTION`, `RERUN_SEGMENT_ADMISSION_CAP`, and `RERUN_ADAPTIVE_SEGMENT_ADMISSION` have no effect.
  Tune the streaming pipeline with `RERUN_DATAFRAME_WINDOW_BYTES` (memory window per partition, default 512 MiB) and `RERUN_DATAFRAME_FETCH_CONCURRENCY` (concurrent fetches per partition, default 24) instead.
