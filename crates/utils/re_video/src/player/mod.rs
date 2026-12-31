//! Video player for decoding video frames over time.

mod sample_decoder;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::time::Duration;

use web_time::Instant;

use crate::{
    DecodeSettings, FrameInfo, KeyframeIndex, SampleIndex, Span, Time, VideoDeliveryMethod,
    VideoSource,
};

pub use sample_decoder::VideoSampleDecoder;

// --- Error types ---

/// Detailed error for unloaded samples.
#[derive(thiserror::Error, Debug, Clone)]
pub enum UnloadedSampleDataError {
    #[error("Video doesn't have any loaded samples.")]
    NoLoadedSamples,

    #[error("Frame data required for the requested sample is not loaded yet.")]
    ExpectedSampleNotLoaded,
}

/// Detailed error for lack of sample data.
#[derive(thiserror::Error, Debug, Clone)]
pub enum InsufficientSampleDataError {
    #[error("Video doesn't have any key frames.")]
    NoKeyFrames,

    #[error("Video doesn't have any samples.")]
    NoSamples,

    #[error("No key frames prior to current time.")]
    NoKeyFramesPriorToRequestedTimestamp,

    #[error("No frames prior to current time.")]
    NoSamplesPriorToRequestedTimestamp,

    #[error("Missing samples between last decoded sample and requested sample.")]
    MissingSamples,

    #[error("Duplicate sample index encountered.")]
    DuplicateSampleIdx,

    #[error("Out of order sample index encountered.")]
    OutOfOrderSampleIdx,
}

/// Error that can occur during playing videos.
#[derive(thiserror::Error, Debug, Clone)]
pub enum VideoPlayerError {
    #[error("The decoder is lagging behind")]
    EmptyBuffer,

    #[error(transparent)]
    InsufficientSampleData(#[from] InsufficientSampleDataError),

    #[error(transparent)]
    UnloadedSampleData(#[from] UnloadedSampleDataError),

    /// e.g. unsupported codec
    #[error("Failed to create video chunk: {0}")]
    CreateChunk(String),

    /// e.g. unsupported codec
    #[error("Failed to decode video chunk: {0}")]
    DecodeChunk(String),

    /// Various errors that can occur during video decoding.
    #[error("Failed to decode: {0}")]
    Decoding(#[from] crate::DecodeError),

    #[error("The timestamp passed was negative.")]
    NegativeTimestamp,

    /// e.g. bad mp4, or bug in mp4 parse
    #[error("Bad data.")]
    BadData,

    #[error("Failed to create gpu texture from decoded data: {0}")]
    TextureUploadError(String),

    #[error("Decoder unexpectedly exited")]
    DecoderUnexpectedlyExited,
}

const _: () = assert!(
    std::mem::size_of::<VideoPlayerError>() <= 64,
    "Error type is too large. Try to reduce its size by boxing some of its variants.",
);

impl VideoPlayerError {
    pub fn should_request_more_frames(&self) -> bool {
        // Decoders often (not always!) recover from errors and will succeed eventually.
        // Gotta keep trying!
        match self {
            Self::Decoding(err) => err.should_request_more_frames(),
            _ => false,
        }
    }

    pub fn severity(&self) -> VideoPlaybackIssueSeverity {
        match self {
            Self::UnloadedSampleData(_) => VideoPlaybackIssueSeverity::Loading,
            Self::Decoding(decode_error) => decode_error.severity(),
            Self::InsufficientSampleData(_) | Self::NegativeTimestamp => {
                VideoPlaybackIssueSeverity::Informational
            }
            _ => VideoPlaybackIssueSeverity::Error,
        }
    }
}

// --- Enums and supporting types ---

/// Severity of a video player error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoPlaybackIssueSeverity {
    /// The video can't be played back due to a proper error.
    ///
    /// E.g. invalid data provided, decoder problems, not supported etc.
    Error,

    /// The video can't be played back right now, but it may not actually be an error.
    Informational,

    /// We're still missing required data before we're able to play this video.
    Loading,
}

impl VideoPlaybackIssueSeverity {
    pub fn loading_to_informational(self) -> Self {
        match self {
            Self::Loading => Self::Informational,
            other => other,
        }
    }
}

pub trait GetVideoSource {
    fn get_video_chunk(&self, source: VideoSource) -> &[u8];

    fn require_video_source(&self, source: VideoSource);
    fn indicate_video_source(&self, source: VideoSource);
}

pub struct VideoSliceSource<'a>(pub &'a [u8]);

impl GetVideoSource for VideoSliceSource<'_> {
    fn get_video_chunk(&self, source: VideoSource) -> &[u8] {
        match source {
            VideoSource::Span(span) => {
                let range = || {
                    let start = usize::try_from(span.start).ok()?;
                    let len = usize::try_from(span.len).ok()?;
                    Some(start..start.checked_add(len)?)
                };
                range()
                    .and_then(|range| self.0.get(range))
                    .unwrap_or_else(|| {
                        re_log::debug_panic!(
                            "Video sample span {span:?} lies outside the {} byte video buffer",
                            self.0.len()
                        );
                        re_log::error_once!(
                            "Video sample lies outside the {} byte video buffer",
                            self.0.len()
                        );
                        &[]
                    })
            }
            VideoSource::Id { .. } => &[],
        }
    }

    fn require_video_source(&self, _source: VideoSource) {}

    fn indicate_video_source(&self, _source: VideoSource) {}
}

/// Describes whether a decoder is lagging behind or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderDelayState {
    /// The decoder is caught up with the most recent requested frame.
    UpToDate,

    /// We're not up to date, but we're close enough to the newest content of a live stream that we're ok.
    ///
    /// The leading edge of livestreams is treated specially since we don't want to show the waiting indicator
    /// as readily.
    /// Furthermore, it mitigates problems with some decoders not emitting the last few frames until
    /// we signal the end of the video (after which we have to restart the decoder).
    ///
    /// I.e. the video texture may be quite a bit behind, but it's better than not showing new frames.
    /// Unlike with [`DecoderDelayState::UpToDateWithinTolerance`], we won't show a loading indicator.
    ///
    /// The tolerance value used for this is the sum of
    /// [`PlayerConfiguration::tolerated_output_delay_in_num_frames`] and
    /// [`crate::AsyncDecoder::min_num_samples_to_enqueue_ahead`].
    UpToDateToleratedEdgeOfLiveStream,

    /// The decoder is caught up within a certain tolerance.
    ///
    /// I.e. the video texture is not the most recently requested frame, but it's quite close.
    ///
    /// The tolerance value used for this is [`PlayerConfiguration::tolerated_output_delay_in_num_frames`].
    UpToDateWithinTolerance,

    /// The decoder is catching up after a long seek.
    ///
    /// The video texture is no longer updated until the decoder is back within tolerance.
    ///
    /// The tolerance value used for this is [`PlayerConfiguration::tolerated_output_delay_in_num_frames`].
    Behind,
}

