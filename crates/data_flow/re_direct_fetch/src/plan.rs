//! Turning chunk byte spans into few, large HTTP range requests.

use re_log_encoding::rrd;
use re_span::Span;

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

/// Merge byte ranges of a single object into fewer, larger HTTP Range requests.
///
/// Ranges are merged when the gap between them is <= `max_gap_size` and the resulting
/// merged range does not exceed [`rrd::MAX_COALESCED_BYTES`].
/// Ranges with the same start offset are fetched once, for the first of them.
///
/// Overlapping ranges merge like adjacent ones, subject to the same size cap, so chunks of one
/// merged range may share bytes. [`crate::RangeLayout`] rejects such a range.
#[tracing::instrument(level = "trace", skip_all)]
pub fn merge_ranges(mut chunks: Vec<(usize, Span<u64>)>, max_gap_size: u64) -> Vec<MergedRange> {
    chunks.sort_by_key(|&(_, span)| span.start);
    chunks.dedup_by_key(|(_, span)| span.start);

    let spans = chunks.iter().map(|&(_, span)| span);
    rrd::coalesce(spans, max_gap_size, rrd::MAX_COALESCED_BYTES)
        .map(|(file_range, entries)| MergedRange {
            file_range,
            chunks: chunks[entries.range()]
                .iter()
                .map(|&(row, span)| ChunkInMergedRange {
                    row,
                    span_in_merged: span.sub(file_range.start),
                })
                .collect(),
        })
        .collect()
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
        let half = rrd::MAX_COALESCED_BYTES / 2;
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
}
