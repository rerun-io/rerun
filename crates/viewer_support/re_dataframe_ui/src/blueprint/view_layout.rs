use itertools::Itertools as _;
use re_log_types::EntityPath;
use re_sdk_types::blueprint::archetypes;
use re_sdk_types::blueprint::components::{
    ColumnName, IncludedContent, TableLayoutKind, VisualizerComponentMapping,
    VisualizerInstructionId,
};
use re_sdk_types::blueprint::encodings::ComponentSourceKind;
use re_types_core::Archetype as _;
use re_viewer_context::{AppBlueprintCtx, BlueprintContext as _, Contents, ViewId};

use crate::blueprint::{CardLayout, TableLayout};
use crate::datafusion_table_widget::{DataColumns, TableColumnHeuristic};
use crate::table_rows_chunk::ROWS_ENTITY_PATH;

/// Resolved runtime configuration for showing table records in a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewLayout<'a> {
    /// The view the records are shown in.
    pub view_id: ViewId,

    /// The card shown when a record is hovered.
    ///
    /// Its `link` is the target opened for a selected record.
    pub card: CardLayout<'a>,
}

impl<'a> ViewLayout<'a> {
    /// Loads the view layout from the blueprint and resolves its fields against the table schema.
    ///
    /// Returns `None` when the blueprint has no view layout.
    /// A view layout that does not reference a view counts as none, and logs a warning.
    pub fn load_and_resolve(
        blueprint: &AppBlueprintCtx<'_>,
        data_columns: &'a DataColumns<'a>,
        additional_column_heuristics: &TableColumnHeuristic<'_>,
        table_layout: &TableLayout<'_>,
    ) -> Option<Self> {
        let results = blueprint.latest_at_in_current_blueprint(
            &"/table/layouts/view".into(),
            archetypes::ViewLayout::all_component_identifiers(),
        );

        let view = results.component_mono::<IncludedContent>(
            archetypes::ViewLayout::descriptor_view().component,
        )?;
        let Some(Contents::View(view_id)) = Contents::try_from(&view.0.clone().into()) else {
            re_log::warn_once!(
                "The view layout of the table blueprint must reference a view, not {:?}",
                view.0.as_str()
            );
            return None;
        };

        let field_order =
            results.component_batch(archetypes::ViewLayout::descriptor_field_order().component);
        let title = results.component_mono(archetypes::ViewLayout::descriptor_title().component);
        let link = results.component_mono(archetypes::ViewLayout::descriptor_link().component);

        let field_order = if field_order.is_some() || title.is_some() {
            field_order.unwrap_or_default()
        } else {
            view_columns(blueprint, view_id)
        };
        let mut card = CardLayout::resolve(
            blueprint,
            TableLayoutKind::View,
            field_order,
            title,
            link,
            data_columns,
            additional_column_heuristics,
        );
        card.link = card.link.or_else(|| {
            table_layout
                .columns
                .iter()
                .find(|column| column.is_preview() && column.is_visible(TableLayoutKind::Table))
                .map(|column| column.physical_name().clone())
        });

        Some(Self { view_id, card })
    }
}

/// The columns that the visualizers of the view `view_id` read, in the order of their mappings.
fn view_columns(blueprint: &AppBlueprintCtx<'_>, view_id: ViewId) -> Vec<ColumnName> {
    let instruction_ids = archetypes::ActiveVisualizers::descriptor_instruction_ids().component;
    let component_map = archetypes::VisualizerInstruction::descriptor_component_map().component;

    let base_path = archetypes::ViewContents::blueprint_base_visualizer_path_for_entity(
        view_id.uuid(),
        &EntityPath::from(ROWS_ENTITY_PATH),
    );
    blueprint
        .latest_at_in_current_blueprint(&base_path, [instruction_ids])
        .component_batch::<VisualizerInstructionId>(instruction_ids)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|instruction_id| {
            let override_path = re_viewer_context::VisualizerInstruction::override_path_for(
                &base_path,
                &instruction_id,
            );
            blueprint
                .latest_at_in_current_blueprint(&override_path, [component_map])
                .component_batch::<VisualizerComponentMapping>(component_map)
                .unwrap_or_default()
        })
        .flat_map(|mapping| mapping.0.sources)
        .filter_map(|source| match source.kind {
            ComponentSourceKind::Column => source
                .source
                .map(|column| ColumnName::from(column.as_str())),
            ComponentSourceKind::AnnotationContext
            | ComponentSourceKind::Default
            | ComponentSourceKind::Override
            | ComponentSourceKind::SourceComponent => None,
        })
        .unique()
        .collect()
}