impl DecoderDelayState {
    /// Whether a user of a video player should keep requesting a more up to date video frame even
    /// if the requested time has not changed.
    pub fn should_request_more_frames(&self) -> bool {
        match self {
            Self::UpToDate => false,

            // Everything that isn't up-to-date means that we have to request more frames
            // since the frame that is displayed right now is the one that was requested.
            Self::UpToDateWithinTolerance
            | Self::Behind
            | Self::UpToDateToleratedEdgeOfLiveStream => true,
        }
    }
}

/// Identifier for an independent video decoding stream.
///
/// A single video may use several decoders at a time to simultaneously decode frames at different timestamps.
/// The id does not need to be globally unique, just unique enough to distinguish streams of the same video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct VideoPlayerStreamId(pub u64);

// --- Player configuration ---

pub struct PlayerConfiguration {
    /// Don't report hickups lasting shorter than this.
    ///
    /// Delaying error reports (and showing last-good images meanwhile) allows us to skip over
    /// transient errors without flickering.
    ///
    /// Same with showing a loading indicator: if we show it too fast, it is annoying.
    ///
    /// This is wallclock time and independent of how fast a video is being played back.
    pub decoding_grace_delay_before_reporting: Duration,

    /// Number of frames we allow to lag behind before no longer updating the output texture.
    ///
    /// This a number of frames on the presentation timeline and independent of
    /// sample order for decoding purposes.
    ///
    /// Discarded alternatives:
    /// * use video time based tolerance:
    ///   - makes it depend on playback speed whether we hit the threshold or not
    /// * use a wall clock time based tolerance:
    ///   - any seek operation that leads to waiting for the decoder to catch up,
    ///     would cause us to show in-progress frames until the tolerance is hit
    pub tolerated_output_delay_in_num_frames: usize,

    /// If we haven't seen new samples in this amount of time, we assume the video has ended
    /// and signal the end of the video to the decoder.
    pub time_until_video_assumed_ended: Duration,
}

impl Default for PlayerConfiguration {
    fn default() -> Self {
        Self {
            decoding_grace_delay_before_reporting: Duration::from_millis(400),
            tolerated_output_delay_in_num_frames: 3,
            time_until_video_assumed_ended: Duration::from_millis(250),
        }
    }
}

#[derive(Debug)]
pub struct TimedDecodingError {
    time_of_first_error: Instant,
    pub latest_error: VideoPlayerError,
}

impl TimedDecodingError {
    pub fn new(latest_error: VideoPlayerError) -> Self {
        Self {
            time_of_first_error: Instant::now(),
            latest_error,
        }
    }
}

// --- Player frame result ---

/// Information about the status of a frame decoding, returned by [`VideoPlayer::frame_at`].
pub struct PlayerFrameStatus {
    /// Whether the decoder is lagging behind or not.
    pub decoder_delay_state: DecoderDelayState,

    /// If true, the output is so out-dated that it should have a loading indicator on top of it.
    pub show_loading_indicator: bool,

    /// Meta information about the decoded frame.
    pub frame_info: Option<FrameInfo>,

    /// Whether the sample at the requested time is a clear. Nothing is shown then.
    pub cleared: bool,
}

// --- VideoPlayer ---

/// Decode video to a texture, optimized for extracting successive frames over time.
///
/// If you want to sample multiple points in a video simultaneously, use multiple video players.
///
/// The generic type `T` represents the output storage, for example a texture.
///
/// Use `()` if you don't need output storage, useful for tests.
pub struct VideoPlayer<T: Default> {
    sample_decoder: VideoSampleDecoder,

    output: Option<T>,

    /// Meta information about the currently displayed frame.
    frame_info: Option<FrameInfo>,

    last_requested: Option<SampleIndex>,
    last_enqueued: Option<SampleIndex>,

    /// Whether we've signaled the end of the video to the decoder since the last decoder reset.
    signaled_end_of_video: bool,

    /// Last error that was encountered during decoding.
    ///
    /// Only fully reset after a successful decode.
    last_error: Option<TimedDecodingError>,

    /// The last time the decoder fully caught up with the frame we want to show, if ever.
    last_time_caught_up: Option<Instant>,

    /// Tracks whether we're waiting for the decoder to catch up or not.
    decoder_delay_state: DecoderDelayState,

    config: PlayerConfiguration,
}

impl<T: Default> re_byte_size::SizeBytes for VideoPlayer<T> {
    fn heap_size_bytes(&self) -> u64 {
        self.sample_decoder.heap_size_bytes()
    }
}

impl<T: Default> Drop for VideoPlayer<T> {
    fn drop(&mut self) {
        re_log::trace!("Dropping VideoPlayer {:?}", self.debug_name());
    }
}

