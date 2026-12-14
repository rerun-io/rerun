from __future__ import annotations

import rerun.blueprint as rrb

from .blueprint_utils import assert_blueprint_contents_are_equal


def test_spatial2d_view_fit() -> None:
    """Various ways to stretch the visual bounds of a `Spatial2DView` blueprint."""

    bp1 = rrb.Spatial2DView(origin="image", visual_bounds=rrb.VisualBounds2D(fit="stretch"))
    bp2 = rrb.Spatial2DView(
        origin="image",
        visual_bounds=rrb.VisualBounds2D(fit=rrb.components.BoundsFit.Stretch),
    )

    assert_blueprint_contents_are_equal(bp1, bp2)
