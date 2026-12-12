from __future__ import annotations

import itertools
from typing import TYPE_CHECKING

import numpy as np
import rerun as rr
from rerun.components import PinholeProjectionBatch, ResolutionBatch, ViewCoordinatesBatch

if TYPE_CHECKING:
    import numpy.typing as npt
    from rerun.encodings import Mat3x3Like, Vec2DLike, ViewCoordinatesLike


def test_pinhole() -> None:
    image_from_cameras: list[Mat3x3Like] = [
        [[1, 2, 3], [4, 5, 6], [7, 8, 9]],
        [1, 2, 3, 4, 5, 6, 7, 8, 9],
        np.array([[1, 2, 3], [4, 5, 6], [7, 8, 9]]),
    ]
    resolutions: list[Vec2DLike] = [[1, 2], (1, 2), np.array([1, 2])]
    camera_xyzs: list[ViewCoordinatesLike | None] = [
        None,
        rr.archetypes.ViewCoordinates.RDF,
        rr.components.ViewCoordinates.RDF,
        [3, 2, 5],
    ]

    all_arrays = itertools.zip_longest(image_from_cameras, resolutions, camera_xyzs)

    for image_from_camera, resolution, camera_xyz in all_arrays:
        image_from_camera = image_from_camera if image_from_camera is not None else image_from_cameras[-1]

        print(
            f"rr.Pinhole(\n"
            f"    image_from_camera={image_from_camera!s}\n"
            f"    resolution={resolution!s}\n"
            f"    camera_xyz={camera_xyz!s}\n"
            f")",
        )
        arch = rr.Pinhole(image_from_camera=image_from_camera, resolution=resolution, camera_xyz=camera_xyz)
        print(f"{arch}\n")

        assert arch.image_from_camera == PinholeProjectionBatch._converter([1, 2, 3, 4, 5, 6, 7, 8, 9])
        assert arch.resolution == ResolutionBatch._converter([1, 2] if resolution is not None else None)
        assert arch.camera_xyz == ViewCoordinatesBatch._converter(
            rr.components.ViewCoordinates.RDF if camera_xyz is not None else None,
        )


def test_pinhole_numpy_scalar_focal_length() -> None:
    # Scalar focal lengths must be accepted whether they are python or numpy scalars,
    # e.g. an entry of a camera matrix `K[0, 0]` is an `np.float64`.
    expected = [[500.0, 0.0, 0.0, 0.0, 500.0, 0.0, 320.0, 240.0, 1.0]]

    focal_lengths: list[npt.ArrayLike] = [500, 500.0, np.int64(500), np.float32(500), np.float64(500)]

    for focal_length in focal_lengths:
        arch = rr.Pinhole(focal_length=focal_length, width=640, height=480)
        assert arch.image_from_camera is not None, f"focal_length={focal_length!r} ({type(focal_length)})"
        assert arch.image_from_camera.as_arrow_array().to_pylist() == expected, f"{focal_length!r}"


def test_pinhole_focal_length_single_element_array() -> None:
    expected = [[500.0, 0.0, 0.0, 0.0, 500.0, 0.0, 320.0, 240.0, 1.0]]
    focal_lengths: list[npt.ArrayLike] = [[500.0], np.array([500], dtype=np.float32)]
    for focal_length in focal_lengths:
        arch = rr.Pinhole(focal_length=focal_length, width=640, height=480)
        assert arch.image_from_camera is not None, f"{focal_length!r}"
        assert arch.image_from_camera.as_arrow_array().to_pylist() == expected, f"{focal_length!r}"


def test_pinhole_focal_length_pair() -> None:
    focal_lengths: list[npt.ArrayLike] = [(500, 600), np.array([500, 600], dtype=np.float32)]
    for focal_length in focal_lengths:
        arch = rr.Pinhole(focal_length=focal_length, width=640, height=480)
        assert arch.image_from_camera is not None
        assert arch.image_from_camera.as_arrow_array().to_pylist() == [[500, 0, 0, 0, 600, 0, 320, 240, 1]]


if __name__ == "__main__":
    test_pinhole()
