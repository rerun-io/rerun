//! Video demultiplexing.
//!
//! Parses a video file into a raw [`VideoDataDescription`] struct, which contains basic metadata and a list of keyframes.
//!
//! The entry point is [`VideoDataDescription::load_from_bytes`]
//! which produces an instance of [`VideoDataDescription`] from any supported video container.

pub mod mp4;

use std::collections::BTreeMap;

use bit_vec::BitVec;
use itertools::Itertools as _;
use re_log::{debug_assert, debug_panic};
use re_media_type::MediaType;
use re_span::Span;
use re_tuid::Tuid;
use web_time::Instant;

use super::{Time, Timescale};
use crate::nalu::AnnexBStreamWriteError;
use crate::player::GetVideoSource;
use crate::{
    Chunk, StableIndexDeque, TrackId, TrackKind, write_avc_chunk_to_annexb,
    write_hevc_chunk_to_annexb,
};

/// Chroma subsampling mode.
///
/// Unlike [`crate::YuvPixelLayout`] this does not specify a certain planarity/layout of
/// the chroma components.
/// Instead, this is just a description whether any subsampling occurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromaSubsamplingModes {
    /// No subsampling at all, since the format is monochrome.
    Monochrome,

    /// No subsampling.
    ///
    /// Note that this also applies to RGB formats, not just YUV.
    /// (but for video data YUV is much more common regardless)
    Yuv444,

    /// Subsampling in X only.
    Yuv422,

    /// Subsampling in both X and Y.
    Yuv420,
}

impl std::fmt::Display for ChromaSubsamplingModes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Could also call this 4:0:0, but that's a fairly uncommon way to describe it.
            Self::Monochrome => write!(f, "monochrome"),
            Self::Yuv444 => write!(f, "4:4:4"),
            Self::Yuv422 => write!(f, "4:2:2"),
            Self::Yuv420 => write!(f, "4:2:0"),
        }
    }
}

/// The basic codec family used to encode the video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    /// Advanced Video Coding (AVC/H.264)
    ///
    /// See <https://en.wikipedia.org/wiki/Advanced_Video_Coding>
    H264,

    /// High Efficiency Video Coding (HEVC/H.265)
    ///
    /// See <https://en.wikipedia.org/wiki/High_Efficiency_Video_Coding>
    H265,

    /// AOMedia Video 1 (AV1)
    ///
    /// See <https://en.wikipedia.org/wiki/AV1>
    AV1,

    /// VP8
    ///
    /// See <https://en.wikipedia.org/wiki/VP8>
    VP8,

    /// VP9
    ///
    /// See <https://en.wikipedia.org/wiki/VP9>
    VP9,

    /// Not a video in the traditional sense, but the data is a sequence
    /// of images that are decoded by image decoders.
    ///
    /// The stored string is the mime-type of the image format. For example
    /// `image/png`. If this is None it means it should be guessed.
    ImageSequence(Option<String>),
}

/// Index used for referencing into [`VideoDataDescription::samples`].
pub type SampleIndex = usize;

/// A span of consecutive [`SampleIndex`]es.
pub type SampleIndexSpan = re_span::Span<SampleIndex>;

/// An index into [`VideoDataDescription::keyframe_indices`], not stable between mutations.
pub type KeyframeIndex = usize;

/// A frame's index in presentation order.
///
/// This is intentionally `u32` because we do not expect to handle videos with more than
/// [`u32::MAX`] frames.
pub type FrameNumber = u32;

/// Distinguishes static videos from potentially ongoing video streams.
#[derive(Clone, Debug)]
pub enum VideoDeliveryMethod {
    /// A static video with a fixed, known duration which won't be updated further.
    Static { duration: Time },

    /// A stream that *may* be periodically updated.
    ///
    /// Video streams may drop samples at the beginning and add new samples at the end.
    /// The last sample's duration is treated as unknown.
    /// However, it is typically assumed to be as long as the average sample duration.
    Stream {
        /// Last time we added/removed samples from the [`VideoDataDescription`].
        ///
        /// This is used solely as a heuristic input for how the player schedules work to decoders.
        /// For live streams, even those that stopped, this is expected to be wallclock time of when a sample was
        /// added do this datastructure. *Not* when the sample was first recorded.
        last_time_updated_samples: Instant,
    },
}

impl VideoDeliveryMethod {
    #[inline]
    pub fn new_stream() -> Self {
        Self::Stream {
            last_time_updated_samples: Instant::now(),
        }
    }
}

/// Description of video data.
///
/// Store various metadata about a video.
/// Doesn't contain the actual data, but rather refers to samples with a byte offset.
#[derive(Clone)]
pub struct VideoDataDescription {
    /// The codec used to encode the video.
    pub codec: VideoCodec,

    /// Various information about how the video was encoded.
    ///
    /// Should any of this change during the lifetime of a decoder, it has to be reset.
    ///
    /// For video streams this is derived on the fly, therefore it may arrive only with the first key frame.
    /// For mp4 this is read from the AVCC box.
    pub encoding_details: Option<VideoEncodingDetails>,

    /// How many time units are there per second.
    ///
    /// `None` if the time units used don't have a defined relationship to seconds.
    /// This happens for streams logged on a non-temporal timeline.
    pub timescale: Option<Timescale>,

    /// Whether this is a finite video or a stream.
    pub delivery_method: VideoDeliveryMethod,

    /// A sorted list of all keyframe's sample indices in the video.
    pub keyframe_indices: Vec<SampleIndex>,

    /// Samples contain the byte offsets into `data` for each frame.
    ///
    /// This list is sorted in ascending order of decode timestamps.
    ///
    /// Samples must be decoded in decode-timestamp order,
    /// and should be presented in composition-timestamp order.
    ///
    /// We assume one sample yields exactly one frame from the decoder.
    ///
    /// To facilitate streaming, samples may be removed from the beginning and added at the end,
    /// but individual samples are never supposed to change.
    pub samples: StableIndexDeque<SampleMetadataState>,

    /// Meta information about the samples.
    pub samples_statistics: SamplesStatistics,

    /// All the tracks in the mp4; not just the video track.
    ///
    /// Can be nice to show in a UI.
    pub mp4_tracks: BTreeMap<TrackId, Option<TrackKind>>,
}

impl re_byte_size::SizeBytes for VideoDataDescription {
    fn heap_size_bytes(&self) -> u64 {
        let Self {
            codec: _,
            encoding_details: _,
            timescale: _,
            delivery_method: _,
            keyframe_indices,
            samples,
            samples_statistics,
            mp4_tracks,
        } = self;

        keyframe_indices.heap_size_bytes()
            + samples.heap_size_bytes()
            + samples_statistics.heap_size_bytes()
            + mp4_tracks.len() as u64 * std::mem::size_of::<(TrackId, Option<TrackKind>)>() as u64
    }
}

impl VideoDataDescription {
    /// Get the group of pictures which use a keyframe, including the keyframe sample itself.
    pub fn gop_sample_range_for_keyframe(&self, keyframe_idx: usize) -> Option<Span<SampleIndex>> {
        Some(Span::from_start_end(
            *self.keyframe_indices.get(keyframe_idx)?,
            self.keyframe_indices
                .get(keyframe_idx + 1)
                .copied()
                .unwrap_or_else(|| self.samples.next_index()),
        ))
    }

    /// If this video is a [`VideoCodec::ImageSequence`], returns the
    /// specified or guessed image media type if it exists.
    pub fn image_codec_media_type(&self) -> Option<MediaType> {
        let VideoCodec::ImageSequence(codec) = &self.codec else {
            return None;
        };

        if let Some(details) = &self.encoding_details {
            Some(details.codec_string.as_str().into())
        } else {
            codec.as_deref().map(MediaType::from)
        }
    }

    /// Checks various invariants that the video description should always uphold.
    ///
    /// Violation of any of these variants is **not** a user(-data) error, but instead an
    /// implementation bug of any code manipulating the video description.
    /// Vice versa, all code using `VideoDataDescription` can assume that these invariants hold.
    ///
    /// It's recommended to run these sanity check only in debug builds as they may be expensive for
    /// large videos.
    ///
    /// Check implementation for details.
    pub fn sanity_check(&self) -> Result<(), SanityCheckError> {
        self.sanity_check_keyframes()?;
        self.sanity_check_samples()?;

        // If an STSD box is present, then its content type must match with the internal codec.
        if let Some(stsd) = self.encoding_details.as_ref().and_then(|e| e.stsd.as_ref()) {
            let stsd_codec = match &stsd.contents {
                re_mp4::StsdBoxContent::Av01(_) => crate::VideoCodec::AV1,
                re_mp4::StsdBoxContent::Avc1(_) => crate::VideoCodec::H264,
                re_mp4::StsdBoxContent::Hvc1(_) | re_mp4::StsdBoxContent::Hev1(_) => {
                    crate::VideoCodec::H265
                }
                re_mp4::StsdBoxContent::Vp08(_) => crate::VideoCodec::VP8,
                re_mp4::StsdBoxContent::Vp09(_) => crate::VideoCodec::VP9,
                _ => {
                    return Err(SanityCheckError::UnsupportedStsdCodec {
                        stsd_contents: format!("{:?}", stsd.contents),
                    });
                }
            };
            if stsd_codec != self.codec {
                return Err(SanityCheckError::StsdCodecMismatch {
                    stsd_contents: format!("{:?}", stsd.contents),
                    codec: self.codec.clone(),
                });
            }
        }

        Ok(())
    }

