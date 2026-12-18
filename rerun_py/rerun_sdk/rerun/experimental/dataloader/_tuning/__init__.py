"""
Controlled trials of a loader configuration, for tuning it with an agent.

`rerun mcp --toolsets dataloader` runs each trial in a fresh process, as
`python -m rerun.experimental.dataloader._tuning`, against a loader factory: a function that takes
a [`LoaderSettings`][] and returns the user's `DataLoader`, or a `(loader, dataset)` pair when the
training wraps it.
"""

from __future__ import annotations

from ._settings import LoaderSettings

__all__ = ["LoaderSettings"]
