"""Support for running the SDK on Python 3.10, which lacks some of the stdlib additions of 3.11."""

from __future__ import annotations

import sys
from enum import Enum

if sys.version_info < (3, 11):

    class StrEnum(str, Enum):
        """Backport of `enum.StrEnum`: `str()` of a member returns its value."""

        def __str__(self) -> str:
            return str(self.value)

else:
    from enum import StrEnum as StrEnum


def add_note(err: BaseException, note: str) -> None:
    """
    Attach a note to an exception, like `BaseException.add_note`.

    On Python 3.10, the note is stored in `__notes__` but tracebacks do not print it.

    Parameters
    ----------
    err:
        The exception to annotate.
    note:
        The note to attach.

    """
    if sys.version_info < (3, 11):
        err.__notes__ = [*getattr(err, "__notes__", []), note]  # type: ignore[attr-defined]  # typeshed declares `__notes__` only for 3.11+
    else:
        err.add_note(note)
