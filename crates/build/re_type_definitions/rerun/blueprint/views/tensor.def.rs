// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A view on a tensor of any dimensionality.
///
/// \example views/tensor title="Use a blueprint to create a TensorView." image="https://static.rerun.io/tensor_view/0af3b81ea1b69dcd03ea2c5953ee9a6782c7bff1/1024w.png" alt="Tensor view showing one slice of a random tensor as a turbo colormap heatmap, with a batch slider and x and y dimension labels"
#[rerun::rerun_type]
#[docs(keywords = "tensor, array, multidimensional, slice")]
#[rerun(view_identifier = "Tensor")]
pub struct TensorView {
    /// How to select the slice of the tensor to show.
    pub slice_selection: rerun::blueprint::archetypes::TensorSliceSelection,

    /// Configures how scalars are mapped to color.
    pub scalar_mapping: rerun::blueprint::archetypes::TensorScalarMapping,

    /// Configures how the selected slice should fit into the view.
    pub view_fit: rerun::blueprint::archetypes::TensorViewFit,

    /// The visible region of the selected slice, in element coordinates.
    ///
    /// Use this to control pan & zoom of the view.
    /// It is cleared when the dimensions shown as width or height change, or when the view fit changes.
    pub visual_bounds: rerun::blueprint::archetypes::VisualBounds2D,
}
