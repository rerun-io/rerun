//! Responsible for tracking in-progress chunk downloads for larger-than-RAM.

use std::collections::BTreeSet;
use std::sync::Arc;

use emath::NumExt as _;
use re_chunk::{Chunk, ChunkId};
use re_mutex::Mutex;

/// Whether a failed chunk load is worth trying again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkLoadErrorKind {
    /// The same request may succeed later, e.g. after a lost connection or a timeout.
    Retryable,

    /// Requesting the same chunks again would fail the same way.
    Permanent,
}

/// Why a requested root chunk did not arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootChunkLoadFailure {
    /// Requesting the root chunk again may succeed.
    Retryable,

    /// Requesting the root chunk again would fail the same way.
    Permanent,

    /// A request for this and other root chunks failed permanently.
    ///
    /// The cause may be any of those root chunks, so request each one alone to find it.
    PermanentInBatch,
}

/// A batch of chunks being loaded from a remote server.
pub type ChunkPromise = poll_promise::Promise<Result<Vec<Chunk>, ChunkLoadErrorKind>>;

/// Information about a batch of chunks being downloaded.
#[derive(Clone, Debug, re_byte_size::SizeBytes)]
pub struct RequestInfo {
    /// What chunks are included in this batch.
    pub root_chunk_ids: ahash::HashSet<ChunkId>,

    /// Row indices in the RRD manifest.
    pub row_indices: BTreeSet<usize>,

    /// Total uncompressed size of all chunks in bytes.
    pub size_bytes_uncompressed: u64,

    /// Size on-wire of all chunks in bytes.
    pub size_bytes_on_wire: u64,
}

/// Represents a batch of chunks being downloaded.
#[derive(re_byte_size::SizeBytes)]
pub struct ChunkBatchRequest {
    // The poll_promise API is a bit unergonomic.
    // For one, it is not `Sync`.
    // For another, it is not `Clone`.
    // There is room for something better here at some point.
    #[size_bytes(ignore)] // No byte size impl
    pub promise: Mutex<Option<ChunkPromise>>,

    pub info: Arc<RequestInfo>,
}

#[derive(Clone, Copy, re_byte_size::SizeBytes)]
pub struct ByteFloat(pub f64);

impl std::iter::Sum for ByteFloat {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        Self(iter.fold(0.0, |acc, item| acc + item.0))
    }
}

impl std::ops::Mul<f32> for ByteFloat {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self::Output {
        Self(self.0 * rhs as f64)
    }
}

impl std::ops::Div<f32> for ByteFloat {
    type Output = Self;

    fn div(self, rhs: f32) -> Self::Output {
        Self(self.0 / rhs as f64)
    }
}

/// The requests that finished since the last call to [`ChunkRequests::receive_finished`].
#[derive(Default)]
pub struct FinishedRequests {
    /// The chunks of the requests that succeeded.
    pub chunks: Vec<Chunk>,

    /// The requested root chunks that arrived.
    pub loaded_root_chunks: Vec<ChunkId>,

    /// The requested root chunks that did not arrive, and why.
    ///
    /// A root chunk that a successful request left out counts as a permanent failure.
    pub failed_root_chunks: Vec<(ChunkId, RootChunkLoadFailure)>,
}

/// In-progress downloads of chunks.
///
/// Used for larger-than-RAM streaming.
#[derive(re_byte_size::SizeBytes)]
pub struct ChunkRequests {
    requests: Vec<ChunkBatchRequest>,

    #[size_bytes(ignore)] // No byte size impl
    pub download_size_history: emath::History<ByteFloat>,

    // Used for debug UI. Could maybe be a `egui::History`.
    #[size_bytes(ignore)] // No byte size impl
    pub recently_canceled: emath::History<usize>,
}

impl Default for ChunkRequests {
    fn default() -> Self {
        Self {
            requests: Vec::new(),
            download_size_history: emath::History::new(0..50, 2.0),
            recently_canceled: emath::History::new(0..100, 1.0),
        }
    }
}

static_assertions::assert_impl_all!(ChunkRequests: Sync);

#[cfg(feature = "testing")]
impl Clone for ChunkRequests {
    fn clone(&self) -> Self {
        use tap::Tap as _;

        // This means the clone will have to start downloads from scratch.
        // In practice, the `Clone` feature is only used for tests.

        Self {
            requests: Vec::new(),

            download_size_history: self.download_size_history.clone().tap_mut(|h| h.clear()),

            recently_canceled: self.recently_canceled.clone().tap_mut(|h| h.clear()),
        }
    }
}

impl ChunkRequests {
    pub fn has_pending(&self) -> bool {
        !self.requests.is_empty()
    }

    /// How much data is currently in transit?
    ///
    /// The size is the on-wire size, which is usually
    /// the _compressed_ size.
    pub fn num_on_wire_bytes_pending(&self) -> u64 {
        self.requests
            .iter()
            .map(|b| b.info.size_bytes_on_wire)
            .sum()
    }

