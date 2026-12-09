"""Legacy module path for unpickling Viewer objects and their result types."""

from __future__ import annotations

from .. import _viewer

ViewerClient = _viewer.Viewer


def __getattr__(name: str) -> object:
    return getattr(_viewer, name)
