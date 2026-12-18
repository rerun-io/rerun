// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Blueprint for showing table records in a view.
///
/// This archetype is stored at the entity `/table/layouts/view`.
///
/// The view shows a recording with one entity, `/rows`, with one instance per record.
/// Visualizers of `/rows` read the columns of the table through component mappings
/// with the column source kind.
///
/// Hovering a record can show a card with its `title` and fields.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
pub struct ViewLayout {
    /// The view the records are shown in.
    ///
    /// Must reference a [`rerun::blueprint::archetypes::ViewBlueprint`] at `/view/{view_id}`.
    #[rerun(required)]
    pub view: rerun::blueprint::components::IncludedContent,

    /// The source column containing the target opened for the records selected in the view.
    ///
    /// If unset, a preview column is used, or else the segment link of the record.
    #[rerun(optional)]
    pub link: Option<rerun::blueprint::components::ColumnName>,

    /// The source column used for the title of the card shown when a record is hovered.
    ///
    /// If unset, a string column is used.
    #[rerun(optional)]
    pub title: Option<rerun::blueprint::components::ColumnName>,

    /// Source columns shown in the card when a record is hovered, in display order.
    ///
    /// Unlisted columns are hidden.
    /// Configure columns at `/table/layouts/view/fields/{column_name}`.
    ///
    /// If neither this nor `title` is set, the card shows the columns that the view reads.
    #[rerun(optional)]
    pub field_order: Option<Vec<rerun::blueprint::components::ColumnName>>,
}
