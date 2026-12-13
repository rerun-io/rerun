// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A bar chart view.
///
/// \example views/bar_chart title="Use a blueprint to create a BarChartView." image="https://static.rerun.io/bar_chart_view/9fca787ca256b0eaa6224a6ab3753975f9751866/1024w.png" alt="Bar chart view showing tan bars of varying heights for a 1D tensor on a dark purple background"
#[rerun::rerun_type]
#[docs(keywords = "bar chart, histogram, comparison")]
#[rerun(view_identifier = "BarChart")]
pub struct BarChartView {
    /// Configures the legend of the plot.
    pub plot_legend: rerun::blueprint::archetypes::PlotLegend,

    /// Configures the background of the plot.
    pub background: rerun::blueprint::archetypes::PlotBackground,
}
