use re_chunk_store::LatestAtQuery;
use re_log_types::{EntityPath, TimePoint};
use re_query::StorageEngineReadGuard;
use re_sdk_types::blueprint::components::VisualizerInstructionId;
use re_sdk_types::{AsComponents, ComponentBatch, ComponentDescriptor, ViewClassIdentifier};

use super::VisualizerCollection;
use crate::ViewerContext;
use crate::{BlueprintContext, CommandSender, DataQueryResult, DataResult, QueryContext, ViewId};

/// The context associated with a view.
///
/// This combines our [`ViewerContext`] with [`crate::ViewState`]
/// and other view-specific information. This is used as the interface for
/// execution of view systems and selection panel UI elements that happen
/// within the context of a view to simplify plumbing of the necessary
/// information to resolve a query with possible overrides and fallback values.
///
/// Never use [`ViewContext`] where [`ViewerContext`] would suffice.
pub struct ViewContext<'a> {
    pub viewer_ctx: &'a ViewerContext<'a>,
    pub view_id: ViewId,
    pub view_class_identifier: ViewClassIdentifier,
    // TODO(RR-3076): Eventually we want to get rid of the _general_ concept of `space_origin`.
    // Until then, we make this available here so that fallback providers have access to it.
    pub space_origin: &'a EntityPath,
    pub view_state: &'a dyn crate::ViewState,
    pub query_result: &'a DataQueryResult,
}

impl BlueprintContext for ViewContext<'_> {
    fn command_sender(&self) -> &CommandSender {
        self.viewer_ctx.command_sender()
    }

    fn current_blueprint(&self) -> &re_entity_db::EntityDb {
        self.viewer_ctx.current_blueprint()
    }

    fn default_blueprint(&self) -> Option<&re_entity_db::EntityDb> {
        self.viewer_ctx.default_blueprint()
    }

    fn blueprint_query(&self) -> &LatestAtQuery {
        self.viewer_ctx.blueprint_query()
    }
}

impl<'a> ViewContext<'a> {
    /// The columns of the table whose records the view shows, if it shows one.
    #[inline]
    pub fn table_columns(&self) -> Option<&dyn crate::TableColumns> {
        self.viewer_ctx.lookup_table_columns(self.view_id)
    }

