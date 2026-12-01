// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Which frames and transforms a [`rerun::blueprint::views::TransformsView`] shows, and how it lays them out.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
pub struct TransformGraphOptions {
    /// Which kinds of frames to show.
    ///
    /// Defaults to named frames.
    #[rerun(optional)]
    pub frame_filter: Option<rerun::blueprint::components::TransformFrameFilter>,

    /// Whether to show static transforms, temporal transforms, or both.
    ///
    /// Defaults to both.
    #[rerun(optional)]
    pub edge_filter: Option<rerun::blueprint::components::TransformEdgeFilter>,

    /// In which direction the graph grows from its roots.
    ///
    /// Defaults to vertical.
    #[rerun(optional)]
    pub layout_direction: Option<rerun::blueprint::components::GraphLayoutDirection>,
}
