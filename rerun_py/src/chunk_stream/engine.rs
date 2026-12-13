//! Pull-based execution engine for chunk pipelines.
//!
//! This module contains the runtime machinery that powers [`super::stream::LazyChunkStream`].
//! Everything here sits behind the [`super::stream::LazyChunkStream::compile`] boundary: the
//! pipeline description builds up a declarative graph, and `compile()` turns it into a chain of
//! [`ChunkStream`] implementors defined here.
//!
//! Each `compile()` call creates a [`CompileContext`] that carries whole-graph state for that
//! single compilation pass (e.g. shared split channels). There is no mutable state shared across
//! compile calls — the same pipeline description can be compiled and drained repeatedly.

use std::collections::HashMap;
use std::sync::Arc;

use pyo3::exceptions::PyStopIteration;
use pyo3::prelude::*;

use re_chunk::Chunk;

use super::error::{ChunkPipelineError, PythonException, py_callable_err};
use super::stream::{
    LazyChunkStream, MergeResult, PipelineStep, SplitOrigin, SplitSide, StreamSource,
    StructuredFilter,
};
use super::{ChunkStream, ChunkStreamFactory};

/// Compile a [`LazyChunkStream`] into a runnable [`ChunkStream`] chain.
pub fn compile(stream: &LazyChunkStream) -> Box<dyn ChunkStream> {
    // First pass: detect dangling split branches so we can degenerate them to filter/drop
    // (a dangling branch would otherwise stall the pipeline via its bounded channel).
    let split_usage = scan_split_usage(stream);

    // Second pass: turn the DAG into a runnable stream.
    let mut ctx = CompileContext::new(split_usage);
    compile_inner(stream, &mut ctx)
}

// ---------------------------------------------------------------------------
// Compile
// ---------------------------------------------------------------------------

/// Channel payload: either a chunk or an error from the upstream thread.
type ChannelItem = Result<Arc<Chunk>, ChunkPipelineError>;

/// Newtype adapter to use `Arc<SplitOrigin>` as a map key, using pointer identity (which is the
/// convention used by [`LazyChunkStream`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SplitOriginId(usize);

impl SplitOriginId {
    fn new(split_origin: &Arc<SplitOrigin>) -> Self {
        Self(Arc::as_ptr(split_origin) as usize)
    }
}

/// The two outbound channels of a split node.
struct SplitChannels {
    rx_match: Option<crossbeam::channel::Receiver<ChannelItem>>,
    rx_nomatch: Option<crossbeam::channel::Receiver<ChannelItem>>,
}

/// Which sides of a split are reachable from the sink.
#[derive(Default)]
struct SplitUsage {
    matched_used: bool,
    unmatched_used: bool,

    /// Prevents scanning the same split's upstream twice.
    upstream_scanned: bool,
}

/// Per-compilation-pass state.
///
/// Carries whole-graph information that is needed when compiling a pipeline tree into a
/// [`ChunkStream`] chain. Currently this is the split channel registry and the reachability
/// information from the scan pass.
struct CompileContext {
    /// For each [`SplitOrigin`], the pair of receivers produced by the routing thread.
    /// The first branch to compile a given split spawns the thread and stashes both
    /// receivers here; the second branch takes the remaining one.
    split_channels: HashMap<SplitOriginId, SplitChannels>,

    /// Per-split reachability from the scan pass.
    split_usage: HashMap<SplitOriginId, SplitUsage>,
}

impl CompileContext {
    fn new(split_usage: HashMap<SplitOriginId, SplitUsage>) -> Self {
        Self {
            split_channels: HashMap::new(),
            split_usage,
        }
    }

