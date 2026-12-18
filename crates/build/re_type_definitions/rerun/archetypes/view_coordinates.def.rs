// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Sets the default orientation for 3D views at or below this entity.
///
/// The orientation determines the 3D view's eye orientation, navigation, and default grid plane.
/// It does not change logged transforms.
///
/// The three directions are always ordered as [x, y, z] and specify where each positive axis points.
/// For example, [Right, Down, Forward] means that +X points right, +Y points down, and +Z points forward.
///
/// A 3D view uses the value logged at its origin entity or the closest ancestor.
/// [SpatialInformation](https://rerun.com/docs/reference/types/views/spatial3d_view) can override it for an individual view.
///
/// ⚠ [Rerun does not yet support left-handed coordinate systems](https://github.com/rerun-io/rerun/issues/5032).
///
/// \example archetypes/view_coordinates_simple title="Set the default 3D view orientation" image="https://static.rerun.io/viewcoordinates/ff29f5cddbd253ce77dc177297adb6243fd34e3f/1024w.png" alt="3D view named world showing red, green, and blue axis arrows meeting at the origin, oriented by the logged view coordinates"
#[rerun::rerun_type]
#[docs(category = "Transforms")]
#[docs(view_types = "Spatial3DView")]
#[rerun(state = "unstable")]
#[rerun(visualizer_none)]
#[rust(derive(PartialEq))]
#[rust(repr = "transparent")]
pub struct ViewCoordinates {
    /// The directions of the [x, y, z] axes.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub xyz: rerun::components::ViewCoordinates,
}
