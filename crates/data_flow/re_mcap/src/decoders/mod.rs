mod attachments;
mod metadata;
mod protobuf;
mod raw;
mod recording_info;
mod ros2;
mod ros2_reflection;
mod schema;
mod stats;

use std::collections::{BTreeMap, BTreeSet};

use itertools::Itertools as _;
#[cfg(not(target_arch = "wasm32"))]
use re_chunk::RowId;
use re_chunk::external::nohash_hasher::IntMap;
use re_chunk::{Chunk, EntityPath};
use re_log_types::TimeType;
use re_span::Span;

pub use self::attachments::McapAttachmentsDecoder;
pub use self::metadata::McapMetadataDecoder;
pub use self::protobuf::McapProtobufDecoder;
pub use self::raw::McapRawDecoder;
pub use self::recording_info::McapRecordingInfoDecoder;
pub use self::ros2::McapRos2Decoder;
pub use self::ros2_reflection::McapRos2ReflectionDecoder;
pub use self::schema::McapSchemaDecoder;
pub use self::stats::McapStatisticDecoder;
use crate::Error;
use crate::parsers::{ChannelId, MessageParser, ParserContext};
use crate::util::collect_empty_channels;

// Write MCAP file info & stats to a dedicated static entity.
// This keeps the general RRD `__properties` clean for user-specific property layers.
const MCAP_PROPERTIES_ENTITY_PATH: &str = "__mcap_properties";

/// Globally unique identifier for a decoder.
#[derive(Clone, Debug, PartialOrd, Ord, PartialEq, Eq)]
#[repr(transparent)]
pub struct DecoderIdentifier(String);

impl From<&'static str> for DecoderIdentifier {
    fn from(value: &'static str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for DecoderIdentifier {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for DecoderIdentifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A decoder describes information that can be extracted from an MCAP file.
///
/// It is the most general level at which we can interpret an MCAP file and can
/// be used to either output general information about the MCAP file or to call
/// into decoders that work on a per-message basis via the [`MessageDecoder`] trait.
pub trait Decoder {
    /// Globally unique identifier for this decoder.
    ///
    /// [`DecoderIdentifier`]s are also be used to select only a subset of active decoders.
    fn identifier() -> DecoderIdentifier
    where
        Self: Sized;

    /// The processing that needs to happen for this decoder.
    ///
    /// This function has access to all file-level processing inputs via [`DecoderContext`].
    // TODO(#10862): Consider abstracting over `Summary` to allow more convenient / performant indexing.
    // For example, we probably don't want to store the entire file in memory.
    fn process(
        &mut self,
        ctx: &DecoderContext<'_>,
        emit: &(dyn Fn(Chunk) + Send + Sync),
    ) -> Result<(), Error>;
}

/// Shared processing context of a decode run.
pub struct DecoderContext<'a> {
    mcap_bytes: &'a [u8],
    summary: &'a ::mcap::Summary,
    topic_filter: &'a TopicFilter,
    empty_channels: BTreeSet<ChannelId>,
}

impl<'a> DecoderContext<'a> {
    pub fn new(
        mcap_bytes: &'a [u8],
        summary: &'a ::mcap::Summary,
        topic_filter: &'a TopicFilter,
        empty_channels: BTreeSet<ChannelId>,
    ) -> Self {
        Self {
            mcap_bytes,
            summary,
            topic_filter,
            empty_channels,
        }
    }

    pub fn summary(&self) -> &'a ::mcap::Summary {
        self.summary
    }

    /// Returns an iterator over all MCAP channels that are relevant for processing
    /// in this context. I.e. all channels after removing empties, applying filters etc.
    pub fn relevant_channels(&self) -> impl Iterator<Item = &std::sync::Arc<mcap::Channel<'a>>> {
        self.summary.channels.values().filter(|channel| {
            !self.empty_channels.contains(&ChannelId(channel.id))
                && self.topic_filter.matches(&channel.topic)
        })
    }

    /// Iterates metadata records referenced by the summary metadata index.
    pub fn metadata_records(
        &self,
    ) -> impl Iterator<
        Item = (
            &'a mcap::records::MetadataIndex,
            Result<mcap::records::Metadata, mcap::McapError>,
        ),
    > + '_ {
        self.summary
            .metadata_indexes
            .iter()
            .map(|index| (index, mcap::read::metadata(self.mcap_bytes, index)))
    }

    /// Iterates attachment records referenced by the summary attachment index.
    pub fn attachment_records(
        &self,
    ) -> impl Iterator<
        Item = (
            &'a mcap::records::AttachmentIndex,
            Result<mcap::Attachment<'a>, mcap::McapError>,
        ),
    > + '_ {
        self.summary
            .attachment_indexes
            .iter()
            .map(|index| (index, mcap::read::attachment(self.mcap_bytes, index)))
    }
}

