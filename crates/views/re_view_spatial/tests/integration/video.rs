#![expect(clippy::unwrap_used)] // It's a test!

use re_chunk_store::RowId;
use re_log_types::TimePoint;
use re_sdk_types::archetypes::{
    AssetVideo, TextLog, Transform3D, VideoFrameReference, VideoStream,
};
use re_sdk_types::components::{self, MediaType, VideoTimestamp};
use re_sdk_types::encodings;
use re_test_context::TestContext;
use re_test_context::external::egui_kittest::SnapshotOptions;
use re_test_viewport::TestContextExt as _;
use re_video::player::VideoSliceSource;
use re_video::{VideoCodec, VideoDataDescription};
use re_viewer_context::{TimeControlCommand, ViewClass as _};
use re_viewport_blueprint::{ViewBlueprint, ViewProperty};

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

fn pixi_ffmpeg_path() -> std::path::PathBuf {
    workspace_dir().join(format!(
        ".pixi/envs/default/Library/bin/ffmpeg{}",
        std::env::consts::EXE_SUFFIX
    ))
}

fn video_test_file_mp4(codec: &VideoCodec, need_dts_equal_pts: bool) -> std::path::PathBuf {
    let codec_str = match codec {
        VideoCodec::H264 => "h264",
        VideoCodec::H265 => "h265",
        VideoCodec::AV1 => "av1",
        VideoCodec::VP8 => "vp8",
        VideoCodec::VP9 => "vp9",
        VideoCodec::ImageSequence(_) => panic!("mp4 can't be an image sequence"),
    };

    if need_dts_equal_pts && (*codec == VideoCodec::H264 || *codec == VideoCodec::H265) {
        // Only H264 and H265 have DTS != PTS when b-frames are present.
        workspace_dir().join(format!(
            "tests/assets/video/Big_Buck_Bunny_1080_1s_{codec_str}_nobframes.mp4",
        ))
    } else {
        workspace_dir().join(format!(
            "tests/assets/video/Big_Buck_Bunny_1080_1s_{codec_str}.mp4",
        ))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoTestSeekLocation {
    BeforeStart,
    Start,
    NotOnFrameboundary,
    BeyondEnd,
}

impl VideoTestSeekLocation {
    const ALL: [Self; 4] = [
        Self::BeforeStart,
        Self::Start,
        Self::NotOnFrameboundary,
        Self::BeyondEnd,
    ];

    fn get_time_ns(&self, frame_timestamps_nanos: &[i64]) -> i64 {
        match self {
            Self::BeforeStart => frame_timestamps_nanos[0] - 1_000,
            Self::Start => frame_timestamps_nanos[0],
            Self::NotOnFrameboundary => {
                // Videos with large GOPs cause a lot of decoding work on seek.
                // For software decoders this can take longer than we can bear in our debug test builds.
                // Therefore, pick a timestamp very close to the start of the video!
                frame_timestamps_nanos[4] + 10
            }
            Self::BeyondEnd => frame_timestamps_nanos.last().unwrap() + 1_000,
        }
    }

    fn get_label(&self) -> &'static str {
        match self {
            Self::BeforeStart => "before_start",
            Self::Start => "start",
            Self::NotOnFrameboundary => "not_on_frame_boundary",
            Self::BeyondEnd => "beyond_end",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoType {
    AssetVideo,
    VideoStream,
    VideoStreamFrameReference,

    /// A video stream with cleared fields between two frames.
    VideoStreamWithClear,
}

impl std::fmt::Display for VideoType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AssetVideo => write!(f, "asset"),
            Self::VideoStream => write!(f, "stream"),
            Self::VideoStreamFrameReference => write!(f, "stream_reference"),
            Self::VideoStreamWithClear => write!(f, "stream_with_clear"),
        }
    }
}

/// [`VideoType::VideoStreamWithClear`] logs the clear between this frame and the next.
const FRAME_BEFORE_CLEAR: usize = 4;

fn clear_time_ns(frame_timestamps_nanos: &[i64]) -> i64 {
    i64::midpoint(
        frame_timestamps_nanos[FRAME_BEFORE_CLEAR],
        frame_timestamps_nanos[FRAME_BEFORE_CLEAR + 1],
    )
}

fn snapshot_options_for_codec(codec: &VideoCodec, viewport_size: egui::Vec2) -> SnapshotOptions {
    match codec {
        // Despite version pinning, ffmpeg's results are quite different depending on the platform
        // and seemingly even between runs!
        // These are nondeterministic even on CI, so we don't use `strict_on_ci` here.
        VideoCodec::H264 | VideoCodec::H265 | VideoCodec::VP8 | VideoCodec::VP9 => {
            re_ui::testing::default_snapshot_options_for_3d(viewport_size)
                .threshold(2.2)
                .max_failed_pixels(300)
        }
        // AV1 has this problem as well but to a lesser extent.
        VideoCodec::AV1 => re_ui::testing::default_snapshot_options_for_3d(viewport_size)
            .threshold(1.2)
            .max_failed_pixels(100),

        VideoCodec::ImageSequence(_) => {
            re_ui::testing::default_snapshot_options_for_3d(viewport_size)
        }
    }
}

fn test_video(video_type: VideoType, codec: &VideoCodec) {
    let mut test_context = TestContext::new_with_view_class::<re_view_spatial::SpatialView2D>();

    // Use pixi ffmpeg install if available.
    let pixi_ffmpeg_path = pixi_ffmpeg_path();
    if pixi_ffmpeg_path.exists() {
        test_context.app_options.video.override_ffmpeg_path = true;
        test_context.app_options.video.ffmpeg_path = pixi_ffmpeg_path.to_str().unwrap().to_owned();

        re_log::info!("Using pixi ffmpeg at {pixi_ffmpeg_path:?}");
    } else {
        // End up using system install. Fine usually, no need to force a pixi environment here.
        re_log::info!("Pixi ffmpeg not found at {pixi_ffmpeg_path:?}");

        // Still have to reset the ffmpeg path - by default we deny ffmpeg access in test-options!
        test_context.app_options.video.override_ffmpeg_path = false;
        test_context.app_options.video.ffmpeg_path = String::new();
    }

    let need_dts_equal_pts = video_type != VideoType::AssetVideo; // TODO(#10090): Video stream doesn't support bframes
    let video_path = video_test_file_mp4(codec, need_dts_equal_pts);

    let video_asset = AssetVideo::from_file_path(&video_path).unwrap();
    let frame_timestamps_nanos = video_asset.read_frame_timestamps_nanos().unwrap();
    let timeline = test_context
        .active_timeline()
        .expect("should have an active timeline");

    // Extend the timeline before the first frame so we can still test rendering
    // before the video starts despite cursor clamping.
    test_context.log_entity("marker", |builder| {
        builder.with_archetype(
            RowId::new(),
            [(timeline, -1_i64)],
            &TextLog::new("before video"),
        )
    });

    match video_type {
        VideoType::AssetVideo => {
            test_context.log_entity("video", |builder| {
                builder.with_archetype(RowId::new(), TimePoint::STATIC, &video_asset)
            });

            test_context.log_entity("video", |mut builder| {
                for nanos in &frame_timestamps_nanos {
                    builder = builder.with_archetype(
                        RowId::new(),
                        [(timeline, *nanos)],
                        &VideoFrameReference::new(VideoTimestamp::from_nanos(*nanos)),
                    );
                }
                builder
            });
        }

        VideoType::VideoStream
        | VideoType::VideoStreamFrameReference
        | VideoType::VideoStreamWithClear => {
            // Pretend the file is a video stream.
            let blob_bytes =
                encodings::Blob::serialized_blob_as_slice(video_asset.blob.as_ref().unwrap())
                    .unwrap();
            let video_data_description = VideoDataDescription::load_from_bytes(
                blob_bytes,
                MediaType::mp4().as_str(),
                video_path.to_str().unwrap(),
            )
            .unwrap();

            assert!(
                video_data_description
                    .samples_statistics
                    .dts_always_equal_pts,
                "TODO(#10090): Video stream doesn't support bframes"
            );

            let mut annexb_stream_state = re_video::AnnexBStreamState::default();

            for (sample_idx, sample) in video_data_description.samples.iter().enumerate() {
                let (codec, sample_bytes) = match video_data_description.codec {
                    VideoCodec::H264 => {
                        let avcc = video_data_description
                            .encoding_details
                            .as_ref()
                            .and_then(|e| e.stsd.as_ref())
                            .and_then(|stsd| match &stsd.contents {
                                re_mp4::StsdBoxContent::Avc1(avc1) => Some(avc1),
                                _ => None,
                            })
                            .expect("AVCC box should be present for H264 mp4");

                        let mut sample_bytes = Vec::new();
                        re_video::write_avc_chunk_to_nalu_stream(
                            avcc,
                            &mut sample_bytes,
                            &sample
                                .sample()
                                .unwrap()
                                .get(&VideoSliceSource(blob_bytes), sample_idx)
                                .unwrap(),
                            &mut annexb_stream_state,
                        )
                        .unwrap();

                        (components::VideoCodec::H264, sample_bytes)
                    }
                    VideoCodec::H265 => {
                        let hvcc = video_data_description
                            .encoding_details
                            .as_ref()
                            .and_then(|e| e.stsd.as_ref())
                            .and_then(|stsd| match &stsd.contents {
                                re_mp4::StsdBoxContent::Hev1(hvcc)
                                | re_mp4::StsdBoxContent::Hvc1(hvcc) => Some(hvcc),
                                _ => None,
                            })
                            .expect("HVCC box should be present for H264 mp4");

                        let mut sample_bytes = Vec::new();
                        re_video::write_hevc_chunk_to_nalu_stream(
                            hvcc,
                            &mut sample_bytes,
                            &sample
                                .sample()
                                .unwrap()
                                .get(&VideoSliceSource(blob_bytes), sample_idx)
                                .unwrap(),
                            &mut annexb_stream_state,
                        )
                        .unwrap();

                        (components::VideoCodec::H265, sample_bytes)
                    }
                    VideoCodec::AV1 | VideoCodec::VP8 | VideoCodec::VP9 => {
                        let chunk = sample
                            .sample()
                            .unwrap()
                            .get(&VideoSliceSource(blob_bytes), sample_idx)
                            .unwrap();
                        let sample_bytes = video_data_description
                            .sample_data_in_stream_format(&chunk)
                            .unwrap();
                        let codec =
                            components::VideoCodec::try_from(video_data_description.codec.clone())
                                .unwrap();
                        (codec, sample_bytes)
                    }
                    VideoCodec::ImageSequence(_) => panic!("Won't be created from a video"),
                };

                let sample_time_ns = sample
                    .sample()
                    .unwrap()
                    .presentation_timestamp
                    .into_nanos(video_data_description.timescale.unwrap());
                let time_ns = if video_type == VideoType::VideoStreamFrameReference {
                    100_000_000_000 + sample_time_ns * 3
                } else {
                    sample_time_ns
                };
                let entity_path = if video_type == VideoType::VideoStreamFrameReference {
                    "camera/live"
                } else {
                    "video"
                };

                test_context.log_entity(entity_path, |builder| {
                    builder.with_archetype(
                        RowId::new(),
                        [(timeline, time_ns)],
                        &VideoStream::new(codec).with_sample(sample_bytes),
                    )
                });

                if video_type == VideoType::VideoStreamWithClear && sample_idx == FRAME_BEFORE_CLEAR
                {
                    test_context.log_entity(entity_path, |builder| {
                        builder.with_archetype(
                            RowId::new(),
                            [(timeline, clear_time_ns(&frame_timestamps_nanos))],
                            &VideoStream::clear_fields(),
                        )
                    });
                }
            }

            if video_type == VideoType::VideoStreamFrameReference {
                test_context.log_entity("keyframe", |builder| {
                    builder
                        .with_archetype(
                            RowId::new(),
                            TimePoint::STATIC,
                            &VideoFrameReference::new(VideoTimestamp::from_secs(2.0))
                                .with_video_reference("/camera/live"),
                        )
                        .with_archetype(
                            RowId::new(),
                            TimePoint::STATIC,
                            &Transform3D::from_translation([1920.0, 0.0, 0.0]),
                        )
                });
            }
        }
    }

    let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
        let view_id = blueprint.add_view_at_root(ViewBlueprint::new_with_root_wildcard(
            re_view_spatial::SpatialView2D::identifier(),
        ));

        // Set a background color other than black so we can see the effect of transparency on errors & lack thereof on the video.
        let property = ViewProperty::from_archetype_for_view::<
            re_sdk_types::blueprint::archetypes::Background,
        >(ctx, view_id);
        property.save_blueprint_component(
            ctx,
            &re_sdk_types::blueprint::archetypes::Background::descriptor_kind(),
            &re_sdk_types::blueprint::components::BackgroundKind::SolidColor,
        );
        property.save_blueprint_component(
            ctx,
            &re_sdk_types::blueprint::archetypes::Background::descriptor_color(),
            &re_sdk_types::components::Color::from_rgb(200, 100, 200),
        );

        view_id
    });

    // Decoding videos can take quite a while!
    let step_dt_seconds = 1.0 / 4.0; // This is also the current egui_kittest default, but let's be explicit since we use `try_run_realtime`.
    let max_total_time_seconds = 60.0;

    let viewport_size = if video_type == VideoType::VideoStreamFrameReference {
        [600.0, 200.0].into()
    } else {
        [300.0, 200.0].into()
    };
    let snapshot_options = snapshot_options_for_codec(codec, viewport_size);
    let snapshot_options = if video_type == VideoType::VideoStreamFrameReference {
        // This snapshot contains two independently decoded frames, so allow roughly twice the usual per-frame pixel variance.
        snapshot_options.max_failed_pixels(700)
    } else {
        snapshot_options
    };
    let mut harness = test_context
        .setup_kittest_for_rendering_3d(viewport_size)
        .with_step_dt(step_dt_seconds)
        .with_max_steps((max_total_time_seconds / step_dt_seconds) as u64)
        .build_ui(|ui| {
            test_context.run_with_single_view(ui, view_id);

            // Decoding runs on another thread: give it time to progress during each frame.
            std::thread::sleep(std::time::Duration::from_millis(20));
        });

    let seek_locations = if video_type == VideoType::VideoStreamFrameReference {
        vec![("at_reference", 102_000_000_000)]
    } else if video_type == VideoType::VideoStreamWithClear {
        // The frame after the clear decodes from the keyframe before the clear.
        vec![
            (
                "frame_before_clear",
                frame_timestamps_nanos[FRAME_BEFORE_CLEAR],
            ),
            ("cleared", clear_time_ns(&frame_timestamps_nanos)),
            ("next_frame", frame_timestamps_nanos[FRAME_BEFORE_CLEAR + 1]),
        ]
    } else {
        VideoTestSeekLocation::ALL
            .into_iter()
            .map(|location| {
                (
                    location.get_label(),
                    location.get_time_ns(&frame_timestamps_nanos),
                )
            })
            .collect()
    };

    for (seek_label, desired_seek_ns) in seek_locations {
        // Using a single harness for all frames - we want to make sure that we use the same decoder,
        // not tearing down the video player!
        test_context.send_time_commands(
            test_context.active_store_id(),
            [
                TimeControlCommand::SetActiveTimeline(*timeline.name()),
                TimeControlCommand::SetTime(desired_seek_ns.into()),
            ],
        );

        // Video decoding happens in a different thread, so it's important that we give it time
        // and don't busy loop.
        harness.try_run_realtime().unwrap();
        harness.snapshot_options(
            format!("video_{video_type}_{codec:?}_{seek_label}"),
            &snapshot_options,
        );
    }
}