    /// Get or create the channel pair for a split. On first call for a given `desc`,
    /// compiles the upstream, spawns the routing thread, and returns the requested receiver.
    /// On second call, returns the remaining receiver.
    fn take_split_receiver(
        &mut self,
        desc: &Arc<SplitOrigin>,
        side: SplitSide,
    ) -> crossbeam::channel::Receiver<ChannelItem> {
        let key = SplitOriginId::new(desc);

        if !self.split_channels.contains_key(&key) {
            // Compile the shared upstream within this same context. We do this before
            // inserting into the map to avoid a borrow conflict. This is safe because
            // the upstream cannot contain this split (that would be a cycle).
            let upstream = compile_inner(&desc.upstream, self);

            let (tx_match, rx_match) =
                crossbeam::channel::bounded::<ChannelItem>(super::CHUNK_CHANNEL_CAPACITY);
            let (tx_nomatch, rx_nomatch) =
                crossbeam::channel::bounded::<ChannelItem>(super::CHUNK_CHANNEL_CAPACITY);

            let filter = desc.filter.clone();

            std::thread::Builder::new()
                .name("chunk-split-router".into())
                .spawn(move || {
                    let mut stream = upstream;
                    let mut match_alive = true;
                    let mut nomatch_alive = true;

                    loop {
                        match stream.next() {
                            Ok(Some(chunk)) => {
                                let (matching, complement) = filter.split(chunk);

                                if match_alive
                                    && let Some(m) = matching
                                    && re_quota_channel::send_crossbeam(&tx_match, Ok(m)).is_err()
                                {
                                    match_alive = false;
                                }

                                if nomatch_alive
                                    && let Some(c) = complement
                                    && re_quota_channel::send_crossbeam(&tx_nomatch, Ok(c)).is_err()
                                {
                                    nomatch_alive = false;
                                }

                                if !match_alive && !nomatch_alive {
                                    break;
                                }
                            }

                            Ok(None) => break,

                            Err(err) => {
                                // Send the error to both live branches so the sink
                                // sees it regardless of which branch it reads first.
                                if match_alive {
                                    re_quota_channel::send_crossbeam(&tx_match, Err(err.clone()))
                                        .ok();
                                }

                                if nomatch_alive {
                                    re_quota_channel::send_crossbeam(&tx_nomatch, Err(err)).ok();
                                }

                                break;
                            }
                        }
                    }
                })
                .expect("Failed to spawn split router thread");

            self.split_channels.insert(
                key,
                SplitChannels {
                    rx_match: Some(rx_match),
                    rx_nomatch: Some(rx_nomatch),
                },
            );
        }

        let channels = self.split_channels.get_mut(&key).expect("just inserted");

        match side {
            SplitSide::Matched => channels.rx_match.take().expect(
                "split matched-branch receiver already taken (compiled twice in same pass?)",
            ),
            SplitSide::Unmatched => channels.rx_nomatch.take().expect(
                "split unmatched-branch receiver already taken (compiled twice in same pass?)",
            ),
        }
    }

    /// Returns `true` if both sides of the split are reachable from the sink.
    fn split_has_both_sides(&self, key: &SplitOriginId) -> bool {
        self.split_usage
            .get(key)
            .is_some_and(|u| u.matched_used && u.unmatched_used)
    }
}

// ---------------------------------------------------------------------------
// Scan pass — detect split branch reachability
// ---------------------------------------------------------------------------

fn scan_split_usage(root: &LazyChunkStream) -> HashMap<SplitOriginId, SplitUsage> {
    let mut usage = HashMap::new();
    scan_inner(root, &mut usage);
    usage
}

fn scan_inner(stream: &LazyChunkStream, usage: &mut HashMap<SplitOriginId, SplitUsage>) {
    match stream.source() {
        StreamSource::SplitBranch { origin, side } => {
            let key = SplitOriginId::new(origin);
            let entry = usage.entry(key).or_default();
            match side {
                SplitSide::Matched => entry.matched_used = true,
                SplitSide::Unmatched => entry.unmatched_used = true,
            }
            if !entry.upstream_scanned {
                entry.upstream_scanned = true;
                scan_inner(&origin.upstream, usage);
            }
        }

        StreamSource::Merged(streams) => {
            for s in streams {
                scan_inner(s, usage);
            }
        }

        StreamSource::StreamFactory(_) | StreamSource::PyIterable(_) => {}
    }
}

/// Recursive compilation with a shared context.
fn compile_inner(stream: &LazyChunkStream, ctx: &mut CompileContext) -> Box<dyn ChunkStream> {
    let all_steps = stream.steps();

    let (source, remaining_steps) = match stream.source() {
        StreamSource::StreamFactory(factory) => build_factory_source(factory.as_ref(), all_steps),

        StreamSource::PyIterable(obj) => {
            let cloned = Python::attach(|py| obj.clone_ref(py));
            (
                Box::new(PyIteratorSource::new(cloned)) as Box<dyn ChunkStream>,
                all_steps,
            )
        }

        StreamSource::Merged(streams) => (compile_merged(streams, ctx), all_steps),

        StreamSource::SplitBranch { origin, side } => {
            (compile_split_branch(origin, *side, ctx), all_steps)
        }
    };

    apply_steps(source, remaining_steps)
}