/// An emitter to use in tests and pass to [`Decoder::process`]
#[cfg(not(target_arch = "wasm32"))]
pub struct TestEmitter {
    rx: std::sync::mpsc::Receiver<Chunk>,
    emitter: Box<dyn Fn(Chunk) + Send + Sync>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for TestEmitter {
    fn default() -> Self {
        #[expect(clippy::disallowed_methods)] // This is intended to use in tests
        let (tx, rx) = std::sync::mpsc::channel();
        let emitter = Box::new(move |chunk| {
            let _res = tx.send(chunk);
        });
        Self { rx, emitter }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::ops::Deref for TestEmitter {
    type Target = dyn Fn(Chunk) + Send + Sync;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.emitter
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TestEmitter {
    pub fn finish(self) -> Vec<Chunk> {
        let Self { rx, emitter } = self;
        drop(emitter);
        rx.iter().collect()
    }
}

/// Can be used to extract per-message information from an MCAP file.
///
/// This is a specialization of [`Decoder`] that allows defining [`MessageParser`]s.
/// to interpret the contents of MCAP chunks.
pub trait MessageDecoder: Send + Sync {
    fn identifier() -> DecoderIdentifier
    where
        Self: Sized;

    fn init(&mut self, _summary: &::mcap::Summary) -> Result<(), Error> {
        Ok(())
    }

    /// Returns `true` if this decoder can handle the given channel.
    ///
    /// This method is used to determine which channels should be processed by which decoders,
    /// particularly for implementing fallback behavior where one decoder handles channels
    /// that other decoders cannot process.
    fn supports_channel(&self, channel: &mcap::Channel<'_>) -> bool;

    /// Instantites a new [`MessageParser`] that expects `num_rows` if it is interested in the current channel.
    ///
    /// Otherwise returns `None`.
    ///
    /// The `num_rows` argument allows parsers to pre-allocate storage with the
    /// correct capacity, avoiding reallocations during message processing.
    fn message_parser(
        &self,
        channel: &mcap::Channel<'_>,
        num_rows: usize,
    ) -> Option<Box<dyn MessageParser>>;
}

type Parser = (ParserContext, Box<dyn MessageParser>);

/// Decodes batches of messages from an MCAP into Rerun chunks.
struct McapChunkDecoder<'a> {
    /// Per-channel parsers.
    ///
    /// Built lazily from [`Self::decoder`] in [`Self::decode_next`], so parsers aren't constructed
    /// for channels whose messages are skipped entirely before decoding (e.g. by time filters).
    parsers: IntMap<ChannelId, Parser>,

    decoder: &'a dyn MessageDecoder,
    allowed: &'a BTreeSet<ChannelId>,

    /// The expected number of messages per channel in the chunk.
    ///
    /// Entries can be missing or inexact for recovered MCAP files that have incomplete `MessageIndex` records.
    capacity_hints: IntMap<ChannelId, usize>,

    time_type: TimeType,
}

impl<'a> McapChunkDecoder<'a> {
    pub fn new(
        decoder: &'a dyn MessageDecoder,
        allowed: &'a BTreeSet<ChannelId>,
        capacity_hints: IntMap<ChannelId, usize>,
        time_type: TimeType,
    ) -> Self {
        Self {
            parsers: IntMap::default(),
            decoder,
            allowed,
            capacity_hints,
            time_type,
        }
    }

    /// Decode the next message in the chunk
    pub fn decode_next(&mut self, msg: &::mcap::Message<'_>) -> Result<(), Error> {
        re_tracing::profile_function!();

        let channel = msg.channel.as_ref();
        let channel_id = ChannelId(channel.id);

        if !self.parsers.contains_key(&channel_id) && self.allowed.contains(&channel_id) {
            let num_rows = self.capacity_hints.get(&channel_id).copied().unwrap_or(0);
            if let Some(parser) = self.decoder.message_parser(channel, num_rows) {
                let entity_path = EntityPath::from(channel.topic.as_str());
                let ctx = ParserContext::new(entity_path, channel.topic.clone(), self.time_type);
                self.parsers.insert(channel_id, (ctx, parser));
            }
        }

        if let Some((ctx, parser)) = self.parsers.get_mut(&channel_id) {
            // If the parser fails, we should _not_ append the timepoint
            parser.append(ctx, msg)?;
            for timepoint in parser.get_log_and_publish_timepoints(msg, self.time_type)? {
                ctx.add_timepoint(timepoint);
            }
        } else {
            // TODO(#10862): If we encounter a message that we can't parse at all we should emit a warning.
            // Note that this quite easy to achieve when using decoders and only selecting a subset.
            // However, to not overwhelm the user this should be reported in a _single_ static chunk,
            // so this is not the right place for this. Maybe we need to introduce something like a "report".
        }
        Ok(())
    }

    /// Finish the decoding process and return the chunks.
    pub fn finish(self) -> impl Iterator<Item = Result<Chunk, Error>> {
        self.parsers
            .into_values()
            .flat_map(|(ctx, parser)| match parser.finalize(ctx) {
                Ok(chunks) => chunks.into_iter().map(Ok).collect::<Vec<_>>(),
                Err(err) => vec![Err(Error::Other(err))],
            })
    }

    /// Finalize accumulated parsers, sort/warn on out-of-order rows, and pass chunks to `emit`.
    fn flush(&mut self, mut emit: impl FnMut(Chunk)) {
        let finished = Self {
            parsers: std::mem::take(&mut self.parsers),
            decoder: self.decoder,
            allowed: self.allowed,
            capacity_hints: IntMap::default(),
            time_type: self.time_type,
        };
        for mut chunk in finished.finish() {
            if let Ok(chunk) = &mut chunk {
                chunk.sort_by_row_ids_if_needed();

                // If we hit this warning, we may be producing unnecessarily slow .rrd files.
                // See RR-4658 for details.
                chunk.warn_if_out_of_order();
            }

            match chunk {
                Ok(c) => emit(c),
                Err(err) => re_log::error!("Failed to decode chunk: {err}"),
            }
        }
    }

    /// Decode every message in `[start, end)` `time_range`, flushing whenever `batch_limits`
    /// (`(max_messages, max_bytes)`) would be exceeded and once at the end.
    fn decode_stream<'m>(
        mut self,
        messages: impl Iterator<Item = ::mcap::McapResult<::mcap::Message<'m>>>,
        time_range: Option<Span<u64>>,
        batch_limits: Option<(usize, usize)>,
        mut emit: impl FnMut(Chunk),
    ) {
        let (mut batch_messages, mut batch_bytes) = (0usize, 0usize);

        for msg in messages {
            match msg {
                Ok(message) => {
                    if let Some(time_range) = time_range
                        && !time_range.contains(message.log_time)
                    {
                        continue;
                    }
                    if let Some((max_messages, max_bytes)) = batch_limits {
                        if !self.allowed.contains(&ChannelId(message.channel.id)) {
                            continue;
                        }
                        let msg_len = message.data.len();
                        if msg_len > i32::MAX as usize {
                            re_log::error_once!(
                                "Skipping oversized MCAP message ({msg_len} bytes) on channel {}",
                                message.channel.topic
                            );
                            continue;
                        }
                        if batch_messages > 0
                            && (batch_messages >= max_messages
                                || batch_bytes.saturating_add(msg_len) > max_bytes)
                        {
                            self.flush(&mut emit);
                            batch_messages = 0;
                            batch_bytes = 0;
                        }
                        if let Err(err) = self.decode_next(&message) {
                            re_log::error_once!(
                                "Failed to decode message on channel {}: {err}",
                                message.channel.topic
                            );
                        }
                        // Count failed decodes too: decoders such as ROS 2 reflection retain
                        // partial Arrow builder state until `flush()` / `finalize()`.
                        batch_messages += 1;
                        batch_bytes = batch_bytes.saturating_add(msg_len);
                    } else if let Err(err) = self.decode_next(&message) {
                        re_log::error_once!(
                            "Failed to decode message on channel {}: {err}",
                            message.channel.topic
                        );
                    }
                }
                Err(err) => {
                    re_log::error_once!("Failed to read message from MCAP file: {err}");
                }
            }
        }

        self.flush(emit);
    }
}

/// Batch limits for unchunked MCAP streams so we neither buffer an entire recording in memory
/// nor overflow Arrow's 32-bit list offsets (`i32::MAX`).
const UNCHUNKED_BATCH_LIMITS: (usize, usize) = (4096, 64 * 1024 * 1024);

/// Used to select certain decoders.
#[derive(Clone, Debug)]
pub enum SelectedDecoders {
    All,
    Subset(BTreeSet<DecoderIdentifier>),
}

impl SelectedDecoders {
    /// Checks if a decoder is part of the current selection.
    pub fn contains(&self, value: &DecoderIdentifier) -> bool {
        match self {
            Self::All => true,
            Self::Subset(subset) => subset.contains(value),
        }
    }
}

/// Regex-based filter selecting which MCAP topics to decode.
///
/// Patterns use [RE2 syntax](https://github.com/google/re2/wiki/Syntax).
///
/// A topic is kept if:
/// - `include` is empty, **or** any pattern in `include` matches; **and**
/// - no pattern in `exclude` matches.
///
/// Patterns are not implicitly anchored; use `^` / `$` if you need anchoring.
#[derive(Default, Clone, Debug)]
pub struct TopicFilter {
    include: Vec<regex_lite::Regex>,
    exclude: Vec<regex_lite::Regex>,
}

impl TopicFilter {
    pub fn with_include_patterns(mut self, include: &[String]) -> Result<Self, regex_lite::Error> {
        self.include = include
            .iter()
            .map(|pattern| regex_lite::Regex::new(pattern))
            .try_collect()?;
        Ok(self)
    }

    pub fn with_exclude_patterns(mut self, exclude: &[String]) -> Result<Self, regex_lite::Error> {
        self.exclude = exclude
            .iter()
            .map(|pattern| regex_lite::Regex::new(pattern))
            .try_collect()?;
        Ok(self)
    }

    /// Returns `true` if the given topic passes the filter.
    pub fn matches(&self, topic: &str) -> bool {
        let included = self.include.is_empty() || self.include.iter().any(|r| r.is_match(topic));
        let excluded = self.exclude.iter().any(|r| r.is_match(topic));
        included && !excluded
    }

    /// Returns `true` if no patterns are configured (i.e. all topics pass).
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }
}

/// Registry fallback strategy.
#[derive(Clone, Debug, Default)]
pub enum Fallback {
    /// No fallback — channels without a handler are simply unassigned.
    #[default]
    None,

    /// Single global fallback message decoder (e.g. `raw`).
    Global(DecoderIdentifier),
}

/// A runner that constrains a [`MessageDecoder`] to a specific set of channels.
pub struct MessageDecoderRunner {
    inner: Box<dyn MessageDecoder>,
    allowed: BTreeSet<ChannelId>,
}

impl MessageDecoderRunner {
    fn new(inner: Box<dyn MessageDecoder>, allowed: BTreeSet<ChannelId>) -> Self {
        Self { inner, allowed }
    }

    fn process(
        &mut self,
        mcap_bytes: &[u8],
        summary: &mcap::Summary,
        time_type: TimeType,
        time_range: Option<Span<u64>>,
        emit: &(dyn Fn(Chunk) + Send + Sync),
    ) -> Result<(), Error> {
        self.inner.init(summary)?;

        let allowed = &self.allowed;
        let inner = &*self.inner;

        let decode_chunk = |chunk: &::mcap::records::ChunkIndex| -> Result<Vec<Chunk>, Error> {
            // Absent or partial in a recovered file, hence the fallible read is not propagated.
            let capacity_hints = summary
                .read_message_indexes(mcap_bytes, chunk)
                .map(|indexes| {
                    indexes
                        .iter()
                        .map(|(channel, msg_offsets)| {
                            (ChannelId::from(channel.id), msg_offsets.len())
                        })
                        .collect::<IntMap<_, _>>()
                })
                .unwrap_or_default();

            let decoder = McapChunkDecoder::new(inner, allowed, capacity_hints, time_type);
            let messages = summary.stream_chunk(mcap_bytes, chunk)?;
            let mut batch = Vec::new();
            decoder.decode_stream(messages, time_range, None, |c| batch.push(c));
            Ok(batch)
        };

        // Chunks are optional in MCAP, so a file can have a summary but no chunk index.
        // Read its messages front to back in bounded batches, unless stats say there are none.
        if summary.chunk_indexes.is_empty()
            && summary
                .stats
                .as_ref()
                .is_none_or(|stats| stats.message_count > 0)
        {
            let decoder = McapChunkDecoder::new(inner, allowed, IntMap::default(), time_type);
            let messages = ::mcap::MessageStream::new(mcap_bytes)?;
            decoder.decode_stream(messages, time_range, Some(UNCHUNKED_BATCH_LIMITS), emit);
            return Ok(());
        }

        // Drop out-of-range chunks here, *before* `stream_chunk` decompresses them.
        // Collected into a `Vec` so the parallel path can index a contiguous `0..total`:
        // its reorder buffer keys on gap-free indices, so skipping inside the worker loop would stall it.
        let selected: Vec<&::mcap::records::ChunkIndex> = match time_range {
            Some(time_range) => summary
                .chunk_indexes
                .iter()
                .filter(|c| {
                    // The chunk index bounds are inclusive on both ends.
                    let chunk_span = Span::from_start_end(
                        c.message_start_time,
                        c.message_end_time.saturating_add(1),
                    );
                    chunk_span.intersects(time_range)
                })
                .collect(),
            None => summary.chunk_indexes.iter().collect(),
        };

        let workers = cfg_select! {
            target_arch = "wasm32" => 1,
            _ => rayon::current_num_threads().max(1),
        };

        if workers <= 2 {
            // Serial path. Used on wasm32 and on small worker counts.
            for chunk in selected.iter().copied() {
                for c in decode_chunk(chunk)? {
                    emit(c);
                }
            }
            return Ok(());
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            // Count-bounded channel: cap how many decoded batches can sit in the queue ahead of
            // the consumer. Workers block on `send` once the queue is full, which gives the
            // reordering time to process.
            let max_in_flight = workers * 2;

            let (batch_tx, batch_rx) =
                crossbeam::channel::bounded::<(usize, Vec<Chunk>)>(max_in_flight);

            // Decode chunks in parallel on a producer thread, and re-order them
            // to be deterministic on another thread.
            //
            // Workers pull chunk indices in FIFO order from a shared atomic counter.
            //
            // Note that we specifically don't use `rayon::join` for the outer completion work here,
            // as it could cause a deadlock: it would wait for a rayon worker, and the pool can be
            // fully occupied by jobs that only finish once this decode is done. The importer
            // forwards the chunks emitted here from such a job.
            let (producer_result, ()) = join_without_pool(
                || {
                    let next_idx = std::sync::atomic::AtomicUsize::new(0);
                    let total = selected.len();
                    let chunk_indexes = &selected;

                    let result: Result<(), Error> = std::thread::scope(|scope| {
                        let handles: Vec<_> = (0..workers)
                            .map(|_| {
                                let batch_tx = batch_tx.clone();
                                let next_idx = &next_idx;
                                let decode_chunk = &decode_chunk;
                                scope.spawn(move || -> Result<(), Error> {
                                    loop {
                                        let idx = next_idx
                                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                        if idx >= total {
                                            return Ok(());
                                        }
                                        let batch = decode_chunk(chunk_indexes[idx])?;
                                        // Blocks once `max_in_flight` batches are queued.
                                        re_quota_channel::send_crossbeam(&batch_tx, (idx, batch))
                                            .map_err(|err| {
                                            Error::Other(anyhow::format_err!(
                                                "Failed to send batch: {err}"
                                            ))
                                        })?;
                                    }
                                })
                            })
                            .collect();

                        let mut first_err: Result<(), Error> = Ok(());
                        for handle in handles {
                            match handle.join().expect("decoder worker panicked") {
                                Err(err) if first_err.is_ok() => first_err = Err(err),
                                Ok(()) | Err(_) => {}
                            }
                        }
                        first_err
                    });
                    // Close the channel so the consumer's iteration terminates.
                    drop(batch_tx);
                    result
                },
                || {
                    // Re-create `RowId`s on this single thread so they are monotonically
                    // increasing in emission order. Workers generate `RowId`s from
                    // thread-local counters that are not comparable across threads.
                    let emit_with_new_row_ids = |chunk: Chunk| {
                        let chunk = chunk.clone_as(chunk.id(), RowId::new());
                        emit(chunk);
                    };

                    let mut buffer: BTreeMap<usize, Vec<Chunk>> = BTreeMap::new();
                    let mut current_idx = 0usize;
                    for (idx, batch) in &batch_rx {
                        if idx == current_idx {
                            for chunk in batch {
                                emit_with_new_row_ids(chunk);
                            }
                            current_idx += 1;
                            while let Some(b) = buffer.remove(&current_idx) {
                                for chunk in b {
                                    emit_with_new_row_ids(chunk);
                                }
                                current_idx += 1;
                            }
                        } else {
                            buffer.insert(idx, batch);
                        }
                    }

                    re_log::debug_assert!(buffer.is_empty(), "All batches should've been consumed");
                },
            );

            producer_result?;
        }

        Ok(())
    }
}

/// A printable assignment used for dry-runs / UI.
#[derive(Clone, Debug)]
pub struct DecoderAssignment {
    pub channel_id: ChannelId,
    pub topic: String,
    pub encoding: String,
    pub schema_name: Option<String>,
    pub decoder: DecoderIdentifier,
}

/// A concrete execution plan for a given MCAP source.
pub struct ExecutionPlan {
    pub file_decoders: Vec<Box<dyn Decoder>>,
    pub runners: Vec<MessageDecoderRunner>,
    pub assignments: Vec<DecoderAssignment>,
    pub topic_filter: TopicFilter,

    /// Optional `[start, end)` `log_time` range (nanoseconds). When set, chunks and messages
    /// whose `log_time` falls outside the range are skipped; chunks that fall entirely outside
    /// are never decompressed, so this bounds peak memory and not just output.
    pub time_range: Option<Span<u64>>,
}

impl ExecutionPlan {
    /// Restrict decoding to messages whose MCAP `log_time` falls in `[start, end)` (nanoseconds).
    ///
    /// Chunks whose index bounds fall entirely outside the range are skipped before decompression.
    /// `None` clears the filter (decode everything).
    #[inline]
    pub fn with_time_range(mut self, time_range: Option<Span<u64>>) -> Self {
        self.time_range = time_range;
        self
    }

    pub fn run(
        self,
        mcap_bytes: &[u8],
        summary: &mcap::Summary,
        time_type: TimeType,
        emit: &(dyn Fn(Chunk) + Send + Sync),
    ) -> anyhow::Result<()> {
        let Self {
            file_decoders,
            mut runners,
            assignments: _,
            topic_filter,
            time_range,
        } = self;

        let empty_channels = collect_empty_channels(mcap_bytes, summary)?;
        let ctx = DecoderContext::new(mcap_bytes, summary, &topic_filter, empty_channels);

        for mut decoder in file_decoders {
            decoder.process(&ctx, emit)?;
        }

        if let Some(time_range) = time_range {
            re_log::info!(
                "Filtering MCAP messages to log_time range [{}, {}) (nanoseconds)",
                time_range.start,
                time_range.end(),
            );
        }
        for runner in &mut runners {
            runner.process(mcap_bytes, summary, time_type, time_range, emit)?;
        }
        Ok(())
    }
}

/// Holds a set of all known decoders, split into file-scoped and message-scoped.
pub struct DecoderRegistry {
    file_factories: BTreeMap<DecoderIdentifier, fn() -> Box<dyn Decoder>>,
    msg_factories: BTreeMap<DecoderIdentifier, fn() -> Box<dyn MessageDecoder>>,
    msg_order: Vec<DecoderIdentifier>,
    fallback: Fallback,
}

impl DecoderRegistry {
    /// Creates an empty registry.
    pub fn empty() -> Self {
        Self {
            file_factories: Default::default(),
            msg_factories: Default::default(),
            msg_order: Vec::new(),
            fallback: Fallback::None,
        }
    }

    /// Creates a registry with all builtin decoders and raw fallback enabled.
    pub fn all_with_raw_fallback() -> Self {
        Self::all_builtin(true)
    }

    /// Creates a registry with all builtin decoders and raw fallback disabled.
    pub fn all_without_raw_fallback() -> Self {
        Self::all_builtin(false)
    }

    /// Creates a registry with all builtin decoders with configurable raw fallback.
    pub fn all_builtin(raw_fallback_enabled: bool) -> Self {
        let mut registry = Self::empty()
            // file decoders:
            .register_file_decoder::<McapRecordingInfoDecoder>()
            .register_file_decoder::<McapAttachmentsDecoder>()
            .register_file_decoder::<McapMetadataDecoder>()
            .register_file_decoder::<McapSchemaDecoder>()
            .register_file_decoder::<McapStatisticDecoder>()
            // message decoders (priority order):
            .register_message_decoder::<McapRos2Decoder>()
            .register_message_decoder::<McapRos2ReflectionDecoder>()
            .register_message_decoder::<McapProtobufDecoder>();

        if raw_fallback_enabled {
            registry = registry
                .register_message_decoder::<McapRawDecoder>()
                .with_global_fallback::<McapRawDecoder>();
        } else {
            // still register raw so users can explicitly select it, just no fallback
            registry = registry.register_message_decoder::<McapRawDecoder>();
        }

        registry
    }

    /// Register a file-scoped decoder (runs once over the file/summary).
    pub fn register_file_decoder<L: Decoder + Default + 'static>(mut self) -> Self {
        let id = L::identifier();
        if self
            .file_factories
            .insert(id.clone(), || Box::new(L::default()))
            .is_some()
        {
            re_log::warn_once!("Inserted file decoder {} twice.", id);
        }
        self
    }

    /// Register a message-scoped decoder (eligible to handle channels).
    pub fn register_message_decoder<M: MessageDecoder + Default + 'static>(mut self) -> Self {
        let id = <M as MessageDecoder>::identifier();
        if self
            .msg_factories
            .insert(id.clone(), || Box::new(M::default()))
            .is_some()
        {
            re_log::warn_once!("Inserted message decoder {} twice.", id);
        }
        self.msg_order.push(id);
        self
    }

