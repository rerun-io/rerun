use std::collections::VecDeque;
use std::sync::LazyLock;

use re_mutex::Mutex;
use re_tuid::Tuid;

use super::web_image_decoder::DecodeJob;

// 32 concurrent decodes allow several frames per camera in a six-camera view.
// At 1920 × 1080, that's about 253 MiB of RGBA pixels in flight.
const MAX_IN_FLIGHT: usize = 32;

// Players from different recordings submit work on the same browser event loop.
// A per-player or per-recording queue would multiply the limit.
static QUEUE: LazyLock<Mutex<ImageDecodeQueue<DecodeJob>>> =
    LazyLock::new(|| Mutex::new(ImageDecodeQueue::new(MAX_IN_FLIGHT)));

pub fn enqueue(decoder: Tuid, job: DecodeJob) {
    if QUEUE.lock().enqueue_and_try_reserve_worker(decoder, job) {
        re_async::spawn_local(decode_worker());
    }
}

pub fn cancel_pending(decoder: Tuid) {
    QUEUE.lock().cancel_pending(decoder);
}

/// Workers take jobs in round-robin order across parallel video streams.
/// Each worker holds one slot until the queue is empty. A decoder reset cancels waiting
/// jobs for that stream, but a running decode keeps its slot until the promise settles.
async fn decode_worker() {
    loop {
        let Some(job) = QUEUE.lock().next() else {
            return;
        };
        job.run().await;
    }
}

struct Stream<T> {
    decoder: Tuid,
    pending: VecDeque<T>,
}

/// Shared by the image decoders on the browser event loop.
struct ImageDecodeQueue<T> {
    streams: VecDeque<Stream<T>>,
    workers: usize,
    limit: usize,
}

impl<T> ImageDecodeQueue<T> {
    fn new(limit: usize) -> Self {
        Self {
            streams: VecDeque::new(),
            workers: 0,
            limit,
        }
    }

    /// A worker must call `next` until it returns `None`, even after a decode error.
    #[must_use = "start a worker if this returns true"]
    fn enqueue_and_try_reserve_worker(&mut self, decoder: Tuid, job: T) -> bool {
        if let Some(stream) = self.streams.iter_mut().find(|s| s.decoder == decoder) {
            stream.pending.push_back(job);
        } else {
            self.streams.push_back(Stream {
                decoder,
                pending: VecDeque::from([job]),
            });
        }

        if self.workers < self.limit {
            self.workers += 1;
            true
        } else {
            false
        }
    }

    /// A browser decode already in flight still occupies its worker until its promise settles.
    fn cancel_pending(&mut self, decoder: Tuid) {
        self.streams.retain(|s| s.decoder != decoder);
    }

    /// Rotate between streams so one stream's prefetch cannot monopolize the workers.
    fn next(&mut self) -> Option<T> {
        if let Some(mut stream) = self.streams.pop_front()
            && let Some(job) = stream.pending.pop_front()
        {
            if !stream.pending.is_empty() {
                self.streams.push_back(stream);
            }
            Some(job)
        } else {
            self.workers -= 1;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use wasm_bindgen_test::wasm_bindgen_test;

    use super::*;

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn resetting_does_not_release_in_flight_slots() {
        let mut queue = ImageDecodeQueue::new(2);
        let a = Tuid::new();
        let b = Tuid::new();
        assert!(queue.enqueue_and_try_reserve_worker(a, 0));
        assert!(queue.enqueue_and_try_reserve_worker(b, 1));
        assert!(!queue.enqueue_and_try_reserve_worker(a, 2));
        assert_eq!(queue.next(), Some(0));
        assert_eq!(queue.next(), Some(1));

        queue.cancel_pending(a);
        assert!(!queue.enqueue_and_try_reserve_worker(a, 3));
        assert_eq!(queue.next(), Some(3));
        assert_eq!(queue.next(), None);
        assert_eq!(queue.next(), None);
        assert!(queue.enqueue_and_try_reserve_worker(b, 4));
    }

    #[wasm_bindgen_test]
    fn cancel_before_workers_start() {
        let mut queue = ImageDecodeQueue::new(1);
        let decoder = Tuid::new();
        assert!(queue.enqueue_and_try_reserve_worker(decoder, 0));
        queue.cancel_pending(decoder);
        assert!(!queue.enqueue_and_try_reserve_worker(decoder, 1));
        assert_eq!(queue.next(), Some(1));
        assert_eq!(queue.next(), None);
    }

    #[wasm_bindgen_test]
    fn round_robin_preserves_order_within_each_stream() {
        let mut queue = ImageDecodeQueue::new(1);
        let a = Tuid::new();
        let b = Tuid::new();
        assert!(queue.enqueue_and_try_reserve_worker(a, 1));
        assert!(!queue.enqueue_and_try_reserve_worker(a, 2));
        assert!(!queue.enqueue_and_try_reserve_worker(b, 3));
        assert!(!queue.enqueue_and_try_reserve_worker(b, 4));
        assert!(!queue.enqueue_and_try_reserve_worker(b, 5));
        assert_eq!(queue.next(), Some(1));
        assert_eq!(queue.next(), Some(3));
        assert_eq!(queue.next(), Some(2));
        assert_eq!(queue.next(), Some(4));
        assert_eq!(queue.next(), Some(5));
        assert_eq!(queue.next(), None);
    }
}
