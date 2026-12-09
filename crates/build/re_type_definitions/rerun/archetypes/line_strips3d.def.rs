// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// 3D line strips with positions and optional colors, radii, labels, etc.
///
/// \example archetypes/line_strips3d_simple !api title="Simple example" image="https://static.rerun.io/line_strip3d_simple/ec0c3bd271fd8dbb2bec76d7957d90c99c794c58/1024w.png" alt="3D view showing one continuous blue line strip zigzagging through space"
/// \example archetypes/line_strips3d_segments_simple !api title="Many individual segments" image="https://static.rerun.io/line_segment3d_simple/c8458544c3e20a851f631c3eb8563aecb5f8decf/1024w.png" alt="3D view showing four separate pink line segments, each drawn between its own pair of points"
/// \example archetypes/line_strips3d_batch title="Many strips" image="https://static.rerun.io/line_strip3d_batch/e2659fe3ccb1dec537e0ec23ff18ba82a2404e2e/1024w.png" alt="3D view with a thick red line strip labeled one strip here and a thin green zigzag strip labeled and one strip there"
/// \example archetypes/line_strips3d_ui_radius title="Lines with scene & UI radius each" image="https://static.rerun.io/line_strip3d_ui_radius/337acb54bd8b78c2c5e96c3bdac3725cfc3239d3/1024w.png" alt="3D view with a blue and a thicker red zigzag line strip, comparing radii given in scene units and in UI points"
/// \example archetypes/line_strips3d_time_window missing="cpp,rs" title="Time-windowed trails (e.g. Trajectories)" image="https://static.rerun.io/line_strips3d_time_window/f434ec4bd1b37f559b9de34defb983408b263036/1024w.png" alt="3D view with a ground grid showing a thick blue curved trail and a thinner orange one, trajectories limited to a time window"
#[rerun::rerun_type]
#[docs(category = "Spatial 3D")]
#[docs(view_types = "Spatial3DView, Spatial2DView: if logged above active projection")]
#[rerun(state = "stable")]
#[rerun(visualizer = "Lines3D")]
#[rust(derive(PartialEq))]
pub struct LineStrips3D {
    /// All the actual 3D line strips that make up the batch.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub strips: Vec<rerun::components::LineStrip3D>,

    /// Optional radii for the line strips.
    #[rerun(recommended)]
    pub radii: Option<Vec<rerun::components::Radius>>,

    /// Optional colors for the line strips.
    ///
    /// The alpha channel is ignored.
    #[rerun(recommended)]
    pub colors: Option<Vec<rerun::components::Color>>,

    /// Optional text labels for the line strips.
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

    /// Optional [`rerun::components::ClassId`]s for the lines.
    ///
    /// The [`rerun::components::ClassId`] provides colors and labels if not specified explicitly.
    #[rerun(optional)]
    pub class_ids: Option<Vec<rerun::components::ClassId>>,
}