    /// Configure a global fallback message decoder (e.g. `raw`).
    pub fn with_global_fallback<M: MessageDecoder + 'static>(mut self) -> Self {
        self.fallback = Fallback::Global(<M as MessageDecoder>::identifier());
        self
    }

    /// Returns all registered decoder identifiers (file + message) as strings.
    pub fn all_identifiers(&self) -> Vec<String> {
        std::iter::chain(self.file_factories.keys(), self.msg_factories.keys())
            .map(|id| id.to_string())
            .collect()
    }

    /// Produce a filtered registry that only contains `selected` decoders.
    pub fn select(&self, selected: &SelectedDecoders) -> Self {
        let file_factories = self
            .file_factories
            .iter()
            .filter(|(id, _)| selected.contains(id))
            .map(|(k, v)| (k.clone(), *v))
            .collect();

        let msg_factories = self
            .msg_factories
            .iter()
            .filter(|(id, _)| selected.contains(id))
            .map(|(k, v)| (k.clone(), *v))
            .collect();

        let msg_order = self
            .msg_order
            .iter()
            .filter(|&id| selected.contains(id))
            .cloned()
            .collect();

        let fallback = self.select_fallback(selected);

        Self {
            file_factories,
            msg_factories,
            msg_order,
            fallback,
        }
    }

    fn select_fallback(&self, selected: &SelectedDecoders) -> Fallback {
        match &self.fallback {
            Fallback::Global(id) if selected.contains(id) => Fallback::Global(id.clone()),
            Fallback::Global(_) | Fallback::None => Fallback::None,
        }
    }

    /// Build a concrete execution plan for a given file.
    pub fn plan(
        &self,
        mcap_bytes: &[u8],
        summary: &mcap::Summary,
        topic_filter: &TopicFilter,
    ) -> anyhow::Result<ExecutionPlan> {
        let file_decoders = self
            .file_factories
            .values()
            .map(|f| f())
            .collect::<Vec<_>>();

        let empty_channels = collect_empty_channels(mcap_bytes, summary)?;

        // instantiate message decoders and init them (supports_channel may depend on init)
        let mut msg_decoders: Vec<(DecoderIdentifier, Box<dyn MessageDecoder>)> = self
            .msg_order
            .iter()
            .filter_map(|id| self.msg_factories.get(id).map(|f| (id.clone(), f())))
            .collect();

        for (_, l) in &mut msg_decoders {
            l.init(summary)?;
        }

        let mut by_decoder: BTreeMap<DecoderIdentifier, BTreeSet<ChannelId>> = BTreeMap::new();
        let mut assignments: Vec<DecoderAssignment> = Vec::new();

        for channel_id in summary.channels.values() {
            let channel_id = ChannelId::from(channel_id.id);
            let channel = summary.channels[&channel_id.0].as_ref();

            if empty_channels.contains(&channel_id) {
                re_log::debug!(
                    "Skipping MCAP channel '{}' (id={}) because it contains no messages.",
                    channel.topic,
                    channel_id.0,
                );
                continue;
            }

            if !topic_filter.matches(&channel.topic) {
                re_log::debug!(
                    "Skipping MCAP channel '{}' because it does not match the topic filter.",
                    channel.topic,
                );
                continue;
            }

            if channel.message_encoding.trim().is_empty() {
                re_log::warn_once!(
                    "MCAP channel '{}' does not specify a message encoding.",
                    channel.topic,
                );
            }

            if channel.schema.is_none() {
                re_log::warn!(
                    "MCAP channel '{}' does not specify a schema.",
                    channel.topic,
                );
            }

            // explicit priority order
            let mut chosen: Option<DecoderIdentifier> = None;
            for (id, decoder) in &msg_decoders {
                if decoder.supports_channel(channel) {
                    chosen = Some(id.clone());
                    break;
                }
            }

            if chosen.is_none() {
                // fallbacks (if any)
                if let Fallback::Global(id) = &self.fallback
                    && self.msg_factories.contains_key(id)
                {
                    chosen = Some(id.clone());
                }
            }

            let schema_name = channel.schema.as_ref().map(|s| s.name.clone());

            let schema_encoding = channel
                .schema
                .as_ref()
                .map(|s| s.encoding.as_str())
                .unwrap_or("Unknown");

            if let Some(id) = chosen {
                by_decoder.entry(id.clone()).or_default().insert(channel_id);

                assignments.push(DecoderAssignment {
                    channel_id,
                    topic: channel.topic.clone(),
                    encoding: schema_encoding.to_owned(),
                    schema_name: channel.schema.as_ref().map(|s| s.name.clone()),
                    decoder: id,
                });
            } else {
                re_log::debug!(
                    "No message decoder selected for topic '{}' (encoding='{}', schema='{:?}')",
                    channel.topic,
                    schema_encoding,
                    schema_name,
                );
            }
        }

        let mut runners = Vec::new();
        for (decoder_id, allowed) in by_decoder {
            if let Some(factory) = self.msg_factories.get(&decoder_id) {
                let inner = factory();
                runners.push(MessageDecoderRunner::new(inner, allowed));
            }
        }

        Ok(ExecutionPlan {
            file_decoders,
            runners,
            assignments,
            topic_filter: topic_filter.clone(),
            time_range: None,
        })
    }
}