    fn sanity_check_keyframes(&self) -> Result<(), SanityCheckError> {
        if !self.keyframe_indices.is_sorted() {
            return Err(SanityCheckError::UnsortedKeyframes);
        }

        for &keyframe in &self.keyframe_indices {
            if keyframe < self.samples.min_index() {
                return Err(SanityCheckError::KeyframeBeforeSamples(keyframe));
            }

            if keyframe >= self.samples.next_index() {
                return Err(SanityCheckError::KeyframeAfterSamples(keyframe));
            }

            match &self.samples[keyframe] {
                SampleMetadataState::Present(sample_metadata) => {
                    // All samples at the beginning of a GOP are marked with `is_sync==true`
                    if !sample_metadata.is_sync {
                        return Err(SanityCheckError::KeyframeNotSync(keyframe));
                    }
                }
                SampleMetadataState::Clear { .. } => {
                    return Err(SanityCheckError::KeyframeIsCleared(keyframe));
                }
                SampleMetadataState::Unloaded { .. } => {
                    return Err(SanityCheckError::KeyframeIsUnloaded(keyframe));
                }
            }
        }

        // Make sure all keyframes are tracked.
        let mut keyframes = self.keyframe_indices.iter().copied();
        for (sample_idx, sample) in self
            .samples
            .iter_indexed()
            .filter_map(|(idx, s)| Some((idx, s.sample()?)))
        {
            if sample.is_sync && keyframes.next().is_none_or(|idx| idx != sample_idx) {
                return Err(SanityCheckError::UntrackedKeyframe(sample_idx));
            }
        }
        Ok(())
    }

    fn sanity_check_samples(&self) -> Result<(), SanityCheckError> {
        // Decode timestamps are monotonically increasing.
        for ((a_idx, a), (b_idx, b)) in self.samples.iter_indexed().tuple_windows() {
            if let SampleMetadataState::Present(a) = a
                && let SampleMetadataState::Present(b) = b
                && a.decode_timestamp > b.decode_timestamp
            {
                return Err(SanityCheckError::NonMonotonicDecodeTimestamps {
                    a_idx,
                    b_idx,
                    a_timestamp: a.decode_timestamp,
                    b_timestamp: b.decode_timestamp,
                });
            }
        }

        // Sample statistics are consistent with the samples.
        let expected_statistics = SamplesStatistics::new(&self.samples);
        if expected_statistics != self.samples_statistics {
            return Err(SanityCheckError::InconsistentStatistics {
                expected: Box::new(expected_statistics),
                actual: Box::new(self.samples_statistics.clone()),
            });
        }

        Ok(())
    }

    /// Returns the encoded bytes for a sample in the format expected by [`VideoCodec`].
    ///
    /// * H.264/H.265: MP4 stores samples using AVCC/HVCC length-prefixed NALs and relies on container
    ///   metadata for SPS/PPS/VPS. This method makes sure to unpack this.
    /// * AV1, VP8, and VP9 samples are stored as-is.
    pub fn sample_data_in_stream_format(
        &self,
        chunk: &crate::Chunk,
    ) -> Result<Vec<u8>, SampleConversionError> {
        match self.codec {
            VideoCodec::H264 => {
                let stsd = self
                    .encoding_details
                    .as_ref()
                    .ok_or_else(|| {
                        SampleConversionError::MissingEncodingDetails(self.codec.clone())
                    })?
                    .stsd
                    .as_ref()
                    .ok_or_else(|| SampleConversionError::MissingStsd(self.codec.clone()))?;

                let re_mp4::StsdBoxContent::Avc1(avc1_box) = &stsd.contents else {
                    return Err(SampleConversionError::UnexpectedStsdContent {
                        codec: self.codec.clone(),
                        found: format!("{:?}", stsd.contents),
                    });
                };

                let mut output = Vec::new();
                write_avc_chunk_to_annexb(avc1_box, &mut output, chunk.is_sync, chunk)
                    .map_err(SampleConversionError::AnnexB)?;
                Ok(output)
            }
            VideoCodec::H265 => {
                let stsd = self
                    .encoding_details
                    .as_ref()
                    .ok_or_else(|| {
                        SampleConversionError::MissingEncodingDetails(self.codec.clone())
                    })?
                    .stsd
                    .as_ref()
                    .ok_or_else(|| SampleConversionError::MissingStsd(self.codec.clone()))?;

                let hvcc_box = match &stsd.contents {
                    re_mp4::StsdBoxContent::Hvc1(hvc1_box)
                    | re_mp4::StsdBoxContent::Hev1(hvc1_box) => hvc1_box,
                    other => {
                        return Err(SampleConversionError::UnexpectedStsdContent {
                            codec: self.codec.clone(),
                            found: format!("{other:?}"),
                        });
                    }
                };

                let mut output = Vec::new();
                write_hevc_chunk_to_annexb(hvcc_box, &mut output, chunk.is_sync, chunk)
                    .map_err(SampleConversionError::AnnexB)?;
                Ok(output)
            }
            VideoCodec::AV1 | VideoCodec::VP8 | VideoCodec::VP9 | VideoCodec::ImageSequence(_) => {
                Ok(chunk.data.clone())
            }
        }
    }
}

/// Errors converting [`VideoDataDescription`] samples into the format expected by the decoder.
#[derive(thiserror::Error, Debug)]
pub enum SampleConversionError {
    #[error("Missing encoding details for codec {0:?}")]
    MissingEncodingDetails(VideoCodec),

    #[error("Missing stsd box for codec {0:?}")]
    MissingStsd(VideoCodec),

    #[error("Unexpected stsd contents for codec {codec:?}: {found}")]
    UnexpectedStsdContent { codec: VideoCodec, found: String },

    #[error("Failed converting sample to Annex-B: {0}")]
    AnnexB(#[from] AnnexBStreamWriteError),
}

/// A violated invariant of a [`VideoDataDescription`], found by [`VideoDataDescription::sanity_check`].
#[derive(thiserror::Error, Debug)]
pub enum SanityCheckError {
    /// The STSD box has a content type without a supported codec.
    #[error("STSD box content type {stsd_contents} doesn't have a supported codec.")]
    UnsupportedStsdCodec {
        /// Debug-formatted STSD box contents.
        stsd_contents: String,
    },

    /// The STSD box content type does not match the codec of the description.
    #[error(
        "STSD box content type {stsd_contents} does not match with the internal codec {codec:?}."
    )]
    StsdCodecMismatch {
        /// Debug-formatted STSD box contents.
        stsd_contents: String,

        /// The codec of the description.
        codec: VideoCodec,
    },

    /// The keyframe indices are not sorted.
    #[error("Keyframes aren't sorted")]
    UnsortedKeyframes,

    /// A keyframe refers to a sample before the first sample.
    #[error("Keyframe {0} refers to sample to the left of the list of samples.")]
    KeyframeBeforeSamples(SampleIndex),

    /// A keyframe refers to a sample after the last sample.
    #[error("Keyframe {0} refers to sample to the right of the list of samples.")]
    KeyframeAfterSamples(SampleIndex),

    /// A keyframe refers to a sample that is not marked as sync.
    #[error("Keyframe {0} is not marked with `is_sync`.")]
    KeyframeNotSync(SampleIndex),

    /// A keyframe refers to a cleared sample.
    #[error("Keyframe {0} refers to a clear")]
    KeyframeIsCleared(SampleIndex),

    /// A keyframe refers to a sample that is not loaded.
    #[error("Keyframe {0} refers to an unloaded sample")]
    KeyframeIsUnloaded(SampleIndex),

    /// A sync sample is not tracked as a keyframe.
    #[error("Not tracking the keyframe {0}.")]
    UntrackedKeyframe(SampleIndex),

    /// Decode timestamps decrease between two consecutive samples.
    #[error(
        "Decode timestamps for {a_idx}..{b_idx} are not monotonically increasing: {a_timestamp:?} {b_timestamp:?}"
    )]
    NonMonotonicDecodeTimestamps {
        /// Index of the first sample.
        a_idx: SampleIndex,

        /// Index of the second sample.
        b_idx: SampleIndex,

        /// Decode timestamp of the first sample.
        a_timestamp: Time,

        /// Decode timestamp of the second sample.
        b_timestamp: Time,
    },

    /// The cached sample statistics differ from the ones computed from the samples.
    #[error(
        "Sample statistics are not consistent with the samples.\nExpected: {expected:?}\nActual: {actual:?}"
    )]
    InconsistentStatistics {
        /// Statistics computed from the samples.
        expected: Box<SamplesStatistics>,

        /// Statistics stored in the description.
        actual: Box<SamplesStatistics>,
    },
}