/// Looks backwards from the given sample index, and either request the first
/// missing sample we find, or stop if we find a keyframe.
///
/// This will also make sure to call `get_video_chunk` for all loaded samples between
/// the found index and the returned index, even if we hit an unloaded sample
/// while looking for the keyframe. This ensures that we get an opportunity to
/// mark those buffers as still being in use so that they don't get unloaded.
///
/// Returns the index of the keyframe if found.
pub fn request_keyframe_before(
    video_description: &crate::VideoDataDescription,
    idx: SampleIndex,
    video_source: &dyn GetVideoSource,
) -> Result<KeyframeIndex, VideoPlayerError> {
    // Need to start from at least `samples.min_index()` since that's the index of the first sample.
    let range = Span::from_start_end(video_description.samples.min_index(), idx + 1);
    if let Some((from_idx, s)) = video_description
        .samples
        .iter_index_range_clamped(range)
        .rev()
        .find(|(_, s)| match s {
            crate::SampleMetadataState::Present(s) => s.is_sync,
            crate::SampleMetadataState::Clear { .. } => false,
            // We don't know if this is a keyframe or not. So we stop here and wait for it
            // to be loaded.
            crate::SampleMetadataState::Unloaded { .. } => true,
        })
        && let Some(from_sample) = video_description.samples.get(from_idx)
    {
        let from_idx = if from_sample.is_unloaded() {
            let gop_size = video_description.samples_statistics.gop_sizes;

            let with_gop_size = idx.saturating_sub(gop_size.smallest);

            if from_idx < with_gop_size {
                from_idx.min(idx.saturating_sub(gop_size.largest))
            } else {
                with_gop_size
            }
        } else {
            from_idx
        };

        // Touch every source from the unloaded/keyframe up until the current index
        // so the host marks them as still in use. We don't need any specific
        // sample's bytes here, so we pass `sample_id: None`.
        for (_, sample) in video_description
            .samples
            .iter_index_range_clamped(Span::from_start_end(from_idx, idx + 1))
            .rev()
        {
            if let Some(source) = sample.source_to_mark_in_use() {
                video_source.require_video_source(source);
            }
        }

        match s {
            crate::SampleMetadataState::Present(_) | crate::SampleMetadataState::Clear { .. } => {
                video_description
                    .keyframe_indices
                    .binary_search(&from_idx)
                    // relint: allow(map_err_dropped): `binary_search` returns the insertion index, not an error
                    .map_err(|_idx| {
                        if cfg!(debug_assertions) {
                            re_log::error_once!(
                                "[DEBUG] Not tracking the keyframe at sample idx {from_idx}"
                            );
                        }
                        VideoPlayerError::BadData
                    })
            }
            crate::SampleMetadataState::Unloaded { .. } => {
                Err(UnloadedSampleDataError::ExpectedSampleNotLoaded.into())
            }
        }
    } else {
        // If we went through all samples and didn't find any that are either unloaded or keyframes,
        // there is a keyframe missing at the start of this video.
        Err(InsufficientSampleDataError::NoKeyFramesPriorToRequestedTimestamp.into())
    }
}

impl<T: Default> VideoPlayer<T> {
    /// Create a new video player for a given video.
    ///
    /// The video data description may change over time by adding and removing samples and GOPs,
    /// but other properties are expected to be stable.
    pub fn new(
        debug_name: &str,
        description: &crate::VideoDataDescription,
        decode_settings: &DecodeSettings,
    ) -> Result<Self, VideoPlayerError> {
        let debug_name = format!(
            "{debug_name}, codec: {}",
            description.human_readable_codec_string()
        );

        // Image sequences can display images with higher bit depth.
        let is_image_sequence = matches!(description.codec, crate::VideoCodec::ImageSequence(_));
        if !is_image_sequence
            && let Some(details) = description.encoding_details.as_ref()
            && let Some(bit_depth) = details.bit_depth
        {
            if bit_depth < 8 {
                re_log::warn_once!("{debug_name} has unusual bit_depth of {bit_depth}");
            } else if 8 < bit_depth {
                re_log::warn_once!(
                    "{debug_name}: HDR videos not supported. See https://github.com/rerun-io/rerun/issues/7594 for more."
                );
            }
        }

        let sample_decoder = VideoSampleDecoder::new(debug_name.clone(), |output_sender| {
            crate::new_decoder(&debug_name, description, decode_settings, output_sender)
        })?;

        Ok(Self::new_with_decoder(sample_decoder))
    }

    pub fn new_with_decoder(sample_decoder: VideoSampleDecoder) -> Self {
        Self {
            sample_decoder,
            output: None,
            frame_info: None,
            last_requested: None,
            last_enqueued: None,
            signaled_end_of_video: false,
            last_error: None,
            last_time_caught_up: None,
            decoder_delay_state: DecoderDelayState::UpToDate,
            config: PlayerConfiguration::default(),
        }
    }

    pub fn with_config(mut self, config: PlayerConfiguration) -> Self {
        self.config = config;
        self
    }

    pub fn debug_name(&self) -> &str {
        self.sample_decoder.debug_name()
    }

    /// Access the output storage.
    pub fn output(&self) -> Option<&T> {
        self.output.as_ref()
    }

