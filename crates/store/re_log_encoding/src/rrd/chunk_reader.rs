use std::collections::VecDeque;
use std::sync::Arc;
use std::task::Poll;

use futures::StreamExt as _;
use futures::stream::FuturesUnordered;
use itertools::Itertools as _;
use re_async::AsyncReadAt;
use re_chunk::{Chunk, ChunkId};
use re_chunk_index::RrdManifest;
use re_span::Span;

use crate::ToApplication as _;
use crate::rrd::{self, CodecError};

/// How many reads of one object the web keeps in flight at once.
///
/// Browsers open at most 6 HTTP/1.1 connections per host, and object stores such as S3 speak
/// only HTTP/1.1. Requests above that wait in the browser's queue, where their timeout already
/// runs.
#[cfg(target_arch = "wasm32")]
const MAX_WEB_CONCURRENCY: usize = 6;

/// How many merged reads [`read_chunks`] decodes at once.
const MAX_CONCURRENT_DECODES: usize = 4;

/// How many read but not yet decoded bytes stop [`read_chunks`] from taking further merged reads.
///
/// Reads continue while decodes run, so a reader with requests in flight keeps receiving.
/// The raw bytes held at once stay below this plus the largest merged read.
const MAX_UNDECODED_BYTES: usize = 64 * 1024 * 1024;

/// Read chunks from an RRD reader by their IDs, using byte offsets from the manifest.
///
/// Merges nearby spans into one [`AsyncReadAt::read_exact_at`] each (see [`rrd::coalesce()`]),
/// keeps several merged reads in flight, and decodes each as it arrives off the async workers
/// (see [`re_async::spawn_blocking`]) while later ones are read.
/// The gap merged across and the reads in flight follow the spans' count and size, as for HTTP
/// range requests. A `read_exact_at` that completes on its first poll, such as a file's, still
/// runs one at a time.
///
/// An uncompressed chunk aliases the merged buffer it was read into, gaps included.
///
/// Returns each distinct requested chunk once, in byte-offset order.
/// Returns [`CodecError::ChunkNotInManifest`] if any chunk ID is not in the manifest,
/// [`CodecError::InvalidChunkSpan`] if its row's byte span overflows, and
/// [`CodecError::ChunkIdMismatch`] if a manifest row points at the message of another chunk.
/// Aborts on first error (no partial results).
pub async fn read_chunks<R: AsyncReadAt>(
    reader: &R,
    manifest: &RrdManifest,
    chunk_ids: &[ChunkId],
) -> Result<Vec<Arc<Chunk>>, CodecError> {
    if chunk_ids.is_empty() {
        return Ok(Vec::new());
    }

    let offsets = manifest.col_chunk_byte_offset();
    let sizes = manifest.col_chunk_byte_size();

    let mut entries: Vec<(ChunkId, Span<u64>)> = chunk_ids
        .iter()
        .unique()
        .map(|&id| -> Result<_, CodecError> {
            let row = manifest
                .chunk_row(id)
                .ok_or(CodecError::ChunkNotInManifest { chunk_id: id })?;
            let (start, len) = (offsets[row], sizes[row]);
            // Merging adds span ends, so each must fit.
            if start.checked_add(len).is_none() {
                return Err(CodecError::InvalidChunkSpan {
                    chunk_id: id,
                    start,
                    len,
                });
            }
            Ok((id, Span::from_start_len(start, len)))
        })
        .try_collect()?;
    entries.sort_by_key(|&(_, span)| span.start);
    let spans: Vec<Span<u64>> = entries.iter().map(|&(_, span)| span).collect();

    let max_gap = rrd::calculate_optimal_gap_size(spans.iter().copied(), None);
    let concurrency = rrd::calculate_adaptive_concurrency(spans.iter().copied());
    #[cfg(target_arch = "wasm32")]
    let concurrency = concurrency.min(MAX_WEB_CONCURRENCY);

    let merged: Vec<(Span<u64>, Span<usize>)> =
        rrd::coalesce(spans.iter().copied(), max_gap, rrd::MAX_COALESCED_BYTES).collect();
    re_log::trace!(
        "Reading {} spans as {} merged reads, gap={max_gap}, concurrency={concurrency}",
        spans.len(),
        merged.len()
    );

    let mut chunks: Vec<Option<Arc<Chunk>>> = vec![None; entries.len()];
    let mut reads = futures::stream::iter(merged)
        .map(|(range, indices)| read_merged(reader, &spans, range, indices))
        .buffer_unordered(concurrency);
    let mut reads_done = false;
    let mut waiting: VecDeque<Vec<SpanBuffer>> = VecDeque::new();
    let mut decoding = FuturesUnordered::new();
    let mut undecoded_bytes = 0;

    std::future::poll_fn(|cx| {
        loop {
            while decoding.len() < MAX_CONCURRENT_DECODES
                && let Some(buffers) = waiting.pop_front()
            {
                let requested = buffers
                    .into_iter()
                    .map(|buffer| {
                        let (id, _) = entries.get(buffer.index).ok_or_else(|| {
                            std::io::Error::other(format!(
                                "read a buffer for unknown span {}",
                                buffer.index
                            ))
                        })?;
                        Ok((*id, buffer))
                    })
                    .collect::<Result<Vec<_>, CodecError>>()?;
                decoding.push(decode_requested(requested));
            }

            let mut progressed = false;

            if !reads_done && undecoded_bytes < MAX_UNDECODED_BYTES {
                match reads.poll_next_unpin(cx) {
                    Poll::Ready(Some(buffers)) => {
                        let buffers = buffers?;
                        undecoded_bytes += buffers.iter().map(|b| b.bytes.len()).sum::<usize>();
                        waiting.push_back(buffers);
                        progressed = true;
                    }
                    Poll::Ready(None) => {
                        reads_done = true;
                        progressed = true;
                    }
                    Poll::Pending => {}
                }
            }

            match decoding.poll_next_unpin(cx) {
                Poll::Ready(Some(decoded)) => {
                    let (num_bytes, batch) = decoded?;
                    undecoded_bytes -= num_bytes;
                    for (index, chunk) in batch {
                        chunks[index] = Some(chunk);
                    }
                    progressed = true;
                }
                Poll::Ready(None) if reads_done && waiting.is_empty() => {
                    return Poll::Ready(Ok::<_, CodecError>(()));
                }
                Poll::Ready(None) | Poll::Pending => {}
            }

            if !progressed {
                return Poll::Pending;
            }
        }
    })
    .await?;

    chunks
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            chunk.ok_or_else(|| std::io::Error::other(format!("span {index} was not read")).into())
        })
        .collect()
}

