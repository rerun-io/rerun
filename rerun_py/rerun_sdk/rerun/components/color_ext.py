from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from . import Color


class ColorExt:
    """Extension for [Color][rerun.components.Color]."""

    @staticmethod
    def from_string(s: str) -> Color:
        """
        Generate a random yet deterministic color based on a string.

        The color is guaranteed to be identical for the same input string.
        """

        import pyarrow as pa

        from ..chunk import Selector
        from . import Color

        # Uses the same hashing and color generation as the viewer's default colors.
        colors = Selector("color_for()").execute(pa.array([s], type=pa.string()))
        assert colors is not None
        return Color(colors[0].as_py())