/// Like `rayon::join`, but never waits on the rayon pool, where a waiting worker could pick up a
/// job that blocks until this very decode finishes (e.g. the importer's forwarding loop).
#[cfg(not(target_arch = "wasm32"))]
fn join_without_pool<RA: Send, RB>(
    a: impl FnOnce() -> RA + Send,
    b: impl FnOnce() -> RB,
) -> (RA, RB) {
    std::thread::scope(|scope| {
        let a = scope.spawn(a);
        let rb = b();
        let ra = a
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (ra, rb)
    })
}

#[cfg(test)]
mod tests {
    use std::io;

    use re_sdk_types::archetypes::McapMessage;

    use super::*;

    #[test]
    fn skips_channels_without_messages() {
        let (summary, buffer, empty_channel_id, active_channel_id) = {
            let cursor = io::Cursor::new(Vec::new());
            let mut writer = mcap::Writer::new(cursor).expect("failed to create writer");

            let empty_channel_id = writer
                .add_channel(0, "empty_topic", "raw", &Default::default())
                .expect("failed to add empty channel");
            let active_channel_id = writer
                .add_channel(0, "active_topic", "raw", &Default::default())
                .expect("failed to add active channel");

            writer
                .write_to_known_channel(
                    &mcap::records::MessageHeader {
                        channel_id: active_channel_id,
                        sequence: 0,
                        log_time: 1,
                        publish_time: 1,
                    },
                    &[1, 2, 3],
                )
                .expect("failed to write message");

            let summary = writer.finish().expect("failed to finish writer");
            let buffer = writer.into_inner().into_inner();

            (summary, buffer, empty_channel_id, active_channel_id)
        };

        let plan = DecoderRegistry::empty()
            .register_file_decoder::<McapSchemaDecoder>()
            .register_message_decoder::<McapRawDecoder>()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");

        assert_eq!(plan.assignments.len(), 1);
        assert_eq!(plan.assignments[0].channel_id, ChannelId(active_channel_id));
        assert_ne!(plan.assignments[0].channel_id, ChannelId(empty_channel_id));

        let emitter = TestEmitter::default();
        plan.run(&buffer, &summary, TimeType::TimestampNs, &*emitter)
            .expect("failed to run plan");

        let chunks = emitter.finish();

        assert_eq!(chunks.len(), 2);
        assert!(
            chunks
                .iter()
                .all(|chunk| !chunk.entity_path().to_string().ends_with("empty_topic"))
        );
        assert!(
            chunks
                .iter()
                .any(|chunk| chunk.entity_path().to_string().ends_with("active_topic"))
        );
    }

