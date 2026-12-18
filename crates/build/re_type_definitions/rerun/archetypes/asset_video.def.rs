// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A video binary.
///
/// Only MP4 containers are currently supported.
// TODO(#7354): fix above if ticket is outdated.
///
/// See <https://rerun.com/docs/log/media#video> for codec support and more general information.
///
/// In order to display a video, you also need to log a [`rerun::archetypes::VideoFrameReference`] for each frame.
///
/// \example archetypes/video_auto_frames title="Video with automatically determined frames" image="https://static.rerun.io/video_manual_frames/7f4263da9ad15b1f5e0f86890289f3e4ae49a216/1024w.png" alt="Rerun Viewer playing a video in a 2D view, an animated forest scene with a large tree above a burrow in a grassy mound"
/// \example archetypes/video_manual_frames title="Demonstrates manual use of video frame references" image="https://static.rerun.io/video_manual_frames/12dfbb95e9f2e20dd8b70fcd1dbc7c9660db6c78/1024w.png" alt="Two side-by-side 2D views named frame_1s and frame_2s, each showing a different frame of the same video"
#[rerun::rerun_type]
#[docs(category = "Video")]
#[docs(view_types = "Spatial2DView, Spatial3DView: if logged under a projection")]
#[rerun(state = "stable")]
#[rerun(visualizer_none)]
pub struct AssetVideo {
    /// The asset's bytes.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub blob: rerun::components::Blob,

    /// The Media Type of the asset.
    ///
    /// Supported values:
    /// * `video/mp4`
    ///
    /// If omitted, the viewer will try to guess from the data blob.
    /// If it cannot guess, it won't be able to render the asset.
    #[rerun(recommended)]
    pub media_type: Option<rerun::components::MediaType>,
}
