// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Blueprint for showing table records in a view.
///
/// This archetype is stored at the entity `/table/layouts/view`.
///
/// The view shows a recording with one entity, `/rows`, with one instance per record.
/// Visualizers of `/rows` read the columns of the table through component mappings
/// with the column source kind.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
pub struct ViewLayout {
    /// The view the records are shown in.
    ///
    /// Must reference a [`rerun::blueprint::archetypes::ViewBlueprint`] at `/view/{view_id}`.
    #[rerun(required)]
    pub view: rerun::blueprint::components::IncludedContent,

    /// The source column containing the target opened when a record is clicked in the view.
    ///
    /// If unset, the first preview column of the table layout is used.
    #[rerun(optional)]
    pub link: Option<rerun::blueprint::components::ColumnName>,
}