    /// The root chunks of all in-progress downloads.
    pub fn pending_root_chunk_ids(&self) -> impl Iterator<Item = ChunkId> + '_ {
        self.requests
            .iter()
            .flat_map(|b| b.info.root_chunk_ids.iter().copied())
    }

    /// Average of bytes/second over recent history.
    pub fn bandwidth(&self) -> Option<f64> {
        self.download_size_history.bandwidth().map(|b| b.0)
    }

    /// Returns how fresh the bandwidth data is, as a normalized value from 0.0 to 1.0.
    ///
    /// - `1.0` means the most recent download just completed.
    /// - `0.0` means no downloads have completed within `Self.download_size_history.max_age()`.
    pub fn bandwidth_data_freshness(&self, egui_now_time: f64) -> f64 {
        self.download_size_history
            .iter()
            .last()
            .map(|(t, _)| {
                let age = egui_now_time - t;

                (1.0 - age / self.download_size_history.max_age() as f64).at_least(0.0)
            })
            .unwrap_or(0.0)
    }

    /// See if any requests have finished since last call.
    #[must_use = "Returns newly received chunks, and root chunks whose download failed"]
    pub fn receive_finished(&mut self, egui_now_time: f64) -> FinishedRequests {
        re_tracing::profile_function!();

        let mut finished = FinishedRequests::default();

        let history = &mut self.download_size_history;
        history.flush(egui_now_time);
        self.requests.retain_mut(|batch| {
            let mut promise_opt = batch.promise.lock();
            if let Some(promise) = promise_opt.take() {
                match promise.try_take() {
                    Ok(Ok(mut chunks)) => {
                        // A chunk the request did not ask for, e.g. read from an object that
                        // changed since its manifest was made, must not reach the store.
                        let num_returned = chunks.len();
                        chunks.retain(|chunk| batch.info.root_chunk_ids.contains(&chunk.id()));
                        if chunks.len() < num_returned {
                            re_log::warn_once!(
                                "A chunk load returned chunks that were not requested; they were dropped"
                            );
                        }

                        let returned: ahash::HashSet<ChunkId> =
                            chunks.iter().map(|chunk| chunk.id()).collect();
                        for &root_chunk_id in &batch.info.root_chunk_ids {
                            if returned.contains(&root_chunk_id) {
                                finished.loaded_root_chunks.push(root_chunk_id);
                            } else {
                                re_log::error_once!(
                                    "The server did not return some chunks that the recording's manifest lists. That data will be missing from the viewer."
                                );
                                finished
                                    .failed_root_chunks
                                    .push((root_chunk_id, RootChunkLoadFailure::Permanent));
                            }
                        }
                        finished.chunks.extend(chunks);
                        history.add(
                            egui_now_time,
                            ByteFloat(batch.info.size_bytes_on_wire as f64),
                        );
                        false
                    }
                    Ok(Err(kind)) => {
                        let failure = match kind {
                            ChunkLoadErrorKind::Retryable => RootChunkLoadFailure::Retryable,
                            ChunkLoadErrorKind::Permanent
                                if batch.info.root_chunk_ids.len() == 1 =>
                            {
                                RootChunkLoadFailure::Permanent
                            }
                            ChunkLoadErrorKind::Permanent => RootChunkLoadFailure::PermanentInBatch,
                        };
                        finished
                            .failed_root_chunks
                            .extend(batch.info.root_chunk_ids.iter().map(|&id| (id, failure)));
                        false
                    }
                    Err(promise) => {
                        *promise_opt = Some(promise);
                        true
                    }
                }
            } else {
                false
            }
        });

        finished
    }

    pub fn add(&mut self, batch: ChunkBatchRequest) {
        self.requests.push(batch);
    }

    /// Returns info about all in-progress downloads.
    pub fn pending_requests(&self) -> Vec<Arc<RequestInfo>> {
        self.requests
            .iter()
            .map(|batch| Arc::clone(&batch.info))
            .collect()
    }

    /// Cancel all fetches of things that are not longer desired.
    ///
    /// Returned all root chunks that whose download got cancelled.
    #[must_use = "Returns root chunks whose download got cancelled. Mark them as unloaded!"]
    pub fn cancel_outdated_requests(
        &mut self,
        egui_now_time: f64,
        desired_root_chunks: &ahash::HashSet<ChunkId>,
    ) -> Vec<ChunkId> {
        re_tracing::profile_function!();

        let batches = &mut self.requests;

        let mut canceled_root_chunks = vec![];

        let num_batches_before = batches.len();
        batches.retain(|batch| {
            if batch.info.root_chunk_ids.is_disjoint(desired_root_chunks) {
                canceled_root_chunks.extend(batch.info.root_chunk_ids.iter().copied());
                false // cancel
            } else {
                true // keep
            }
        });

        let num_canceled = num_batches_before - batches.len();

        self.recently_canceled.flush(egui_now_time);

        if 0 < num_canceled {
            re_log::trace!("Canceled {num_canceled} in-flight chunk fetches");
            self.recently_canceled.add(egui_now_time, num_canceled);
        }

        canceled_root_chunks
    }
}