/// Various information about how the video was encoded.
///
/// For video streams this is derived on the fly.
/// For mp4 this is read from the AVCC box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoEncodingDetails {
    /// Detailed codec string as specified by the `WebCodecs` codec registry.
    ///
    /// See <https://www.w3.org/TR/webcodecs-codec-registry/#video-codec-registry>
    ///
    /// For image based decoders this is the mime-type of the image format. For
    /// example `image/png`.
    pub codec_string: String,

    /// Encoded width & height.
    pub coded_dimensions: [u16; 2],

    /// Per color component bit depth.
    ///
    /// Usually 8, but 10 for HDR (for example).
    ///
    /// `None` if this couldn't be determined, either because of lack of implementation
    /// or missing information at this point.
    pub bit_depth: Option<u8>,

    /// Chroma subsampling mode.
    ///
    /// `None` if this couldn't be determined, either because of lack of implementation
    /// or missing information at this point.
    pub chroma_subsampling: Option<ChromaSubsamplingModes>,

    /// How many frames a decoder may have to hold back before it can output in presentation order.
    ///
    /// Read from the bitstream: `max_num_reorder_frames` for H.264, `max_num_reorder_pics` for
    /// H.265. This bounds a decoder's output delay, so it tells us how many samples we have to
    /// enqueue before we can expect a frame back.
    ///
    /// `None` when the bitstream doesn't state it, which for H.264 means a decoder is allowed to
    /// assume the worst case its level permits.
    pub max_num_reorder_frames: Option<u32>,

    /// Optional mp4 stsd box from which this data was derived.
    ///
    /// Used by some decoders directly for configuration.
    /// For H.264 & H.265, its presence implies that the bitstream is in the AVCC format rather than Annex B.
    // TODO(andreas):
    // It would be nice to instead have an enum of all the actually needed descriptors.
    // We know for sure that H.264 & H.265 need an AVCC/HVCC box for data from mp4, since the stream
    // is otherwise not readable. But what about the other codecs? On Web we *do* pass additional information right now.
    pub stsd: Option<re_mp4::StsdBox>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GopSizes {
    pub smallest: usize,
    pub largest: usize,
}

impl GopSizes {
    const NO_SAMPLES: Self = Self {
        smallest: 0,
        largest: 0,
    };
}

/// Meta information about the video samples.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamplesStatistics {
    /// Whether all decode timestamps are equal to presentation timestamps.
    ///
    /// If true, the video typically has no B-frames as those require frame reordering.
    pub dts_always_equal_pts: bool,

    /// If `dts_always_equal_pts` is false, then this gives for each sample whether its PTS is the highest seen so far.
    /// If `dts_always_equal_pts` is true, then this is left as `None`.
    /// This is used for optimizing PTS search.
    ///
    /// TODO(andreas): We don't have a mechanism for shrinking this bitvec when dropping samples, i.e. it will keep growing.
    /// ([`StableIndexDeque`] makes sure that indices in the bitvec will still match up with the samples even when samples are dropped from the front.)
    pub has_sample_highest_pts_so_far: Option<BitVec>,

    /// Stats about the gop sizes that have been observed.
    ///
    /// This can be 0 if we haven't seen any samples yet.
    pub gop_sizes: GopSizes,
}

impl re_byte_size::SizeBytes for SamplesStatistics {
    fn heap_size_bytes(&self) -> u64 {
        let Self {
            dts_always_equal_pts: _,
            has_sample_highest_pts_so_far,
            gop_sizes: _,
        } = self;
        has_sample_highest_pts_so_far
            .as_ref()
            .map_or(0, |bitvec| bitvec.capacity() as u64 / 8)
    }
}

impl SamplesStatistics {
    /// Special case for videos that have no h264/h265 B-frames.
    ///
    /// This is the most common case for video streams.
    // TODO(andreas): so, av1 bframes are possible with this config, right?! confirm and then maybe come up with a better name.
    pub const NO_BFRAMES: Self = Self {
        dts_always_equal_pts: true,
        has_sample_highest_pts_so_far: None,
        gop_sizes: GopSizes::NO_SAMPLES,
    };

    pub fn new(samples: &StableIndexDeque<SampleMetadataState>) -> Self {
        re_tracing::profile_function!();

        let dts_always_equal_pts = samples
            .iter()
            .filter_map(|s| s.sample())
            .all(|s| s.decode_timestamp == s.presentation_timestamp);

        let mut biggest_pts_so_far = Time::MIN;
        let has_sample_highest_pts_so_far = (!dts_always_equal_pts).then(|| {
            samples
                .iter()
                .map(move |sample| {
                    sample.presentation_timestamp().is_some_and(|pts| {
                        if pts > biggest_pts_so_far {
                            biggest_pts_so_far = pts;
                            true
                        } else {
                            false
                        }
                    })
                })
                .collect()
        });

        let gop_sizes = samples
            .iter()
            .fold(
                (None::<GopSizes>, 0usize),
                |(mut sizes, mut count), sample| {
                    let ends_gop = match sample {
                        SampleMetadataState::Present(s) => s.is_sync,
                        SampleMetadataState::Clear { .. } => false,
                        SampleMetadataState::Unloaded { .. } => true,
                    };

                    if ends_gop && count > 0 {
                        sizes = Some(match sizes {
                            Some(s) => GopSizes {
                                smallest: s.smallest.min(count),
                                largest: s.largest.max(count),
                            },
                            None => GopSizes {
                                smallest: count,
                                largest: count,
                            },
                        });
                        count = 0;
                    }

                    if sample.is_loaded() {
                        count += 1;
                    }

                    (sizes, count)
                },
            )
            .0
            .unwrap_or(GopSizes::NO_SAMPLES);

        Self {
            dts_always_equal_pts,
            has_sample_highest_pts_so_far,
            gop_sizes,
        }
    }
}

impl VideoDataDescription {
    /// Loads a video from the given data.
    ///
    /// Does not copy any sample data, but instead stores offsets into the buffer.
    pub fn load_from_bytes(
        data: &[u8],
        media_type: &MediaType,
        debug_name: &str,
    ) -> Result<Self, VideoLoadError> {
        if data.is_empty() {
            return Err(VideoLoadError::ZeroBytes);
        }

        re_tracing::profile_function!();
        if *media_type == MediaType::MP4 {
            Self::load_mp4(data, debug_name)
        } else if media_type.is_video() {
            Err(VideoLoadError::UnsupportedMimeType {
                provided_or_detected_media_type: media_type.clone(),
            })
        } else {
            Err(VideoLoadError::MimeTypeIsNotAVideo {
                provided_or_detected_media_type: media_type.clone(),
            })
        }
    }

    /// The codec used to encode the video.
    #[inline]
    pub fn human_readable_codec_string(&self) -> String {
        let base_codec_string = match &self.codec {
            VideoCodec::H264 => "H.264 AVC1",
            VideoCodec::H265 => "H.265 HEV1",
            VideoCodec::AV1 => "AV1",
            VideoCodec::VP8 => "VP8",
            VideoCodec::VP9 => "VP9",
            VideoCodec::ImageSequence(_) => {
                return if let Some(media_type) = self.image_codec_media_type() {
                    media_type.to_string()
                } else {
                    "unknown".to_owned()
                };
            }
        }
        .to_owned();

        if let Some(encoding_details) = self.encoding_details.as_ref() {
            format!("{base_codec_string} ({})", encoding_details.codec_string)
        } else {
            base_codec_string
        }
    }

    /// The number of samples in the video.
    ///
    /// Video containers and codecs like talking about samples or chunks rather than frames, but for how we define a chunk today,
    /// a frame is always a single chunk of data is always a single sample, see [`crate::decode::Chunk`].
    /// So for all practical purposes the sample count _is_ the number of frames, at least how we use it today.
    #[inline]
    pub fn num_samples(&self) -> usize {
        self.samples.num_elements()
    }

    /// Duration of all present samples.
    ///
    /// Returns `None` iff the video has no timescale.
    /// Other special cases like zero samples or single sample with unknown duration will return a zero duration.
    ///
    /// Since this is only about present samples and not historical, future or missing data,
    /// the duration may shrink as samples are dropped and grow as new samples are added.
    // TODO(andreas): This makes it somewhat unsuitable for various usecases in the viewer. We should probably accumulate the max duration somewhere.
    pub fn duration(&self) -> Option<std::time::Duration> {
        let timescale = self.timescale?;

        Some(match &self.delivery_method {
            VideoDeliveryMethod::Static { duration } => duration.duration(timescale),

            VideoDeliveryMethod::Stream { .. } => match self.samples.num_elements() {
                0 => std::time::Duration::ZERO,
                1 => {
                    let first = self.samples.iter().find_map(|s| s.sample())?;
                    first
                        .duration
                        .map(|d| d.duration(timescale))
                        .unwrap_or(std::time::Duration::ZERO)
                }
                _ => {
                    // TODO(#10090): This is only correct because there's no b-frames on streams right now.
                    // If there are b-frames determining the last timestamp is a bit more complicated.
                    let first = self.samples.iter().find_map(|s| s.sample())?;
                    let last = self.samples.iter().rev().find_map(|s| s.sample())?;

                    let last_sample_duration = last.duration.map_or_else(
                        || {
                            // Use average duration of all samples so far.
                            (last.presentation_timestamp - first.presentation_timestamp)
                                .duration(timescale)
                                / last.frame_nr.abs_diff(first.frame_nr).max(1)
                        },
                        |d| d.duration(timescale),
                    );

                    (last.presentation_timestamp - first.presentation_timestamp).duration(timescale)
                        + last_sample_duration
                }
            },
        })
    }

