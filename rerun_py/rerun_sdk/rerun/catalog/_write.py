from __future__ import annotations

import itertools
from pathlib import Path
from typing import TYPE_CHECKING, Any, Literal, TypeAlias

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable, Iterator
    from typing import BinaryIO

    from rerun.chunk import Chunk, LazyChunkStream, StoreEntry
    from rerun_bindings import ChunkInternal, LazyChunkStreamInternal

    from ._entry import DatasetEntry, OnDuplicateSegmentLayer
    from ._write_operation import WriteOperation

    _EncodedSource: TypeAlias = str | Path | bytes | bytearray | memoryview | BinaryIO | Iterable[bytes]
    _ChunkSource: TypeAlias = Chunk | Iterable[Chunk] | LazyChunkStream
    _WriteSource: TypeAlias = _EncodedSource | _ChunkSource


def _chunk_source_or_bytes(
    source: Iterable[bytes] | Iterable[Chunk] | Chunk | LazyChunkStream,
) -> Iterator[ChunkInternal] | LazyChunkStreamInternal | bytes:
    """Pass chunk sources to the catalog binding, or join an iterable of byte chunks."""
    from rerun.chunk import Chunk, LazyChunkStream
    from rerun.chunk._chunk import _chunk_internals

    if isinstance(source, Chunk):
        return iter([source._internal])
    if isinstance(source, LazyChunkStream):
        return source._internal
    try:
        iterator = iter(source)
    except TypeError as err:
        raise TypeError("expected a finite chunk source or encoded file; use .stream() on readers and stores") from err
    try:
        first = next(iterator)
    except StopIteration as err:
        raise ValueError("source is empty") from err
    # The item type is only known once the first item has been seen.
    items: Iterator[Any] = itertools.chain([first], iterator)
    if isinstance(first, Chunk):
        return _chunk_internals(items)
    if isinstance(first, (bytes, bytearray, memoryview)):
        # TODO(RR-6198): Use the bounded streaming upload path.
        return b"".join(items)
    raise TypeError("source iterable must contain chunks or bytes")


def _write_recording(
    dataset: DatasetEntry,
    source: _WriteSource,
    *,
    storage_prefix: str | None,
    kind: Literal["segment", "blueprint", "asset"],
    optimize: bool,
    storage_location: str | None = None,
    layer_name: str,
    on_duplicate: OnDuplicateSegmentLayer,
    segment_id: str | None = None,
    store: StoreEntry | tuple[str, str] | None = None,
    configure: Callable[[list[str]], None] | None = None,
) -> WriteOperation:
    from ._entry import _store_selection
    from ._write_operation import WriteOperation

    store_selection = _store_selection(store, "`store`")

    if isinstance(source, (str, Path)):
        return WriteOperation(
            dataset._internal.write_path(
                str(source),
                storage_prefix,
                kind,
                layer_name,
                on_duplicate,
                segment_id,
                store_selection,
                storage_location,
                optimize,
            ),
            configure,
        )

    if isinstance(source, (bytes, bytearray, memoryview)):
        data = bytes(source)
    elif callable(read := getattr(source, "read", None)):
        data = read()
        if not isinstance(data, bytes):
            raise TypeError("binary readers must return bytes")
    else:
        chunks = _chunk_source_or_bytes(source)
        if isinstance(chunks, bytes):
            data = chunks
        else:
            if segment_id is None:
                raise ValueError("segment_id is required for chunk sources")
            if store_selection is not None:
                raise ValueError("store picks one store of an encoded file, and cannot be used with chunk sources")
            return WriteOperation(
                dataset._internal.write_chunks(
                    chunks, storage_prefix, kind, layer_name, on_duplicate, segment_id, storage_location, optimize
                ),
                configure,
            )
    return WriteOperation(
        dataset._internal.write_bytes(
            data,
            storage_prefix,
            kind,
            layer_name,
            on_duplicate,
            segment_id,
            store_selection,
            storage_location,
            optimize,
        ),
        configure,
    )
