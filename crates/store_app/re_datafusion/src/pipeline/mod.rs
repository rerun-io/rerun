//! The streaming dataset-query pipeline (`PIPELINE_V2.md`).
//!
//! Per DataFusion partition, one owned stream tree: a plan-driven fetch
//! executor (`buffered(N)`, issuance gated by the byte window `W`) feeds
//! per-segment processing driven by a plan-cursor watermark, with ordered
//! head-of-line emission.
//!
//! The pure internals here carry the invariants the executor relies on:
//!
//! * [`plan`] — the immutable per-partition fetch plan, ordered by
//!   `[segment, cursor key]`, which is both issuance and emission order.
//! * [`window`] — `W`, the single flow-control knob, denominated in
//!   plan-estimate bytes.
//! * [`emitter`] — what turns a segment's chunks into rows, on the
//!   `QueryHandle` path or the columnar one ([`columnar`]).
//! * [`segment`] — per-segment state, whose plan cursor yields the safe
//!   horizon that gates emission.
//!
//! Runs every dataset scan unless `RERUN_DATAFRAME_PIPELINE=v1` (see
//! [`DataframePipeline`]); the branch point is `SegmentStreamExec::execute`.

mod bridge;
mod columnar;
mod config;
mod driver;
mod emitter;
mod executor;
pub(crate) mod plan;
#[cfg(test)]
mod reference;
pub(crate) mod segment;
#[cfg(test)]
mod test_support;
pub(crate) mod window;

pub use bridge::{V2PartitionCtx, execute_partition};
pub use config::{DataframePipeline, FetchConfig, RowEmitterKind};
#[cfg(test)]
pub use test_support::{
    FetchBehavior, MockFetchClient, chunk_info_batch, scalar_chunk, segment_id_only_schema,
    test_pending_analytics,
};