    /// `num_frames / duration`.
    ///
    /// Note that the video could have a variable frame rate!
    #[inline]
    pub fn average_fps(&self) -> Option<f32> {
        self.duration().map(|duration| {
            let num_frames = self.num_samples();

            // NOTE: the video duration includes the duration of the final frame too,
            // so we don't have a fence-post problem here!
            num_frames as f32 / duration.as_secs_f32()
        })
    }

    /// Average bitrate in bits per second.
    ///
    /// Computed over the samples whose byte size is currently known (i.e. those with a
    /// [`VideoSource::Span`] source). For a fully loaded video asset this is the bitrate of the
    /// whole video; for a partially downloaded video it is the average bitrate over the portion
    /// that has arrived so far.
    ///
    /// Returns `None` if no sample sizes are known (e.g. video streams whose bytes live in
    /// external chunks) or if the covered duration is zero.
    pub fn average_bitrate(&self) -> Option<f64> {
        let timescale = self.timescale?;

        let mut total_bytes: u64 = 0;
        let mut total_secs = 0.0;
        for state in self.samples.iter() {
            let Some(sample) = state.sample() else {
                continue;
            };
            let VideoSource::Span(span) = sample.source else {
                continue;
            };
            let Some(duration) = sample.duration else {
                continue;
            };
            total_bytes += span.len;
            total_secs += duration.into_secs(timescale);
        }

        (total_secs > 0.0).then_some(total_bytes as f64 * 8.0 / total_secs)
    }

    /// Determines the video timestamps of all present frames inside a video, returning raw time values.
    /// Reserved sample has no timestamp information and are thus ignored.
    ///
    /// Returns None if the video has no timescale.
    /// Returned timestamps are in nanoseconds since start and are guaranteed to be monotonically increasing.
    pub fn frame_timestamps_nanos(&self) -> Option<impl Iterator<Item = i64> + '_> {
        let timescale = self.timescale?;

        Some(
            self.samples
                .iter()
                .filter_map(|sample| Some(sample.sample()?.presentation_timestamp))
                .sorted()
                .map(move |pts| pts.into_nanos(timescale)),
        )
    }

    /// For a given decode (!) timestamp, returns the index of the first sample whose
    /// decode timestamp is lesser than or equal to the given timestamp.
    fn latest_sample_index_at_decode_timestamp(
        samples: &StableIndexDeque<SampleMetadataState>,
        decode_time: Time,
    ) -> Option<SampleIndex> {
        let idx = samples
            .partition_point(|sample| sample.decode_timestamp() <= decode_time)
            .checked_sub(1)?;

        (idx >= samples.min_index()).then_some(idx)
    }

    /// See [`Self::latest_sample_index_at_presentation_timestamp`], split out for testing purposes.
    ///
    /// If ok, the returned sample index is guaranteed to be [`SampleMetadataState::Present`]
    /// or [`SampleMetadataState::Clear`].
    ///
    /// ### Returns
    /// If we find a loaded sample with the best presentation timestamp, returns `Ok(sample_idx)`.
    /// If we run into some unloaded sample that should be decoded at this timestamp, returns
    /// `Err(Some(sample_idx))`. Otherwise, returns `Err(None)`.
    fn latest_sample_index_at_presentation_timestamp_internal(
        samples: &StableIndexDeque<SampleMetadataState>,
        sample_statistics: &SamplesStatistics,
        presentation_timestamp: Time,
    ) -> Result<SampleIndex, Option<SampleIndex>> {
        // Find the latest sample where `decode_timestamp <= presentation_timestamp`.
        // Because `decode <= presentation`, we never have to look further backwards in the
        // video than this.
        let decode_sample_idx =
            Self::latest_sample_index_at_decode_timestamp(samples, presentation_timestamp)
                .ok_or(None)?;

        if let Some(sample) = samples.get(decode_sample_idx)
            && sample.is_unloaded()
        {
            return Err(Some(decode_sample_idx));
        }

        // It's very common that dts==pts in which case we're done!
        let Some(has_sample_highest_pts_so_far) =
            sample_statistics.has_sample_highest_pts_so_far.as_ref()
        else {
            debug_assert!(sample_statistics.dts_always_equal_pts);
            return Ok(decode_sample_idx);
        };
        debug_assert!(has_sample_highest_pts_so_far.len() == samples.num_elements());

        // Search backwards, starting at `decode_sample_idx`, looking for
        // the first sample where `sample.presentation_timestamp <= presentation_timestamp`.
        // I.e. the sample with the biggest PTS that is smaller or equal to the requested PTS.
        //
        // The tricky part is that we can't just take the first sample with a presentation timestamp that matches
        // since smaller presentation timestamps may still show up further back!
        let mut best_index = SampleIndex::MAX;
        let mut best_pts = Time::MIN;
        for sample_idx in (samples.min_index()..=decode_sample_idx).rev() {
            let Some(sample_pts) = samples[sample_idx].presentation_timestamp() else {
                return Err(Some(sample_idx));
            };

            if sample_pts == presentation_timestamp {
                // Clean hit. Take this one, no questions asked :)
                // (assuming that each PTS is unique!)
                return Ok(sample_idx);
            }

            if sample_pts < presentation_timestamp && sample_pts > best_pts {
                best_pts = sample_pts;
                best_index = sample_idx;
            }

            if best_pts != Time::MIN
                && has_sample_highest_pts_so_far[sample_idx - samples.min_index()]
            {
                // We won't see any bigger PTS values anymore, meaning we're as close as we can get to the requested PTS!
                return Ok(best_index);
            }
        }

        Err(None)
    }

    /// For a given presentation timestamp, return the index of the first sample
    /// whose presentation timestamp is lesser than or equal to the given timestamp.
    ///
    /// Remember that samples after (i.e. with higher index) may have a *lower* presentation time
    /// if the stream has sample reordering!
    ///
    /// ### Returns
    /// If we find a loaded sample or a clear with the best presentation timestamp, returns `Ok(sample_idx)`.
    /// If we run into some unloaded sample that should be decoded at this timestamp, returns
    /// `Err(Some(sample_idx))`. Otherwise, returns `Err(None)`.
    pub fn latest_sample_index_at_presentation_timestamp(
        &self,
        presentation_timestamp: Time,
    ) -> Result<SampleIndex, Option<SampleIndex>> {
        Self::latest_sample_index_at_presentation_timestamp_internal(
            &self.samples,
            &self.samples_statistics,
            presentation_timestamp,
        )
    }

    /// The index of the sample that has its bytes at the given source.
    ///
    /// Only samples presented at `presentation_timestamp` are considered.
    /// Samples sharing a presentation timestamp sit next to each other,
    /// so this walks back from the last of them.
    ///
    /// Returns `None` if we no longer have that sample around.
    pub fn sample_index_of_source(
        &self,
        presentation_timestamp: Time,
        source: VideoSource,
    ) -> Option<SampleIndex> {
        let last_idx = self
            .latest_sample_index_at_presentation_timestamp(presentation_timestamp)
            .ok()?;

        for sample_idx in (self.samples.min_index()..=last_idx).rev() {
            let sample = match &self.samples[sample_idx] {
                SampleMetadataState::Present(sample) => sample,
                SampleMetadataState::Clear { timestamp, .. } => {
                    if *timestamp != presentation_timestamp {
                        break;
                    }
                    continue;
                }
                SampleMetadataState::Unloaded { .. } => return None,
            };

            if sample.presentation_timestamp != presentation_timestamp {
                break;
            }
            if sample.source.is_same_sample(&source) {
                return Some(sample_idx);
            }
        }

        None
    }

    /// Returns the sample presenteed directly prior to the given sample.
    ///
    /// Remember that samples are ordered in decode timestamp order,
    /// and that sample presented immediately prior to the given sample may have a higher decode timestamp.
    /// Therefore, this may be a jump on sample index.
    ///
    /// Clears in between are skipped.
    pub fn previous_presented_sample(&self, sample: &SampleMetadata) -> Option<&SampleMetadata> {
        let mut pts = sample.presentation_timestamp;
        loop {
            let idx = Self::latest_sample_index_at_presentation_timestamp_internal(
                &self.samples,
                &self.samples_statistics,
                pts - Time::new(1),
            )
            .ok()?;
            match self.samples.get(idx) {
                Some(SampleMetadataState::Present(sample)) => return Some(sample),
                Some(SampleMetadataState::Clear { timestamp, .. }) => pts = *timestamp,
                None | Some(SampleMetadataState::Unloaded { .. }) => unreachable!(),
            }
        }
    }

    /// Returns the index of the keyframe for a specific sample.
    pub fn sample_keyframe_idx(&self, sample_idx: SampleIndex) -> Option<KeyframeIndex> {
        self.keyframe_indices
            .partition_point(|idx| *idx <= sample_idx)
            .checked_sub(1)
    }

    fn find_keyframe_index(
        &self,
        cmp_time: impl Fn(&SampleMetadata) -> bool,
    ) -> Option<KeyframeIndex> {
        self.keyframe_indices
            .partition_point(|sample_idx| {
                if let Some(sample) = self.samples[*sample_idx].sample() {
                    cmp_time(sample)
                } else {
                    debug_panic!("keyframe indices should always be valid");

                    false
                }
            })
            .checked_sub(1)
    }

    /// For a given decode (!) timestamp, return the index of the keyframe index containing the given timestamp.
    pub fn decode_time_keyframe_index(&self, decode_time: Time) -> Option<KeyframeIndex> {
        self.find_keyframe_index(|t| t.decode_timestamp <= decode_time)
    }

    /// For a given presentation timestamp, return the index of the keyframe index containing the given timestamp.
    pub fn presentation_time_keyframe_index(&self, pts: Time) -> Option<KeyframeIndex> {
        self.find_keyframe_index(|t| t.presentation_timestamp <= pts)
    }
}

