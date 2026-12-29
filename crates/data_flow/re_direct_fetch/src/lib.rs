//! Fetch RRD chunks straight from object storage, merging nearby byte spans into HTTP range
//! requests.
//!
//! The building blocks plan merged ranges, send and retry range requests, and decode chunks.
//! They do no accounting, authentication or global concurrency limiting of their own.
//! [`HttpRangeReader`] reads spans of an object, such as its footer or its chunks, so
//! `RrdChunkProvider<HttpRangeReader>` serves the chunks of an RRD at a URL.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

mod decode;
mod error;
mod http;
mod object_version;
mod plan;
mod range_reader;
mod scatter;

#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub mod testing;

pub use self::decode::decode_chunk_from_bytes;
pub use self::error::{DirectFetchError, DirectFetchErrorKind};
pub use self::http::{
    DIRECT_FETCH_HTTP_CLIENT, DIRECT_FETCH_MAX_ATTEMPTS, FetchedRange, RetryFailure,
    build_range_request, fetch_range_bytes, retry_direct_fetch,
};
pub use self::object_version::ObjectVersion;
pub use self::plan::{ChunkInMergedRange, MergedRange, merge_ranges};
pub use self::range_reader::{HttpRangeReader, SharedReaders};
pub use self::scatter::{
    Gap, InvalidLayout, RangeLayout, ScatterSink, ScatterTarget, TooManyBytes, UnexpectedEof,
};
