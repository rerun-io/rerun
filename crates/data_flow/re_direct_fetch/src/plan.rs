//! Turning chunk byte spans into few, large HTTP range requests.

use re_span::Span;

/// Maximum size of a single merged HTTP Range request.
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

/// Returns the largest gap to merge across, given the chunk spans to fetch.
///
/// Uses 25% of the average chunk size, so merging wastes at most 25% extra bandwidth.
///
/// When the chunks total at most `min_total_bytes`, returns `min_total_bytes` instead, so the
/// chunks of a small fetch merge across gaps of up to `min_total_bytes`.
/// Chunks further apart still need separate requests, and [`merge_ranges`] still caps each
/// merged range at 16 MiB.
/// Pass it for stores whose request-rate limits cost more than the wasted bandwidth.
pub fn calculate_optimal_gap_size(ranges: &[Span<u64>], min_total_bytes: Option<u64>) -> u64 {
    if ranges.len() < 2 {
        return 0;
    }

    let total_bytes = ranges
        .iter()
        .fold(0u64, |total, span| total.saturating_add(span.len));

    if let Some(min_bytes) = min_total_bytes
        && total_bytes <= min_bytes
    {
        return min_bytes;
    }

    let avg_chunk_size = total_bytes as f64 / ranges.len() as f64;
    (avg_chunk_size * 0.25) as u64
}

