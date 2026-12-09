"""
Experimental features for Rerun.

These features are not yet stable and may change in future releases without
going through the normal deprecation cycle.

`rerun.experimental.ViewerClient` is deprecated. Use [`rerun.Viewer`][] instead.
"""

from __future__ import annotations

from typing import TYPE_CHECKING as _TYPE_CHECKING, Any

from .._viewer import (
    Blueprint as Blueprint,
    BlueprintInfo as BlueprintInfo,
    Command as Command,
    ComponentSchema as ComponentSchema,
    DatasetAssetSchema as DatasetAssetSchema,
    DatasetSchema as DatasetSchema,
    EntitySchema as EntitySchema,
    LoadingSource as LoadingSource,
    LogEntry as LogEntry,
    OpenResult as OpenResult,
    ProfileTrace as ProfileTrace,
    Recording as Recording,
    RecordingSchema as RecordingSchema,
    SelectedComponent as SelectedComponent,
    SelectedContainer as SelectedContainer,
    SelectedEntity as SelectedEntity,
    SelectedItem as SelectedItem,
    SelectedRecording as SelectedRecording,
    SelectedView as SelectedView,
    Selection as Selection,
    StoreId as StoreId,
    TableColumnSchema as TableColumnSchema,
    Timeline as Timeline,
    View as View,
    ViewerState as ViewerState,
    ViewerViewType as ViewerViewType,
    ViewReport as ViewReport,
)
from . import video as video
from ._hdf5_reader import DatasetInfo as DatasetInfo, Hdf5Reader as Hdf5Reader
from ._lerobot_reader import LeRobotReader as LeRobotReader
from ._mp4_reader import Mp4Info as Mp4Info, Mp4Reader as Mp4Reader, Mp4TranscodeOptions as Mp4TranscodeOptions
from ._object_store import BearerTokenObjectStoreAuth as BearerTokenObjectStoreAuth, ObjectStoreAuth as ObjectStoreAuth
from ._optimizer_settings import (
    _GopBatchingRule as _GopBatchingRule,
    _MergeSplitSettings as _MergeSplitSettings,
    _OwnChunkRule as _OwnChunkRule,
)
from ._parquet_reader import ParquetReader as ParquetReader
from ._query_metrics import (
    MetricsCollector as MetricsCollector,
    QueryMetrics as QueryMetrics,
    query_metrics as query_metrics,
)

if _TYPE_CHECKING:
    from .._viewer import Viewer as ViewerClient


# Type checkers give every forwarded name this return type, so it must be `Any` (PEP 562).
def __getattr__(name: str) -> Any:  # noqa: ANN401
    """Forward deprecated names to their new home with a deprecation warning (see PEP 562)."""
    # Deprecated in 0.46.
    if name == "ViewerClient":
        import warnings

        from .._viewer import Viewer

        warnings.warn(
            "`rerun.experimental.ViewerClient` is deprecated and will be removed in a future release. "
            "Use `rerun.Viewer` instead.",
            DeprecationWarning,
            stacklevel=2,
        )
        return Viewer
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")


# Wildcard imports must also resolve the deprecated name through __getattr__.
__all__ = [name for name in globals() if not name.startswith("_")] + ["ViewerClient"]