    #[inline]
    pub fn query_context(
        &'a self,
        data_result: &'a DataResult,
        query: LatestAtQuery,
        instruction_id: impl Into<Option<VisualizerInstructionId>>,
    ) -> QueryContext<'a> {
        QueryContext {
            view_ctx: self,
            target_entity_path: &data_result.entity_path,
            instruction_id: instruction_id.into(),
            archetype_name: None,
            query,
            annotation_context: None,
        }
    }

    /// The same context, but addressing a different view.
    ///
    /// The returned context has an empty [`Self::query_result`], so it is only good for reading
    /// and writing that view's blueprint properties.
    pub fn with_view_id(&self, view_id: ViewId) -> Self {
        static EMPTY_QUERY_RESULT: std::sync::LazyLock<DataQueryResult> =
            std::sync::LazyLock::new(DataQueryResult::default);

        Self {
            view_id,
            query_result: &EMPTY_QUERY_RESULT,
            ..*self
        }
    }

    #[inline]
    pub fn render_ctx(&self) -> &re_renderer::RenderContext {
        self.viewer_ctx.app_ctx.render_ctx
    }

    #[inline]
    pub fn egui_ctx(&self) -> &egui::Context {
        self.viewer_ctx.app_ctx.egui_ctx
    }

    pub fn tokens(&self) -> &'static re_ui::DesignTokens {
        self.viewer_ctx.tokens()
    }

    /// The active recording.
    #[inline]
    pub fn recording(&self) -> &re_entity_db::EntityDb {
        self.viewer_ctx.recording()
    }

    /// The `StorageEngine` for the active recording.
    #[inline]
    pub fn recording_engine(&self) -> StorageEngineReadGuard<'_> {
        self.viewer_ctx.recording_engine()
    }

    /// The active blueprint.
    #[inline]
    pub fn blueprint_db(&self) -> &re_entity_db::EntityDb {
        self.viewer_ctx.blueprint_db()
    }

    /// The blueprint query used for resolving blueprint in this frame
    #[inline]
    pub fn blueprint_query(&self) -> &LatestAtQuery {
        self.viewer_ctx.blueprint_query
    }

    /// The `StoreId` of the active recording.
    #[inline]
    pub fn store_id(&self) -> &re_log_types::StoreId {
        self.viewer_ctx.store_id()
    }

    /// Returns the current selection.
    #[inline]
    pub fn selection(&self) -> &crate::ItemCollection {
        self.viewer_ctx.selection()
    }

    /// Returns the currently hovered objects.
    #[inline]
    pub fn hovered(&self) -> &crate::ItemCollection {
        self.viewer_ctx.hovered()
    }

    #[inline]
    pub fn selection_state(&self) -> &crate::ApplicationSelectionState {
        self.viewer_ctx.selection_state()
    }

    /// Runs `add_tooltip` if the view shows tooltips for the data under the pointer.
    ///
    /// The view shows them if the `tooltips` of its blueprint, or its fallback, is true,
    /// and no table shows its own card for the hovered record in this view.
    /// Each call queries the blueprint, so only call it when something is hovered.
    /// For a tooltip attached to a single [`egui::Response`], use [`Self::show_view_tooltip_for`].
    pub fn show_view_tooltip<R>(&self, add_tooltip: impl FnOnce() -> R) -> Option<R> {
        use re_sdk_types::Archetype as _;
        use re_sdk_types::blueprint::{archetypes::ViewBlueprint, components::Enabled};

        if self.viewer_ctx.table_shows_record_card(self.view_id) {
            return None;
        }

        let component = ViewBlueprint::descriptor_tooltips().component;
        let view_path = self.view_id.as_entity_path();
        let tooltips = self
            .blueprint_db()
            .latest_at(self.blueprint_query(), &view_path, [component])
            .component_mono::<Enabled>(component)
            .unwrap_or_else(|| {
                let query_context = QueryContext {
                    view_ctx: self,
                    target_entity_path: &view_path,
                    instruction_id: None,
                    archetype_name: Some(ViewBlueprint::name()),
                    query: self.blueprint_query().clone(),
                    annotation_context: None,
                };
                crate::typed_fallback_for(&query_context, component)
            });

        bool::from(tooltips).then(add_tooltip)
    }

    /// Runs `add_tooltip` if `response` is hovered or its tooltip is open,
    /// and the view shows tooltips.
    ///
    /// Use this for tooltips like [`egui::Response::on_hover_ui`] on one widget.
    /// The tooltip may be interactive, so it stays open while the pointer is over it.
    pub fn show_view_tooltip_for(&self, response: &egui::Response, add_tooltip: impl FnOnce()) {
        if response.hovered() || response.is_tooltip_open() {
            self.show_view_tooltip(add_tooltip);
        }
    }

    /// The current time query, based on the current time control.
    #[inline]
    pub fn current_query(&self) -> LatestAtQuery {
        self.viewer_ctx.current_query()
    }

    #[inline]
    pub fn lookup_query_result(&self, id: ViewId) -> &DataQueryResult {
        self.viewer_ctx.lookup_query_result(id)
    }

    #[inline]
    pub fn save_blueprint_array(
        &self,
        entity_path: EntityPath,
        component_descr: ComponentDescriptor,
        array: arrow::array::ArrayRef,
    ) {
        self.viewer_ctx
            .save_blueprint_array(entity_path, component_descr, array);
    }

    #[inline]
    pub fn save_blueprint_archetype(&self, entity_path: EntityPath, components: &dyn AsComponents) {
        self.viewer_ctx
            .save_blueprint_archetype(entity_path, components);
    }

    #[inline]
    pub fn save_blueprint_component(
        &self,
        entity_path: EntityPath,
        component_desc: &ComponentDescriptor,
        component_batch: &dyn ComponentBatch,
    ) {
        self.viewer_ctx
            .save_blueprint_component(entity_path, component_desc, component_batch);
    }

    #[inline]
    pub fn reset_blueprint_component(
        &self,
        entity_path: EntityPath,
        component_descr: ComponentDescriptor,
    ) {
        self.viewer_ctx
            .reset_blueprint_component(entity_path, component_descr);
    }

    /// Clears a component in the blueprint store by logging an empty array if it exists.
    #[inline]
    pub fn clear_blueprint_component(
        &self,
        entity_path: EntityPath,
        component_descr: ComponentDescriptor,
    ) {
        self.viewer_ctx
            .clear_blueprint_component(entity_path, component_descr);
    }

    #[inline]
    pub fn blueprint_timepoint_for_writes(&self) -> TimePoint {
        self.viewer_ctx
            .store_context
            .blueprint_timepoint_for_writes()
    }

    /// Iterates over all visualizers that are registered for this view.
    ///
    /// Note that these are newly instantiated visualizers, therefore their internal
    /// state is likely not of any use.
    pub fn new_visualizer_collection(&self) -> VisualizerCollection {
        self.viewer_ctx
            .view_class_registry()
            .new_visualizer_collection(self.view_class_identifier)
    }

    /// Returns the view class for the currently active view.
    pub fn view_class(&self) -> &dyn crate::ViewClass {
        self.viewer_ctx
            .view_class_registry()
            .get_class_or_log_error(self.view_class_identifier)
    }

    /// Returns the view class for the currently active view.
    pub fn view_class_entry(&self) -> &crate::view::view_class_registry::ViewClassRegistryEntry {
        self.viewer_ctx
            .view_class_registry()
            .get_class_entry_or_log_error(self.view_class_identifier)
    }
}
