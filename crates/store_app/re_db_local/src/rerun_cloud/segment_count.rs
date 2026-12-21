use std::sync::atomic::{AtomicUsize, Ordering};

use re_log_types::EntryId;
use re_protos::common::v1alpha1::ext::DatasetKind;

use super::RerunCloudHandler;
use crate::store::{Dataset, InMemoryStore};

#[cfg(not(target_arch = "wasm32"))]
const SEGMENT_COUNT_THRESHOLDS: [u32; 5] = [100, 1_000, 10_000, 100_000, MILLION_SEGMENTS];

#[cfg(not(target_arch = "wasm32"))]
const RERUN_DB_HINT_MIN_SEGMENTS: u32 = 10_000;

#[cfg(not(target_arch = "wasm32"))]
const MILLION_SEGMENTS: u32 = 1_000_000;

pub struct SegmentCount {
    current: AtomicUsize,

    #[cfg(not(target_arch = "wasm32"))]
    peak: AtomicUsize,

    #[cfg(not(target_arch = "wasm32"))]
    reports_growth: bool,
}

impl SegmentCount {
    pub fn new(store: &InMemoryStore) -> Self {
        let count = store
            .iter_datasets()
            .map(recording_segments_of)
            .sum::<usize>();
        Self {
            current: count.into(),
            #[cfg(not(target_arch = "wasm32"))]
            peak: count.into(),
            #[cfg(not(target_arch = "wasm32"))]
            reports_growth: false,
        }
    }

    pub fn changed(&self, before: usize, after: usize) {
        if after >= before {
            let total_before = self.current.fetch_add(after - before, Ordering::Relaxed);
            #[cfg(not(target_arch = "wasm32"))]
            if self.reports_growth
                && let Some(threshold) = self.new_threshold_reached(total_before + (after - before))
            {
                report_catalog_growth(threshold);
            }
            #[cfg(target_arch = "wasm32")]
            let _ = total_before;
        } else {
            self.current.fetch_sub(before - after, Ordering::Relaxed);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn new_threshold_reached(&self, total: usize) -> Option<u32> {
        let peak_before = self.peak.fetch_max(total, Ordering::Relaxed);
        crossed_threshold(peak_before, total)
    }
}

impl RerunCloudHandler {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_catalog_growth_reports(mut self) -> Self {
        self.segment_count.reports_growth = true;
        self
    }

    /// The number of segments across all recording datasets.
    pub fn num_recording_segments(&self) -> usize {
        self.segment_count.current.load(Ordering::Relaxed)
    }
}

pub fn recording_segments_in(store: &InMemoryStore, entry_id: EntryId) -> usize {
    store.dataset(entry_id).map_or(0, recording_segments_of)
}

fn recording_segments_of(dataset: &Dataset) -> usize {
    if dataset.dataset_kind() == DatasetKind::Recording {
        dataset.segments().len()
    } else {
        0
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn crossed_threshold(before: usize, after: usize) -> Option<u32> {
    SEGMENT_COUNT_THRESHOLDS
        .into_iter()
        .rev()
        .find(|&threshold| before < threshold as usize && threshold as usize <= after)
}

// TODO(RR-6723): show the hint where Python and viewer users see it.
#[cfg(not(target_arch = "wasm32"))]
fn report_catalog_growth(threshold: u32) {
    if threshold == MILLION_SEGMENTS {
        re_log::info!(
            "Wow! This catalog now holds a million segments or more. \
             We would love to hear how you use Rerun."
        );
    } else if RERUN_DB_HINT_MIN_SEGMENTS <= threshold {
        re_log::info!(
            "This catalog now holds {threshold} or more segments. \
             Need your data in object storage, shared with your team, or beyond one machine? \
             See Rerun DB: https://rerun.com/db"
        );
    }
    re_analytics::record(|| re_analytics::event::DbLocalCatalogGrew {
        segments_at_least: threshold,
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn catalog_growth_reports_the_largest_threshold_passed() {
        assert_eq!(crossed_threshold(0, 99), None);
        assert_eq!(crossed_threshold(99, 100), Some(100));
        assert_eq!(crossed_threshold(100, 999), None);
        assert_eq!(crossed_threshold(50, 20_000), Some(10_000));
        assert_eq!(crossed_threshold(150, 120), None);
        assert_eq!(crossed_threshold(999_999, 1_000_000), Some(1_000_000));
    }

    #[test]
    fn catalog_growth_reports_each_threshold_once() {
        let count = SegmentCount::new(&InMemoryStore::default());
        assert_eq!(count.new_threshold_reached(10_000), Some(10_000));
        assert_eq!(count.new_threshold_reached(9_999), None);
        assert_eq!(count.new_threshold_reached(10_000), None);
        assert_eq!(count.new_threshold_reached(100_000), Some(100_000));
    }
}