#[cfg(test)]
mod tests {
    use re_chunk::RowId;
    use re_log_types::TimePoint;
    use re_log_types::example_components::{MyPoint, MyPoints};

    use super::*;

    fn request(root_chunk_ids: &[ChunkId], promise: ChunkPromise) -> ChunkBatchRequest {
        ChunkBatchRequest {
            promise: Mutex::new(Some(promise)),
            info: Arc::new(RequestInfo {
                root_chunk_ids: root_chunk_ids.iter().copied().collect(),
                row_indices: BTreeSet::new(),
                size_bytes_uncompressed: 0,
                size_bytes_on_wire: 0,
            }),
        }
    }

    /// One request fails while another is still in progress. The root chunks of the failed
    /// request are returned once, and the other request stays pending.
    #[test]
    fn failed_request_returns_its_root_chunks() {
        let failed_chunk_id = ChunkId::new();
        let pending_chunk_id = ChunkId::new();
        let (_sender, pending) = ChunkPromise::new();

        let mut requests = ChunkRequests::default();
        requests.add(request(
            &[failed_chunk_id],
            ChunkPromise::from_ready(Err(ChunkLoadErrorKind::Retryable)),
        ));
        requests.add(request(&[pending_chunk_id], pending));

        let finished = requests.receive_finished(0.0);
        assert!(finished.chunks.is_empty());
        assert_eq!(
            finished.failed_root_chunks,
            vec![(failed_chunk_id, RootChunkLoadFailure::Retryable)]
        );

        assert_eq!(requests.pending_requests().len(), 1);
        assert!(requests.receive_finished(0.0).failed_root_chunks.is_empty());
    }

    /// A request for several root chunks fails permanently. Each of them is to be requested
    /// alone, since any one of them may be the cause.
    #[test]
    fn permanent_failure_of_a_batch_isolates_its_root_chunks() {
        let lone = ChunkId::new();
        let batched = [ChunkId::new(), ChunkId::new()];

        let mut requests = ChunkRequests::default();
        requests.add(request(
            &[lone],
            ChunkPromise::from_ready(Err(ChunkLoadErrorKind::Permanent)),
        ));
        requests.add(request(
            &batched,
            ChunkPromise::from_ready(Err(ChunkLoadErrorKind::Permanent)),
        ));

        let failures: ahash::HashMap<ChunkId, RootChunkLoadFailure> = requests
            .receive_finished(0.0)
            .failed_root_chunks
            .into_iter()
            .collect();
        assert_eq!(failures[&lone], RootChunkLoadFailure::Permanent);
        for id in batched {
            assert_eq!(failures[&id], RootChunkLoadFailure::PermanentInBatch);
        }
    }

    fn chunk() -> Chunk {
        Chunk::builder("points")
            .with_component_batch(
                RowId::new(),
                TimePoint::STATIC,
                (
                    MyPoints::descriptor_points(),
                    &[MyPoint::new(1.0, 2.0)] as _,
                ),
            )
            .build()
            .expect("chunk builds")
    }

    fn finished_request(root_chunk_ids: &[ChunkId], chunks: Vec<Chunk>) -> FinishedRequests {
        let mut requests = ChunkRequests::default();
        requests.add(request(
            root_chunk_ids,
            ChunkPromise::from_ready(Ok(chunks)),
        ));
        requests.receive_finished(0.0)
    }

    #[test]
    fn a_chunk_left_out_of_a_successful_load_fails_permanently() {
        let returned = chunk();
        let left_out = ChunkId::new();

        let finished = finished_request(&[returned.id(), left_out], vec![returned.clone()]);

        assert_eq!(finished.loaded_root_chunks, [returned.id()]);
        assert_eq!(
            finished.failed_root_chunks,
            [(left_out, RootChunkLoadFailure::Permanent)]
        );
        assert_eq!(finished.chunks.len(), 1);
    }

    #[test]
    fn a_chunk_that_was_not_requested_is_dropped() {
        let requested = chunk();
        let unrequested = chunk();

        let finished = finished_request(&[requested.id()], vec![requested.clone(), unrequested]);

        assert_eq!(finished.loaded_root_chunks, [requested.id()]);
        assert!(finished.failed_root_chunks.is_empty());
        assert_eq!(
            finished.chunks.iter().map(Chunk::id).collect::<Vec<_>>(),
            [requested.id()]
        );
    }
}
