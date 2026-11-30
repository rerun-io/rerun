// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Configures spatial view properties.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
pub struct SpatialInformation {
    /// The target reference frame for all transformations.
    ///
    /// Defaults to the coordinate frame used by the space origin entity.
    #[rerun(optional)]
    pub target_frame: rerun::components::TransformFrameId,

    /// Whether the bounding box should be shown.
    // TODO(andreas): Make this an enum so the user can choose between showing bounding boxes,
    // regions of interest, or per-entity bounding boxes.
    #[rerun(optional)]
    pub show_bounding_box: Option<rerun::blueprint::components::Enabled>,

    /// Whether axes should be shown at the origin.
    #[rerun(optional)]
    pub show_axes: Option<rerun::blueprint::components::Enabled>,

    /// Controls the orientation of the axes.
    ///
    /// The three directions are always ordered as [x, y, z]
    /// and specify where each positive axis points.
    /// For example, [Right, Down, Forward] means that
    /// +X points right, +Y points down, and +Z points forward.
    ///
    /// In a 3D view, this determines the eye orientation, navigation, and default grid plane.
    /// When this property is unset, a 3D view first uses [`rerun::archetypes::ViewCoordinates`]
    /// logged at its origin entity or the closest ancestor.
    /// If none is found, it uses the camera orientation
    /// from the closest ancestor [`rerun::archetypes::Pinhole`].
    /// If neither is found, the fallback is RFU.
    ///
    /// In a 2D view, only the directions of X and Y are used,
    /// which determine where the axes point on screen.
    /// X points either left or right, and Y points either up or down.
    /// For example, [Right, Up, Back] shows +Y pointing up, like in a plot.
    /// When this property is unset, a 2D view uses [`rerun::archetypes::ViewCoordinates`]
    /// logged on the entity of its target frame,
    /// if X points left or right and Y points up or down.
    /// Otherwise it uses [Right, Down, Forward], like image coordinates.
    ///
    /// ⚠ Rerun does not yet support left-handed coordinate systems in 3D views,
    /// see [#5032](https://github.com/rerun-io/rerun/issues/5032).
    #[rerun(optional)]
    pub axes: Option<rerun::components::ViewCoordinates>,
}
