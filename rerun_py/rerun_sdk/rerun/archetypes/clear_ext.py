from __future__ import annotations

import warnings
from typing import TYPE_CHECKING, Any

from typing_extensions import deprecated

if TYPE_CHECKING:
    from .clear import Clear

# TODO(RR-6225): remove recursive clears
_RECURSIVE_DEPRECATION = "Recursive clears are deprecated. Log a flat clear, `rr.Clear()`, on each entity instead."


class ClearExt:
    """Extension for [Clear][rerun.archetypes.Clear]."""

    def __init__(
        self: Any,
        *,
        recursive: bool = False,
    ) -> None:
        """
        Create a new instance of the Clear archetype.

        Parameters
        ----------
        recursive:
             Whether to recursively clear all children.

             Recursive clears are deprecated and will be removed in a future release.
             Log a flat clear on each entity instead.

        """

        if recursive:
            warnings.warn(_RECURSIVE_DEPRECATION, DeprecationWarning, stacklevel=2)

        # Enforce named parameter and rename parameter to just `recursive`.
        self.__attrs_init__(is_recursive=recursive)

    @staticmethod
    def flat() -> Clear:
        """
        Returns a non-recursive clear archetype.

        This will empty all components of the associated entity at the logged timepoint.
        Children will be left untouched.
        """
        from .clear import Clear

        return Clear(recursive=False)

    @staticmethod
    @deprecated(_RECURSIVE_DEPRECATION)
    def recursive() -> Clear:
        """
        Returns a recursive clear archetype.

        This will empty all components of the associated entity at the logged timepoint, as well as
        all components of all its recursive children.
        """
        from .clear import Clear

        # `@deprecated` already warned, so skip `__init__`, which would warn a second time.
        clear = Clear.__new__(Clear)
        clear.__attrs_init__(is_recursive=True)
        return clear