    /// Writes one raw-channel message per entry in `log_times`. When `chunk_per_message` is set,
    /// each message is flushed into its own MCAP chunk (distinct chunk-index time bounds); otherwise
    /// all messages share a single chunk (used to exercise per-message, within-chunk filtering).
    fn raw_summary_with_log_times(
        log_times: &[u64],
        chunk_per_message: bool,
    ) -> (mcap::Summary, Vec<u8>) {
        write_raw_mcap(log_times, mcap::WriteOptions::new(), chunk_per_message)
    }

    fn write_raw_mcap(
        log_times: &[u64],
        options: mcap::WriteOptions,
        chunk_per_message: bool,
    ) -> (mcap::Summary, Vec<u8>) {
        let mut writer = mcap::Writer::with_options(io::Cursor::new(Vec::new()), options)
            .expect("failed to create writer");
        let channel_id = writer
            .add_channel(0, "topic", "raw", &Default::default())
            .expect("failed to add channel");

        for (seq, &log_time) in log_times.iter().enumerate() {
            writer
                .write_to_known_channel(
                    &mcap::records::MessageHeader {
                        channel_id,
                        sequence: seq as u32,
                        log_time,
                        publish_time: log_time,
                    },
                    &[1, 2, 3],
                )
                .expect("failed to write message");
            if chunk_per_message {
                writer.flush().expect("failed to flush chunk");
            }
        }

        let summary = writer.finish().expect("failed to finish writer");
        let buffer = writer.into_inner().into_inner();
        (summary, buffer)
    }

    /// Collects the `message_log_time` values from `chunks`, in emission order.
    fn emitted_log_times(chunks: &[Chunk]) -> Vec<i64> {
        let mut times = Vec::new();
        for chunk in chunks {
            for (name, time_column) in chunk.timelines() {
                if name.as_str() == "message_log_time" {
                    times.extend_from_slice(time_column.times_raw());
                }
            }
        }
        times
    }

