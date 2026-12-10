//! Turning chunk byte spans into few, large HTTP range requests.

use re_span::Span;

/// Maximum size of a single merged HTTP Range request (16 MiB, matching server).
const MAX_MERGED_RANGE_SIZE: u64 = 16 * 1024 * 1024;

/// Where a single chunk lives within a merged range response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkInMergedRange {
    /// The caller's index for this chunk.
    pub row: usize,

    /// Byte span of this chunk within the merged response body.
    pub span_in_merged: Span<u64>,
}

/// A single HTTP Range request that may cover multiple nearby chunks of one object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedRange {
    /// Absolute byte span within the object.
    pub file_range: Span<u64>,

    /// Individual chunks to extract from the merged response.
    pub chunks: Vec<ChunkInMergedRange>,
}

impl MergedRange {
    /// Bytes of the response that belong to a requested chunk.
    pub fn useful_bytes(&self) -> u64 {
        self.chunks
            .iter()
            .map(|chunk| chunk.span_in_merged.len)
            .sum()
    }
}

/// Two chunk spans of one object share bytes.
///
/// Every chunk is a self-contained message, so a manifest whose spans overlap is corrupt.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("a chunk at {span:?} starts before the previous one ends at byte {previous_end}")]
pub struct OverlappingSpans {
    /// The span that starts too early.
    pub span: Span<u64>,

    /// Where the previous span ends.
    pub previous_end: u64,
}

/// Returns the optimal gap size for merging adjacent byte ranges.
///
/// Uses 25% of average chunk size — merging across a gap "wastes" at most 25% extra bandwidth.
pub fn calculate_optimal_gap_size(ranges: &[Span<u64>]) -> u64 {
    if ranges.len() < 2 {
        return 0;
    }
    let avg_chunk_size: f64 =
        ranges.iter().map(|span| span.len as f64).sum::<f64>() / ranges.len() as f64;
    (avg_chunk_size * 0.25) as u64
}

/// Merge byte ranges of a single object into fewer, larger HTTP Range requests.
///
/// Ranges are merged when the gap between them is <= `max_gap_size` and the resulting
/// merged range does not exceed `MAX_MERGED_RANGE_SIZE` (16 MiB).
/// Ranges with the same start offset are fetched once, for the first of them.
pub fn merge_ranges(
    mut chunks: Vec<(usize, Span<u64>)>,
    max_gap_size: u64,
) -> Result<Vec<MergedRange>, OverlappingSpans> {
    if chunks.is_empty() {
        return Ok(vec![]);
    }

    chunks.sort_by_key(|&(_, span)| span.start);
    chunks.dedup_by_key(|(_, span)| span.start);

    let mut merged_ranges = Vec::new();
    let (first_row, first_span) = chunks[0];
    let mut current_span = first_span;
    let mut chunk_infos = vec![ChunkInMergedRange {
        row: first_row,
        span_in_merged: Span::from_start_len(0, first_span.len),
    }];

    for (row, span) in chunks.into_iter().skip(1) {
        let Some(gap_size) = span.start.checked_sub(current_span.end()) else {
            return Err(OverlappingSpans {
                span,
                previous_end: current_span.end(),
            });
        };

        // Chunks are sorted, so the start of the merged range stays put.
        let candidate = current_span.union(span);

        let should_merge = gap_size <= max_gap_size && candidate.len <= MAX_MERGED_RANGE_SIZE;

        if should_merge {
            chunk_infos.push(ChunkInMergedRange {
                row,
                span_in_merged: Span::from_start_len(span.start - current_span.start, span.len),
            });
            current_span = candidate;
        } else {
            merged_ranges.push(MergedRange {
                file_range: current_span,
                chunks: chunk_infos,
            });

            current_span = span;
            chunk_infos = vec![ChunkInMergedRange {
                row,
                span_in_merged: Span::from_start_len(0, span.len),
            }];
        }
    }

    merged_ranges.push(MergedRange {
        file_range: current_span,
        chunks: chunk_infos,
    });

    Ok(merged_ranges)
}

/// Calculate adaptive concurrency based on range sizes and total data volume.
///
/// Small ranges are latency-bound (high concurrency helps), large ranges are
/// bandwidth-bound (fewer concurrent requests avoids contention).
pub fn calculate_adaptive_concurrency(ranges: &[Span<u64>]) -> usize {
    if ranges.is_empty() {
        return 1;
    }
    let total_range_size: usize = ranges.iter().map(|span| span.len as usize).sum();
    let avg_range_size = total_range_size / ranges.len();

    // Factor 1: range size determines base concurrency
    let base_concurrency = if avg_range_size <= 128 * 1024 {
        130
    } else if avg_range_size <= 2 * 1024 * 1024 {
        90
    } else {
        30
    };

    // Factor 2: memory pressure limiter based on total data
    let memory_limit = if total_range_size <= 50 * 1024 * 1024 {
        base_concurrency
    } else if total_range_size <= 200 * 1024 * 1024 {
        25
    } else {
        8
    };

    base_concurrency.min(memory_limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u64, len: u64) -> Span<u64> {
        Span::from_start_len(start, len)
    }

    #[test]
    fn merges_within_the_gap() {
        let merged = merge_ranges(vec![(0, span(0, 100)), (1, span(120, 100))], 20).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].file_range, span(0, 220));
        assert_eq!(merged[0].chunks[1].span_in_merged, span(120, 100));
    }

    #[test]
    fn splits_past_the_gap() {
        let merged = merge_ranges(vec![(1, span(500, 10)), (0, span(0, 100))], 20).unwrap();
        let rows: Vec<Vec<usize>> = merged
            .iter()
            .map(|range| range.chunks.iter().map(|chunk| chunk.row).collect())
            .collect();
        assert_eq!(rows, [vec![0], vec![1]]);
    }

    #[test]
    fn fetches_ranges_with_the_same_start_once_for_the_first() {
        let merged = merge_ranges(vec![(0, span(0, 100)), (1, span(0, 100))], 20).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].chunks.len(), 1);
        assert_eq!(merged[0].chunks[0].row, 0);
    }

    #[test]
    fn keeps_adjacent_chunks_together() {
        let spans = |merged: Vec<MergedRange>| -> Vec<Span<u64>> {
            merged.iter().map(|range| range.file_range).collect()
        };
        let chunks = vec![(0, span(10, 5)), (1, span(0, 10)), (2, span(20, 5))];

        assert_eq!(
            spans(merge_ranges(chunks.clone(), 5).unwrap()),
            [span(0, 25)]
        );
        assert_eq!(
            spans(merge_ranges(chunks, 0).unwrap()),
            [span(0, 15), span(20, 5)]
        );
    }

    #[test]
    fn rejects_overlapping_chunks() {
        for chunks in [
            vec![(0, span(0, 10)), (1, span(5, 10))],
            vec![(0, span(0, 10)), (1, span(2, 3))],
        ] {
            for max_gap_size in [0, u64::MAX] {
                assert!(merge_ranges(chunks.clone(), max_gap_size).is_err());
            }
        }
    }

    #[test]
    fn caps_the_merged_size() {
        let half = MAX_MERGED_RANGE_SIZE / 2 + 1;
        let merged =
            merge_ranges(vec![(0, span(0, half)), (1, span(half, half))], u64::MAX).unwrap();
        assert_eq!(merged.len(), 2);
    }
}
