from __future__ import annotations

from typing import TYPE_CHECKING, overload

from rerun._tracing import with_tracing

from ._entry import DatasetEntry, OnDuplicateSegmentLayer
from ._write import _write_recording

if TYPE_CHECKING:
    from rerun.chunk import StoreEntry
    from rerun_bindings import SegmentInternal

    from . import Schema, UnregistrationHandle, WriteOperation
    from ._write import _ChunkSource, _EncodedSource, _WriteSource


class Segment:
    """
    A lightweight reference to one segment in a dataset.

    Obtain a handle with [`DatasetEntry.segment()`][rerun.catalog.DatasetEntry.segment].
    The handle retains its originating dataset entry, but does not cache segment metadata.
    """

    __slots__ = ("_internal",)

    def __init__(self, inner: SegmentInternal) -> None:
        self._internal = inner

    def __repr__(self) -> str:
        return repr(self._internal)

    def __str__(self) -> str:
        return str(self._internal)

    @property
    def id(self) -> str:
        """The segment ID within its dataset."""
        return self._internal.id

    @property
    def dataset(self) -> DatasetEntry:
        """The dataset entry that created this segment handle."""
        return DatasetEntry(self._internal.dataset)

    @property
    def url(self) -> str:
        """The URL for this segment in the Rerun Viewer."""
        return self._internal.url

    @with_tracing("Segment.schema")
    def schema(self, *, include_assets: bool = False) -> Schema:
        """
        Fetch the current schema of this segment's registered layers.

        Raises [`NotFoundError`][rerun.catalog.NotFoundError] if the segment or dataset does not exist.

        Parameters
        ----------
        include_assets:
            Also include the schemas of the dataset's assets that apply to this segment, without their properties.
            This matches what [`DatasetEntry.segment_store`][rerun.catalog.DatasetEntry.segment_store] serves with
            `include_assets=True`, as long as all of the assets load.

        """
        from ._schema import Schema

        return Schema(self._internal.schema(include_assets=include_assets))

    @with_tracing("Segment.layers")
    def layers(self) -> set[str]:
        """
        Read the current layer names from the segment table.

        Raises [`NotFoundError`][rerun.catalog.NotFoundError] if the segment or dataset does not exist.
        """
        return self._internal.layers()

    @overload
    def write_layer(
        self,
        layer_name: str,
        source: _EncodedSource,
        *,
        storage_prefix: str | None = None,
        storage_location: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation: ...

    @overload
    def write_layer(
        self,
        layer_name: str,
        source: _ChunkSource,
        *,
        storage_prefix: str | None = None,
        storage_location: str | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation: ...

    @with_tracing("Segment.write_layer")
    def write_layer(
        self,
        layer_name: str,
        source: _WriteSource,
        *,
        storage_prefix: str | None = None,
        storage_location: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation:
        """
        Write a complete named layer to this segment. Call `wait()` to wait for registration.

        Accepts the same sources and upload options as
        [`DatasetEntry.write_segments()`][rerun.catalog.DatasetEntry.write_segments].
        For chunk sources, this segment's ID becomes the embedded recording ID. For an encoded
        file, it is a registration override and does not change the embedded ID.
        If a file contains several recordings, the layer holds the first unless you pass `store`.

        An existing layer is an error by default. `REPLACE` replaces that whole layer, not
        the other layers of this segment. `SKIP` keeps the existing layer but can still upload an object.

        Parameters
        ----------
        layer_name:
            The name of the layer to write.

        source:
            A local path, file contents, binary reader, iterable of bytes, `Chunk`, iterable of chunks,
            or `LazyChunkStream`. See [`DatasetEntry.write_segments()`][rerun.catalog.DatasetEntry.write_segments].

        storage_prefix:
            Optional prefix for the generated file name, under `__files__` in the storage location.

        storage_location:
            Alias of the writable location to upload to. Omit it to use the server default.

        store:
            The recording of an encoded file to write, instead of the first: a
            [`StoreEntry`][rerun.chunk.StoreEntry] or an `(application_id, recording_id)` tuple.

        optimize:
            Merge and split chunks for object storage before uploading.
            `False` uploads a file unchanged and preserves the chunk boundaries of a chunk source.

        on_duplicate:
            What to do if this segment already has the layer.

        """
        return _write_recording(
            self.dataset,
            source,
            storage_prefix=storage_prefix,
            kind="segment",
            optimize=optimize,
            storage_location=storage_location,
            layer_name=layer_name,
            on_duplicate=on_duplicate,
            segment_id=self.id,
            store=store,
        )

    @with_tracing("Segment.delete_layer")
    def delete_layer(self, name: str) -> UnregistrationHandle:
        """
        Unregister one layer from this segment and return a handle to track completion.

        Call `wait()` on the returned handle to wait for deletion.
        Other segments and layers are unchanged.
        A missing segment or layer is a no-op; a missing dataset raises
        [`NotFoundError`][rerun.catalog.NotFoundError].
        """
        from ._unregistration_handle import UnregistrationHandle

        return UnregistrationHandle(self._internal.delete_layer(name))
