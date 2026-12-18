---
title: Compare dataloader metric snapshots
hidden: true
type: feature
---

### Compare dataloader metric snapshots

`dataset.metrics.snapshot()` now returns immutable cumulative dataloader metrics.
Call `later.delta(earlier)` to measure one training interval without resetting the collector or interfering with another metrics consumer.
It returns `None` when the snapshots cannot be compared; pass `raise_on_error=True` to raise `ValueError` instead.
Snapshots expose their raw counters, derived `summary()`, issue counts, elapsed time, and whether every active worker was read coherently.