/// Merge byte ranges of a single object into fewer, larger HTTP Range requests.
///
/// Ranges are merged when the gap between them is <= `max_gap_size` and the resulting
/// merged range does not exceed 16 MiB.
/// Ranges with the same start offset are fetched once, for the first of them.
///
/// Overlapping ranges merge like adjacent ones, subject to the same size cap, so chunks of one
/// merged range may share bytes. [`crate::RangeLayout`] rejects such a range.
#[tracing::instrument(level = "trace", skip_all)]
pub fn merge_ranges(mut chunks: Vec<(usize, Span<u64>)>, max_gap_size: u64) -> Vec<MergedRange> {
    if chunks.is_empty() {
        return vec![];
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
        let gap_size = span.start.saturating_sub(current_span.end());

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

    merged_ranges
}

/// Calculate adaptive concurrency based on range sizes and total data volume.
///
/// Small ranges are latency-bound (high concurrency helps), large ranges are
/// bandwidth-bound (fewer concurrent requests avoids contention).
pub fn calculate_adaptive_concurrency(ranges: &[Span<u64>]) -> usize {
    if ranges.is_empty() {
        return 1;
    }
    let total_range_size = ranges.iter().fold(0usize, |total, span| {
        total.saturating_add(span.len as usize)
    });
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

    /// Each merged range with the spans of its chunks within it.
    fn plan(spans: &[Span<u64>], max_gap_size: u64) -> Vec<(Span<u64>, Vec<Span<u64>>)> {
        merge_ranges(spans.iter().copied().enumerate().collect(), max_gap_size)
            .into_iter()
            .map(|range| {
                let chunks = range.chunks.iter().map(|c| c.span_in_merged).collect();
                (range.file_range, chunks)
            })
            .collect()
    }

    #[test]
    fn gap_is_a_quarter_of_the_average_chunk() {
        assert_eq!(calculate_optimal_gap_size(&[span(100, 200)], None), 0);
        assert_eq!(
            calculate_optimal_gap_size(&[span(0, 100), span(100, 100)], None),
            25
        );
        assert_eq!(
            calculate_optimal_gap_size(&[span(0, 10), span(10, 20), span(30, 30)], None),
            5
        );
    }

    #[test]
    fn gap_size_saturates_on_huge_spans() {
        let huge = [span(0, u64::MAX), span(0, u64::MAX)];
        let expected = ((u64::MAX as f64 / 2.0) * 0.25) as u64;
        assert_eq!(
            calculate_optimal_gap_size(&huge, Some(1024 * 1024)),
            expected
        );
    }

    #[test]
    fn small_fetches_merge_up_to_the_floor() {
        let min_total_bytes = 1024 * 1024;
        let spans = [
            span(0, 1024),
            span(100 * 1024, 1024),
            span(200 * 1024, 1024),
            span(300 * 1024, 1024),
        ];
        assert_eq!(calculate_optimal_gap_size(&spans, None), 256);
        let gap = calculate_optimal_gap_size(&spans, Some(min_total_bytes));
        assert_eq!(gap, min_total_bytes);
        assert_eq!(plan(&spans, gap).len(), 1);

        // Past the floor, the quarter-of-average rule applies again.
        let spans = [
            span(0, min_total_bytes),
            span(2 * min_total_bytes, min_total_bytes),
        ];
        assert_eq!(
            calculate_optimal_gap_size(&spans, Some(min_total_bytes)),
            min_total_bytes / 4
        );
    }

    #[test]
    fn merges_mixed_gaps() {
        let spans = [
            span(0, 50),
            span(100, 3),
            span(105, 2),
            span(500, 100),
            span(600, 80),
            span(2000, 200),
        ];
        assert_eq!(
            plan(&spans, 50),
            [
                (
                    Span::from_start_end(0, 107),
                    vec![span(0, 50), span(100, 3), span(105, 2)]
                ),
                (
                    Span::from_start_end(500, 680),
                    vec![span(0, 100), span(100, 80)]
                ),
                (Span::from_start_end(2000, 2200), vec![span(0, 200)]),
            ]
        );
    }

    #[test]
    fn fetches_duplicates_once() {
        let spans = [
            span(100, 50),
            span(200, 60),
            span(100, 50),
            span(300, 40),
            span(200, 60),
            span(300, 30),
        ];
        assert_eq!(
            plan(&spans, 1000),
            [(
                Span::from_start_end(100, 340),
                vec![span(0, 50), span(100, 60), span(200, 40)]
            )]
        );
    }

    #[test]
    fn caps_the_merged_size() {
        let half = MAX_MERGED_RANGE_SIZE / 2;
        assert_eq!(plan(&[span(0, half), span(half, half)], half).len(), 1);
        assert_eq!(
            plan(&[span(0, half), span(half, half + 1)], u64::MAX).len(),
            2
        );
    }

    #[test]
    fn plans_nothing_for_no_chunks() {
        assert!(merge_ranges(vec![], 1000).is_empty());
    }

    #[test]
    fn splits_past_the_gap() {
        let merged = merge_ranges(vec![(1, span(500, 10)), (0, span(0, 100))], 20);
        let rows: Vec<Vec<usize>> = merged
            .iter()
            .map(|range| range.chunks.iter().map(|chunk| chunk.row).collect())
            .collect();
        assert_eq!(rows, [vec![0], vec![1]]);
    }

    #[test]
    fn fetches_ranges_with_the_same_start_once_for_the_first() {
        let merged = merge_ranges(vec![(0, span(0, 100)), (1, span(0, 100))], 20);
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

        assert_eq!(spans(merge_ranges(chunks.clone(), 5)), [span(0, 25)]);
        assert_eq!(spans(merge_ranges(chunks, 0)), [span(0, 15), span(20, 5)]);
    }

    #[test]
    fn merges_overlapping_chunks() {
        let merged = merge_ranges(vec![(0, span(0, 10)), (1, span(5, 10))], 0);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].file_range, span(0, 15));
        assert_eq!(merged[0].chunks[1].span_in_merged, span(5, 10));

        let merged = merge_ranges(vec![(0, span(0, 10)), (1, span(2, 3))], 0);
        assert_eq!(merged[0].file_range, span(0, 10));
        assert_eq!(merged[0].chunks[1].span_in_merged, span(2, 3));
    }

    #[test]
    fn concurrency_drops_as_ranges_grow() {
        let mib = 1024 * 1024;
        assert_eq!(calculate_adaptive_concurrency(&[]), 1);
        assert_eq!(calculate_adaptive_concurrency(&[span(0, 1024)]), 130);
        assert_eq!(calculate_adaptive_concurrency(&[span(0, mib)]), 90);
        assert_eq!(calculate_adaptive_concurrency(&[span(0, 4 * mib)]), 30);
        assert_eq!(calculate_adaptive_concurrency(&[span(0, 100 * mib)]), 25);
        assert_eq!(calculate_adaptive_concurrency(&[span(0, u64::MAX); 2]), 8);
    }
}
