// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// 2D line strips with positions and optional colors, radii, labels, etc.
///
/// \example archetypes/line_strips2d_simple !api image="https://static.rerun.io/line_strip2d_simple/c078c929e466c28dae23796dad674cff630637f9/1024w.png" alt="2D view showing a single blue line strip that zigzags through four points"
/// \example archetypes/line_strips2d_segments_simple !api image="https://static.rerun.io/line_segment2d_simple/6ca810b46ebb31feca8bb62679659cd80abacb59/1024w.png" alt="2D view showing two separate, parallel magenta line segments instead of one connected strip"
/// \example archetypes/line_strips2d_batch image="https://static.rerun.io/line_strip2d_batch/e3cff3ce60f11333788902c972e6408fb19b685f/1024w.png" alt="2D view with a thick red line strip labeled one strip here above a thin green zigzag strip labeled and one strip there"
/// \example archetypes/line_strips2d_ui_radius title="Lines with scene & UI radius each" image="https://static.rerun.io/line_strip2d_ui_radius/d3d7d5bd36278564ee37e2ed6932963ec16f5131/1200w.png
#[rerun::rerun_type]
#[docs(category = "Spatial 2D")]
#[docs(view_types = "Spatial2DView, Spatial3DView: if logged under a projection")]
#[rerun(state = "stable")]
#[rerun(visualizer = "Lines2D")]
#[rust(derive(PartialEq))]
pub struct LineStrips2D {
    /// All the actual 2D line strips that make up the batch.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub strips: Vec<rerun::components::LineStrip2D>,

    /// Optional radii for the line strips.
    #[rerun(recommended)]
    pub radii: Option<Vec<rerun::components::Radius>>,

    /// Optional colors for the line strips.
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

    /// An optional floating point value that specifies the 2D drawing order of each line strip.
    ///
    /// Objects with higher values are drawn on top of those with lower values.
    /// Defaults to `20.0`.
    #[rerun(optional)]
    pub draw_order: Option<rerun::components::DrawOrder>,

    /// Optional [`rerun::components::ClassId`]s for the lines.
    ///
    /// The [`rerun::components::ClassId`] provides colors and labels if not specified explicitly.
    #[rerun(optional)]
    pub class_ids: Option<Vec<rerun::components::ClassId>>,
}
