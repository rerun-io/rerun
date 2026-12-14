from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Sequence
    from pathlib import Path

    import datafusion

    from rerun.catalog import ContentFilter, IndexValuesLike, Schema
    from rerun.experimental._chunk_index import ChunkIndex
    from rerun.experimental._optimizer_settings import _GopBatchingRule, _OwnChunkRule
    from rerun_bindings import ChunkStoreInternal

    from ._chunk import Chunk
    from ._lazy_chunk_stream import LazyChunkStream


class ChunkStore:
    """
    A fully-materialized, in-memory chunk store.

    Build one from chunks via
    [`ChunkStore.from_chunks`][rerun.chunk.ChunkStore.from_chunks], or
    fully materialize an [`IndexedReader`][rerun.chunk.IndexedReader]
    via `reader.stream().collect()`.
    For lazy, on-demand chunk loading, see [`LazyStore`][rerun.chunk.LazyStore].

    Use `stream()` to process chunks through the lazy pipeline, or
    `write_rrd()` to persist to disk.
    """

    _internal: ChunkStoreInternal

    def __init__(self, internal: ChunkStoreInternal) -> None:
        self._internal = internal

    @staticmethod
    def from_chunks(chunks: Sequence[Chunk]) -> ChunkStore:
        """Build a ChunkStore from a sequence of chunks."""
        from rerun_bindings import ChunkStoreInternal

        internals = [c._internal for c in chunks]
        return ChunkStore(ChunkStoreInternal.from_chunks(internals))

    def schema(self) -> Schema:
        """The schema describing all columns in this store."""
        from rerun.catalog import Schema

        return Schema(self._internal.schema())

    def summary(self) -> str:
        """
        Compact, deterministic summary of every chunk in the store.

        Each line describes one chunk:

            {entity_path}  rows={n}  static={True|False}  timelines=[…]  cols=[…]

        Useful for snapshot testing.
        """
        return self._internal.summary()

    def stream(self) -> LazyChunkStream:
        """Return a lazy stream over all chunks in this store."""
        from ._lazy_chunk_stream import LazyChunkStream

        return LazyChunkStream(self._internal.stream())

    def _chunk_index(self) -> ChunkIndex:
        """
        Build the store's chunk index (an in-memory raw RRD manifest), one row per chunk.

        Private and experimental. Costs a full pass over the store, including the heavy
        manifest sanity checks; byte offsets are synthesized in `ChunkId` (TUID) order — the
        store's iteration order, which the optimizer's file-order sweep therefore follows — and
        `chunk_byte_size_uncompressed` holds heap sizes (not IPC payload sizes as on a file).
        """
        from rerun.experimental._chunk_index import ChunkIndex

        store_id, batch = self._internal._chunk_index()
        return ChunkIndex(store_id, batch)

    def _optimized_stream(
        self,
        *,
        chunk_max_bytes: int | None = None,
        chunk_max_rows: int | None = None,
        chunk_max_rows_if_unsorted: int | None = None,
        target_timeline: str | None = None,
        own_chunk: Sequence[_OwnChunkRule] | None = None,
        gop_batching: Sequence[_GopBatchingRule] | None = None,
    ) -> LazyChunkStream:
        """
        Return a lazy stream of optimized chunks.

        Private and experimental. Merge and split chunks toward `chunk_max_bytes`, with
        `chunk_max_rows` as a row guard. Defaults (`None`) are the object-store profile.

        Parameters
        ----------
        chunk_max_bytes:
            The target chunk size in bytes. `0` disables merging and splitting; video streams
            are still re-cut at keyframes under the default GoP rule.
        chunk_max_rows:
            The maximum number of rows per chunk. `0` disables the limit.
        chunk_max_rows_if_unsorted:
            Replaces `chunk_max_rows` for outputs with at least one time-unsorted timeline.
            `0` disables the limit.
        target_timeline:
            The timeline that orders the merge sweep by time; `None` means file order.
        own_chunk:
            The components that always get a chunk of their own, as
            [`_OwnChunkRule`][rerun.experimental._OwnChunkRule]s tried in order. `None` selects
            every type tagged `own_chunk` in the type definitions, on every entity; an empty
            sequence disables the split.
        gop_batching:
            The video streams whose chunks are re-cut at keyframes, as
            [`_GopBatchingRule`][rerun.experimental._GopBatchingRule]s tried in order. `None` batches
            every entity with a codec and samples, keyframes in chunks of their own; an empty
            sequence disables GoP batching.

        """
        from ._lazy_chunk_stream import LazyChunkStream

        return LazyChunkStream(
            self._internal._optimized_stream(
                chunk_max_bytes=chunk_max_bytes,
                chunk_max_rows=chunk_max_rows,
                chunk_max_rows_if_unsorted=chunk_max_rows_if_unsorted,
                target_timeline=target_timeline,
                own_chunk=None if own_chunk is None else [rule._to_internal() for rule in own_chunk],
                gop_batching=None if gop_batching is None else [rule._to_internal() for rule in gop_batching],
            )
        )

    def reader(
        self,
        index: str | None,
        *,
        contents: ContentFilter | str | list[str] | None = None,
        include_semantically_empty_columns: bool = False,
        include_tombstone_columns: bool = False,
        fill_latest_at: bool = False,
        using_index_values: IndexValuesLike | None = None,
        ctx: datafusion.SessionContext | None = None,
    ) -> datafusion.DataFrame:
        """
        Build a DataFusion DataFrame over this store.

        The returned DataFrame is data-equivalent to the result of round-tripping
        the same chunks through `write_rrd → rr.server.Server → dataset.reader()`,
        modulo the `rerun_segment_id` column (absent here because a single
        `ChunkStore` has no segment concept).

        Parameters
        ----------
        index
            The index (timeline) column to use, or `None` for the static-only view.
        contents
            Entity-path filter. A `ContentFilter` built with the fluent API, a single
            entity-path expression, a list of expressions, or `None` for everything.
            An empty list returns no rows.
        include_semantically_empty_columns
            Whether to include columns that are semantically empty.
        include_tombstone_columns
            Whether to include tombstone columns.
        fill_latest_at
            Whether to fill null values with the latest valid data.
        using_index_values
            Index values at which to **resample** data.

            When specified, this argument changes the way rows are returned. Instead
            of returning the rows that exist in the data, one row is returned per
            `index_value` you provide. If the segment has no row at that index value,
            nulls are returned — or the latest prior value if fill_latest_at=True`
            (which is typically what you want for resampling).

            Don't use this argument for plain index slicing — use a DataFusion filter
            on the index column instead. For example:

            ```python
            from datafusion import col, lit

            # All rows in a time window.
            store.reader(index="real_time").filter(
                (col("real_time") >= lit(t0)) & (col("real_time") <= lit(t1))
            )
            ```
        ctx
            DataFusion `SessionContext` to register the table into. When `None`,
            uses `datafusion.SessionContext.global_ctx()` — the process-wide
            default.
            Pass an explicit `ctx` for isolation or a custom `SessionConfig`.

        """
        import datafusion

        from rerun.catalog._content_filter import ContentFilter

        contents_list: list[str] | None
        match contents:
            case ContentFilter():
                contents_list = contents.to_exprs()
            case str():
                contents_list = [contents]
            case None:
                contents_list = None
            case _:
                contents_list = list(contents)

        table = self._internal.reader(
            index=index,
            contents=contents_list,
            include_semantically_empty_columns=include_semantically_empty_columns,
            include_tombstone_columns=include_tombstone_columns,
            fill_latest_at=fill_latest_at,
            using_index_values=using_index_values,
        )
        if ctx is None:
            # TODO(RR-4795): we should use a SDK-provided context (with pre-populated UDF, etc.) instead of global_ctx
            ctx = datafusion.SessionContext.global_ctx()
        return ctx.read_table(table)

    def write_rrd(
        self,
        path: str | Path,
        *,
        application_id: str,
        recording_id: str,
    ) -> None:
        """
        Write all chunks to an RRD file.

        Parameters
        ----------
        path:
            Destination RRD file.
        application_id:
            Application ID to store in the file.
        recording_id:
            Recording ID to store in the file.

        """
        self.stream().write_rrd(
            path,
            application_id=application_id,
            recording_id=recording_id,
        )

    def __len__(self) -> int:
        """Return the number of chunks in this store."""
        return self._internal.num_chunks()

    def __repr__(self) -> str:
        return f"ChunkStore({len(self)} chunks)"
