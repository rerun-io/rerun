// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// 3D arrows with optional colors, radii, labels, etc.
///
/// \example archetypes/arrows3d_simple title="Simple batch of 3D arrows" image="https://static.rerun.io/arrow3d_simple/b376bcc4359ef4fb49cf7cd1b7905a2f2ac71829/1024w.png" alt="3D view of arrows fanning out from a shared origin in a spiral, growing longer and shifting from pink to green"
/// \example archetypes/arrows3d_row_updates !api title="Update a fixed number of arrows over time" image="https://static.rerun.io/arrows3d_column_updates/68e7fb7c6a52702a3af91d9e1a3b47778c03d86e/1024w.png" alt="3D view of cyan arrows of increasing length rising from the ground grid, at the end of the time timeline"
/// \example archetypes/arrows3d_column_updates !api title="Update a fixed number of arrows over time, in a single operation" image="https://static.rerun.io/arrows3d_column_updates/68e7fb7c6a52702a3af91d9e1a3b47778c03d86e/1024w.png" alt="3D view of cyan arrows of increasing length rising from the ground grid, at the end of the time timeline"
#[rerun::rerun_type]
#[cpp(no_field_ctors)]
#[docs(category = "Spatial 3D")]
#[docs(view_types = "Spatial3DView, Spatial2DView: if logged above active projection")]
#[rerun(state = "stable")]
#[rerun(visualizer = "Arrows3D")]
#[rust(derive(PartialEq))]
#[rust(new_pub_crate)]
pub struct Arrows3D {
    /// All the vectors for each arrow in the batch.
    #[rerun(required)]
    pub vectors: Vec<rerun::components::Vector3D>,

    /// All the origin (base) positions for each arrow in the batch.
    ///
    /// If no origins are set, (0, 0, 0) is used as the origin for each arrow.
    #[rerun(recommended)]
    pub origins: Option<Vec<rerun::components::Position3D>>,

    /// Optional radii for the arrows.
    ///
    /// The shaft is rendered as a line with `radius = 0.5 * radius`.
    /// The tip is rendered with `height = 2.0 * radius` and `radius = 1.0 * radius`.
    #[rerun(optional)]
    pub radii: Option<Vec<rerun::components::Radius>>,

    /// Optional colors for the points.
    #[rerun(optional)]
    pub colors: Option<Vec<rerun::components::Color>>,

    /// Optional text labels for the arrows.
    ///
    /// If there's a single label present, it will be placed at the center of the entity.
    /// Otherwise, each instance will have its own label.
    #[rerun(optional)]
    pub labels: Option<Vec<rerun::components::Text>>,

    /// Whether the text labels should be shown.
    ///
    /// If not set, labels will automatically appear when there is exactly one label for this entity
    /// or the number of instances on this entity is under a certain threshold.
    #[rerun(optional)]
    pub show_labels: Option<rerun::components::ShowLabels>,

    /// Optional class Ids for the points.
    ///
    /// The [`rerun::components::ClassId`] provides colors and labels if not specified explicitly.
    #[rerun(optional)]
    pub class_ids: Option<Vec<rerun::components::ClassId>>,
}