#[test]
fn test_video_asset_codec_h264() {
    test_video(VideoType::AssetVideo, &VideoCodec::H264);
}

#[test]
fn test_video_asset_codec_h265() {
    test_video(VideoType::AssetVideo, &VideoCodec::H265);
}

#[test]
fn test_video_asset_codec_vp8() {
    test_video(VideoType::AssetVideo, &VideoCodec::VP8);
}

#[test]
fn test_video_asset_codec_vp9() {
    test_video(VideoType::AssetVideo, &VideoCodec::VP9);
}

#[test]
fn test_video_asset_codec_av1() {
    test_video(VideoType::AssetVideo, &VideoCodec::AV1);
}

#[test]
fn test_video_stream_codec_h264() {
    test_video(VideoType::VideoStream, &VideoCodec::H264);
}

#[test]
fn test_video_stream_frame_reference_h264() {
    test_video(VideoType::VideoStreamFrameReference, &VideoCodec::H264);
}

#[test]
fn test_video_stream_with_clear_h264() {
    test_video(VideoType::VideoStreamWithClear, &VideoCodec::H264);
}

#[test]
fn test_video_stream_codec_h265() {
    test_video(VideoType::VideoStream, &VideoCodec::H265);
}

#[test]
fn test_video_stream_codec_vp8() {
    test_video(VideoType::VideoStream, &VideoCodec::VP8);
}