/// The state of the current sample.
///
/// When the source is loaded, all of its samples are either `Present` or `Clear`.
#[derive(Debug, Clone, re_byte_size::SizeBytes)]
pub enum SampleMetadataState {
    /// Sample is present and contains video data.
    Present(SampleMetadata),

    /// Nothing is shown from `timestamp` until the next sample.
    ///
    /// A clear has no video data and is never a keyframe. Decoding continues across it.
    /// `source_id` is the primary id of the container the clear comes from.
    Clear { source_id: Tuid, timestamp: Time },

    /// The source for this sample hasn't arrived yet.
    ///
    /// `min_dts` is the minimum decode time of this unloaded sample.
    /// `source_id` is the primary id of the container this sample is expected
    /// to come from; the host can use it to keep that container alive.
    Unloaded { source_id: Tuid, min_dts: Time },
}

impl SampleMetadataState {
    pub fn sample(&self) -> Option<&SampleMetadata> {
        match self {
            Self::Present(sample_metadata) => Some(sample_metadata),
            Self::Clear { .. } | Self::Unloaded { .. } => None,
        }
    }

    pub fn sample_mut(&mut self) -> Option<&mut SampleMetadata> {
        match self {
            Self::Present(sample_metadata) => Some(sample_metadata),
            Self::Clear { .. } | Self::Unloaded { .. } => None,
        }
    }

    /// The presentation timestamp of a present sample or a clear.
    ///
    /// `None` for unloaded samples.
    pub fn presentation_timestamp(&self) -> Option<Time> {
        match self {
            Self::Present(sample) => Some(sample.presentation_timestamp),
            Self::Clear { timestamp, .. } => Some(*timestamp),
            Self::Unloaded { .. } => None,
        }
    }

    pub fn is_clear(&self) -> bool {
        matches!(self, Self::Clear { .. })
    }

    /// The full [`VideoSource`] descriptor for this sample.
    ///
    /// For unloaded samples we don't yet know the sample id so it's lifted to an
    /// `Id { sample_id: None }` form.
    pub fn source(&self) -> VideoSource {
        match self {
            Self::Present(sample) => sample.source,
            Self::Clear { source_id, .. } | Self::Unloaded { source_id, .. } => VideoSource::Id {
                container_id: *source_id,
                sample_id: None,
            },
        }
    }

    /// The primary id of the sample's source, if any.
    ///
    /// For unloaded samples this is the container id we expect the sample to
    /// come from. For loaded samples it's whichever id is stored in
    /// [`VideoSource::Id`]; `Span` sources don't have one (the host already
    /// knows which buffer they refer to).
    pub fn source_primary_id(&self) -> Option<Tuid> {
        match self {
            Self::Present(sample) => sample.source.primary_id(),
            Self::Clear { source_id, .. } | Self::Unloaded { source_id, .. } => Some(*source_id),
        }
    }

    /// A [`VideoSource`] to pass to `get_video_chunk` purely to let the host
    /// mark this sample's container as still in use, without asking for any
    /// actual bytes.
    ///
    /// Returns `None` for [`VideoSource::Span`] sources, which have no
    /// container the host could unload, and for clears, which need no data.
    pub fn source_to_mark_in_use(&self) -> Option<VideoSource> {
        if self.is_clear() {
            return None;
        }

        self.source_primary_id()
            .map(|container_id| VideoSource::Id {
                container_id,
                sample_id: None,
            })
    }

    /// Reassign the primary id of this sample's source (e.g. after the host
    /// renames or relocates the container). The sample id is preserved.
    /// No-op for `Span` sources, which don't have a primary id.
    pub fn set_source_primary_id(&mut self, new_id: Tuid) {
        match self {
            Self::Present(sample) => match &mut sample.source {
                VideoSource::Span(_) => {}
                VideoSource::Id { container_id, .. } => *container_id = new_id,
            },
            Self::Clear { source_id, .. } | Self::Unloaded { source_id, .. } => {
                *source_id = new_id;
            }
        }
    }

    /// Get the samples decode timestamp.
    ///
    /// In the case of this being an unloaded sample, the timestamp
    /// is a conservative guess. If the sample has never been loaded
    /// all samples from a data source are located at the start of
    /// said data source. If it has been loaded we retain the dts from
    /// the actual loaded sample and assume next time this sample is
    /// loaded it will have the same dts.
    pub fn decode_timestamp(&self) -> Time {
        match self {
            Self::Present(sample) => sample.decode_timestamp,
            Self::Clear { timestamp, .. } => *timestamp,
            Self::Unloaded { min_dts, .. } => *min_dts,
        }
    }

    pub fn unload(&mut self, new_primary_id: Option<Tuid>) {
        match self {
            Self::Present(sample) => {
                let dts = sample.decode_timestamp;
                // Use whatever the caller provided, or the present sample's primary
                // id if it has one. `Span` sources don't, so we fall back to
                // `Tuid::ZERO` — those samples don't really have a meaningful
                // unloaded form anyway.
                let id = new_primary_id
                    .or_else(|| sample.source.primary_id())
                    .unwrap_or(Tuid::ZERO);

                *self = Self::Unloaded {
                    source_id: id,
                    min_dts: dts,
                }
            }
            Self::Clear {
                source_id,
                timestamp,
            } => {
                *self = Self::Unloaded {
                    source_id: new_primary_id.unwrap_or(*source_id),
                    min_dts: *timestamp,
                }
            }
            Self::Unloaded {
                source_id,
                min_dts: _,
            } => {
                if let Some(new_id) = new_primary_id {
                    *source_id = new_id;
                }
            }
        }
    }

    pub fn is_loaded(&self) -> bool {
        match self {
            Self::Present(_) | Self::Clear { .. } => true,
            Self::Unloaded { .. } => false,
        }
    }

    pub fn is_unloaded(&self) -> bool {
        !self.is_loaded()
    }
}

/// A single sample in a video.
///
/// This is equivalent to MP4's definition of a single sample.
/// Note that in MP4, each sample is forms a single access unit,
/// see 3.1.1 [ISO_IEC_14496-14](https://ossrs.io/lts/zh-cn/assets/files/ISO_IEC_14496-14-MP4-2003-9a3eb04879ded495406399602ff2e587.pdf):
/// > 3.1.1 Elementary Stream Data
/// > To maintain the goals of streaming protocol independence, the media data is stored in its most ‘natural’ format,
/// > and not fragmented. This enables easy local manipulation of the media data. Therefore media-data is stored
/// > as access units, a range of contiguous bytes for each access unit (a single access unit is the definition of a
/// > ‘sample’ for an MPEG-4 media stream).
///
/// Access units in H.264/H.265 are always yielding a single frame upon decoding,
/// see <https://en.wikipedia.org/wiki/Network_Abstraction_Layer#Access_Units/>:
/// > A set of NAL units in a specified form is referred to as an access unit.
/// > The decoding of each access unit results in one decoded picture.
/// > Where a video sample's bytes live.
///
/// The interpretation is up to the caller of [`SampleMetadata::get`]: `re_video`
/// itself only forwards the value to the user-supplied fetch callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub enum VideoSource {
    /// The bytes occupy this byte range within a single source buffer the user
    /// already knows about. Used for e.g. mp4 assets.
    Span(#[size_bytes(ignore)] /* pod without size bytes impl */ Span<u64>),

    /// An identifier pair the host resolves to the sample's bytes.
    ///
    /// `container_id` identifies a container (e.g. a Rerun chunk for video streams),
    /// `sample_id` selects the sample within. `sample_id == None` can be used if
    /// the specific sample within the container is not known, for example
    /// when the sample is unloaded.
    ///
    /// `sample_id` is used to uniquely identify a sample across a whole video.
    Id {
        container_id: Tuid,
        sample_id: Option<Tuid>,
    },
}

impl VideoSource {
    /// Identify a specific item within a container.
    #[inline]
    pub fn id(container_id: Tuid, sample_id: Tuid) -> Self {
        Self::Id {
            container_id,
            sample_id: Some(sample_id),
        }
    }

    /// Do both sources point at the same sample?
    #[inline]
    pub fn is_same_sample(&self, other: &Self) -> bool {
        match (self, other) {
            // The container id is reassigned when compactions happen,
            // so use `sample_id` to uniquely identify the sample.
            (
                Self::Id {
                    sample_id: Some(a), ..
                },
                Self::Id {
                    sample_id: Some(b), ..
                },
            ) => a == b,
            _ => self == other,
        }
    }