/// The bytes of one requested span, tagged with its index in the sorted spans.
struct SpanBuffer {
    index: usize,
    bytes: bytes::Bytes,
}

/// Read the merged `range` once and slice it into the buffers of the spans at `indices`.
async fn read_merged<R: AsyncReadAt>(
    reader: &R,
    spans: &[Span<u64>],
    range: Span<u64>,
    indices: Span<usize>,
) -> std::io::Result<Vec<SpanBuffer>> {
    let buf = reader.read_exact_at(range).await?;
    if buf.len() as u64 != range.len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            format!(
                "read {} of {} bytes at {}",
                buf.len(),
                range.len,
                range.start
            ),
        ));
    }
    indices
        .range()
        .map(|index| {
            let in_read = spans[index]
                .sub(range.start)
                .try_cast::<usize>()
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "span exceeds usize")
                })?;
            Ok(SpanBuffer {
                index,
                bytes: buf.slice(in_read.range()),
            })
        })
        .collect()
}

/// Decode each buffer off the async workers, checking that it holds the chunk it was read for.
///
/// Returns how many raw bytes it decoded, with each chunk and the index of its span.
async fn decode_requested(
    requested: Vec<(ChunkId, SpanBuffer)>,
) -> Result<(usize, Vec<(usize, Arc<Chunk>)>), CodecError> {
    let num_bytes = requested.iter().map(|(_, buffer)| buffer.bytes.len()).sum();
    let chunks = re_async::spawn_blocking(move || {
        requested
            .into_iter()
            .map(|(id, SpanBuffer { index, bytes })| {
                re_tracing::profile_scope!("decode_chunk_from_bytes");
                let chunk = decode_chunk_from_bytes(bytes)?;
                if chunk.id() != id {
                    return Err(CodecError::ChunkIdMismatch {
                        expected: id,
                        found: chunk.id(),
                    });
                }
                Ok((index, Arc::new(chunk)))
            })
            .collect::<Result<Vec<_>, CodecError>>()
    })
    .await
    .map_err(std::io::Error::other)??;
    Ok((num_bytes, chunks))
}

