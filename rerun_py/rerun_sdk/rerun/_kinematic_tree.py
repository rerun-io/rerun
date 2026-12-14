"""The parts of `rerun.urdf` and `rerun.mjcf` that do not depend on the model format."""

from __future__ import annotations

import warnings
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import numpy.typing as npt
    import pyarrow as pa

    from rerun_bindings import _MjcfJointInternal, _MjcfTreeInternal, _UrdfJointInternal, _UrdfTreeInternal

    from . import Transform3D
    from ._baseclasses import ComponentColumnList
    from .chunk import LazyChunkStream
    from .recording_stream import RecordingStream


class _KinematicJoint:
    def __init__(self, inner: _UrdfJointInternal | _MjcfJointInternal) -> None:
        self._inner = inner

    @property
    def num_values(self) -> int:
        """
        The number of values that pose this joint.

        This is 1 for joints with a single degree of freedom, 0 for fixed URDF joints, and larger for the joints
        described in `compute_transform`.
        """
        return self._inner.num_values

    def compute_transform(self, value: npt.ArrayLike, *, clamp: bool = True) -> Transform3D:
        """
        Compute a Transform3D for this joint at the given value.

        Parameters
        ----------
        value:
            Joint value: an angle in radians for rotating joints, or a distance in meters for sliding joints.
            Joints with several degrees of freedom take `num_values` values:

            * MJCF `ball`: the rotation as a quaternion `qw, qx, qy, qz`.
            * MJCF `free`: the position `x, y, z`, followed by the rotation as a quaternion `qw, qx, qy, qz`.
            * URDF `spherical`: the rotation as a quaternion `qx, qy, qz, qw`.
            * URDF `floating`: the position `x, y, z`, followed by the rotation as a quaternion `qx, qy, qz, qw`.
            * URDF `planar`: `x, y, theta`, the position in the plane perpendicular to the joint axis,
              and the angle about the axis.

            The MJCF layouts are those of MuJoCo's `qpos`, so a joint's slice of `qpos` can be passed as is.
            Quaternions do not have to be normalized.

            Values outside limits are clamped with a warning if `clamp` is True.
        clamp:
            Whether to clamp & warn about values outside joint limits.

        Returns
        -------
        Transform3D
            Transform with rotation, translation, parent_frame, and child_frame ready to log.

        """
        import numpy as np

        from . import Transform3D
        from .encodings import Quaternion

        values = np.atleast_1d(np.asarray(value, dtype=np.float64))
        if values.ndim != 1:
            raise ValueError(f"Expected a single value or a 1D array of joint values, got shape {values.shape}")

        result = self._inner.compute_transform(values.tolist(), clamp=clamp)

        for warning in result["warnings"]:
            warnings.warn(warning, UserWarning, stacklevel=2)

        return Transform3D(
            quaternion=Quaternion(xyzw=result["quaternion_xyzw"]),
            translation=result["translation"],
            parent_frame=result["parent_frame"],
            child_frame=result["child_frame"],
        )

    def compute_transform_columns(self, values: npt.ArrayLike, *, clamp: bool = True) -> ComponentColumnList:
        """
        Compute transforms for this joint at multiple values, returning columnar data for use with `send_columns`.

        Parameters
        ----------
        values:
            Joint values, one row per transform.
            For joints with a single degree of freedom this is a sequence of `N` values: angles in radians
            for rotating joints, or distances in meters for sliding joints.
            For joints with several degrees of freedom this is an array of shape
            `(N, num_values)`, with the layout described in `compute_transform`.
            Values outside limits are clamped with a warning if `clamp` is True.
        clamp:
            Whether to clamp & warn about values outside joint limits.

        Returns
        -------
        ComponentColumnList
            Columnar transform data ready for use with [`rerun.send_columns`][].

        """
        import numpy as np

        from . import Transform3D

        rows = np.asarray(values, dtype=np.float64)
        if rows.ndim == 1:
            rows = rows.reshape(-1, 1)
        elif rows.ndim != 2:
            raise ValueError(f"Expected a 1D or 2D array of joint values, got shape {rows.shape}")

        result = self._inner.compute_transform_columns(np.ascontiguousarray(rows), clamp=clamp)

        for warning in result["warnings"]:
            warnings.warn(warning, UserWarning, stacklevel=2)

        return Transform3D.columns(
            translation=result["translations"],
            quaternion=result["quaternions_xyzw"],
            parent_frame=[result["parent_frame"]] * len(rows),
            child_frame=[result["child_frame"]] * len(rows),
        )

    def __repr__(self) -> str:
        return self._inner.__repr__()


class _KinematicTree:
    def __init__(self, inner: _UrdfTreeInternal | _MjcfTreeInternal) -> None:
        self._inner = inner

    @property
    def name(self) -> str:
        """Name of the model."""
        return self._inner.name

    @property
    def frame_prefix(self) -> str | None:
        """The frame prefix, if set."""
        return self._inner.frame_prefix

    def log_to_recording(self, recording: RecordingStream | None = None) -> None:
        """
        Log the full model (geometry + static transforms) to a recording stream.

        This can be used as alternative to [`rerun.log_file_from_path`][],
        especially in cases where you need the extra configuration options of loading the model yourself
        (e.g. `frame_prefix` for multi-robot setups).

        Parameters
        ----------
        recording:
            The recording stream to log to. If `None`, the current active recording is used.

        """
        self._inner.log(recording.to_native() if recording is not None else None)

    def stream(self, *, include_joint_transforms: bool = True) -> LazyChunkStream:
        """
        Return a lazy stream over chunks emitted from this model.

        Parameters
        ----------
        include_joint_transforms:
            Whether to include the static joint transforms of the model's reference configuration.

        """
        from .chunk import LazyChunkStream

        return LazyChunkStream(self._inner.stream(include_joint_transforms=include_joint_transforms))

    def compute_joint_transform_batches(
        self,
        names: pa.Array,
        values: pa.Array,
        *,
        clamp: bool = False,
    ) -> pa.Array:
        """
        Compute batches of 3D transform components from Arrow list arrays containing joint names and values.

        `names` must be a `ListArray` with `Utf8` values.
        `values` must be a `ListArray` with values castable to `Float64`.

        The output is a `ListArray` with `translation`, `quaternion`, `parent_frame`, and
        `child_frame` fields and the same outer row count as the inputs.
        Each output row has one transform per named joint, in order.

        Note: this is intended as a helper for lens pipelines, where you would usually pipe this output
        through an additional lens that scatters each batch into final `Transform3D` component rows.

        Parameters
        ----------
        names:
            Joint names for each row.
        values:
            Joint values for each row.
        clamp:
            Whether to clamp & warn about values outside joint limits.

        Returns
        -------
        pa.Array
            Transform batches with one outer row for each input row.

        """
        return self._inner.compute_joint_transform_batches(names, values, clamp=clamp)

    def __repr__(self) -> str:
        return self._inner.__repr__()