    /// Returns the same source with the per-sample selector cleared.
    ///
    /// Useful when calling the player's `get_video_chunk` callback purely to
    /// mark a container as still in-use, without asking for any specific sample.
    ///
    /// `Span` sources are returned unchanged.
    #[inline]
    pub fn only_source(self) -> Self {
        match self {
            Self::Span(_) => self,
            Self::Id { container_id, .. } => Self::Id {
                container_id,
                sample_id: None,
            },
        }
    }

    /// The primary id of this source, if any.
    ///
    /// `Span`-style sources have no primary id (the host already knows which
    /// buffer they refer to).
    #[inline]
    pub fn primary_id(&self) -> Option<Tuid> {
        match self {
            Self::Span(_) => None,
            Self::Id { container_id, .. } => Some(*container_id),
        }
    }
}

#[derive(Debug, Clone, re_byte_size::SizeBytes)]
pub struct SampleMetadata {
    /// Is this the start of a new (closed) group of pictures?
    ///
    /// What this means in detail is dependent on the codec but they are generally
    /// at least I(DR)-frames and often have additional metadata such that
    /// a decoder can restart at this frame.
    pub is_sync: bool,

    /// Which frame does this sample belong to?
    ///
    /// This is on the assumption that each sample produces a single frame,
    /// which is true for MP4.
    ///
    /// This is the index of samples ordered by [`Self::presentation_timestamp`].
    ///
    /// Do **not** ever use this for indexing into the array of samples.
    pub frame_nr: FrameNumber,

    /// Time at which this sample appears in the decoded bitstream, in time units.
    ///
    /// Samples should be decoded in this order.
    ///
    /// `decode_timestamp <= presentation_timestamp`
    pub decode_timestamp: Time,

    /// Time at which this sample appears in the frame stream, in time units.
    ///
    /// The frame should be shown at this time.
    ///
    /// `decode_timestamp <= presentation_timestamp`
    pub presentation_timestamp: Time,

    /// Duration of the sample.
    ///
    /// Typically the time difference in presentation timestamp to the next sample.
    /// May be unknown if this is the last sample in an ongoing video stream.
    pub duration: Option<Time>,

    /// Where to fetch the sample's bytes from.
    ///
    /// The player's `get_video_chunk` callback receives this value and is
    /// expected to return a slice containing exactly the sample's bytes.
    pub source: VideoSource,
}

impl SampleMetadata {
    /// Read the sample from the video data.
    ///
    /// For video assets, `data` _must_ be a reference to the original asset
    /// from which the [`VideoDataDescription`] was loaded.
    /// For video streams, `data` refers to the currently available data
    /// which is described by the [`VideoDataDescription`].
    ///
    /// Returns `None` if the sample is out of bounds, which can only happen
    /// if `data` is not the original video data.
    pub fn get(&self, video_source: &dyn GetVideoSource, sample_idx: SampleIndex) -> Option<Chunk> {
        let Self {
            is_sync,
            frame_nr,
            decode_timestamp,
            presentation_timestamp,
            duration,
            source,
        } = *self;

        let bytes = video_source.get_video_chunk(source);

        if bytes.is_empty() {
            return None;
        }

        Some(Chunk {
            data: bytes.to_vec(),
            sample_idx,
            frame_nr,
            decode_timestamp,
            presentation_timestamp,
            duration,
            is_sync,
            source,
        })
    }
}

/// Errors that can occur when loading a video.
// Close enough.
#[derive(thiserror::Error, Debug, re_byte_size::SizeBytes)]
pub enum VideoLoadError {
    #[error("The video file is empty (zero bytes)")]
    ZeroBytes,

    #[error("MP4 error: {0}")]
    ParseMp4(
        #[from]
        #[size_bytes(ignore)]
        re_mp4::Error,
    ),

    #[error("I/O error: {0}")]
    Io(
        #[from]
        #[size_bytes(ignore)]
        std::io::Error,
    ),

    #[error("Video file has no video tracks")]
    NoVideoTrack,

    #[error("Video file track config is invalid")]
    InvalidConfigFormat,

    #[error("Video file has invalid sample entries")]
    InvalidSamples,

