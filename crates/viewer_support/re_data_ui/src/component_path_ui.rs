use re_chunk_store::ChunkTrackingMode;
use re_log_types::{ComponentPath, Instance};
use re_query::ComponentState;
use re_ui::UiExt as _;
use re_viewer_context::{StoreViewContext, UiLayout};

use crate::latest_all_instance_ui::LatestAllInstanceResult;

use super::DataUi;

impl DataUi for ComponentPath {
    fn data_ui(&self, ctx: &StoreViewContext<'_>, ui: &mut egui::Ui, ui_layout: UiLayout) {
        let Self {
            entity_path,
            component,
        } = self.clone();

        let engine = ctx.db.storage_engine();
        let query = ctx.query();

        let results = engine.cache().latest_all(
            ChunkTrackingMode::ReportTransient,
            &query,
            &entity_path,
            [component],
        );

        let is_not_loaded = match results.get(component) {
            ComponentState::Loaded(hits) => {
                LatestAllInstanceResult {
                    entity_path,
                    component,
                    instance: Instance::ALL,
                    hits,
                }
                .data_ui(ctx, ui, ui_layout);
                return;
            }
            ComponentState::Absent => false,
            ComponentState::NotLoaded => true,
        };

        if engine.store().entity_tree().subtree(&entity_path).is_some() {
            // TODO(RR-3670): figure out how to handle missing chunks
            if is_not_loaded && ctx.db.can_fetch_chunks_from_redap() {
                ui.loading_indicator("Fetching chunks from Rerun DB");
            } else if engine.store().entity_has_component_on_timeline(
                Some(&ctx.timeline_name()),
                &entity_path,
                component,
            ) {
                ui.label("<unset>");
            } else {
                ui.warning_label(format!("Entity {entity_path} has no component {component}"));
            }
        } else {
            ui.error_label(format!("Unknown component path: {self}"));
        }
    }
}