#[test]
fn test_video_stream_codec_vp9() {
    test_video(VideoType::VideoStream, &VideoCodec::VP9);
}

#[test]
fn test_video_stream_codec_av1() {
    test_video(VideoType::VideoStream, &VideoCodec::AV1);
}

/// A pinhole without a resolution falls back to the resolution of a video stream logged at the
/// same entity path.
#[test]
fn test_pinhole_resolution_fallback_from_video_stream() {
    let mut test_context = TestContext::new_with_view_class::<re_view_spatial::SpatialView3D>();
    let timeline = test_context
        .active_timeline()
        .expect("should have an active timeline");

    let video_path = video_test_file_mp4(&VideoCodec::H264, true);
    let video_asset = AssetVideo::from_file_path(&video_path).unwrap();
    let blob_bytes =
        encodings::Blob::serialized_blob_as_slice(video_asset.blob.as_ref().unwrap()).unwrap();
    let video_data_description = VideoDataDescription::load_from_bytes(
        blob_bytes,
        MediaType::mp4().as_str(),
        video_path.to_str().unwrap(),
    )
    .unwrap();
    let avcc = video_data_description
        .encoding_details
        .as_ref()
        .and_then(|e| e.stsd.as_ref())
        .and_then(|stsd| match &stsd.contents {
            re_mp4::StsdBoxContent::Avc1(avc1) => Some(avc1),
            _ => None,
        })
        .expect("AVCC box should be present for H264 mp4");

    // The first sample is a keyframe, which carries the SPS with the resolution.
    let mut sample_bytes = Vec::new();
    re_video::write_avc_chunk_to_nalu_stream(
        avcc,
        &mut sample_bytes,
        &video_data_description.samples[0]
            .sample()
            .unwrap()
            .get(&VideoSliceSource(blob_bytes), 0)
            .unwrap(),
        &mut re_video::AnnexBStreamState::default(),
    )
    .unwrap();
    test_context.log_entity("camera", |builder| {
        builder.with_archetype(
            RowId::new(),
            [(timeline, 0)],
            &VideoStream::new(components::VideoCodec::H264).with_sample(sample_bytes),
        )
    });

    let resolution = test_context.run_once_in_egui_central_panel(|ctx, _ui| {
        re_viewer_context::resolution_of_image_at(ctx, &ctx.current_query(), &"camera".into())
    });
    assert_eq!(
        resolution,
        Some(components::Resolution::from([1920.0, 1080.0]))
    );
}
