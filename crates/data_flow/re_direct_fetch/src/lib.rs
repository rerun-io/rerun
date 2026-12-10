//! Fetch RRD chunks straight from object storage, merging nearby byte spans into HTTP range
//! requests.
//!
//! The building blocks plan merged ranges, send and retry range requests, and decode chunks.
//! They do no accounting, authentication or global concurrency limiting of their own.

mod decode;
mod error;
mod http;
mod plan;
mod scatter;

pub use self::decode::decode_chunk_from_bytes;
pub use self::error::{DirectFetchError, DirectFetchErrorKind};
pub use self::http::{
    DIRECT_FETCH_HTTP_CLIENT, DIRECT_FETCH_MAX_ATTEMPTS, FetchedRange, RetryFailure,
    build_range_request, fetch_range_bytes, retry_direct_fetch,
};
pub use self::plan::{
    ChunkInMergedRange, MergedRange, OverlappingSpans, calculate_adaptive_concurrency,
    calculate_optimal_gap_size, merge_ranges,
};
pub use self::scatter::{
    Gap, InvalidLayout, RangeLayout, ScatterSink, ScatterTarget, TooManyBytes, UnexpectedEof,
};
