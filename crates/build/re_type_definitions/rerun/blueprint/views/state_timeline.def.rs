// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A view for displaying state transitions over time, for use with [`rerun::archetypes::StateChange`].
// TODO(RR-4240): Add a proper snippet and update screenshot.
///
/// \example views/state_timeline title="Use a blueprint to show a StateTimelineView." image="https://static.rerun.io/status_view/8368b61acd14bb192faa12602cd4c5d467ce301b/1024w.png" alt="State timeline view titled State Transitions with a /door lane switching from open to closed and back to open"
#[rerun::rerun_type]
#[docs(keywords = "state, timeline, transitions, events")]
#[rerun(view_identifier = "StateTimeline")]
pub struct StateTimelineView {
    /// Configures the horizontal time axis of the state timeline.
    pub time_view: rerun::blueprint::archetypes::TimeAxis,

    /// Configures which range of states on each timeline is displayed, unless specified differently per entity.
    ///
    /// This filters the displayed states without changing the axis window configured by `time_view`.
    /// If not specified, states are not filtered by time range.
    /// If a timeline is specified more than once, the first entry will be used.
    pub time_ranges: rerun::blueprint::archetypes::VisibleTimeRanges,
}
