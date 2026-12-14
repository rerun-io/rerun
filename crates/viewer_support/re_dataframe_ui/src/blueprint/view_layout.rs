use re_sdk_types::blueprint::archetypes;
use re_sdk_types::blueprint::components::{ColumnName, IncludedContent};
use re_types_core::Archetype as _;
use re_viewer_context::{AppBlueprintCtx, BlueprintContext as _, Contents, ViewId};

/// Resolved runtime configuration for showing table records in a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewLayout {
    /// The view the records are shown in.
    pub view_id: ViewId,

    /// The physical name of the source column with the target opened when a record is clicked.
    pub link: Option<ColumnName>,
}

impl ViewLayout {
    /// Loads the view layout from the blueprint.
    ///
    /// Returns `None` when the blueprint has no view layout.
    /// A view layout that does not reference a view counts as none, and logs a warning.
    pub fn load(blueprint: &AppBlueprintCtx<'_>) -> Option<Self> {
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

        Some(Self {
            view_id,
            link: results.component_mono(archetypes::ViewLayout::descriptor_link().component),
        })
    }
}
