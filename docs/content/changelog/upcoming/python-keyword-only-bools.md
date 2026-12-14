---
title: Python bool parameters are keyword-only
type: breaking
---

### Python `bool` parameters are keyword-only

The `bool` parameters of these Python functions can no longer be passed by position.
Parameters that come after them are keyword-only too.
This stops a value from landing in a `bool` parameter by mistake, as in `rr.AnyValues("some_name")`.

- `rr.AnyValues` and `rr.AnyValues.columns`: `drop_untyped_nones`.
- `rr.DynamicArchetype` and `rr.DynamicArchetype.columns`: `drop_untyped_nones` and `components`.
- `rr.AnyBatchValue.column`: `drop_untyped_nones`.
- `rr.encodings.TensorData.numpy`: `force`.
- Every component and encoding batch, such as `rr.components.ColorBatch`: `strict`.
- `rr.urdf.UrdfJoint.compute_transform` and `rr.mjcf.MjcfJoint.compute_transform`: `clamp`.
- `rr.catalog.DatasetEntry.do_maintenance`: all parameters.
- `rr.notebook.Viewer.display`: `block_until_ready`.
- `rr.utilities.datafusion.collect_to_string_list`: `remove_nulls`.

A positional argument in one of these places now raises `TypeError`, also when strict mode is off.

```python
# Before
rr.DynamicArchetype("my_archetype", True, {"confidence": 0.5})
dataset.do_maintenance(True)

# After
rr.DynamicArchetype("my_archetype", drop_untyped_nones=True, components={"confidence": 0.5})
dataset.do_maintenance(optimize_indexes=True)
```