    /// Get the video frame at the given time stamp.
    ///
    /// This will seek in the video if needed.
    /// If you want to sample multiple points in a video simultaneously, use multiple decoders.
    ///
    /// The video data description may change over time by adding and removing samples and GOPs,
    /// but other properties are expected to be stable.
    // TODO(andreas): have to detect when decoder is playing catch-up and don't show images that we're not interested in.
    pub fn frame_at(
        &mut self,
        requested_pts: Time,
        video_description: &crate::VideoDataDescription,
        update_output: &mut dyn FnMut(&mut T, &crate::Frame) -> Result<(), VideoPlayerError>,
        video_source: &dyn GetVideoSource,
    ) -> Result<PlayerFrameStatus, VideoPlayerError> {
        if requested_pts.0 < 0 {
            return Err(VideoPlayerError::NegativeTimestamp);
        }

        // Find which sample best represents the requested PTS.
        let requested_sample_idx =
            match video_description.latest_sample_index_at_presentation_timestamp(requested_pts) {
                Ok(sample_idx) => sample_idx,
                Err(sample_idx) => {
                    if let Some(sample_idx) = sample_idx {
                        request_keyframe_before(video_description, sample_idx, video_source)?;
                    }

                    self.reset(video_description)?;

                    return Err(if video_description.samples.is_empty() {
                        InsufficientSampleDataError::NoSamples.into()
                    } else if sample_idx.is_some() {
                        UnloadedSampleDataError::NoLoadedSamples.into()
                    } else {
                        InsufficientSampleDataError::NoSamplesPriorToRequestedTimestamp.into()
                    });
                }
            };

        // A clear shows nothing and leaves the decoder and the last output as they are.
        if video_description
            .samples
            .get(requested_sample_idx)
            .is_some_and(|s| s.is_clear())
        {
            return Ok(PlayerFrameStatus {
                decoder_delay_state: DecoderDelayState::UpToDate,
                show_loading_indicator: false,
                frame_info: None,
                cleared: true,
            });
        }

        let requested_sample = video_description
            .samples
            .get(requested_sample_idx)
            .and_then(|s| s.sample()); // This is only `None` if we no longer have the sample around, or the sample hasn't loaded yet.
        let requested_sample_pts =
            requested_sample.map_or(requested_pts, |s| s.presentation_timestamp);
        let requested_sample_source = requested_sample.map(|s| s.source);

        // Ensure we have enough samples enqueued to the decoder to cover the request.
        // (This method also makes sure that the next few frames become available, so call this even if we already have the frame we want.)
        self.enqueue_samples(video_description, requested_sample_idx, video_source)?;

        // Grab best decoded frame for the requested PTS and discard all earlier frames to save memory.
        self.sample_decoder
            // Use the `requested_pts` which may be a bit higher than the PTS of the latest-at sample for `requested_pts`.
            // This is to hedge against not well-behaved decoders, that may produce PTS values that
            // don't show up in the input data (that in and on its own is a bug, but this makes it more robust)
            .process_incoming_frames_and_drop_earlier_than(requested_pts, video_description);
        if let Some(decoded_frame) = self.sample_decoder.oldest_available_frame() {
            self.decoder_delay_state = self.determine_new_decoder_delay_state(
                video_description,
                requested_sample,
                requested_sample_idx,
                &decoded_frame.info,
            );

            // On a live stream, a decoder that is slower than the incoming samples is always `Behind`.
            // It still shows every frame that is newer than the current output, and each of them
            // counts as catching up for the loading indicator.
            let current_frame_info = self.frame_info.as_ref();
            let is_newer_live_frame = treat_video_as_live_stream(&self.config, video_description)
                && current_frame_info.is_none_or(|current| {
                    current.presentation_timestamp < decoded_frame.info.presentation_timestamp
                });

            // Update the output if it isn't already up to date and we're not waiting for the decoder to catch up.
            if !is_frame_of_sample(
                current_frame_info,
                requested_sample_pts,
                requested_sample_source,
            ) && (self.decoder_delay_state != DecoderDelayState::Behind || is_newer_live_frame)
            {
                let output = self.output.get_or_insert_with(T::default);
                update_output(output, decoded_frame)?; // Update errors are very unusual, error out on those immediately.
                self.frame_info = Some(decoded_frame.info.clone());

                if is_newer_live_frame {
                    self.last_time_caught_up = Some(Instant::now());
                }
            }

            // We apparently recovered from any errors we had previously!
            // (otherwise we wouldn't have received a frame from the decoder)
            self.last_error = None;
        } else {
            // If the sample decoder didn't report a frame we naturally still use the last output.
            // This output may or may not be up to date, update the delay state accordingly!
            self.decoder_delay_state = if let Some(last_decoded_frame) = self.frame_info.as_ref() {
                self.determine_new_decoder_delay_state(
                    video_description,
                    requested_sample,
                    requested_sample_idx,
                    last_decoded_frame,
                )
            } else {
                DecoderDelayState::Behind
            };
        }

        // Decide whether to show a loading indicator or even error out.
        let show_loading_indicator = match self.decoder_delay_state {
            DecoderDelayState::UpToDate => {
                self.last_time_caught_up = Some(Instant::now());
                false
            }

            // Haven't caught up, but intentionally don't show a loading indicator.
            DecoderDelayState::UpToDateToleratedEdgeOfLiveStream => false,

            DecoderDelayState::UpToDateWithinTolerance | DecoderDelayState::Behind => {
                // Might we be pending because of an error?
                if let Some(last_error) = self.last_error.as_ref() {
                    // If we've been in this error state for a while now, report the error.
                    // (sometimes errors are very transient and we recover from them quickly)
                    if last_error.time_of_first_error.elapsed()
                        > self.config.decoding_grace_delay_before_reporting
                    {
                        // Report the error only if we have been in an error state for a certain amount of time.
                        // Don't immediately report the error, since we might immediately recover from it.
                        // Otherwise, this would cause aggressive flickering!
                        return Err(last_error.latest_error.clone());
                    }
                }

                self.output.is_none()
                    || self.last_time_caught_up.is_none_or(|last_time_caught_up| {
                        last_time_caught_up.elapsed()
                            > self.config.decoding_grace_delay_before_reporting
                    })
            }
        };

        Ok(PlayerFrameStatus {
            decoder_delay_state: self.decoder_delay_state,
            show_loading_indicator,
            frame_info: self.frame_info.clone(),
            cleared: false,
        })
    }

