---
title: The dataloader says what it skipped
hidden: true
type: feature
---

### The dataloader says what it skipped

`dataset.metrics.issues()` now lists [everything a dataset recovered from](../train/dataloader.md#measure-pipeline-performance), by reason and field, such as the samples it skipped because a field had no value.

`RerunIterableDataset` now reports a skipped sample through the `rerun.experimental.dataloader` logger instead of `warnings.warn`.
The first skip for each field names the segment and index value, and later ones are logged at the 10th, 100th, and so on.
A warning filter such as `-W error::RuntimeWarning` therefore no longer fails a run that skips a sample; pass `max_consecutive_skipped_samples=0` to raise on the first skipped sample.

Exceeding `max_consecutive_skipped_samples` now raises `TooManySkippedSamplesError`, a `DataLoaderError`: the base class of the errors a dataset raises when it gives up on its own.
Other failures, such as a rejected token, still propagate as the error they are.
Like the rest of `rerun.experimental.dataloader`, this is experimental and may change.
