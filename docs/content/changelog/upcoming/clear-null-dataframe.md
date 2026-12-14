---
title: A cleared cell is now null in dataframe queries
hidden: true
type: breaking
---

A [`Clear`](../reference/types/archetypes/clear.md) logged on a timeline now shows as null in dataframe queries, on the row at which it was logged.
This affects `dataset.reader()`, the dataframe view, and every other dataframe query.

Before, that one row showed an empty list, and every later row showed null.
Now a cleared cell is always null, and an empty list only means that an empty batch was logged.
The row of the `Clear` is still in the output.

This only changes the `Clear` archetype.
A component that was cleared by logging an empty batch to it, for example with `rr.Points2D.cleared()`, still shows as an empty list.

For example:

```python
rr.set_time("frame", sequence=1)
rr.log("points", rr.Points2D([[1, 1]]))
rr.set_time("frame", sequence=2)
rr.log("points", rr.Clear())
rr.set_time("frame", sequence=3)
rr.log("other", rr.Scalars(1.0))
```

```
# before
frame  /other:Scalars:scalars  /points:Points2D:positions
1      null                    [[1.0, 1.0]]
2      null                    []
3      [1.0]                   null

# after
frame  /other:Scalars:scalars  /points:Points2D:positions
1      null                    [[1.0, 1.0]]
2      null                    null
3      [1.0]                   null
```

Two things to check in code that reads cleared data:

- A filter that keeps the rows where a column is not null no longer returns the row of the `Clear`.
- A forward fill done after the query, such as pandas `ffill`, used to stop at the empty list.
  It now carries the old value past the `Clear`.
  Query with `fill_latest_at=True` instead, which stops at a `Clear`.

To tell a cleared cell from one where nothing was logged, query with `include_tombstone_columns=True`.
Without `fill_latest_at`, the `Clear:is_recursive` column of an entity has a value only on the rows at which a `Clear` was logged on that entity.