    /// Makes sure enough samples have been enqueued to cover the requested presentation timestamp.
    fn enqueue_samples(
        &mut self,
        video_description: &crate::VideoDataDescription,
        requested_sample_idx: SampleIndex,
        video_source: &dyn GetVideoSource,
    ) -> Result<(), VideoPlayerError> {
        re_tracing::profile_function!();

        // Some terminology:
        //   - presentation timestamp (PTS) == composition timestamp
        //     = the time at which the frame should be shown
        //   - decode timestamp (DTS)
        //     = determines the decoding order of samples
        //
        // Note: `decode <= composition` for any given sample.
        //       For some codecs & videos, the two timestamps are the same.
        // We must enqueue samples in decode order, but show them in composition order.
        // In the presence of b-frames this order may be different!

        // This will request either:
        // - From the requested samples keyframe, up to `requested_sample_idx`, indicating that
        //   their sources should stay loaded.
        // - From the last unloaded sample before `requested_sample_idx`, indicating both that
        //   the unloaded sample should now be loaded, and the other samples should stay loaded.
        //
        // Meaning that if we get past this we know we have all samples between
        // the keyframe and the requested sample loaded. Which is not technically
        // required for the encoder to work if we've already enqueued the frames,
        // but it does make it more stable to still have those in-memory.
        let requested_keyframe_idx =
            request_keyframe_before(video_description, requested_sample_idx, video_source)
                .inspect_err(|_err| {
                    // We're already returning an error here.
                    let _res = self.reset(video_description);
                })?;

        let did_reset = self.handle_errors_and_reset_decoder_if_needed(
            video_description,
            requested_sample_idx,
            requested_keyframe_idx,
        )?;

        // Ensure that we have as many keyframes enqueued currently as needed in order to…
        // * cover the keyframe of the requested sample _plus one_ so we can always smoothly transition to the next keyframe
        // * cover at least `min_num_samples_to_enqueue_ahead` samples to work around issues with some decoders
        //   (note that for large keyframe ranges this is usually irrelevant)
        //
        // Furthermore, we have to take into account whether the current keyframe got expanded since we last enqueued samples.
        // This happens regularly in live video streams.
        //
        // (potentially related to:) TODO(#7595): We don't necessarily have to enqueue full keyframe ranges always.

        // Find the keyframe of the last enqueued sample.
        let mut keyframe_idx = if let Some(last_enqueued) = self.last_enqueued
            && let Some(keyframe_idx) = video_description.sample_keyframe_idx(last_enqueued)
        {
            // A new live GOP may start exactly after the last enqueued sample.
            // Keep completed frames in that case: resetting would discard them before display.
            if keyframe_idx < requested_keyframe_idx && last_enqueued + 1 != requested_sample_idx {
                // Need to reset if we're skipping frames.
                self.reset(video_description)?;
                // Skip forward and just enqueue the requested keyframe.
                self.enqueue_keyframe_range(
                    video_description,
                    requested_keyframe_idx,
                    requested_sample_idx,
                    video_source,
                )?;

                requested_keyframe_idx
            } else {
                keyframe_idx
            }
        } else {
            if !did_reset {
                self.reset(video_description)?;
            }
            // We haven't enqueued anything so far. Enqueue the requested keyframe range.
            self.enqueue_keyframe_range(
                video_description,
                requested_keyframe_idx,
                requested_sample_idx,
                video_source,
            )?;

            requested_keyframe_idx
        };

        let min_last_sample_idx =
            requested_sample_idx + self.sample_decoder.min_num_samples_to_enqueue_ahead();

        let max_last_sample_idx =
            requested_sample_idx + self.sample_decoder.max_num_samples_to_enqueue_ahead();

        while let Some(last_enqueued) = self.last_enqueued {
            // Enqueued enough samples as described above?
            let enqueued_min_amount = last_enqueued >= min_last_sample_idx;
            let enqueued_max_amount = last_enqueued + 1 >= max_last_sample_idx;
            // Have we requested in the next gop?
            //
            // Being a gop ahead only tells us the decoder has enough to work with if it has
            // actually decoded something. Until then `min_num_samples_to_enqueue_ahead` is an
            // unverified claim, and stopping on it strands a decoder whose real output delay is
            // larger: it sits on the samples and the view never gets a frame. Keep going to the
            // maximum instead, so an underestimate costs some decode work rather than every frame.
            let ahead_one_gop = requested_keyframe_idx + 1 < keyframe_idx
                && self.sample_decoder.produced_frame_since_reset();

            if enqueued_min_amount && (enqueued_max_amount || ahead_one_gop) {
                break;
            }

            match video_description.samples.get(last_enqueued + 1) {
                Some(crate::SampleMetadataState::Unloaded {
                    source_id,
                    min_dts: _,
                }) => {
                    // We require all samples and one additional we're enqueuing before the requested
                    // sample to be present.
                    //
                    // Usually `last_enqueued` is greater than `requested_sample_idx`
                    // since we stay ahead of the requested sample as described above.
                    if last_enqueued <= requested_sample_idx {
                        video_source.require_video_source(crate::VideoSource::Id {
                            container_id: *source_id,
                            sample_id: None,
                        });

                        return Err(UnloadedSampleDataError::ExpectedSampleNotLoaded.into());
                    }
                    // So far we have only requested backwards from the requested
                    // sample. This will request forward for when we're enqueueing
                    // infront of a sample.
                    video_source.indicate_video_source(crate::VideoSource::Id {
                        container_id: *source_id,
                        sample_id: None,
                    });

                    break;
                }
                Some(_state) => {}
                None => break,
            }

            let next_keyframe_idx = keyframe_idx + 1;
            let next_keyframe = video_description
                .keyframe_indices
                .get(next_keyframe_idx)
                .copied();

            // Check if the last enqueued keyframe range is actually fully enqueued.
            if let Some(next_keyframe) = next_keyframe
                && last_enqueued + 1 >= next_keyframe
            {
                self.enqueue_keyframe_range(
                    video_description,
                    next_keyframe_idx,
                    requested_sample_idx,
                    video_source,
                )?;

                keyframe_idx = next_keyframe_idx;
            }
            // If not, enqueue its remaining samples.
            else {
                let keyframe_range = video_description
                    .gop_sample_range_for_keyframe(keyframe_idx)
                    .ok_or(VideoPlayerError::BadData)?;

                // Touch the keyframe's source so the host marks it as still in
                // use. We don't need the sample's bytes here.
                if let Some(sample) = video_description.samples.get(keyframe_range.start)
                    && let Some(source) = sample.source_to_mark_in_use()
                {
                    video_source.require_video_source(source);
                }

                let range = Span::from_start_end(
                    last_enqueued + 1,
                    keyframe_range.end().min(
                        requested_sample_idx
                            + self.sample_decoder.max_num_samples_to_enqueue_ahead()
                            + 1,
                    ),
                );
                self.enqueue_sample_range(video_description, range, video_source)?;
            }
        }

        self.last_requested = Some(requested_sample_idx);

        // Signal the end of the video if we reached it.
        // This is important for some decoders to flush out all the frames.
        if !self.signaled_end_of_video
            && !treat_video_as_live_stream(&self.config, video_description)
            && self.enqueued_last_sample_of_video(video_description)
        {
            re_log::trace!("Signaling end of video");
            self.signaled_end_of_video = true;
            self.sample_decoder.end_of_video()?;
        }

        Ok(())
    }

    fn enqueued_last_sample_of_video(
        &self,
        video_description: &crate::VideoDataDescription,
    ) -> bool {
        self.last_enqueued.is_some_and(|last_enqueued| {
            last_enqueued + 1 == video_description.samples.next_index()
        })
    }

