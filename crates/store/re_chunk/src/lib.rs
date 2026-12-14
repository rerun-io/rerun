#![allow(clippy::iter_over_hash_type)]

//! A chunk of Rerun data, encoded using Arrow. Used for logging, transport, storage and compute.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

mod builder;
mod chunk;
mod clear;
mod earliest_at;
mod iter;
mod latest_at;
mod merge;
mod range;
mod shuffle;
mod slice;
pub mod split_columns;
mod split_rows;
mod transport;
mod unit_chunk;

#[cfg(not(target_arch = "wasm32"))]
mod batcher;

// Re-exports
#[doc(no_inline)]
pub use {
    arrow::array::Array as ArrowArray,
    re_log_types::{EntityPath, TimeInt, TimePoint, Timeline, TimelineName},
    re_span::Span,
    re_types_core::{ArchetypeName, ChunkId, ComponentIdentifier, ComponentType, RowId},
};

#[cfg(not(target_arch = "wasm32"))]
pub use self::batcher::{
    BatcherFlushError, BatcherHooks, ChunkBatcher, ChunkBatcherConfig, ChunkBatcherError,
    ChunkBatcherResult, PendingRow,
};
pub use self::builder::{ChunkBuilder, TimeColumnBuilder};
pub use self::chunk::{
    Chunk, ChunkComponents, ChunkError, ChunkResult, OutOfBoundsKind, TimeColumn, TimeColumnError,
};
pub use self::earliest_at::EarliestAtQuery;
pub use self::iter::{
    BoolOptSliceIter, ChunkComponentIter, ChunkComponentIterItem, ChunkComponentSlicer,
    ChunkIndicesIter, NativeOptSliceIter, StringOptSliceIter,
};
pub use self::latest_at::LatestAtQuery;
pub use self::range::{RangeQuery, RangeQueryOptions};
pub use self::split_rows::SplitRowsOptions;
pub use self::unit_chunk::{ChunkShared, UnitChunkShared};

pub mod external {
    #[cfg(not(target_arch = "wasm32"))]
    pub use crossbeam;
    pub use {arrow, nohash_hasher, re_byte_size, re_log_types};
}