/// Collect and AND-merge leading [`PipelineStep::Filter`] steps into a single filter.
///
/// Stops at the first non-`Filter` step (`Drop`, `Lenses`, `Map`, `FlatMap`) and at the first
/// merge `Conflict` or `Empty` (both leave the offending filter in place for normal post-source
/// execution). Returns `(merged, remaining)` where `remaining` is the slice of unconsumed steps,
/// or `None` if no meaningful filter can be pushed (no leading filters at all, or the merged
/// filter ended up a no-op).
fn collect_leading_filters(steps: &[PipelineStep]) -> Option<(StructuredFilter, &[PipelineStep])> {
    let mut merged: Option<StructuredFilter> = None;
    let mut consumed = 0;

    for step in steps {
        let PipelineStep::Filter(f) = step else {
            break;
        };

        match merged.as_ref() {
            None => {
                merged = Some(f.clone());
                consumed += 1;
            }

            Some(cur) => match cur.try_merge(f) {
                MergeResult::Merged(m) => {
                    merged = Some(m);
                    consumed += 1;
                }

                MergeResult::Conflict | MergeResult::Empty => break,
            },
        }
    }

    let m = merged?;
    if m.is_noop() {
        None
    } else {
        Some((m, &steps[consumed..]))
    }
}

/// Build the source `ChunkStream` for a [`StreamSource::StreamFactory`], opportunistically
/// pushing leading filters into the factory. Returns the source stream and the slice of
/// pipeline steps that remain to be applied by `apply_steps`.
///
/// Factories that can't push down anything inherit the trait's default `create_with_pushdown`,
/// which calls `create()` and wraps the result in a `FilterStream`. The net effect is that any
/// leading-filter prefix is consolidated into a single post-source `FilterStream`, whether or
/// not the source did real pushdown work.
fn build_factory_source<'a>(
    factory: &dyn ChunkStreamFactory,
    steps: &'a [PipelineStep],
) -> (Box<dyn ChunkStream>, &'a [PipelineStep]) {
    let Some((merged, remaining)) = collect_leading_filters(steps) else {
        let source: Box<dyn ChunkStream> = match factory.create() {
            Ok(s) => s,
            Err(err) => Box::new(FailedSource(Some(err))),
        };
        return (source, steps);
    };

    match factory.create_with_pushdown(&merged) {
        Ok(stream) => (stream, remaining),
        Err(err) => (Box::new(FailedSource(Some(err))), steps),
    }
}

fn apply_steps(mut compiled: Box<dyn ChunkStream>, steps: &[PipelineStep]) -> Box<dyn ChunkStream> {
    for step in steps {
        compiled = match step {
            PipelineStep::Filter(f) => Box::new(FilterStream::new(compiled, f.clone())),
            PipelineStep::Drop(f) => Box::new(DropStream::new(compiled, f.clone())),
            PipelineStep::Lenses { lenses, content } => {
                Box::new(LensesStream::new(compiled, lenses.clone(), content.clone()))
            }
            PipelineStep::Map(callable) => {
                let cloned = Python::attach(|py| callable.clone_ref(py));
                Box::new(MapStream {
                    inner: compiled,
                    map_fn: cloned,
                })
            }
            PipelineStep::FlatMap(callable) => {
                let cloned = Python::attach(|py| callable.clone_ref(py));
                Box::new(FlatMapStream {
                    inner: compiled,
                    map_fn: cloned,
                    buffer: std::collections::VecDeque::new(),
                })
            }
        };
    }
    compiled
}

fn compile_merged(streams: &[LazyChunkStream], ctx: &mut CompileContext) -> Box<dyn ChunkStream> {
    let compiled: Vec<Box<dyn ChunkStream>> =
        streams.iter().map(|s| compile_inner(s, ctx)).collect();

    let (tx, rx) = crossbeam::channel::bounded::<ChannelItem>(super::CHUNK_CHANNEL_CAPACITY);
    for upstream in compiled {
        let tx = tx.clone();
        std::thread::Builder::new()
            .name("chunk-merge-source".into())
            .spawn(move || {
                let mut stream = upstream;
                loop {
                    match stream.next() {
                        Ok(Some(chunk)) => {
                            if re_quota_channel::send_crossbeam(&tx, Ok(chunk)).is_err() {
                                break; // receiver dropped
                            }
                        }

                        Ok(None) => break,

                        Err(err) => {
                            re_quota_channel::send_crossbeam(&tx, Err(err)).ok();
                            break;
                        }
                    }
                }
            })
            .expect("Failed to spawn merge source thread");
    }
    drop(tx); // channel closes when all source threads finish
    Box::new(ChannelStream::new(rx))
}

