//! Planning batched reads of byte spans: how far apart two spans may be to share one read, how
//! many reads to keep in flight, and the grouping itself.

use re_span::Span;

/// Largest span one coalesced read may cover, gaps included.
///
/// Bounds the memory one in-flight read holds, and the bytes a retry of it repeats.
pub const MAX_COALESCED_BYTES: u64 = 16 * 1024 * 1024;

/// Group spans sorted by start, yielding each covering span and its input indices.
///
/// Both limits are inclusive. A span larger than `max_size` forms its own group.
/// Each input span's exclusive end must fit in `u64`.
pub fn coalesce(
    spans: impl Iterator<Item = Span<u64>>,
    max_gap: u64,
    max_size: u64,
) -> impl Iterator<Item = (Span<u64>, Span<usize>)> {
    let mut spans = spans.enumerate().peekable();
    std::iter::from_fn(move || {
        let (first, mut merged) = spans.next()?;
        let mut entries = Span::from_start_len(first, 1);
        while let Some(&(_, next)) = spans.peek() {
            if next.start.saturating_sub(merged.end()) > max_gap {
                break;
            }
            let candidate = merged.union(next);
            if candidate.len > max_size {
                break;
            }
            merged = candidate;
            entries.len += 1;
            spans.next();
        }
        Some((merged, entries))
    })
}

/// The number of `spans` and their total length, saturating.
fn count_and_total(spans: impl IntoIterator<Item = Span<u64>>) -> (usize, u64) {
    spans.into_iter().fold((0, 0u64), |(count, total), span| {
        (count + 1, total.saturating_add(span.len))
    })
}

/// Returns the largest gap to read across, given the spans to read before merging.
///
/// Uses 25% of the average span size, so merging wastes at most 25% extra bandwidth.
///
/// When the spans total at most `min_total_bytes`, returns `min_total_bytes` instead, so the
/// spans of a small read merge across gaps of up to `min_total_bytes`.
/// Spans further apart still need separate reads, and [`coalesce`]'s size limit still applies.
/// Pass it for stores whose request-rate limits cost more than the wasted bandwidth.
pub fn calculate_optimal_gap_size(
    spans: impl IntoIterator<Item = Span<u64>>,
    min_total_bytes: Option<u64>,
) -> u64 {
    let (count, total_bytes) = count_and_total(spans);
    if count < 2 {
        return 0;
    }

    if let Some(min_bytes) = min_total_bytes
        && total_bytes <= min_bytes
    {
        return min_bytes;
    }

    let avg_chunk_size = total_bytes as f64 / count as f64;
    (avg_chunk_size * 0.25) as u64
}

/// How many reads to keep in flight, from the spans to read before merging.
///
/// Small spans are latency-bound (high concurrency helps), large spans are
/// bandwidth-bound (fewer concurrent reads avoids contention).
pub fn calculate_adaptive_concurrency(spans: impl IntoIterator<Item = Span<u64>>) -> usize {
    let (count, total_bytes) = count_and_total(spans);
    if count == 0 {
        return 1;
    }
    let avg_range_size = total_bytes / count as u64;

    // Factor 1: range size determines base concurrency
    let base_concurrency = if avg_range_size <= 128 * 1024 {
        130
    } else if avg_range_size <= 2 * 1024 * 1024 {
        90
    } else {
        30
    };

    // Factor 2: memory pressure limiter based on total data
    let memory_limit = if total_bytes <= 50 * 1024 * 1024 {
        base_concurrency
    } else if total_bytes <= 200 * 1024 * 1024 {
        25
    } else {
        8
    };

    base_concurrency.min(memory_limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_preserves_indices_across_gap_and_size_limits() {
        let span = Span::from_start_len;
        let spans = [span(0, 3), span(0, 3), span(5, 2), span(7, 1), span(11, 1)];
        let groups = coalesce(spans.into_iter(), 2, 7).collect::<Vec<_>>();
        assert_eq!(
            groups,
            [
                (span(0, 7), Span::from_start_len(0, 3)),
                (span(7, 1), Span::from_start_len(3, 1)),
                (span(11, 1), Span::from_start_len(4, 1)),
            ]
        );
    }

    #[test]
    fn gap_is_a_quarter_of_the_average_span() {
        let span = Span::from_start_len;
        assert_eq!(calculate_optimal_gap_size([span(100, 200)], None), 0);
        assert_eq!(
            calculate_optimal_gap_size([span(0, 100), span(100, 100)], None),
            25
        );
        assert_eq!(
            calculate_optimal_gap_size([span(0, 10), span(10, 20), span(30, 30)], None),
            5
        );
    }

    #[test]
    fn gap_size_saturates_on_huge_spans() {
        let huge = [Span::from_start_len(0, u64::MAX); 2];
        let expected = ((u64::MAX as f64 / 2.0) * 0.25) as u64;
        assert_eq!(
            calculate_optimal_gap_size(huge, Some(1024 * 1024)),
            expected
        );
    }

    #[test]
    fn small_reads_merge_up_to_the_floor() {
        let span = Span::from_start_len;
        let min_total_bytes = 1024 * 1024;
        let spans = [
            span(0, 1024),
            span(100 * 1024, 1024),
            span(200 * 1024, 1024),
            span(300 * 1024, 1024),
        ];
        assert_eq!(calculate_optimal_gap_size(spans, None), 256);
        let gap = calculate_optimal_gap_size(spans, Some(min_total_bytes));
        assert_eq!(gap, min_total_bytes);
        assert_eq!(coalesce(spans.into_iter(), gap, u64::MAX).count(), 1);

        // Past the floor, the quarter-of-average rule applies again.
        let spans = [
            span(0, min_total_bytes),
            span(2 * min_total_bytes, min_total_bytes),
        ];
        assert_eq!(
            calculate_optimal_gap_size(spans, Some(min_total_bytes)),
            min_total_bytes / 4
        );
    }

    #[test]
    fn concurrency_drops_as_spans_grow() {
        let span = Span::from_start_len;
        let mib = 1024 * 1024;
        assert_eq!(calculate_adaptive_concurrency([]), 1);
        assert_eq!(calculate_adaptive_concurrency([span(0, 1024)]), 130);
        assert_eq!(calculate_adaptive_concurrency([span(0, mib)]), 90);
        assert_eq!(calculate_adaptive_concurrency([span(0, 4 * mib)]), 30);
        assert_eq!(calculate_adaptive_concurrency([span(0, 100 * mib)]), 25);
        assert_eq!(calculate_adaptive_concurrency([span(0, u64::MAX); 2]), 8);
    }
}
