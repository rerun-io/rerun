// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Specifies the coordinate frame for an entity.
///
/// If not specified, the coordinate frame uses an implicit frame derived from the entity path.
/// The implicit frame's name is `tf#/your/entity/path` and has an identity transform connection to its parent path.
///
/// To learn more about transforms see [Spaces & Transforms](https://rerun.com/docs/data-model/transforms) in the reference.
///
/// \example archetypes/coordinate_frame_builtin_frames title="Change coordinate frame to different built-in frames" image="https://static.rerun.io/coordinate_frame_builtin_frame/4365bf84e86e5b4ddc1392eb93b78cff63f12921/1024w.png" alt="3D view with a yellow sphere inside a blue box, next to a red box"
/// \example archetypes/transform3d_hierarchy_frames title="Transform hierarchy with explicit frames" !api image="https://static.rerun.io/transform_hierarchy_frames/f3ec403251d9f73729a40a260bbc5c3c63693dce/1024w.png" alt="3D view of a yellow sun, a blue planet, and a gray moon, with circular orbit paths drawn around the sun and the planet"
#[rerun::rerun_type]
#[docs(category = "Transforms")]
#[docs(view_types = "Spatial3DView, Spatial2DView, TransformsView")]
#[rerun(state = "stable")]
#[rerun(visualizer_none)]
#[rust(derive(PartialEq))]
pub struct CoordinateFrame {
    /// The coordinate frame to use for the current entity.
    ///
    /// Note that empty strings are not valid transform frame IDs.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub frame: rerun::components::TransformFrameId,
}