fn compile_split_branch(
    origin: &Arc<SplitOrigin>,
    side: SplitSide,
    ctx: &mut CompileContext,
) -> Box<dyn ChunkStream> {
    let key = SplitOriginId::new(origin);
    if ctx.split_has_both_sides(&key) {
        // Both branches are reachable: use the full router thread.
        let rx = ctx.take_split_receiver(origin, side);
        Box::new(ChannelStream::new(rx))
    } else {
        // Only one branch is reachable: degenerate to filter/drop.
        re_log::warn!(
            "Only one branch of a split is connected to the pipeline. \
             The split has been optimized into a filter/drop operation."
        );
        let upstream = compile_inner(&origin.upstream, ctx);
        match side {
            SplitSide::Matched => Box::new(FilterStream::new(upstream, origin.filter.clone())),
            SplitSide::Unmatched => Box::new(DropStream::new(upstream, origin.filter.clone())),
        }
    }
}

// ---------------------------------------------------------------------------
// PyIteratorSource
// ---------------------------------------------------------------------------

pub struct PyIteratorSource {
    iter_obj: Py<PyAny>,
}

impl PyIteratorSource {
    pub fn new(iterable: Py<PyAny>) -> Self {
        Self { iter_obj: iterable }
    }
}

impl ChunkStream for PyIteratorSource {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        Python::attach(|py| {
            let iter = self.iter_obj.bind(py);
            match iter.call_method0("__next__") {
                Ok(obj) => {
                    let internal: PyRef<'_, crate::chunk::PyChunkInternal> = obj
                        .extract()
                        .map_err(|err: pyo3::pyclass::PyClassGuardError<'_, '_>| {
                            ChunkPipelineError::PythonIterator(PythonException::new(err.into()))
                        })?;
                    Ok(Some(Arc::clone(internal.inner())))
                }

                Err(err) if err.is_instance_of::<PyStopIteration>(py) => Ok(None),

                Err(err) => Err(ChunkPipelineError::PythonIterator(PythonException::new(
                    err,
                ))),
            }
        })
    }
}

// ---------------------------------------------------------------------------
// FilterStream
// ---------------------------------------------------------------------------

pub struct FilterStream {
    inner: Box<dyn ChunkStream>,
    filter: StructuredFilter,
}

impl FilterStream {
    pub fn new(inner: Box<dyn ChunkStream>, filter: StructuredFilter) -> Self {
        Self { inner, filter }
    }
}

impl ChunkStream for FilterStream {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        loop {
            let Some(chunk) = self.inner.next()? else {
                return Ok(None);
            };

