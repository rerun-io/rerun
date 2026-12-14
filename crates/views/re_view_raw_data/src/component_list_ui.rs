use arrow::array::Array;
use itertools::Itertools as _;

use re_chunk_store::ChunkTrackingMode;
use re_data_ui::ComponentUiOptions;
use re_entity_db::InstancePath;
use re_format::TimestampFormat;
use re_query::{ComponentState, LatestAllComponentResults};
use re_sdk_types::ComponentIdentifier;
use re_sdk_types::blueprint::components::ViewDensity;
use re_ui::{UiExt as _, list_item};
use re_viewer_context::{StoreViewContext, UiLayout};

/// Render the configured components, grouped by archetype.
pub fn component_list_ui(
    ctx: &StoreViewContext<'_>,
    ui: &mut egui::Ui,
    instance_path: &InstancePath,
    components: Option<&[ComponentIdentifier]>,
    style: ViewDensity,
) {
    re_tracing::profile_function!();

    // Spacious rows sit under archetype headings; compact rows name their archetype instead.
    let spacious = style == ViewDensity::Spacious;

    let engine = ctx.db.storage_engine();
    let store = engine.store();
    let entity_path = &instance_path.entity_path;
    let Some(available) = store.all_components_on_timeline(Some(&ctx.timeline_name()), entity_path)
    else {
        return;
    };

    let rows = re_data_ui::sorted_component_list_by_archetype_for_ui(
        ctx.app_ctx.reflection,
        available
            .iter()
            .copied()
            .filter(|id| components.is_none_or(|shown| shown.contains(id)))
            .filter_map(|component| {
                store
                    .schema()
                    .entity_component_descriptor(entity_path, component)
            }),
    )
    .into_values()
    .flatten()
    .collect_vec();
    let query_results = engine.cache().latest_all(
        ChunkTrackingMode::Report,
        &ctx.query(),
        entity_path,
        rows.iter().map(|row| row.component),
    );
    let can_fetch = ctx.db.can_fetch_chunks_from_redap();
    let sole_row = rows.len() == 1;
    let show_unnamed_heading = rows.iter().any(|row| row.archetype.is_some());

    let density = match style {
        ViewDensity::Spacious => re_ui::ListItemDensity::Spacious,
        ViewDensity::Compact => re_ui::ListItemDensity::Compact,
    };
    let list_style = list_item::ListItemStyle::default().with_density(density);
    list_item::list_item_scope_with_style(ui, ("component list", entity_path), list_style, |ui| {
        let mut first_group = true;
        for (archetype, rows) in &rows.iter().chunk_by(|row| row.archetype) {
            if spacious && (archetype.is_some() || show_unnamed_heading) {
                if !first_group {
                    ui.add_space(4.0);
                }
                first_group = false;

                // Not using `re_data_ui::archetype_label_list_item_ui(ui, archetype.as_ref());`
                // Debatable, but it has a bit of a different style that doesn't quite fit in.
                ui.list_item()
                    .with_y_offset(1.0)
                    .with_density(re_ui::ListItemDensity::Compact)
                    .interactive(false)
                    .show_hierarchical(
                        ui,
                        list_item::LabelContent::new(
                            egui::RichText::new(
                                archetype
                                    .as_ref()
                                    .map_or("Without archetype", |a| a.short_name()),
                            )
                            .text_style(re_ui::DesignTokens::small())
                            .color(ui.tokens().text_subdued),
                        ),
                    );
            }

            let mut any_without_value = false;
            for row in rows {
                let hits = match query_results.get(row.component) {
                    ComponentState::Loaded(hits) => hits,
                    ComponentState::Absent => {
                        any_without_value = true;
                        continue;
                    }
                    ComponentState::NotLoaded => {
                        // If we can fetch it, the loading indicator at the end covers it.
                        any_without_value |= !can_fetch;
                        continue;
                    }
                };
                re_data_ui::component_ui(
                    ctx,
                    ui,
                    UiLayout::SelectionPanel,
                    instance_path,
                    row,
                    hits,
                    ComponentUiOptions {
                        expandable: has_inner_structure(row.component, hits),
                        default_open: sole_row,
                        show_archetype: !spacious,
                        hide_type_icon: true,
                        value_ui: Some(&|ui, layout| {
                            component_value_ui(ctx, ui, layout, row.component, hits);
                        }),
                    },
                );
            }

            if any_without_value {
                ui.list_item().interactive(false).show_flat(
                    ui,
                    list_item::PropertyContent::new("-").with_icon_fn(|_ui, _rect, _visuals| {}),
                );
            }
        }
    });
    if query_results.any_missing_chunks() && can_fetch {
        ui.loading_indicator("Fetching chunks from Rerun DB");
    }
}

fn component_value_ui(
    ctx: &StoreViewContext<'_>,
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
    component: ComponentIdentifier,
    hits: &LatestAllComponentResults,
) {
    let timestamp_format = ctx.app_ctx.app_options.timestamp_format;

    let arrays = hits
        .iter_units()
        .filter_map(|unit| unit.component_batch_raw(component))
        .collect_vec();

    match arrays.as_slice() {
        [] => {
            ui.weak("-");
        }
        [array] => single_value_ui(ui, ui_layout, timestamp_format, array.as_ref()),
        _ => re_arrow_ui::arrays_as_list_ui(ui, ui_layout, timestamp_format, &arrays),
    }
}

fn single_value_ui(
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
    timestamp_format: TimestampFormat,
    array: &dyn Array,
) {
    if ui_layout.is_single_line() {
        re_arrow_ui::arrow_ui(ui, ui_layout, timestamp_format, array);
        return;
    }

    let options = re_arrow_ui::DisplayOptions {
        timestamp_format,
        ..Default::default()
    };
    match re_arrow_ui::ArrayUi::try_new(array, &options) {
        Ok(array_ui) => {
            ui.list_item_scope("arrow_ui", |ui| {
                if array.len() == 1 {
                    array_ui.show_value(0, ui);
                } else {
                    array_ui.show(ui);
                }
            });
        }
        Err(err) => {
            ui.error_with_details_on_hover(err.to_string());
        }
    }
}

/// Would expanding this row reveal anything the one-line summary does not already show?
///
/// True for structs and lists, for several instances, and for several values logged onto the same
/// time point — all of which the summary has to truncate.
fn has_inner_structure(component: ComponentIdentifier, hits: &LatestAllComponentResults) -> bool {
    let Some(unit) = hits.try_as_unit() else {
        // Several values on one time point; expanding lists them separately.
        return true;
    };

    let Some(array) = unit.component_batch_raw(component) else {
        return false;
    };

    1 < array.len() || array.data_type().is_nested()
}
