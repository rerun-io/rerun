from __future__ import annotations

from typing import Any

from rerun_bindings import (
    AlreadyExistsError as AlreadyExistsError,
    ChunkNotIndexedError as ChunkNotIndexedError,
    ComponentColumnDescriptor as ComponentColumnDescriptor,
    ComponentColumnSelector as ComponentColumnSelector,
    EntryId as EntryId,
    EntryKind as EntryKind,
    IndexColumnDescriptor as IndexColumnDescriptor,
    IndexColumnSelector as IndexColumnSelector,
    NotFoundError as NotFoundError,
)
from rerun_bindings.types import (
    IndexValuesLike as IndexValuesLike,
)

from ._catalog_client import CatalogClient as CatalogClient, VersionInfo as VersionInfo
from ._chunk_indexing_policy import ChunkIndexingPolicy as ChunkIndexingPolicy
from ._content_filter import ContentFilter as ContentFilter
from ._dataset_info import (
    DatasetInfo as DatasetInfo,
    LayerInfo as LayerInfo,
    TimelineInfo as TimelineInfo,
    TimelineKind as TimelineKind,
)
from ._dataset_policy_handle import DatasetPolicyHandle as DatasetPolicyHandle
from ._entry import (
    DatasetEntry as DatasetEntry,
    DatasetQueryScope as DatasetQueryScope,
    DatasetSelection as DatasetSelection,
    Entry as Entry,
    OnDuplicateSegmentLayer as OnDuplicateSegmentLayer,
    TableEntry as TableEntry,
)
from ._layer import Layer as Layer
from ._location import StorageLocation as StorageLocation, StorageLocations as StorageLocations
from ._registered_blueprint import RegisteredBlueprint as RegisteredBlueprint
from ._registration_handle import (
    RegistrationOperation as RegistrationOperation,
    RegistrationResult as RegistrationResult,
    SegmentRegistrationResult as SegmentRegistrationResult,
)
from ._schema import Schema as Schema
from ._segment import Segment as Segment
from ._unregistration_handle import (
    UnregistrationHandle as UnregistrationHandle,
)
from ._write_operation import WriteOperation as WriteOperation, WriteResult as WriteResult, WriteStatus as WriteStatus


# Type checkers give every forwarded name this return type, so it must be `Any` (PEP 562).
def __getattr__(name: str) -> Any:  # noqa: ANN401
    """Lazy module-level attribute lookup for deprecated aliases (see PEP 562)."""
    if name == "RegistrationHandle":
        import warnings

        warnings.warn(
            "`rerun.catalog.RegistrationHandle` was renamed to `rerun.catalog.RegistrationOperation`. "
            "The `RegistrationHandle` alias is deprecated and will be removed in a future release.",
            DeprecationWarning,
            stacklevel=2,
        )
        return RegistrationOperation
    # TODO(RR-6017): remove the `DatasetView` alias.
    if name == "DatasetView":
        import warnings

        warnings.warn(
            "`rerun.catalog.DatasetView` was renamed to `rerun.catalog.DatasetSelection`. "
            "The `DatasetView` alias is deprecated and will be removed in a future release.",
            DeprecationWarning,
            stacklevel=2,
        )
        return DatasetSelection
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