    fn run_with_time_range(
        buffer: &[u8],
        summary: &mcap::Summary,
        time_range: Option<Span<u64>>,
    ) -> Vec<i64> {
        let plan = DecoderRegistry::all_with_raw_fallback()
            .plan(buffer, summary, &TopicFilter::default())
            .expect("failed to plan")
            .with_time_range(time_range);
        let emitter = TestEmitter::default();
        plan.run(buffer, summary, TimeType::TimestampNs, &*emitter)
            .expect("failed to run plan");
        emitted_log_times(&emitter.finish())
    }

    #[test]
    fn time_range_skips_out_of_range_chunks() {
        let (summary, buffer) = raw_summary_with_log_times(&[10, 20, 30], true);
        // Sanity: each message landed in its own chunk, so filtering happens at the chunk level.
        assert_eq!(summary.chunk_indexes.len(), 3);

        // No range and a fully-covering range are equivalent to decoding everything.
        assert_eq!(
            run_with_time_range(&buffer, &summary, None),
            vec![10, 20, 30]
        );
        assert_eq!(
            run_with_time_range(&buffer, &summary, Some(Span::from_start_end(0, u64::MAX))),
            vec![10, 20, 30]
        );
        // Half-open `[start, end)`: 15..25 keeps only 20.
        assert_eq!(
            run_with_time_range(&buffer, &summary, Some(Span::from_start_end(15, 25))),
            vec![20]
        );
        // Inclusive start, exclusive end: [20, 30) keeps 20 but not 30.
        assert_eq!(
            run_with_time_range(&buffer, &summary, Some(Span::from_start_end(20, 30))),
            vec![20]
        );
        // A range that overlaps no chunk yields nothing.
        assert_eq!(
            run_with_time_range(&buffer, &summary, Some(Span::from_start_end(100, 200))),
            Vec::<i64>::new()
        );
    }

    #[test]
    fn time_range_drops_messages_within_a_straddling_chunk() {
        let (summary, buffer) = raw_summary_with_log_times(&[10, 20, 30], false);
        // Sanity: a single chunk straddles the requested range, so the per-message check runs.
        assert_eq!(summary.chunk_indexes.len(), 1);

        assert_eq!(
            run_with_time_range(&buffer, &summary, Some(Span::from_start_end(15, 25))),
            vec![20]
        );
    }

    /// Chunks are optional in MCAP: messages may be stored directly in the data section.
    #[test]
    fn unchunked_messages_are_decoded() {
        for emit_statistics in [true, false] {
            let options = mcap::WriteOptions::new()
                .use_chunks(false)
                .emit_statistics(emit_statistics);
            let (_, buffer) = write_raw_mcap(&[10, 20, 30], options, false);

            // Read the summary back from the file, like `McapFile` does.
            let mut summary = crate::read_summary(io::Cursor::new(&buffer))
                .expect("failed to read summary")
                .expect("file has a summary");
            assert!(summary.chunk_indexes.is_empty());
            assert_eq!(summary.stats.is_some(), emit_statistics);

            assert_eq!(
                run_with_time_range(&buffer, &summary, None),
                vec![10, 20, 30]
            );
            assert_eq!(
                run_with_time_range(&buffer, &summary, Some(Span::from_start_end(15, 25))),
                vec![20]
            );

            // Per the MCAP spec, channel_message_counts may be empty even when message_count > 0.
            if let Some(stats) = &mut summary.stats {
                stats.channel_message_counts.clear();
                assert_eq!(
                    run_with_time_range(&buffer, &summary, None),
                    vec![10, 20, 30]
                );
            }
        }

        // Verify bounded batching flushes on both message-count and byte limits (3-byte payloads).
        let options = mcap::WriteOptions::new().use_chunks(false);
        let (summary, buffer) = write_raw_mcap(&[10, 20, 30, 40, 50], options, false);
        let mut decoder = McapRawDecoder;
        decoder.init(&summary).expect("init");
        let allowed = summary.channels.keys().copied().map(ChannelId).collect();
        for limits in [(2, usize::MAX), (usize::MAX, 6)] {
            let emitter = TestEmitter::default();
            let messages = ::mcap::MessageStream::new(&buffer).expect("stream");
            McapChunkDecoder::new(&decoder, &allowed, IntMap::default(), TimeType::TimestampNs)
                .decode_stream(messages, None, Some(limits), &*emitter);
            let chunks = emitter.finish();
            assert_eq!(chunks.len(), 3, "limits: {limits:?}");
            assert_eq!(emitted_log_times(&chunks), vec![10, 20, 30, 40, 50]);
        }

        // Verify repeated decode failures still trigger batch flushes.
        let flushes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct FailingDecoder(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        struct FailingParser(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl MessageDecoder for FailingDecoder {
            fn identifier() -> DecoderIdentifier {
                "failing".into()
            }
            fn supports_channel(&self, _channel: &mcap::Channel<'_>) -> bool {
                true
            }
            fn message_parser(
                &self,
                _channel: &mcap::Channel<'_>,
                _num_rows: usize,
            ) -> Option<Box<dyn crate::parsers::MessageParser>> {
                Some(Box::new(FailingParser(self.0.clone())))
            }
        }
        impl crate::parsers::MessageParser for FailingParser {
            fn append(
                &mut self,
                _ctx: &mut ParserContext,
                _msg: &mcap::Message<'_>,
            ) -> anyhow::Result<()> {
                anyhow::bail!("corrupt payload")
            }
            fn finalize(self: Box<Self>, _ctx: ParserContext) -> anyhow::Result<Vec<Chunk>> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(Vec::new())
            }
        }
        let failing = FailingDecoder(flushes.clone());
        let emitter = TestEmitter::default();
        let messages = ::mcap::MessageStream::new(&buffer).expect("stream");
        McapChunkDecoder::new(&failing, &allowed, IntMap::default(), TimeType::TimestampNs)
            .decode_stream(messages, None, Some((2, usize::MAX)), &*emitter);
        assert_eq!(flushes.load(std::sync::atomic::Ordering::Relaxed), 3);
    }

    #[test]
    fn time_range_serial_and_parallel_paths_agree() {
        // Enough single-message chunks to exercise the parallel reorder buffer.
        let log_times: Vec<u64> = (0..64).map(|i| i * 10).collect();
        let (summary, buffer) = raw_summary_with_log_times(&log_times, true);
        assert_eq!(summary.chunk_indexes.len(), 64);

        // `workers = current_num_threads()`, so a 1-thread pool forces the serial path and a
        // larger pool forces the parallel reorder path. Both must emit the same in-range messages
        // in the same order (RowId is regenerated on the parallel path, so we compare times only).
        let run_in_pool = |threads: usize, time_range: Option<Span<u64>>| -> Vec<i64> {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("failed to build thread pool");
            pool.install(|| run_with_time_range(&buffer, &summary, time_range))
        };

        let filter = Some(Span::from_start_end(100, 500));
        let expected: Vec<i64> = (100..500).step_by(10).collect();

        let serial = run_in_pool(1, filter);
        let parallel = run_in_pool(4, filter);

        assert_eq!(serial, expected);
        assert_eq!(parallel, expected);
        assert_eq!(serial, parallel);
    }

    /// Tests that decoding runs to completion without acquiring a rayon worker.
    ///
    /// The pool can be occupied by jobs that only finish once this decode has emitted
    /// everything: the file importer forwards the emitted chunks onwards from such a job.
    /// Decoding therefore uses its own threads and asks the pool for a thread count only. Were it
    /// to wait for a worker, the two sides would wait on each other and neither would finish.
    #[test]
    fn decodes_while_the_rayon_pool_is_saturated() {
        // Four workers puts us above the threshold for the parallel path. Each test binary runs
        // in its own process, so sizing the global pool here is safe; if it is already
        // configured, we use whatever it has.
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build_global()
            .ok();

        let pool_threads = rayon::current_num_threads();
        assert!(
            pool_threads > 2,
            "the parallel path needs more than 2 workers"
        );

        // Occupy every worker, so that anything waiting for one waits indefinitely.
        let (release_tx, release_rx) = crossbeam::channel::bounded::<()>(0);
        // Large enough that a job never blocks while reporting in.
        let (started_tx, started_rx) = crossbeam::channel::bounded::<()>(pool_threads);
        for _ in 0..pool_threads {
            let release_rx = release_rx.clone();
            let started_tx = started_tx.clone();
            rayon::spawn(move || {
                re_quota_channel::send_crossbeam(&started_tx, ()).ok();
                release_rx.recv().ok();
            });
        }
        for _ in 0..pool_threads {
            started_rx
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("a job never started, so the pool is not saturated");
        }

        let log_times: Vec<u64> = (0..64).map(|i| i * 10).collect();
        let (summary, buffer) = raw_summary_with_log_times(&log_times, true);
        let expected: Vec<i64> = log_times
            .iter()
            .map(|t| i64::try_from(*t).unwrap())
            .collect();

        // Decode on a thread outside the pool, as the importer does, and collect the result with
        // a timeout so that a failure is reported here instead of hanging the test binary.
        let (done_tx, done_rx) = crossbeam::channel::bounded::<Vec<i64>>(1);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                re_quota_channel::send_crossbeam(
                    &done_tx,
                    run_with_time_range(&buffer, &summary, None),
                )
                .ok();
            });

