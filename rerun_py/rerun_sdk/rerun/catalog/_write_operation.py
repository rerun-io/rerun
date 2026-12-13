from __future__ import annotations

from dataclasses import dataclass
from threading import Lock
from typing import TYPE_CHECKING

from rerun._python_compatibility import StrEnum, add_note

if TYPE_CHECKING:
    from collections.abc import Callable

    from rerun_bindings import WriteOperationInternal


class WriteStatus(StrEnum):
    """The current phase or terminal outcome of a write."""

    FAILED = "failed"
    REGISTERING = "registering"
    SUCCEEDED = "succeeded"
    UPLOADING = "uploading"


@dataclass(frozen=True)
class WriteResult:
    """Result of a completed upload and registration."""

    segment_ids: list[str]
    """The IDs of the registered segments."""

    storage_url: str
    """The uploaded RRD's storage URL."""

    storage_location: str | None = None
    """The alias used for upload and registration, or None if the server reports no alias."""


class WriteOperation:
    """A finite upload followed by registration. Call `wait()` to query completion or raise errors."""

    def __init__(self, internal: WriteOperationInternal, configure: Callable[[list[str]], None] | None = None) -> None:
        self._internal = internal
        self._configure = configure
        self._lock = Lock()
        self._configuration_error: Exception | None = None

    def __repr__(self) -> str:
        return f"WriteOperation(status={self.status().value!r})"

    def status(self) -> WriteStatus:
        """Return the last observed status without querying the server. Use `wait()`, not polling, to confirm completion."""
        if self._configuration_error is not None:
            return WriteStatus.FAILED
        status = WriteStatus(self._internal.status())
        if status == WriteStatus.SUCCEEDED and self._configure is not None:
            return WriteStatus.REGISTERING
        return status

    def wait(self, timeout_secs: int | None = None) -> WriteResult:
        """
        Wait for the upload to finish, then for registration, or raise the write failure.

        `timeout_secs` bounds only the wait for server-side registration.
        The upload has no deadline: its duration depends on the payload size and the network.
        Use `status()` to see which phase the write is in.

        For assets and blueprints, only this call applies requested coverage, names, or defaults.
        If configuration fails, registration and any completed configuration steps are not rolled back.
        Correct the registered segments rather than uploading them again.
        A registration timeout or query error does not cancel the write; call `wait()` again to query completion.
        A failed registration is final: `status()` reports `FAILED`, and `wait()` raises the same error again.
        Interrupting this call (Ctrl-C) stops waiting but does not cancel the upload or registration.

        Parameters
        ----------
        timeout_secs
            Registration timeout in seconds. `None` uses the SDK's default timeout.

        """
        segment_ids, storage_url, storage_location = self._internal.wait(timeout_secs)
        # TODO(RR-6578): Configuration belongs in the write itself, not in `wait()`. Until then a
        # blueprint or asset is registered but unconfigured until the caller waits.
        # Concurrent or repeated waits must not reapply metadata after another caller edits it.
        with self._lock:
            if self._configuration_error is not None:
                raise self._configuration_error
            if self._configure is not None:
                try:
                    self._configure(segment_ids)
                except Exception as err:
                    add_note(
                        err,
                        f"Registration succeeded but configuration failed.\nSegments: {segment_ids!r}\nStorage URL: {storage_url}",
                    )
                    self._configuration_error = err
                    raise
                self._configure = None
        return WriteResult(segment_ids=segment_ids, storage_url=storage_url, storage_location=storage_location)
