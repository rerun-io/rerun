use re_sdk_types::blueprint::archetypes;
use re_sdk_types::blueprint::components::{ColumnName, TableLayoutKind};
use re_types_core::Archetype as _;
use re_viewer_context::{AppBlueprintCtx, BlueprintContext as _};

use crate::blueprint::TableColumn;
use crate::blueprint::table_column::resolve_columns;
use crate::datafusion_table_widget::{DataColumns, TableColumnHeuristic};

/// Resolved runtime configuration for displaying table records as cards.
///
/// Every source column is loaded from the table schema.
/// `field_order` makes fields visible by default and orders them first.
/// Every field has its visibility set, so it reads the same for any [`TableLayoutKind`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardLayout<'a> {
    /// The physical name of the source column used for card titles.
    ///
    /// If unset, the first visible string column is used as the title,
    /// else the `name` or `rerun_segment_id` column.
    pub title: Option<ColumnName>,

    /// The physical name of the source column containing the target opened when a card is activated.
    ///
    /// If unset, the first configured preview field is used, then the first inferred URL column.
    pub link: Option<ColumnName>,

    /// The columns included in each card, in display order.
    pub fields: Vec<TableColumn<'a>>,
}

impl<'a> CardLayout<'a> {
    /// Loads the card layout from the blueprint and resolves its columns against the table schema.
    ///
    /// Returns `None` only when the blueprint contains no card layout fields at all.
    pub fn load_and_resolve(
        blueprint: &AppBlueprintCtx<'_>,
        data_columns: &'a DataColumns<'a>,
        additional_column_heuristics: &TableColumnHeuristic<'_>,
    ) -> Option<Self> {
        let results = blueprint.latest_at_in_current_blueprint(
            &"/table/layouts/cards".into(),
            archetypes::CardLayout::all_component_identifiers(),
        );
        if results.is_empty() {
            return None;
        }

        Some(Self::resolve(
            blueprint,
            TableLayoutKind::Cards,
            results
                .component_batch(archetypes::CardLayout::descriptor_field_order().component)
                .unwrap_or_default(),
            results.component_mono(archetypes::CardLayout::descriptor_title().component),
            results.component_mono(archetypes::CardLayout::descriptor_link().component),
            data_columns,
            additional_column_heuristics,
        ))
    }

    /// Resolves the fields listed in `field_order`, and the `title` and `link` columns, against
    /// the table schema.
    pub fn resolve(
        blueprint: &AppBlueprintCtx<'_>,
        layout_kind: TableLayoutKind,
        field_order: Vec<ColumnName>,
        title: Option<ColumnName>,
        link: Option<ColumnName>,
        data_columns: &'a DataColumns<'a>,
        additional_column_heuristics: &TableColumnHeuristic<'_>,
    ) -> Self {
        let mut fields = field_order
            .into_iter()
            .map(|source| {
                // Mentioned fields are default visible.
                TableColumn::load(source, blueprint, layout_kind).with_default_visibility(true)
            })
            .collect();
        resolve_columns(
            blueprint,
            layout_kind,
            &mut fields,
            data_columns,
            additional_column_heuristics,
        );

        Self {
            title: resolve_title(data_columns, title, &fields),
            link: resolve_link(data_columns, link, &fields),
            fields,
        }
    }

    /// Whether the card has a title or a visible field.
    pub fn has_content(&self) -> bool {
        self.title.is_some()
            || self
                .fields
                .iter()
                .any(|field| field.is_visible(TableLayoutKind::Cards))
    }

    /// Returns the first visible field of component type [`re_sdk_types::components::Flag`],
    /// which is shown in the card header.
    pub fn flag(&self) -> Option<&TableColumn<'a>> {
        self.fields
            .iter()
            .find(|field| field.is_visible(TableLayoutKind::Cards) && field.is_flag())
    }
}

/// The title column of a card, the configured `title` if the table has it.
///
/// Otherwise the first visible string field, else the `name` or `rerun_segment_id` column.
fn resolve_title(
    data_columns: &DataColumns<'_>,
    mut title: Option<ColumnName>,
    fields: &[TableColumn<'_>],
) -> Option<ColumnName> {
    // Silently ignore invalid title.
    if title
        .as_ref()
        .is_some_and(|title| data_columns.find_by_physical_name(title).is_none())
    {
        title = None;
    }

    // Try coming up with a title.
    title
        .or_else(|| {
            fields.iter().find_map(|field| {
                if !field.is_visible(TableLayoutKind::Cards) {
                    return None;
                }
                let (_, column) = data_columns.find_by_physical_name(field.physical_name())?;
                column
                    .is_string_component()
                    .then(|| column.physical_name().clone())
            })
        })
        .or_else(|| name_column(data_columns))
}

/// The `name` or `rerun_segment_id` string column, whichever comes first in the table.
fn name_column(data_columns: &DataColumns<'_>) -> Option<ColumnName> {
    data_columns
        .iter()
        .find(|column| {
            TableColumn::default_order_priority(column.physical_name()) == 0
                && column.is_string_component()
        })
        .map(|column| column.physical_name().clone())
}

/// The link column of a record, the configured `link` if the table has it.
///
/// Otherwise the first visible preview field of `fields`.
fn resolve_link(
    data_columns: &DataColumns<'_>,
    mut link: Option<ColumnName>,
    fields: &[TableColumn<'_>],
) -> Option<ColumnName> {
    // Silently ignore invalid column names on title & link.
    if link
        .as_ref()
        .is_some_and(|link| data_columns.find_by_physical_name(link).is_none())
    {
        link = None;
    }

    link.or_else(|| {
        fields.iter().find_map(|field| {
            (field.is_preview() && field.is_visible(TableLayoutKind::Cards))
                .then(|| field.physical_name().clone())
        })
    })
}
