---
title: Static clears now apply in dataframe queries
hidden: true
type: breaking
---

A [`Clear`](../reference/types/archetypes/clear.md) logged as static now hides data in dataframe queries the same way it does in the viewer.
This affects `dataset.reader()`, the dataframe view, and every other dataframe query.

Before, a static `Clear` on an entity had no effect on the temporal data of that entity in a dataframe: the rows still showed their values.
Now that data is gone from the dataframe, and so are the static values logged before the `Clear`.
The cells are null, and the cleared data adds no rows: an index value that only the cleared entity logged at is no longer in the output.
Static data logged after the `Clear` still shows.

For example:

```python
rr.set_time("frame", sequence=1)
rr.log("points", rr.Points2D([[1, 1]]))
rr.log("boxes", rr.Boxes2D(sizes=[[2, 2]]))
rr.set_time("frame", sequence=2)
rr.log("points", rr.Points2D([[3, 3]]))
rr.log("points", rr.Clear(recursive=False), static=True)
```

```
# before
frame  /boxes:Boxes2D:half_sizes  /points:Points2D:positions
1      [[1.0, 1.0]]               [[1.0, 1.0]]
2      null                       [[3.0, 3.0]]

# after
frame  /boxes:Boxes2D:half_sizes  /points:Points2D:positions
1      [[1.0, 1.0]]               null
```

If you read data back from under a static `Clear`, log the `Clear` on a timeline instead, or stop logging it.