    /// Not even the first sample of the video track fits within the file.
    #[error(
        "Video file is truncated or corrupt: the first sample is {sample_size} bytes at offset {sample_offset}, but the file is only {file_size} bytes"
    )]
    SampleOutOfBounds {
        sample_offset: u64,
        sample_size: u64,
        file_size: u64,
    },

    #[error(
        "Video file has no timescale, which is required to determine frame timestamps in time units"
    )]
    NoTimescale,

    #[error("The media type of the blob is not a video: {provided_or_detected_media_type}")]
    MimeTypeIsNotAVideo {
        #[size_bytes(ignore)]
        provided_or_detected_media_type: MediaType,
    },

    #[error("MIME type '{provided_or_detected_media_type}' is not supported for videos")]
    UnsupportedMimeType {
        #[size_bytes(ignore)]
        provided_or_detected_media_type: MediaType,
    },

    /// Not used in `re_video` itself, but useful for media type detection ahead of calling [`VideoDataDescription::load_from_bytes`].
    #[error("Could not detect MIME type from the video contents")]
    UnrecognizedMimeType,

    // `FourCC`'s debug impl doesn't quote the result
    #[error("Video track uses unsupported codec \"{0}\"")] // NOLINT
    UnsupportedCodec(#[size_bytes(ignore)] re_mp4::FourCC),

    #[error("Unable to determine codec string from the video contents")]
    UnableToDetermineCodecString,

    #[error("Failed to parse H.264 SPS from mp4: {0:?}")]
    SpsParsingError(#[size_bytes(ignore)] h264_reader::nal::sps::SpsError),

    #[error("Failed to parse H.265 SPS from mp4: {0}")]
    H265SpsParsingError(#[size_bytes(ignore)] String),
}

impl std::fmt::Debug for VideoDataDescription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            codec,
            encoding_details,
            timescale,
            delivery_method,
            keyframe_indices,
            samples,
            samples_statistics,
            mp4_tracks,
        } = self;
        f.debug_struct("Video")
            .field("codec", codec)
            .field("encoding_details", encoding_details)
            .field("timescale", timescale)
            .field("delivery_method", delivery_method)
            .field("keyframe_indices", keyframe_indices)
            .field("samples", &samples.iter_indexed().collect::<Vec<_>>())
            .field("samples_statistics", samples_statistics)
            .field("mp4_tracks", mp4_tracks)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{nalu::ANNEXB_NAL_START_CODE, player::VideoSliceSource};

    #[test]
    fn test_latest_sample_index_at_presentation_timestamp() {
        // This is a snippet of real world data!
        let pts = [
            0, 1024, 512, 256, 768, 2048, 1536, 1280, 1792, 3072, 2560, 2304, 2816, 4096, 3584,
            3328, 3840, 4864, 4352, 4608, 5888, 5376, 5120, 5632, 6912, 6400, 6144, 6656, 7936,
            7424, 7168, 7680, 8960, 8448, 8192, 8704, 9984, 9472, 9216, 9728, 11008, 10496, 10240,
            10752, 12032, 11520, 11264, 11776, 13056, 12544,
        ];
        let dts = [
            -512, -256, 0, 256, 512, 768, 1024, 1280, 1536, 1792, 2048, 2304, 2560, 2816, 3072,
            3328, 3584, 3840, 4096, 4352, 4608, 4864, 5120, 5376, 5632, 5888, 6144, 6400, 6656,
            6912, 7168, 7424, 7680, 7936, 8192, 8448, 8704, 8960, 9216, 9472, 9728, 9984, 10240,
            10496, 10752, 11008, 11264, 11520, 11776, 12032,
        ];

        // Checking our basic assumptions about this data:
        assert_eq!(pts.len(), dts.len());
        assert!(std::iter::zip(&pts, &dts).all(|(pts, dts)| dts <= pts));

        // Create fake samples from this.
        let mut samples = std::iter::zip(pts, dts)
            .map(|(pts, dts)| {
                SampleMetadataState::Present(SampleMetadata {
                    is_sync: true,
                    frame_nr: 0, // unused
                    decode_timestamp: Time(dts),
                    presentation_timestamp: Time(pts),
                    duration: Some(Time(1)),
                    source: VideoSource::Span(Default::default()),
                })
            })
            .collect::<StableIndexDeque<_>>();

        let sample_statistics = SamplesStatistics::new(&samples);
        assert!(!sample_statistics.dts_always_equal_pts);

        // Test queries on the samples.
        let query_pts = |pts| {
            VideoDataDescription::latest_sample_index_at_presentation_timestamp_internal(
                &samples,
                &sample_statistics,
                pts,
            )
        };

        // Check that query for all exact positions works as expected using brute force search as the reference.
        for (idx, sample) in samples.iter_indexed() {
            assert_eq!(
                Ok(idx),
                query_pts(sample.sample().unwrap().presentation_timestamp)
            );
        }

        // Check that for slightly offsetted positions the query is still correct.
        // This works because for this dataset we know the minimum presentation timesetampe distance is always 256.
        for (idx, sample) in samples.iter_indexed() {
            assert_eq!(
                Ok(idx),
                query_pts(sample.sample().unwrap().presentation_timestamp + Time(1))
            );
            assert_eq!(
                Ok(idx),
                query_pts(sample.sample().unwrap().presentation_timestamp + Time(255))
            );
        }

        // A few hardcoded cases - both for illustrative purposes and to make sure the generic tests above are correct.

        // Querying before the first sample.
        assert_eq!(Err(None), query_pts(Time(-1)));
        assert_eq!(Err(None), query_pts(Time(-123)));

        // Querying for the first sample
        assert_eq!(Ok(0), query_pts(Time(0)));
        assert_eq!(Ok(0), query_pts(Time(1)));
        assert_eq!(Ok(0), query_pts(Time(88)));
        assert_eq!(Ok(0), query_pts(Time(255)));

        // The next sample is a jump in index!
        assert_eq!(Ok(3), query_pts(Time(256)));
        assert_eq!(Ok(3), query_pts(Time(257)));
        assert_eq!(Ok(3), query_pts(Time(400)));
        assert_eq!(Ok(3), query_pts(Time(511)));

        // And the one after that should jump back again.
        assert_eq!(Ok(2), query_pts(Time(512)));
        assert_eq!(Ok(2), query_pts(Time(513)));
        assert_eq!(Ok(2), query_pts(Time(600)));
        assert_eq!(Ok(2), query_pts(Time(767)));

        // And another one!
        assert_eq!(Ok(4), query_pts(Time(768)));
        assert_eq!(Ok(4), query_pts(Time(1023)));

        // Test way outside of the range.
        // (this is not the last element in the list since that one doesn't have the highest PTS)
        assert_eq!(Ok(48), query_pts(Time(123123123123123123)));

        // Unload sample 4 (dts=512). Querying for a PTS where the decode
        // lookup lands directly on the unloaded sample returns Err(Some).
        samples[4].unload(None);
        let sample_statistics = SamplesStatistics::new(&samples);
        let query_pts_unloaded = |pts| {
            VideoDataDescription::latest_sample_index_at_presentation_timestamp_internal(
                &samples,
                &sample_statistics,
                pts,
            )
        };
        assert_eq!(Err(Some(4)), query_pts_unloaded(Time(768)));

        // Queries that don't touch the unloaded sample still work.
        assert_eq!(Ok(0), query_pts_unloaded(Time(0)));
        assert_eq!(Ok(3), query_pts_unloaded(Time(256)));
    }

    /// Helper function to check if data contains Annex B start codes
    fn has_annexb_start_codes(data: &[u8]) -> bool {
        data.windows(4).any(|w| w == ANNEXB_NAL_START_CODE)
    }

    fn workspace_dir() -> std::path::PathBuf {
        std::env::var_os("CARGO_MANIFEST_DIR")
            .map_or_else(
                || std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                std::path::PathBuf::from,
            )
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf()
    }

    fn video_test_file_mp4(codec: &VideoCodec, need_dts_equal_pts: bool) -> std::path::PathBuf {
        let workspace_dir = workspace_dir();

        let codec_str = match codec {
            VideoCodec::H264 => "h264",
            VideoCodec::H265 => "h265",
            VideoCodec::AV1 => "av1",
            VideoCodec::VP8 => "vp8",
            VideoCodec::VP9 => "vp9",
            VideoCodec::ImageSequence(_) => panic!("mp4 won't be an image sequence"),
        };

        if need_dts_equal_pts && (*codec == VideoCodec::H264 || *codec == VideoCodec::H265) {
            // Only H264 and H265 have DTS != PTS when b-frames are present.
            workspace_dir.join(format!(
                "tests/assets/video/Big_Buck_Bunny_1080_1s_{codec_str}_nobframes.mp4",
            ))
        } else {
            workspace_dir.join(format!(
                "tests/assets/video/Big_Buck_Bunny_1080_1s_{codec_str}.mp4",
            ))
        }
    }

    /// Helper function to test video sampling for a specific codec
    fn test_video_codec_sampling(codec: &VideoCodec, need_dts_equal_pts: bool) {
        let video_path = video_test_file_mp4(codec, need_dts_equal_pts);
        let data = std::fs::read(&video_path).unwrap();
        let video_data = VideoDataDescription::load_from_bytes(
            &data,
            &MediaType::MP4,
            &format!("test_{codec:?}_video_sampling"),
        )
        .unwrap();

        let mut idr_count = 0;
        let mut non_idr_count = 0;

        for (sample_idx, sample) in video_data.samples.iter_indexed() {
            let chunk = sample
                .sample()
                .unwrap()
                .get(&VideoSliceSource(&data), sample_idx)
                .unwrap();
            let converted = video_data.sample_data_in_stream_format(&chunk).unwrap();

            if chunk.is_sync {
                idr_count += 1;

                // IDR frame should have SPS/PPS (only for H.264)
                if *codec == VideoCodec::H264 {
                    let has_sps = converted
                        .windows(5)
                        .any(|w| w[0..4] == *ANNEXB_NAL_START_CODE && (w[4] & 0x1F) == 7);
                    assert!(has_sps, "IDR frame at index {sample_idx} should have SPS");
                }
            } else {
                non_idr_count += 1;
            }

            // All frames should have Annex B start codes (only for H.264/H.265)
            if *codec == VideoCodec::H264 || *codec == VideoCodec::H265 {
                assert!(
                    has_annexb_start_codes(&converted),
                    "Frame at index {sample_idx} should have Annex B start codes",
                );
            }
        }

        assert!(idr_count > 0, "Should have at least one IDR frame");
        assert!(non_idr_count > 0, "Should have at least one non-IDR frame");
    }

    #[test]
    fn test_full_video_sampling_all_codecs() {
        for codec in [
            VideoCodec::H264,
            VideoCodec::H265,
            VideoCodec::AV1,
            VideoCodec::VP8,
            VideoCodec::VP9,
        ] {
            test_video_codec_sampling(&codec, false);
        }
    }

    #[test]
    fn test_unsupported_codec_reports_codec_not_missing_track() {
        // A video file whose track uses a codec we don't support, such as MPEG-4 Part 2,
        // should report the unsupported codec rather than claim the file has no video track.
        let data =
            std::fs::read(workspace_dir().join("tests/assets/video/mpeg4_part2.mp4")).unwrap();

        match VideoDataDescription::load_from_bytes(&data, &MediaType::MP4, "mpeg4_part2") {
            Err(VideoLoadError::UnsupportedCodec(fourcc)) => {
                assert_eq!(fourcc, re_mp4::FourCC::from(*b"mp4v"));
            }
            Err(other) => panic!("expected UnsupportedCodec, got {other:?}"),
            Ok(_) => panic!("expected loading MPEG-4 Part 2 to fail"),
        }
    }

    /// Appends zero bytes to the first SPS of the `avcC` box, growing every box around it.
    ///
    /// Sample offsets are only left intact if `moov` comes after `mdat`.
    fn pad_avcc_sps(mp4: &[u8], num_zeros: usize) -> Vec<u8> {
        let mut padded = mp4.to_vec();
        let mut grow = |offset: usize, num_bytes: usize| {
            let field = &mut padded[offset..offset + num_bytes];
            let value = field
                .iter()
                .fold(0, |value, &byte| (value << 8) | byte as usize);
            let value = (value + num_zeros).to_be_bytes();
            field.copy_from_slice(&value[value.len() - num_bytes..]);
        };

        let mut offset = 0;
        loop {
            let size = u32::from_be_bytes(mp4[offset..offset + 4].try_into().unwrap()) as usize;
            let children_offset = match &mp4[offset + 4..offset + 8] {
                b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => 8,
                b"stsd" => 16,
                b"avc1" => 86,
                b"avcC" => break,
                _ => {
                    offset += size;
                    continue;
                }
            };
            grow(offset, 4);
            offset += children_offset;
        }

        grow(offset, 4);
        let sps_len_offset = offset + 14;
        let sps_len = u16::from_be_bytes([mp4[sps_len_offset], mp4[sps_len_offset + 1]]) as usize;
        grow(sps_len_offset, 2);

        let sps_end = sps_len_offset + 2 + sps_len;
        padded.splice(sps_end..sps_end, std::iter::repeat_n(0x00, num_zeros));
        padded
    }

    fn avcc_sps(details: &VideoEncodingDetails) -> &[u8] {
        match &details.stsd.as_ref().unwrap().contents {
            re_mp4::StsdBoxContent::Avc1(avc1) => &avc1.avcc.sequence_parameter_sets[0].bytes,
            _ => panic!("expected an `avc1` sample entry"),
        }
    }

    #[test]
    fn test_load_mp4_with_zero_padded_avcc_sps() {
        let mp4 = std::fs::read(video_test_file_mp4(&VideoCodec::H264, false)).unwrap();

        let original = VideoDataDescription::load_mp4(&mp4, "original").unwrap();
        let original_details = original.encoding_details.unwrap();

        for num_zeros in 1..=4 {
            let padded = VideoDataDescription::load_mp4(&pad_avcc_sps(&mp4, num_zeros), "padded")
                .unwrap_or_else(|err| panic!("{num_zeros} trailing zero bytes: {err}"));
            let padded_details = padded.encoding_details.unwrap();

            let mut expected_sps = avcc_sps(&original_details).to_vec();
            expected_sps.resize(expected_sps.len() + num_zeros, 0x00);
            assert_eq!(avcc_sps(&padded_details), expected_sps);

            assert_eq!(
                VideoEncodingDetails {
                    stsd: None,
                    ..padded_details
                },
                VideoEncodingDetails {
                    stsd: None,
                    ..original_details.clone()
                }
            );
            assert_eq!(
                padded.samples.num_elements(),
                original.samples.num_elements()
            );
        }
    }

    /// Overwrites the size of one sample in the first `stsz` box.
    fn set_sample_size(mp4: &mut [u8], sample_idx: usize, size: u32) {
        let stsz = mp4.windows(4).position(|w| w == b"stsz").unwrap();
        // Box type, version & flags, uniform sample size, sample count, then the per-sample sizes.
        assert_eq!(
            mp4[stsz + 8..stsz + 12],
            [0; 4],
            "fixture must use per-sample sizes"
        );
        let entry = stsz + 16 + 4 * sample_idx;
        mp4[entry..entry + 4].copy_from_slice(&size.to_be_bytes());
    }

    fn fixture(codec: &str) -> Vec<u8> {
        let path = format!("tests/assets/video/Big_Buck_Bunny_1080_1s_{codec}.mp4");
        std::fs::read(workspace_dir().join(path)).unwrap()
    }

    fn assert_all_samples_readable(video: &VideoDataDescription, data: &[u8]) {
        for (sample_idx, sample) in video.samples.iter_indexed() {
            let sample = sample.sample().unwrap();
            assert!(
                sample.get(&VideoSliceSource(data), sample_idx).is_some(),
                "sample {sample_idx} is not readable"
            );
        }
    }

    /// The end of the byte span of the given sample.
    fn sample_end(video: &VideoDataDescription, sample_idx: SampleIndex) -> usize {
        match video.samples[sample_idx].sample().unwrap().source {
            VideoSource::Span(span) => span.range_usize().end,
            VideoSource::Id { .. } => panic!("mp4 samples are spans"),
        }
    }

    #[test]
    fn test_truncated_file_keeps_leading_samples() {
        // The VP8 fixture has its `moov` box up front, so cutting the file only loses samples.
        let full = fixture("vp8");
        let full_video =
            VideoDataDescription::load_from_bytes(&full, &MediaType::MP4, "vp8").unwrap();
        let full_duration = full_video.duration().unwrap();

        // Cut one byte short of the end of sample 20.
        let truncated = &full[..sample_end(&full_video, 20) - 1];
        let video =
            VideoDataDescription::load_from_bytes(truncated, &MediaType::MP4, "vp8").unwrap();

        assert_eq!(video.samples.num_elements(), 20);
        assert!(
            video.duration().unwrap() < full_duration,
            "the duration must not cover the dropped samples"
        );
        assert_all_samples_readable(&video, truncated);
    }

    #[test]
    fn test_truncated_keyframe_is_not_listed_as_keyframe() {
        let full =
            std::fs::read(workspace_dir().join("tests/assets/video/Sintel_1080_10s_av1.mp4"))
                .unwrap();
        let full_video =
            VideoDataDescription::load_from_bytes(&full, &MediaType::MP4, "av1").unwrap();
        let second_keyframe = full_video.keyframe_indices[1];

        let truncated = &full[..sample_end(&full_video, second_keyframe) - 1];
        let video =
            VideoDataDescription::load_from_bytes(truncated, &MediaType::MP4, "av1").unwrap();

        assert_eq!(video.samples.num_elements(), second_keyframe);
        assert_eq!(video.keyframe_indices, vec![full_video.keyframe_indices[0]]);
        video.sanity_check().unwrap();
    }

    #[test]
    fn test_truncated_trailing_box_is_ignored() {
        let full = fixture("h264");
        let num_samples = VideoDataDescription::load_from_bytes(&full, &MediaType::MP4, "h264")
            .unwrap()
            .samples
            .num_elements();

        // A `moof` box that declares 112 bytes, cut off at various lengths.
        let mut moof = 112_u32.to_be_bytes().to_vec();
        moof.extend_from_slice(b"moof");
        moof.resize(111, 0);

        for cut in [1, 7, 8, 60, 111] {
            let mut data = full.clone();
            data.extend_from_slice(&moof[..cut]);

            let video =
                VideoDataDescription::load_from_bytes(&data, &MediaType::MP4, "h264").unwrap();

            assert_eq!(video.samples.num_elements(), num_samples, "cut at {cut}");
        }
    }

    #[test]
    fn test_sample_past_end_of_file_drops_the_tail() {
        // VP9 reads samples while loading, the others only when sampled later.
        for codec in ["vp9", "h264"] {
            let mut data = fixture(codec);
            set_sample_size(&mut data, 10, u32::MAX);

            let video =
                VideoDataDescription::load_from_bytes(&data, &MediaType::MP4, codec).unwrap();

            assert_eq!(video.samples.num_elements(), 10, "{codec}");
            assert_all_samples_readable(&video, &data);
        }
    }

    #[test]
    fn test_first_sample_past_end_of_file_is_rejected() {
        for codec in ["vp9", "h264"] {
            let mut data = fixture(codec);
            set_sample_size(&mut data, 0, u32::MAX);

            match VideoDataDescription::load_from_bytes(&data, &MediaType::MP4, codec) {
                Err(VideoLoadError::SampleOutOfBounds { file_size, .. }) => {
                    assert_eq!(file_size, data.len() as u64);
                }
                Err(other) => panic!("expected SampleOutOfBounds, got {other:?}"),
                Ok(_) => panic!("expected loading {codec} with an oversized sample to fail"),
            }
        }
    }

    fn sample(dts: i64, is_sync: bool) -> SampleMetadataState {
        SampleMetadataState::Present(SampleMetadata {
            is_sync,
            frame_nr: 0,
            decode_timestamp: Time(dts),
            presentation_timestamp: Time(dts),
            duration: Some(Time(1)),
            source: VideoSource::Span(Default::default()),
        })
    }

    fn unloaded(dts: i64) -> SampleMetadataState {
        SampleMetadataState::Unloaded {
            source_id: Tuid::new(),
            min_dts: Time(dts),
        }
    }

    #[test]
    fn test_stream_duration_with_one_present_sample() {
        let mut last = sample(5, true);
        if let Some(meta) = last.sample_mut() {
            meta.duration = None;
        }
        let samples: StableIndexDeque<_> = [unloaded(0), last].into_iter().collect();
        let video = VideoDataDescription {
            codec: VideoCodec::H264,
            encoding_details: None,
            timescale: Some(Timescale::new(30)),
            delivery_method: VideoDeliveryMethod::new_stream(),
            keyframe_indices: vec![1],
            samples_statistics: SamplesStatistics::new(&samples),
            samples,
            mp4_tracks: Default::default(),
        };

        assert_eq!(video.duration(), Some(std::time::Duration::ZERO));
    }

    #[test]
    fn test_gop_sizes_empty() {
        let samples = StableIndexDeque::new();
        let stats = SamplesStatistics::new(&samples);
        assert_eq!(stats.gop_sizes, GopSizes::NO_SAMPLES);
    }

    /// Uniform GOPs: [K _ _ _ K _ _ _]
    #[test]
    fn test_gop_sizes_uniform() {
        let samples: StableIndexDeque<_> = [
            sample(0, true),
            sample(1, false),
            sample(2, false),
            sample(3, false),
            sample(4, true),
            sample(5, false),
            sample(6, false),
            sample(7, false),
        ]
        .into_iter()
        .collect();

        let stats = SamplesStatistics::new(&samples);
        assert_eq!(stats.gop_sizes.smallest, 4);
        assert_eq!(stats.gop_sizes.largest, 4);
    }

    /// Varying GOPs: [K _ K _ _ K _ _ _]
    #[test]
    fn test_gop_sizes_varying() {
        let samples: StableIndexDeque<_> = [
            sample(0, true),
            sample(1, false),
            sample(2, true),
            sample(3, false),
            sample(4, false),
            sample(5, true),
            sample(6, false),
            sample(7, false),
            sample(8, false),
        ]
        .into_iter()
        .collect();

        let stats = SamplesStatistics::new(&samples);
        assert_eq!(stats.gop_sizes.smallest, 2);
        assert_eq!(stats.gop_sizes.largest, 3);
    }

    /// An unloaded sample terminates the current GOP: [K _ _ U K _ _]
    #[test]
    fn test_gop_sizes_with_unloaded() {
        let samples: StableIndexDeque<_> = [
            sample(0, true),
            sample(1, false),
            sample(2, false),
            unloaded(3),
            sample(4, true),
            sample(5, false),
            sample(6, false),
        ]
        .into_iter()
        .collect();

        let stats = SamplesStatistics::new(&samples);
        assert_eq!(stats.gop_sizes.smallest, 3);
        assert_eq!(stats.gop_sizes.largest, 3);
    }

    /// A single GOP that is never closed by another keyframe produces no size info.
    #[test]
    fn test_gop_sizes_single_keyframe() {
        let samples: StableIndexDeque<_> = [sample(0, true), sample(1, false), sample(2, false)]
            .into_iter()
            .collect();

        let stats = SamplesStatistics::new(&samples);
        assert_eq!(stats.gop_sizes, GopSizes::NO_SAMPLES);
    }
}
