// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A view that shows the transform graph, with transform frames as nodes and transforms as edges.
///
/// The graph reflects the transforms known at the current time cursor.
/// It always shows the whole recording's transform graph; the view's origin and contents have no effect.
#[rerun::rerun_type]
#[docs(keywords = "transform, frame, tf, tree, forest, graph, hierarchy, debug")]
#[rerun(view_identifier = "Transforms")]
#[rerun(state = "unstable")]
pub struct TransformsView {
    /// Which frames and transforms to show, and how to lay them out.
    pub graph_options: rerun::blueprint::archetypes::TransformGraphOptions,
}
