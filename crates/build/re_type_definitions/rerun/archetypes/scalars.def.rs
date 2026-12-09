// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// One or more double-precision scalar values, e.g. for use for time-series plots.
///
/// The current timeline value will be used for the time/X-axis, hence scalars
/// should not be static.
/// Number of scalars per timestamp is expected to be the same over time.
///
/// When used to produce a plot, this archetype is used to provide the data that
/// is referenced by [`rerun::archetypes::SeriesLines`] or [`rerun::archetypes::SeriesPoints`]. You can do
/// this by logging both archetypes to the same path, or alternatively configuring
/// the plot-specific archetypes through the blueprint.
///
/// Each scalar in a batch is plotted as its own series.
/// To show only some of them, set `visible_series` of [`rerun::archetypes::SeriesLines`] or [`rerun::archetypes::SeriesPoints`],
/// or click series in the plot legend.
///
/// \example archetypes/scalars_simple !api title="Simple line plot" image="https://static.rerun.io/scalar_simple/6e54a6c0b39939505a2546629d114535bf3e2d28/1024w.png" alt="Time series view plotting one full period of a sine wave as an orange line between 1 and -1, with a hover tooltip showing the value at step 10"
/// \example archetypes/scalars_multiple_plots !api title="Multiple time series plots" image="https://static.rerun.io/scalar_multiple/77f1a271d7071abf679b86f5331ed3bea84e34b5/1024w.png" alt="Three time series views: a scatter plot of yellow points, a green cosine curve, and a red sine curve"
/// \example archetypes/scalars_row_updates title="Update a scalar over time" image="https://static.rerun.io/transform3d_column_updates/c1f495235c9853f5a3c1e2782304d763f554371e/1024w.png" alt="Time series view showing one full period of a sine wave of scalars plotted along the step timeline"
/// \example archetypes/scalars_column_updates title="Update a scalar over time, in a single operation" image="https://static.rerun.io/transform3d_column_updates/c1f495235c9853f5a3c1e2782304d763f554371e/1024w.png" alt="Time series view showing one full period of a sine wave of scalars plotted along the step timeline"
#[rerun::rerun_type]
#[docs(category = "Plotting")]
#[docs(view_types = "TimeSeriesView")]
#[rerun(state = "stable")]
#[rerun(visualizer_none)]
#[rust(derive(PartialEq))]
pub struct Scalars {
    /// The scalar values to log.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub scalars: Vec<rerun::components::Scalar>,
    // TODO(#1289): Support labeling points.
}
