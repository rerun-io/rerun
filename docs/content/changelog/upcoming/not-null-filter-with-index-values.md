---
title: "A not-null filter on a dataframe query now always matches the rows it returns"
type: breaking
---

A not-null filter on a component column of a dataset reader now returns the rows of the same query without the filter, minus the rows on which that column is null.
With `fill_latest_at=True`, a filled cell is not null, so the filter only drops the rows on which the column has no value yet.
This is what [aligning columns on a common clock](../process/time_alignment.md) relies on.

For example, take a segment that logs `/gripper` at frames 10 and 30, and `/imu` at frame 20, and filter on `/gripper`:

```python
df = dataset.reader(index="frame_nr", fill_latest_at=True)
df = df.filter(col("/gripper:Scalars:scalars").is_not_null())
```

| Reader arguments | Frames before | Frames now |
|---|---|---|
| `fill_latest_at=True` | 10, 30 | 10, 20, 30 |
| `using_index_values=[5, 10, 20, 30], fill_latest_at=True` | 5, 10, 20, 30 | 10, 20, 30 |
| `using_index_values=[5, 10, 20, 30]` | 5, 10, 20, 30 | 10, 30 |
| none | 10, 30 | 10, 30 |

With `using_index_values`, the filter used to be ignored.
With `fill_latest_at=True` and no `using_index_values`, the rows on which the column is filled used to be dropped, so such a query now returns more rows than before.

To keep getting one row per logged value of a column, with the other columns filled, read the column's index values without fill and sample at them:

```python
logged = (
    dataset
    .reader(index="frame_nr")
    .filter(col("/gripper:Scalars:scalars").is_not_null())
    .select("rerun_segment_id", "frame_nr")
)
df = dataset.reader(index="frame_nr", using_index_values=logged, fill_latest_at=True)
```

A column with a static value is never null, so a not-null filter on it now keeps every row.

In Rust, `QueryExpression::filtered_is_not_null` is now an `Option<NotNullFilter>`, which holds the column and a `NotNullFilterMode`.
`NotNullFilter::new` uses `NotNullFilterMode::OwnIndexValues`, which keeps the earlier meaning of `filtered_is_not_null`: a row only at the index values where the column itself has a value.
Combined with `using_index_values`, `filtered_is_not_null` now drops the sampled index values where that is not the case, instead of being ignored.
`NotNullFilterMode::AfterFill` gives the rows the Python filter returns.
