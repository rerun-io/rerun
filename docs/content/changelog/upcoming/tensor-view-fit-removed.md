---
title: TensorViewFit is replaced
hidden: true
type: breaking
---

### `TensorViewFit` is replaced

The blueprint archetype `TensorViewFit` and the component `ViewFit` are removed.
The `VisualBounds2D` of the [tensor](../reference/types/views/tensor_view.md) and 2D views now has a `fit` field.
The tensor view always starts out showing the whole slice.

| Before | After |
|---|---|
| `view_fit="fill"` | `visual_bounds=rrb.VisualBounds2D(fit="stretch")` |
| `view_fit="fillkeepaspectratio"` | the default |
| `view_fit="original"` | no replacement |

Before:

```python
rrb.TensorView(view_fit="fill")
```

After:

```python
rrb.TensorView(visual_bounds=rrb.VisualBounds2D(fit="stretch"))
```