    /// Returns `Ok(true)` if the decoder was reset.
    fn handle_errors_and_reset_decoder_if_needed(
        &mut self,
        video_description: &crate::VideoDataDescription,
        requested: SampleIndex,
        requested_keyframe: KeyframeIndex,
    ) -> Result<bool, VideoPlayerError> {
        // If we haven't decoded anything at all yet, reset the decoder.
        let Some(last_requested) = self.last_requested else {
            self.reset(video_description)?;
            return Ok(true);
        };

        // Decoding errors
        if let Some(error) = self.sample_decoder.take_error() {
            // If we already have an error set on this player, preserve its wallclock time.
            // Otherwise, set the error using the time at which it was registered.
            if let Some(last_error) = &mut self.last_error {
                last_error.latest_error = error.latest_error;
            } else {
                self.last_error = Some(error);
            }

            // For each new (!) error after entering the error state, we reset the decoder.
            // This way, it might later recover from the error as we progress in the video.
            self.reset(video_description)?;
            return Ok(true);
        }
        // Reset if seeking forward by more than one GOP
        // (starting over is more efficient than trying to have the decoder catch up)
        else if let Some(last_keyframe) = requested_keyframe.checked_sub(1)
            && self.last_enqueued.is_some_and(|enqueued_idx| {
                enqueued_idx < video_description.keyframe_indices[last_keyframe]
            })
        {
            self.reset(video_description)?;
            return Ok(true);
        }
        // Previously signaled the end of the video, but encountering frames that are newer than the last enqueued.
        else if self.signaled_end_of_video
            && !self.enqueued_last_sample_of_video(video_description)
        {
            re_log::debug!(
                "Reset because new frames appeared since we previously signaled the end of video."
            );
            self.reset(video_description)?;
            return Ok(true);
        }
        // Backwards seeking within the current GOP
        else if requested != last_requested {
            let requested_sample = video_description
                .samples
                .get(last_requested)
                .and_then(|s| s.sample()); // If it is not available, it got GC'ed by now. Or hasn't been loaded yet.
            let current_pts = requested_sample
                .map(|s| s.presentation_timestamp)
                .unwrap_or(Time::MIN);

            let requested_sample = video_description
                .samples
                .get(requested)
                .and_then(|s| s.sample());
            let requested_pts = requested_sample
                .map(|s| s.presentation_timestamp)
                .unwrap_or(Time::MIN);

            if requested_pts < current_pts {
                re_log::trace!(
                    "Seeking backwards to sample {} (frame_nr {})",
                    requested,
                    requested_sample
                        .map(|s| s.frame_nr.to_string())
                        .unwrap_or_else(|| "<unknown>".to_owned())
                );

                // special case: handle seeking backwards within a single GOP
                // this is super inefficient, but it's the only way to handle it
                // while maintaining a buffer of only 2 GOPs
                //
                // Note that due to sample reordering (in the presence of b-frames), if can happen
                // that `self.current_sample_idx` is *behind* the `requested_sample_idx` even if we're
                // seeking backwards!
                // Therefore, it's important to compare presentation timestamps instead of sample indices.
                // (comparing decode timestamps should be equivalent to comparing sample indices)
                self.reset(video_description)?;
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn enqueue_keyframe_range(
        &mut self,
        video_description: &crate::VideoDataDescription,
        keyframe_idx: KeyframeIndex,
        requested_sample_idx: SampleIndex,
        video_source: &dyn GetVideoSource,
    ) -> Result<(), VideoPlayerError> {
        let max_last_sample_idx =
            requested_sample_idx + self.sample_decoder.max_num_samples_to_enqueue_ahead();
        let sample_range = video_description
            .gop_sample_range_for_keyframe(keyframe_idx)
            .ok_or(VideoPlayerError::BadData)?;

        if sample_range.start < max_last_sample_idx {
            let sample_range = Span::from_start_end(
                sample_range.start,
                sample_range.end().min(max_last_sample_idx + 1),
            );

            self.enqueue_sample_range(video_description, sample_range, video_source)
        } else {
            re_log::debug_panic!(
                "[DEBUG] Tried to enqueue gop starting after max samples to enqueue"
            );
            Ok(())
        }
    }

    /// Enqueues sample range *within* a keyframe range.
    ///
    /// All samples have to belong to the same keyframe.
    fn enqueue_sample_range(
        &mut self,
        video_description: &crate::VideoDataDescription,
        sample_range: Span<SampleIndex>,
        video_source: &dyn GetVideoSource,
    ) -> Result<(), VideoPlayerError> {
        for (sample_idx, sample) in video_description
            .samples
            .iter_index_range_clamped(sample_range)
        {
            let sample = match sample {
                crate::SampleMetadataState::Present(sample) => sample,
                crate::SampleMetadataState::Clear { .. } => {
                    self.sample_decoder.skip(sample_idx)?;
                    self.last_enqueued = Some(sample_idx);
                    continue;
                }
                crate::SampleMetadataState::Unloaded { .. } => {
                    // We handle unloaded samples in `Self::enqueue_samples`
                    return Ok(());
                }
            };
            let chunk = sample
                .get(video_source, sample_idx)
                .ok_or(VideoPlayerError::BadData)?;
            self.sample_decoder.decode(chunk)?;

            // Update continuously, since we want to keep track of our last state in case of errors.
            self.last_enqueued = Some(sample_idx);
        }

        Ok(())
    }

    /// Reset the video decoder and discard all frames.
    pub fn reset(
        &mut self,
        video_descr: &crate::VideoDataDescription,
    ) -> Result<(), VideoPlayerError> {
        self.sample_decoder.reset(video_descr)?;
        self.last_requested = None;
        self.last_enqueued = None;
        self.signaled_end_of_video = false;

        // A live stream resets on each new keyframe, so the grace period for the loading
        // indicator keeps running across resets.
        if !treat_video_as_live_stream(&self.config, video_descr) {
            self.last_time_caught_up = None;
        }

        // Do *not* reset the error state or last output.
        //
        // We want to keep track of the last error, and also be able to display
        // the last successfully decoded frame.
        Ok(())
    }

    /// The index of the last sample that was enqueued to the decoder, if any.
    pub fn last_enqueued(&self) -> Option<SampleIndex> {
        self.last_enqueued
    }

    pub fn last_requested(&self) -> Option<SampleIndex> {
        self.last_requested
    }

    /// Shift index tracking after a splice at `splice_start` that changed the
    /// sample deque size by `delta` (positive = grew, negative = shrank).
    ///
    /// This does NOT reset the decoder -- the caller should decide whether a
    /// reset is needed based on the player's active GOP range.
    pub fn shift_indices(&mut self, change_end: SampleIndex, delta: isize) {
        for i in [&mut self.last_enqueued, &mut self.last_requested]
            .into_iter()
            .flatten()
        {
            if *i >= change_end {
                *i = i.saturating_add_signed(delta);
            }
        }
        // We can't be sure the end-of-video state is still valid.
        self.signaled_end_of_video = false;
    }

    /// Given the current decoder delay state, update it based on the new requested frame and the last decoded frame.
    #[must_use]
    fn determine_new_decoder_delay_state(
        &self,
        video_description: &crate::VideoDataDescription,
        requested_sample: Option<&crate::SampleMetadata>,
        requested_sample_idx: SampleIndex,
        last_decoded_frame: &crate::FrameInfo,
    ) -> DecoderDelayState {
        let last_decoded_frame_pts = last_decoded_frame.presentation_timestamp;

        let Some(requested_sample) = requested_sample else {
            // Desired sample doesn't exist. This should only happen if the video is being GC'ed from the back.
            // We're technically not catching up, but we may as well behave as if we are.
            return DecoderDelayState::Behind;
        };

        if is_frame_of_sample(
            Some(last_decoded_frame),
            requested_sample.presentation_timestamp,
            Some(requested_sample.source),
        ) {
            return DecoderDelayState::UpToDate;
        }

        // If we're streaming in live video, we're a bit more relaxed about what counts as "catching up" for newly incoming frames:
        // * we don't want to show the loading indicator too eagerly and rather give the impression of a delayed stream
        // * some decoders need a certain amount of samples in the queue to produce a frame.
        //   See AsyncDecoder::min_num_samples_to_enqueue_ahead for more details about decoder peculiarities.
        if treat_video_as_live_stream(&self.config, video_description) {
            let min_num_samples_to_enqueue_ahead =
                self.sample_decoder.min_num_samples_to_enqueue_ahead();
            let allowed_delay =
                min_num_samples_to_enqueue_ahead + self.config.tolerated_output_delay_in_num_frames;

            let sample_idx_end = video_description.samples.next_index();
            for (_, sample) in
                video_description
                    .samples
                    .iter_index_range_clamped(Span::from_start_end(
                        sample_idx_end.saturating_sub(allowed_delay + 1),
                        sample_idx_end,
                    ))
            {
                let Some(sample) = sample.sample() else {
                    continue;
                };

                if sample.presentation_timestamp <= last_decoded_frame_pts {
                    return DecoderDelayState::UpToDateToleratedEdgeOfLiveStream;
                }
            }
        }

        if is_significantly_behind(
            video_description,
            requested_sample,
            requested_sample_idx,
            last_decoded_frame,
            self.config.tolerated_output_delay_in_num_frames,
        ) {
            DecoderDelayState::Behind
        } else {
            DecoderDelayState::UpToDateWithinTolerance
        }
    }
}

/// Whether we should assume the video has a defined end and won't add new samples.
///
/// Note that we need to be robust against this being wrong and the video getting new samples in the future after all.
/// The result should be treated as a heuristic.
fn treat_video_as_live_stream(
    config: &PlayerConfiguration,
    video_description: &crate::VideoDataDescription,
) -> bool {
    // If this is a potentially live stream, signal the end of the video after a certain amount of time.
    // This helps decoders to flush out any pending frames.
    // (in particular the ffmpeg-executable based decoder profits from this as it tends to not emit the last 5~10 frames otherwise)
    match &video_description.delivery_method {
        VideoDeliveryMethod::Static { .. } => false,
        VideoDeliveryMethod::Stream {
            last_time_updated_samples,
        } => last_time_updated_samples.elapsed() < config.time_until_video_assumed_ended,
    }
}

/// Is this the frame decoded from the given sample?
///
/// Samples can share a presentation timestamp, so the source decides which of them a frame came from.
///
/// If either side doesn't know its source, the presentation timestamp is all we have to go on.
fn is_frame_of_sample(
    frame: Option<&crate::FrameInfo>,
    sample_pts: Time,
    sample_source: Option<VideoSource>,
) -> bool {
    frame.is_some_and(|frame| {
        frame.presentation_timestamp == sample_pts
            && Option::zip(frame.source, sample_source).is_none_or(
                |(frame_source, sample_source)| frame_source.is_same_sample(&sample_source),
            )
    })
}

/// Determine whether the decoder is catching up with the requested frame within a certain tolerance.
fn is_significantly_behind(
    video_description: &crate::VideoDataDescription,
    requested_sample: &crate::SampleMetadata,
    requested_sample_idx: SampleIndex,
    decoded_frame: &crate::FrameInfo,
    tolerated_output_delay_in_num_frames: usize,
) -> bool {
    let requested_pts = requested_sample.presentation_timestamp;
    let decoded_frame_pts = decoded_frame.presentation_timestamp;

    if decoded_frame_pts == requested_pts {
        // Samples can share a timestamp, so measure the distance in samples.
        // Only the source tells us which of them the frame was decoded from.
        let Some(decoded_sample_idx) = decoded_frame
            .source
            .and_then(|source| video_description.sample_index_of_source(requested_pts, source))
        else {
            // Without a source we can't tell samples with the same timestamp apart.
            return false;
        };

        return requested_sample_idx.saturating_sub(decoded_sample_idx)
            > tolerated_output_delay_in_num_frames;
    }

    if decoded_frame_pts > requested_pts {
        // We did a backwards seek and haven't decoded a single frame since then.
        return true;
    }

    // Decoder did not produce the desired frame, but something _before_ the requested frame.
    // Figure out how many frames we're behind. If this is higher than a certain tolerance, don't report it as catching up.
    //
    // Note that this can happen either because:
    // * we did a non-trivial seek operation and are waiting for the decoder to catch up, showing between results would be irritating
    // * the decoder is not fast enough to keep up with playback, i.e. we'll never catch up so anything we show will always be wrong
    //
    // Since frames aren't in presentation time order and may have varying durations (i.e. the video has variable frame rate),
    // we have to successively use `latest_sample_index_at_presentation_timestamp`:
    // Start at the desired sample and walk backwards from there until we find the sample for the actually produced frame.
    let mut num_frames_behind = 0;
    let mut sample = Some(requested_sample);
    loop {
        let Some(current_sample) = sample else {
            // Sample doesn't exist anymore. This should only happen if the video is being GC'ed from the back.
            // We're technically not catching up, but we may as well behave as if we are.
            return true;
        };
        if current_sample.presentation_timestamp <= decoded_frame_pts {
            // Decoded PTS is _supposed_ to show be exactly matched with one of the sample PTS.
            // Checking for smaller equal here, hedges against bugs in decoders that may emit PTS values
            // that don't show up in the input data.
            if current_sample.presentation_timestamp != decoded_frame_pts {
                re_log::debug!(
                    "PTS {:?} of decoded sample is not equal to any sample pts {:?}. This hints at a bug in the decoder implementation.",
                    decoded_frame_pts,
                    current_sample.presentation_timestamp
                );
            }

            // This is the frame we actually got and we stayed under the tolerance.
            // This may happen if the load on the decoder fluctuates or it is just about able to keep up with playback.
            return false;
        }

        num_frames_behind += 1;
        if num_frames_behind > tolerated_output_delay_in_num_frames {
            return true;
        }

        // Check the sample prior to this one.
        sample = video_description.previous_presented_sample(current_sample);
    }
}

#[cfg(test)]
mod tests {
    use re_span::Span;

    use super::{GetVideoSource as _, VideoSliceSource};
    use crate::VideoSource;

    #[test]
    fn test_slice_source_with_in_bounds_span() {
        let data = [0_u8; 16];
        let in_bounds = VideoSource::Span(Span { start: 8, len: 8 });
        assert_eq!(VideoSliceSource(&data).get_video_chunk(in_bounds).len(), 8);
    }

    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "DEBUG PANIC"))]
    fn test_slice_source_with_out_of_bounds_span_is_empty() {
        let data = [0_u8; 16];
        let source = VideoSliceSource(&data);
        for span in [
            Span { start: 8, len: 9 },
            Span { start: 17, len: 0 },
            Span {
                start: u64::MAX,
                len: 2,
            },
        ] {
            assert!(source.get_video_chunk(VideoSource::Span(span)).is_empty());
        }
    }