/// Decode a chunk from raw protobuf `ArrowMsg` bytes.
///
/// `buf` is sliced from the read buffer, which is what an uncompressed chunk keeps alive
/// (see [`re_protos::common::v1alpha1::ext::record_batch_from_ipc_bytes`]).
fn decode_chunk_from_bytes(buf: bytes::Bytes) -> Result<Chunk, CodecError> {
    use crate::rrd::Decodable as _;

    let transport_arrow_msg = re_protos::log_msg::v1alpha1::ArrowMsg::from_rrd_bytes(buf)?;
    let app_arrow_msg = transport_arrow_msg.to_application(())?;
    Ok(Chunk::from_arrow_msg(&app_arrow_msg)?)
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::rrd::test_util::{
        encode_test_rrd, encode_test_rrd_to_file_with_options, make_test_chunks,
    };

    #[test]
    fn test_read_chunks_roundtrip() {
        let chunks = make_test_chunks(5);
        let (rrd, store_id) = encode_test_rrd(&chunks);
        let footer_file = File::open(rrd.path()).unwrap();
        let footer = futures::executor::block_on(crate::read_rrd_footer(&footer_file))
            .unwrap()
            .unwrap();
        let file = File::open(rrd.path()).unwrap();
        let raw_manifest = &footer.manifests[&store_id];
        let manifest = RrdManifest::try_new(raw_manifest).unwrap();

        let chunk_ids = manifest.col_chunk_ids();
        assert_eq!(chunk_ids.len(), chunks.len());

        // Read all chunks.
        let loaded = futures::executor::block_on(read_chunks(&file, &manifest, chunk_ids)).unwrap();
        assert_eq!(loaded.len(), chunks.len());

        for (i, loaded_chunk) in loaded.iter().enumerate() {
            assert_eq!(loaded_chunk.entity_path(), chunks[i].entity_path());
            assert_eq!(loaded_chunk.num_rows(), chunks[i].num_rows());
        }
    }

    /// A manifest row that points at another chunk's message must not pass that chunk off as
    /// the requested one.
    #[test]
    fn test_read_chunks_rejects_a_row_pointing_at_another_chunk() {
        use arrow::array::{ArrayRef, UInt64Array};

        let chunks = make_test_chunks(2);
        let (rrd, store_id) = encode_test_rrd(&chunks);
        let file = File::open(rrd.path()).unwrap();
        let footer = futures::executor::block_on(crate::read_rrd_footer(&file))
            .unwrap()
            .unwrap();
        let mut raw = footer.manifests[&store_id].clone();

        // Point row 1 at the span of row 0.
        let schema = raw.data.schema();
        let mut columns = raw.data.columns().to_vec();
        for name in ["chunk_byte_offset", "chunk_byte_size"] {
            let index = schema.index_of(name).unwrap();
            let values = columns[index]
                .as_any()
                .downcast_ref::<UInt64Array>()
                .unwrap();
            let first = values.value(0);
            columns[index] = Arc::new(UInt64Array::from(vec![first, first])) as ArrayRef;
        }
        raw.data = arrow::array::RecordBatch::try_new_with_options(
            schema,
            columns,
            &arrow::array::RecordBatchOptions::new().with_row_count(Some(2)),
        )
        .unwrap();
        let manifest = RrdManifest::try_new(&raw).unwrap();

        let second = manifest.col_chunk_ids()[1];
        let result = futures::executor::block_on(read_chunks(&file, &manifest, &[second]));
        assert!(
            matches!(result, Err(CodecError::ChunkIdMismatch { expected, .. }) if expected == second),
            "{result:?}"
        );
    }

    #[test]
    fn test_read_chunks_subset() {
        let chunks = make_test_chunks(5);
        let (rrd, store_id) = encode_test_rrd(&chunks);
        let footer_file = File::open(rrd.path()).unwrap();
        let footer = futures::executor::block_on(crate::read_rrd_footer(&footer_file))
            .unwrap()
            .unwrap();
        let file = File::open(rrd.path()).unwrap();
        let raw_manifest = &footer.manifests[&store_id];
        let manifest = RrdManifest::try_new(raw_manifest).unwrap();

        // Read only the first and last chunk.
        let chunk_ids = manifest.col_chunk_ids();
        let subset = [chunk_ids[0], chunk_ids[chunk_ids.len() - 1]];
        let loaded = futures::executor::block_on(read_chunks(&file, &manifest, &subset)).unwrap();
        assert_eq!(loaded.len(), 2);
    }

    #[test]
    fn test_read_chunks_unknown_id_errors() {
        let chunks = make_test_chunks(3);
        let (rrd, store_id) = encode_test_rrd(&chunks);
        let footer_file = File::open(rrd.path()).unwrap();
        let footer = futures::executor::block_on(crate::read_rrd_footer(&footer_file))
            .unwrap()
            .unwrap();
        let file = File::open(rrd.path()).unwrap();
        let raw_manifest = &footer.manifests[&store_id];
        let manifest = RrdManifest::try_new(raw_manifest).unwrap();

        let bogus_id = ChunkId::new();
        let result = futures::executor::block_on(read_chunks(&file, &manifest, &[bogus_id]));
        assert!(
            matches!(result, Err(crate::CodecError::ChunkNotInManifest { .. })),
            "Expected ChunkNotInManifest error, got: {result:?}"
        );
    }

    /// The footer's byte spans must point at whatever was actually written, whether or not the
    /// LZ4 request was honored for a given chunk, so random access works on a mixed file.
    #[test]
    fn test_read_chunks_mixed_compression() {
        let chunks = vec![
            crate::rrd::test_util::make_incompressible_chunk(64 * 1024),
            crate::rrd::test_util::make_compressible_chunk(64 * 1024),
        ];
        let rrd = tempfile::NamedTempFile::new().unwrap();

        let store_id = re_log_types::StoreId::random(re_log_types::StoreKind::Recording, "test");
        encode_test_rrd_to_file_with_options(
            rrd.path(),
            &chunks,
            &store_id,
            true,
            crate::EncodingOptions::PROTOBUF_COMPRESSED,
        );

        let footer_file = File::open(rrd.path()).unwrap();
        let footer = futures::executor::block_on(crate::read_rrd_footer(&footer_file))
            .unwrap()
            .unwrap();
        let manifest = RrdManifest::try_new(&footer.manifests[&store_id]).unwrap();

        let stored = manifest.col_chunk_byte_size();
        let ipc = manifest.col_chunk_byte_size_uncompressed();
        let index_of = |chunk: &Chunk| {
            manifest
                .col_chunk_ids()
                .iter()
                .position(|id| *id == chunk.id())
                .unwrap()
        };
        let incompressible = index_of(&chunks[0]);
        let compressible = index_of(&chunks[1]);
        assert!(
            stored[incompressible] >= ipc[incompressible],
            "an incompressible chunk is stored as-is, so its span ({}) holds the IPC bytes ({}) plus the protobuf envelope",
            stored[incompressible],
            ipc[incompressible]
        );
        assert!(
            stored[compressible] * 10 < ipc[compressible],
            "a compressible chunk is stored as LZ4, so its span ({}) is far below its IPC size ({})",
            stored[compressible],
            ipc[compressible]
        );

        let file = File::open(rrd.path()).unwrap();
        let loaded =
            futures::executor::block_on(read_chunks(&file, &manifest, manifest.col_chunk_ids()))
                .unwrap();
        assert_eq!(loaded.len(), chunks.len());
        for (loaded_chunk, chunk) in std::iter::zip(&loaded, &chunks) {
            assert_eq!(loaded_chunk.id(), chunk.id());
            assert_eq!(loaded_chunk.num_rows(), chunk.num_rows());
        }
    }

    #[test]
    fn test_read_chunks_uncompressed() {
        let chunks = make_test_chunks(3);
        let rrd = tempfile::NamedTempFile::new().unwrap();

        let store_id = re_log_types::StoreId::random(re_log_types::StoreKind::Recording, "test");
        encode_test_rrd_to_file_with_options(
            rrd.path(),
            &chunks,
            &store_id,
            true,
            crate::EncodingOptions::PROTOBUF_UNCOMPRESSED,
        );

        let footer_file = File::open(rrd.path()).unwrap();
        let footer = futures::executor::block_on(crate::read_rrd_footer(&footer_file))
            .unwrap()
            .unwrap();
        let file = File::open(rrd.path()).unwrap();
        let raw_manifest = &footer.manifests[&store_id];
        let manifest = RrdManifest::try_new(raw_manifest).unwrap();

        let loaded =
            futures::executor::block_on(read_chunks(&file, &manifest, manifest.col_chunk_ids()))
                .unwrap();
        assert_eq!(loaded.len(), chunks.len());

        for (i, loaded_chunk) in loaded.iter().enumerate() {
            assert_eq!(loaded_chunk.entity_path(), chunks[i].entity_path());
            assert_eq!(loaded_chunk.num_rows(), chunks[i].num_rows());
        }
    }
}