            let times = done_rx
                .recv_timeout(std::time::Duration::from_mins(1))
                .expect("decoding did not finish, so it is waiting for a rayon worker");
            assert_eq!(times, expected);

            // Let the occupying jobs finish.
            drop(release_tx);
        });
    }

    #[test]
    fn emits_file_level_and_message_content() {
        let (summary, buffer) = raw_summary_with_log_times(&[10, 20, 30], false);

        let plan = DecoderRegistry::all_with_raw_fallback()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");
        let emitter = TestEmitter::default();
        plan.run(&buffer, &summary, TimeType::TimestampNs, &*emitter)
            .expect("failed to run plan");
        let chunks = emitter.finish();

        // Per-message data is emitted.
        assert!(
            chunks
                .iter()
                .any(|c| c.entity_path().to_string().ends_with("topic")),
            "per-message data should be emitted"
        );

        // File-level (static, whole-file) content — e.g. the MCAP-properties entity — is emitted.
        assert!(
            chunks.iter().any(|c| {
                c.entity_path()
                    .to_string()
                    .contains(MCAP_PROPERTIES_ENTITY_PATH)
            }),
            "file-level content should be emitted"
        );
    }

    /// Test helper for creating an MCAP summary & blob with a ros2msg-schema channel.
    fn ros2_summary(
        schema_name: &str,
        schema_content: &[u8],
        topic: &str,
        message_encoding: &str,
        payload: &[u8],
    ) -> (mcap::Summary, Vec<u8>) {
        let cursor = io::Cursor::new(Vec::new());
        let mut writer = mcap::Writer::new(cursor).expect("failed to create writer");
        let schema_id = writer
            .add_schema(schema_name, "ros2msg", schema_content)
            .expect("failed to add schema");
        let channel_id = writer
            .add_channel(schema_id, topic, message_encoding, &Default::default())
            .expect("failed to add channel");

        writer
            .write_to_known_channel(
                &mcap::records::MessageHeader {
                    channel_id,
                    sequence: 0,
                    log_time: 1,
                    publish_time: 1,
                },
                payload,
            )
            .expect("failed to write message");

        let summary = writer.finish().expect("failed to finish writer");
        let buffer = writer.into_inner().into_inner();
        (summary, buffer)
    }

    /// Checks that a schema which parses but references a missing message definition falls back
    /// to the raw decoder, instead of failing the whole file.
    #[test]
    fn ros2msg_channel_with_unresolvable_schema_is_forwarded_as_raw_blob() {
        let (summary, buffer) = ros2_summary(
            "custom_msgs/msg/Foo",
            b"custom_msgs/Missing missing\n",
            "unresolvable_topic",
            "cdr",
            &[0, 1, 0, 0],
        );

        let plan = DecoderRegistry::all_with_raw_fallback()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("an unresolvable ROS 2 schema must not fail the whole file");

        let assignment = plan
            .assignments
            .iter()
            .find(|assignment| assignment.topic == "unresolvable_topic")
            .expect("missing assignment");
        assert_eq!(assignment.decoder.to_string(), "raw");

        let emitter = TestEmitter::default();
        plan.run(&buffer, &summary, TimeType::TimestampNs, &*emitter)
            .expect("failed to run plan");
        assert!(emitter.finish().iter().any(|chunk| {
            chunk
                .entity_path()
                .to_string()
                .ends_with("unresolvable_topic")
                && chunk.num_rows() == 1
        }));
    }

    /// We expect CDR as encoding for ros2msg-schema messages.
    /// Test that a non-CDR channel that claims to have ros2msg
    /// falls back to raw forwarding instead of message reflection.
    #[test]
    fn non_cdr_ros2msg_channel_is_forwarded_as_raw_blob() {
        let (summary, buffer) = ros2_summary(
            "custom_msgs/msg/Foo",
            b"string data",
            "non_cdr_topic",
            "json",
            br#"{"data":"hello"}"#,
        );

        let plan = DecoderRegistry::all_with_raw_fallback()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");

        let assignment = plan
            .assignments
            .iter()
            .find(|assignment| assignment.topic == "non_cdr_topic")
            .expect("missing assignment");
        assert_eq!(assignment.decoder.to_string(), "raw");

        let test_emitter = TestEmitter::default();
        plan.run(&buffer, &summary, TimeType::TimestampNs, &*test_emitter)
            .expect("failed to run plan");

        let chunks = test_emitter.finish();

        assert!(chunks.iter().any(|chunk| {
            chunk.entity_path().to_string().ends_with("non_cdr_topic")
                && chunk
                    .component_descriptors()
                    .any(|descr| descr.component == McapMessage::descriptor_data().component)
        }));
    }

    /// Tests that an MCAP channel payload without schema is passed through as raw blob (with a warning).
    #[test]
    fn schema_less_channel_is_forwarded_as_raw_blob() {
        let (summary, buffer) = {
            let cursor = io::Cursor::new(Vec::new());
            let mut writer = mcap::Writer::new(cursor).expect("failed to create writer");

            let channel_id = writer
                .add_channel(0, "schema_less_topic", "raw", &Default::default())
                .expect("failed to add channel");

            writer
                .write_to_known_channel(
                    &mcap::records::MessageHeader {
                        channel_id,
                        sequence: 0,
                        log_time: 1,
                        publish_time: 2,
                    },
                    &[1, 2, 3],
                )
                .expect("failed to write message");

            let summary = writer.finish().expect("failed to finish writer");
            let buffer = writer.into_inner().into_inner();
            (summary, buffer)
        };

        let plan = DecoderRegistry::all_with_raw_fallback()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");

        let assignment = plan
            .assignments
            .iter()
            .find(|assignment| assignment.topic == "schema_less_topic")
            .expect("missing assignment");
        assert_eq!(assignment.schema_name, None);
        assert_eq!(assignment.decoder.to_string(), "raw");

        let test_emitter = TestEmitter::default();
        plan.run(&buffer, &summary, TimeType::TimestampNs, &*test_emitter)
            .expect("failed to run plan");

        let chunks = test_emitter.finish();
        assert!(chunks.iter().any(|chunk| {
            chunk
                .entity_path()
                .to_string()
                .ends_with("schema_less_topic")
                && chunk.num_rows() == 1
                && chunk
                    .component_descriptors()
                    .any(|descr| descr.component == McapMessage::descriptor_data().component)
                && chunk
                    .timelines()
                    .values()
                    .any(|timeline| timeline.name() == "message_log_time")
                && chunk
                    .timelines()
                    .values()
                    .any(|timeline| timeline.name() == "message_publish_time")
        }));
    }

    /// Tests that semantic ROS 2 parsers also reject non-CDR channels.
    #[test]
    fn semantic_ros2_decoder_does_not_claim_non_cdr_channels() {
        let (summary, buffer) = ros2_summary(
            "std_msgs/msg/String",
            b"string data",
            "non_cdr_string_topic",
            "json",
            br#"{"data":"hello"}"#,
        );

        let plan = DecoderRegistry::all_with_raw_fallback()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");

        let assignment = plan
            .assignments
            .iter()
            .find(|assignment| assignment.topic == "non_cdr_string_topic")
            .expect("missing assignment");
        assert_eq!(assignment.decoder.to_string(), "raw");
    }

    /// Tests that standard ROS 2 schemas prefer semantic decoding by default and support reflection-only selection.
    #[test]
    fn standard_ros2_schema_respects_decoder_selection() {
        let (summary, buffer) = ros2_summary(
            "sensor_msgs/msg/Imu",
            b"string data",
            "imu_topic",
            "cdr",
            &[0, 1, 0, 0],
        );

        // In the default set of decoders, `sensor_msgs/msgs/Imu` is assigned to the semantic `ros2msg`.
        let default_plan = DecoderRegistry::all_with_raw_fallback()
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");
        assert_eq!(default_plan.assignments[0].decoder.to_string(), "ros2msg");

        // If only `ros2_reflection` is selected, it shall run reflection for _all_ ROS messages including
        // ones supported by `ros2msg` (i.e. also the IMU message here), and not fall back to `raw`.
        let selected =
            SelectedDecoders::Subset(BTreeSet::from([DecoderIdentifier::from("ros2_reflection")]));
        let reflection_plan = DecoderRegistry::all_with_raw_fallback()
            .select(&selected)
            .plan(&buffer, &summary, &TopicFilter::default())
            .expect("failed to plan");
        assert_eq!(
            reflection_plan.assignments[0].decoder.to_string(),
            "ros2_reflection"
        );
    }

    #[test]
    fn topic_filter_matches() {
        // Empty filter accepts everything.
        let filter = TopicFilter::default();
        assert!(filter.is_empty());
        assert!(filter.matches("/anything"));
        assert!(filter.matches("/foo/bar"));

        // Pure include: only matching topics pass.
        let filter = TopicFilter {
            include: vec![regex_lite::Regex::new(r"^/camera/").unwrap()],
            exclude: vec![],
        };
        assert!(!filter.is_empty());
        assert!(filter.matches("/camera/rgb"));
        assert!(filter.matches("/camera/depth"));
        assert!(!filter.matches("/imu"));

        // Pure exclude: empty include means everything passes except excluded.
        let filter = TopicFilter {
            include: vec![],
            exclude: vec![regex_lite::Regex::new(r"^/diagnostics").unwrap()],
        };
        assert!(filter.matches("/camera/rgb"));
        assert!(!filter.matches("/diagnostics/agg"));

        // Combined: exclude takes precedence over include.
        let filter = TopicFilter {
            include: vec![regex_lite::Regex::new(r"^/camera/").unwrap()],
            exclude: vec![regex_lite::Regex::new(r"depth$").unwrap()],
        };
        assert!(filter.matches("/camera/rgb"));
        assert!(!filter.matches("/camera/depth"));
        assert!(!filter.matches("/imu"));

        // Multiple includes: match if ANY matches.
        let filter = TopicFilter {
            include: vec![
                regex_lite::Regex::new(r"^/camera/").unwrap(),
                regex_lite::Regex::new(r"^/imu$").unwrap(),
            ],
            exclude: vec![],
        };
        assert!(filter.matches("/camera/rgb"));
        assert!(filter.matches("/imu"));
        assert!(!filter.matches("/lidar"));
    }

    #[test]
    fn filter_skips_unselected_topics() {
        let (summary, buffer) = {
            let cursor = io::Cursor::new(Vec::new());
            let mut writer = mcap::Writer::new(cursor).expect("failed to create writer");

            let camera_rgb = writer
                .add_channel(0, "/camera/rgb", "raw", &Default::default())
                .expect("failed to add channel");
            let camera_depth = writer
                .add_channel(0, "/camera/depth", "raw", &Default::default())
                .expect("failed to add channel");
            let imu = writer
                .add_channel(0, "/imu", "raw", &Default::default())
                .expect("failed to add channel");

            for channel_id in [camera_rgb, camera_depth, imu] {
                writer
                    .write_to_known_channel(
                        &mcap::records::MessageHeader {
                            channel_id,
                            sequence: 0,
                            log_time: 1,
                            publish_time: 1,
                        },
                        &[1, 2, 3],
                    )
                    .expect("failed to write message");
            }

            let summary = writer.finish().expect("failed to finish writer");
            let buffer = writer.into_inner().into_inner();
            (summary, buffer)
        };

        // Include only /camera/* topics.
        let filter = TopicFilter {
            include: vec![regex_lite::Regex::new(r"^/camera/").unwrap()],
            exclude: vec![],
        };

        let plan = DecoderRegistry::empty()
            .register_message_decoder::<McapRawDecoder>()
            .plan(&buffer, &summary, &filter)
            .expect("failed to plan");

        assert_eq!(plan.assignments.len(), 2);
        let topics: BTreeSet<_> = plan.assignments.iter().map(|a| a.topic.as_str()).collect();
        assert!(topics.contains("/camera/rgb"));
        assert!(topics.contains("/camera/depth"));
        assert!(!topics.contains("/imu"));

        // Exclude /camera/depth.
        let filter = TopicFilter {
            include: vec![],
            exclude: vec![regex_lite::Regex::new(r"depth$").unwrap()],
        };

        let plan = DecoderRegistry::empty()
            .register_message_decoder::<McapRawDecoder>()
            .plan(&buffer, &summary, &filter)
            .expect("failed to plan");

        let topics: BTreeSet<_> = plan.assignments.iter().map(|a| a.topic.as_str()).collect();
        assert_eq!(topics.len(), 2);
        assert!(topics.contains("/camera/rgb"));
        assert!(topics.contains("/imu"));
        assert!(!topics.contains("/camera/depth"));

        // Include + exclude combined.
        let filter = TopicFilter {
            include: vec![regex_lite::Regex::new(r"^/camera/").unwrap()],
            exclude: vec![regex_lite::Regex::new(r"depth$").unwrap()],
        };

        let plan = DecoderRegistry::empty()
            .register_message_decoder::<McapRawDecoder>()
            .plan(&buffer, &summary, &filter)
            .expect("failed to plan");

        assert_eq!(plan.assignments.len(), 1);
        assert_eq!(plan.assignments[0].topic, "/camera/rgb");
    }
}