            if let Some(filtered) = self.filter.apply(chunk) {
                return Ok(Some(filtered));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// DropStream
// ---------------------------------------------------------------------------

struct DropStream {
    inner: Box<dyn ChunkStream>,
    filter: StructuredFilter,
}

impl DropStream {
    pub fn new(inner: Box<dyn ChunkStream>, filter: StructuredFilter) -> Self {
        Self { inner, filter }
    }
}

impl ChunkStream for DropStream {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        loop {
            let Some(chunk) = self.inner.next()? else {
                return Ok(None);
            };

            if let Some(complement) = self.filter.apply_complement(chunk) {
                return Ok(Some(complement));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// LensesStream
// ---------------------------------------------------------------------------

struct LensesStream {
    inner: Box<dyn ChunkStream>,
    lenses: re_lenses_core::Lenses,
    content: Option<re_log_types::ResolvedEntityPathFilter>,
    buffer: std::collections::VecDeque<Arc<Chunk>>,
}

impl LensesStream {
    pub fn new(
        inner: Box<dyn ChunkStream>,
        lenses: re_lenses_core::Lenses,
        content: Option<re_log_types::ResolvedEntityPathFilter>,
    ) -> Self {
        Self {
            inner,
            lenses,
            content,
            buffer: std::collections::VecDeque::new(),
        }
    }
}

impl ChunkStream for LensesStream {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        loop {
            // Drain buffer first.
            if let Some(chunk) = self.buffer.pop_front() {
                return Ok(Some(chunk));
            }

            // Pull next chunk from upstream.
            let Some(chunk) = self.inner.next()? else {
                return Ok(None);
            };

            // If a content predicate is set and the chunk doesn't match,
            // pass it through unchanged without consulting the lenses.
            if let Some(content) = &self.content
                && !content.matches(chunk.entity_path())
            {
                return Ok(Some(chunk));
            }

            // Apply lenses — may produce 0..N output chunks.
            for result in self.lenses.apply(chunk, &re_lenses::default_runtime()) {
                match result {
                    Ok(out) => self.buffer.push_back(Arc::new(out)),
                    Err(partial) => {
                        let reason = partial
                            .errors()
                            .map(|e| e.to_string())
                            .collect::<Vec<_>>()
                            .join("; ");
                        return Err(ChunkPipelineError::Lenses { reason });
                    }
                }
            }

            // If lenses produced output, the next iteration will drain the buffer.
            // If they produced nothing (e.g. DropUnmatched with no match), loop to
            // pull the next upstream chunk.
        }
    }
}

// ---------------------------------------------------------------------------
// MapStream
// ---------------------------------------------------------------------------

struct MapStream {
    inner: Box<dyn ChunkStream>,
    map_fn: Py<PyAny>,
}

impl ChunkStream for MapStream {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        let Some(chunk) = self.inner.next()? else {
            return Ok(None);
        };

        Python::attach(|py| {
            let py_chunk =
                Py::new(py, crate::chunk::PyChunkInternal::new(chunk)).map_err(py_callable_err)?;
            let result = self
                .map_fn
                .call1(py, (py_chunk,))
                .map_err(py_callable_err)?;
            let result_ref: PyRef<'_, crate::chunk::PyChunkInternal> =
                result
                    .extract(py)
                    .map_err(|err: pyo3::pyclass::PyClassGuardError<'_, '_>| {
                        py_callable_err(err.into())
                    })?;
            Ok(Some(Arc::clone(result_ref.inner())))
        })
    }
}

// ---------------------------------------------------------------------------
// FlatMapStream
// ---------------------------------------------------------------------------

struct FlatMapStream {
    inner: Box<dyn ChunkStream>,
    map_fn: Py<PyAny>,
    buffer: std::collections::VecDeque<Arc<Chunk>>,
}

impl ChunkStream for FlatMapStream {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        loop {
            if let Some(chunk) = self.buffer.pop_front() {
                return Ok(Some(chunk));
            }

            let Some(chunk) = self.inner.next()? else {
                return Ok(None);
            };

            Python::attach(|py| -> Result<(), ChunkPipelineError> {
                let py_chunk = Py::new(py, crate::chunk::PyChunkInternal::new(chunk))
                    .map_err(py_callable_err)?;
                let result = self
                    .map_fn
                    .call1(py, (py_chunk,))
                    .map_err(py_callable_err)?;
                let bound = result.bind(py);
                for item in bound.try_iter().map_err(py_callable_err)? {
                    let item = item.map_err(py_callable_err)?;
                    let chunk_ref: PyRef<'_, crate::chunk::PyChunkInternal> = item
                        .extract()
                        .map_err(|err: pyo3::pyclass::PyClassGuardError<'_, '_>| {
                            py_callable_err(err.into())
                        })?;
                    self.buffer.push_back(Arc::clone(chunk_ref.inner()));
                }
                Ok(())
            })?;
        }
    }
}

// ---------------------------------------------------------------------------
// ChannelStream
// ---------------------------------------------------------------------------

struct ChannelStream {
    rx: crossbeam::channel::Receiver<ChannelItem>,
}

impl ChannelStream {
    pub fn new(rx: crossbeam::channel::Receiver<ChannelItem>) -> Self {
        Self { rx }
    }
}

impl ChunkStream for ChannelStream {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        match self.rx.recv() {
            Ok(Ok(chunk)) => Ok(Some(chunk)),
            Ok(Err(err)) => Err(err),
            Err(crossbeam::channel::RecvError) => Ok(None), // channel closed — stream exhausted
        }
    }
}

// ---------------------------------------------------------------------------
// FailedSource
// ---------------------------------------------------------------------------

/// A stream that yields a single error, then terminates.
/// Used to defer factory creation errors to the pipeline consumer.
struct FailedSource(Option<ChunkPipelineError>);

impl ChunkStream for FailedSource {
    fn next(&mut self) -> Result<Option<Arc<Chunk>>, ChunkPipelineError> {
        match self.0.take() {
            Some(err) => Err(err),
            None => Ok(None),
        }
    }
}