    /// Verifies that initial playback, forward cross-GOP seeks, and backward seeks each reset the decoder only once.
    #[test]
    fn test_seek_resets_decoder_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::{VideoPlayer, VideoSampleDecoder};
        use crate::{
            AsyncDecoder, Chunk, DecodedFrameContent, Frame, FrameInfo, FrameResult, PixelFormat,
            SampleMetadata, SampleMetadataState, SamplesStatistics, StableIndexDeque, Time,
            Timescale, VideoCodec, VideoDataDescription,
        };

        struct CountingDecoder {
            output_sender: crate::Sender<FrameResult>,
            resets: Arc<AtomicUsize>,
        }

        impl AsyncDecoder for CountingDecoder {
            fn submit_chunk(&mut self, chunk: Chunk) -> crate::decode::Result<()> {
                let decoded = DecodedFrameContent {
                    data: vec![0; 4],
                    width: 2,
                    height: 1,
                    format: PixelFormat::L16,
                };
                let content = cfg_select! {
                    target_arch = "wasm32" => crate::decode::FrameContent::Decoded(decoded),
                    _ => decoded,
                };
                let frame = Frame {
                    content,
                    info: FrameInfo {
                        is_sync: Some(chunk.is_sync),
                        frame_nr: Some(chunk.frame_nr),
                        presentation_timestamp: chunk.presentation_timestamp,
                        duration: chunk.duration,
                        latest_decode_timestamp: Some(chunk.decode_timestamp),
                        source: Some(chunk.source),
                    },
                };
                self.output_sender.send(Ok(frame)).ok();
                Ok(())
            }

