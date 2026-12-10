---
title: Transforms for multi-DOF joints of MJCF and URDF models
type: feature
---

### Transforms for multi-DOF joints of MJCF and URDF models

In the Python SDK, `MjcfJoint` and `UrdfJoint` can now compute transforms for joints with several degrees of freedom: MJCF `ball` and `free` joints, and URDF `floating`, `planar` and `spherical` joints.
`compute_transform()` takes the joint's values as a sequence, and `compute_transform_columns()` as an array with one row per time step.
MJCF joints take their slice of MuJoCo's `qpos` as it is.
See [Ball and free joints](../convert/mjcf.md#ball-and-free-joints) and [Floating, planar and spherical joints](../convert/urdf.md#floating-planar-and-spherical-joints).

**Breaking:** passing a single value to one of these joints in `compute_transform()` or `compute_transform_columns()` now raises `ValueError` instead of `NotImplementedError`.
If you caught `NotImplementedError` to skip these joints, pass the joint's values instead:

```python
# Before
try:
    rec.log("transforms", joint.compute_transform(data.joint(joint.name).qpos[0]))
except NotImplementedError:
    pass  # ball or free joint

# After
rec.log("transforms", joint.compute_transform(data.joint(joint.name).qpos))
```

Joints with a single degree of freedom are unaffected.
