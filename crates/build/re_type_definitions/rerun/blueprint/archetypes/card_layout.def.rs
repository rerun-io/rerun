// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Blueprint for displaying table records as cards.
///
/// This archetype is stored at the entity `/table/layouts/cards`.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
pub struct CardLayout {
    /// The source column used for card titles.
    ///
    /// If unset, the first visible string column is used as the title,
    /// else the `name` or `rerun_segment_id` column.
    #[rerun(optional)]
    pub title: Option<rerun::blueprint::components::ColumnName>,

    /// The source column containing the target opened when a card is activated.
    ///
    /// If unset, the first configured preview field is used, then the first inferred URL column.
    #[rerun(optional)]
    pub link: Option<rerun::blueprint::components::ColumnName>,

    /// Source columns visible by default in each card, in display order.
    ///
    /// Unlisted fields are hidden unless their [`rerun::blueprint::archetypes::TableColumn`] visibility overrides the default.
    /// Each source column may appear at most once.
    ///
    /// The first visible field of component type [`rerun::components::Flag`] is shown in the card header
    /// instead of the labeled-field list.
    #[rerun(required)]
    pub field_order: Vec<rerun::blueprint::components::ColumnName>,
}