            fn end_of_video(&mut self) -> crate::decode::Result<()> {
                Ok(())
            }

            fn reset(&mut self, _video_descr: &VideoDataDescription) -> crate::decode::Result<()> {
                self.resets.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        }

        // 60 samples, 6 GOPs of 10 frames each (keyframes at 0, 10, 20, 30, 40, 50).
        let data = vec![0_u8; 60];
        let samples: StableIndexDeque<SampleMetadataState> = (0..60_u32)
            .map(|i| {
                SampleMetadataState::Present(SampleMetadata {
                    is_sync: i.is_multiple_of(10),
                    frame_nr: i,
                    decode_timestamp: Time(i64::from(i)),
                    presentation_timestamp: Time(i64::from(i)),
                    duration: Some(Time(1)),
                    source: VideoSource::Span(Span {
                        start: u64::from(i),
                        len: 1,
                    }),
                })
            })
            .collect();
        let samples_statistics = SamplesStatistics::new(&samples);
        let video_descr = VideoDataDescription {
            codec: VideoCodec::H265,
            encoding_details: None,
            timescale: Some(Timescale::new(30)),
            delivery_method: crate::VideoDeliveryMethod::Static { duration: Time(60) },
            keyframe_indices: vec![0, 10, 20, 30, 40, 50],
            samples,
            samples_statistics,
            mp4_tracks: Default::default(),
        };

        let resets = Arc::new(AtomicUsize::new(0));
        let resets_clone = Arc::clone(&resets);
        let decoder = VideoSampleDecoder::new("counting".to_owned(), move |tx| {
            Ok(Box::new(CountingDecoder {
                output_sender: tx,
                resets: resets_clone,
            }))
        })
        .unwrap();
        let mut player = VideoPlayer::<()>::new_with_decoder(decoder);
        let source = VideoSliceSource(&data);

        let step = |player: &mut VideoPlayer<()>, idx: i64| {
            player
                .frame_at(Time(idx), &video_descr, &mut |(), _| Ok(()), &source)
                .unwrap();
        };

        // Initial frame: 1 reset (not 2).
        step(&mut player, 0);
        assert_eq!(resets.swap(0, Ordering::Relaxed), 1, "initial frame");

        // Sequential playback across GOP boundary 0 -> 1: 0 resets.
        for i in 1..=12 {
            step(&mut player, i);
        }
        assert_eq!(resets.swap(0, Ordering::Relaxed), 0, "sequential playback");

        // Verify `last_enqueued` is strictly before keyframe 4 (sample 40), so seeking to 55
        // (GOP 5, keyframe 50) actually exercises the forward cross-GOP reset branch.
        assert!(
            player
                .last_enqueued
                .is_some_and(|idx| idx < video_descr.keyframe_indices[4]),
            "expected last_enqueued < keyframe[4] (40), got {:?}",
            player.last_enqueued
        );

        // Forward jump skipping > 1 GOP beyond enqueued lookahead (12 -> 55): 1 reset (not 2).
        step(&mut player, 55);
        assert_eq!(
            resets.swap(0, Ordering::Relaxed),
            1,
            "forward cross-GOP seek"
        );

        // Backward seek across GOPs (55 -> 5): 1 reset (not 2).
        step(&mut player, 5);
        assert_eq!(
            resets.swap(0, Ordering::Relaxed),
            1,
            "backward cross-GOP seek"
        );

        // Backward seek within the same GOP (5 -> 2): 1 reset (not 2).
        step(&mut player, 2);
        assert_eq!(
            resets.swap(0, Ordering::Relaxed),
            1,
            "backward intra-GOP seek"
        );
    }
}
