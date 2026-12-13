from __future__ import annotations

import warnings
from dataclasses import dataclass

from typing_extensions import deprecated


@dataclass(frozen=True)
class StorageLocation:
    """A storage location configured in this catalog deployment."""

    alias: str
    """Deployment-local alias accepted by `storage_location` during registration."""

    display_name: str | None
    region: str
    bucket_name: str
    """The base path on the server, without a URI scheme."""

    prefix: str | None
    """Object keys are relative to this prefix."""

    read_only: bool
    """The location forbids writes even if its credentials permit them."""


@dataclass(frozen=True)
class StorageLocations:
    """Storage locations and their file and table defaults."""

    locations: list[StorageLocation]
    file_default_alias: str
    """Alias used for files, such as recordings, when no storage location is specified."""

    table_default_alias: str
    """Alias used for tables when no storage location is specified."""

    # TODO(RR-6315): Remove the deprecated property.
    @property
    @deprecated("default_alias is deprecated; use file_default_alias or table_default_alias instead.")
    def default_alias(self) -> str:
        """Alias used for files, such as recordings, when no storage location is specified."""
        return self.file_default_alias

    def __repr__(self) -> str:
        if not self.locations:
            return "StorageLocations(empty)"

        labels = {self.file_default_alias: " (default)"}
        if self.table_default_alias != self.file_default_alias:
            labels = {self.file_default_alias: " (file default)", self.table_default_alias: " (table default)"}

        rows = [("Alias", "Name", "Region", "Bucket", "Prefix", "Access")]
        rows.extend(
            (
                location.alias + labels.get(location.alias, ""),
                location.display_name or "",
                location.region,
                location.bucket_name,
                location.prefix or "",
                "read-only" if location.read_only else "read-write",
            )
            for location in sorted(self.locations, key=lambda location: location.alias)
        )
        widths = [max(len(cell) for cell in column) for column in zip(*rows, strict=True)]
        lines = ["StorageLocations"]
        for index, row in enumerate(rows):
            lines.append("  " + "  ".join(cell.ljust(width) for cell, width in zip(row, widths, strict=True)).rstrip())
            if index == 0:
                lines.append("  " + "  ".join("-" * width for width in widths))
        return "\n".join(lines)


# TODO(RR-6315): Remove this resolver when object_store_config support ends.
def _resolve_storage_location(
    storage_location: str | None, object_store_config: str | None, *, stacklevel: int = 3
) -> str | None:
    if storage_location is not None and object_store_config is not None:
        raise ValueError("storage_location and object_store_config cannot both be supplied")
    if object_store_config is not None:
        warnings.warn(
            "object_store_config is deprecated; use storage_location instead.",
            DeprecationWarning,
            stacklevel=stacklevel,
        )
    return storage_location if storage_location is not None else object_store_config
