---
title: Combine span selections on a curation
hidden: true
type: breaking
---

### Combine span selections on a curation

The experimental `Curation` has `filter_spans()` and `exclude_spans()` methods that keep or remove time spans, such as rows of a filtered `SpanTable.reader()`, so selections from several span tables combine into one training manifest.
`Curation.from_source()` no longer takes `spans`, and `SpanTable.to_curation_arrow()` is removed; narrow the curation instead.

Before:

```python
chosen = annotations.reader().filter(col("state") == "grasp")
coordinates = annotations.to_curation_arrow(chosen.to_arrow_table(), index="time")
curation = Curation.from_source(view, index="time", spans=coordinates)
curation = Curation.from_source(view, index="time", spans=other_curation)
```

After:

```python
chosen = annotations.reader().filter(col("state") == "grasp")
curation = Curation.from_source(view.filter_segments(chosen), index="time").filter_spans(chosen)
curation = Curation.from_source(view, index="time").filter_spans(other_curation)
```

Narrowing the view to the spans' segments first keeps `from_source` from reading the range of every other segment.

Wrap previously exported coordinates with `Curation.from_arrow(dataset, coordinates)` before passing them.
Overlapping and adjacent intervals are now merged, so `num_spans()` and the exported rows can differ from curations built with `spans`.
See [Select spans for training](../train/spans.md#select-spans-for-training).
