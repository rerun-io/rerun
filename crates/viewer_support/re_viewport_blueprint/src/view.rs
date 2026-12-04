use itertools::{FoldWhile, Itertools as _};
use re_chunk::{Chunk, RowId};
use re_chunk_store::LatestAtQuery;
use re_entity_db::{EntityDb, EntityPath};
use re_log_types::{EntityPathSubs, Timeline};
use re_sdk_types::ViewClassIdentifier;
use re_sdk_types::blueprint::archetypes as blueprint_archetypes;
use re_sdk_types::blueprint::components::{self as blueprint_components, ViewOrigin};
use re_sdk_types::components::{Name, Visible};
use re_types_core::Archetype as _;
use re_viewer_context::{
    ActiveStoreContext, BlueprintContext as _, ContentsName, QueryRange, RecommendedView,
    SystemCommand, SystemCommandSender as _, ViewClass, ViewClassRegistry, ViewContext, ViewId,
    ViewState, ViewStates, ViewerContext,
};

use crate::{ViewContents, ViewProperty};

/// A view of a space.
///
/// Note: [`ViewBlueprint`] doesn't implement Clone because it stores an internal
/// uuid used for identifying the path of its data in the blueprint store. It's ambiguous
/// whether the intent is for a clone to write to the same place.
///
/// If you want a new view otherwise identical to an existing one, use
/// `re_viewport::ViewportBlueprint::duplicate_view`.
#[derive(Clone, Debug)]
pub struct ViewBlueprint {
    pub id: ViewId,
    pub display_name: Option<String>,
    class_identifier: ViewClassIdentifier,

    /// The "anchor point" of this view.
    /// The transform at this path forms the reference point for all scene->world transforms in this view.
    /// I.e. the position of this entity path in space forms the origin of the coordinate system in this view.
    /// Furthermore, this is the primary indicator for heuristics on what entities we show in this view.
    pub space_origin: EntityPath,

    /// The content of this view as defined by its queries.
    pub contents: ViewContents,

    /// True if this view is visible in the UI.
    pub visible: bool,

    /// True if this view shows its title bar, unless it shares a tab container with other views.
    pub titlebar: bool,

    /// Whether this view shows tooltips for the data under the pointer.
    ///
    /// `None` uses the fallback.
    pub tooltips: Option<bool>,

    /// Path where these views defaults can be found.
    pub defaults_path: EntityPath,

    /// Pending blueprint writes for nested components from duplicate.
    pending_writes: Vec<Chunk>,
}

impl ViewBlueprint {
    /// Path at which a view writes defaults for components.
    pub fn defaults_path(view_id: ViewId) -> EntityPath {
        view_id.as_entity_path().join(&"defaults".into())
    }

    /// Creates a new [`ViewBlueprint`] with a single [`ViewContents`].
    ///
    /// This [`ViewBlueprint`] is ephemeral. If you want to make it permanent, you
    /// must call [`Self::save_to_blueprint_store`].
    pub fn new(view_class: ViewClassIdentifier, recommended: RecommendedView) -> Self {
        Self::new_with_id(view_class, recommended, ViewId::random())
    }

    /// Creates a view of the requested class without an explicit configuration.
    ///
    /// Uses the first explicit-creation recommendation, or the root subtree if there are none.
    pub fn new_for_user_request(ctx: &ViewerContext<'_>, view_class: ViewClassIdentifier) -> Self {
        let heuristics = ctx
            .view_class_registry()
            .get_class_or_log_error(view_class)
            .spawn_heuristics(ctx, re_viewer_context::ViewSpawnContext::Explicit);
        Self::new(
            view_class,
            heuristics
                .into_vec()
                .into_iter()
                .next()
                .unwrap_or_else(RecommendedView::root),
        )
    }

    /// Creates a new [`ViewBlueprint`] with a single [`ViewContents`] containing everything under the root.
    ///
    /// This [`ViewBlueprint`] is ephemeral. If you want to make it permanent, you
    /// must call [`Self::save_to_blueprint_store`].
    pub fn new_with_root_wildcard(view_class: ViewClassIdentifier) -> Self {
        Self::new(view_class, RecommendedView::root())
    }

    /// Creates a new [`ViewBlueprint`] with a single [`ViewContents`], using the provided id.
    ///
    /// Useful for testing contexts where random ids are not desired. Avoid using in production
    /// code.
    ///
    /// This [`ViewBlueprint`] is ephemeral. If you want to make it permanent, you
    /// must call [`Self::save_to_blueprint_store`].
    pub fn new_with_id(
        view_class: ViewClassIdentifier,
        recommended: RecommendedView,
        id: ViewId,
    ) -> Self {
        let path_subs = EntityPathSubs::new_with_origin(&recommended.origin);
        let query_filter = recommended.query_filter.resolve_forgiving(&path_subs);

        Self {
            display_name: None,
            class_identifier: view_class,
            id,
            space_origin: recommended.origin,
            contents: ViewContents::new(id, view_class, query_filter),
            visible: true,
            titlebar: true,
            tooltips: None,
            defaults_path: Self::defaults_path(id),
            pending_writes: Default::default(),
        }
    }

    /// Placeholder name displayed in the UI if the user hasn't explicitly named the view.
    pub fn missing_name_placeholder(&self) -> String {
        let entity_path = self
            .space_origin
            .iter()
            .rev()
            .fold_while(String::new(), |acc, path| {
                if acc.len() > 10 {
                    FoldWhile::Done(format!("…/{acc}"))
                } else {
                    FoldWhile::Continue(format!(
                        "{}{}{}",
                        path.ui_string(),
                        if acc.is_empty() { "" } else { "/" },
                        acc
                    ))
                }
            })
            .into_inner();

        if entity_path.is_empty() {
            "/".to_owned()
        } else {
            entity_path
        }
    }

    /// Returns this view's display name.
    ///
    /// Returns [`ContentsName::Placeholder`] when no display name has been set.
    pub fn display_name_or_default(&self) -> ContentsName {
        self.display_name.clone().map_or_else(
            || ContentsName::Placeholder(self.missing_name_placeholder()),
            ContentsName::Named,
        )
    }

    /// Attempt to load a [`ViewBlueprint`] from the blueprint store.
    pub fn try_from_db(id: ViewId, blueprint_db: &EntityDb, query: &LatestAtQuery) -> Option<Self> {
        re_tracing::profile_function!();

        let results = blueprint_db.storage_engine().cache().latest_at(
            re_chunk_store::ChunkTrackingMode::Report,
            query,
            &id.as_entity_path(),
            blueprint_archetypes::ViewBlueprint::all_component_identifiers(),
        );

        // This is a required component. Note that when loading views we crawl the subtree and so
        // cleared empty views paths may exist transiently. The fact that they have an empty class_identifier
        // is the marker that the have been cleared and not an error: an empty string is not a valid
        // `ViewClassIdentifier`, so the `try_new` below turns it into a `None` and we skip the view.
        let class_identifier = results.component_mono::<blueprint_components::ViewClass>(
            blueprint_archetypes::ViewBlueprint::descriptor_class_identifier().component,
        )?;
        let display_name = results.component_mono::<Name>(
            blueprint_archetypes::ViewBlueprint::descriptor_display_name().component,
        );
        let space_origin = results.component_mono::<ViewOrigin>(
            blueprint_archetypes::ViewBlueprint::descriptor_space_origin().component,
        );
        let visible = results.component_mono::<Visible>(
            blueprint_archetypes::ViewBlueprint::descriptor_visible().component,
        );
        let titlebar = results.component_mono::<blueprint_components::Enabled>(
            blueprint_archetypes::ViewBlueprint::descriptor_titlebar().component,
        );
        let tooltips = results.component_mono::<blueprint_components::Enabled>(
            blueprint_archetypes::ViewBlueprint::descriptor_tooltips().component,
        );

        let space_origin = space_origin.map_or_else(EntityPath::root, |origin| origin.0.into());
        let class_identifier = ViewClassIdentifier::try_new(class_identifier.0.as_str()).ok()?;
        let display_name = display_name.map(|v| v.0.to_string());

        let space_env = EntityPathSubs::new_with_origin(&space_origin);

        let contents =
            ViewContents::from_db_or_default(id, blueprint_db, query, class_identifier, &space_env);
        let visible = visible.is_none_or(|v| *v.0);
        let titlebar = titlebar.is_none_or(bool::from);
        let tooltips = tooltips.map(bool::from);
        let defaults_path = id.as_entity_path().join(&"defaults".into());

        Some(Self {
            id,
            display_name,
            class_identifier,
            space_origin,
            contents,
            visible,
            titlebar,
            tooltips,
            defaults_path,
            pending_writes: Default::default(),
        })
    }

    /// Persist the entire [`ViewBlueprint`] to the blueprint store.
    ///
    /// This only needs to be called if the [`ViewBlueprint`] was created with [`Self::new`].
    ///
    /// Otherwise, incremental calls to `set_` functions will write just the necessary component
    /// update directly to the store.
    pub fn save_to_blueprint_store(&self, ctx: &ViewerContext<'_>) {
        let timepoint = ctx.store_context.blueprint_timepoint_for_writes();

        let Self {
            id,
            display_name,
            class_identifier,
            space_origin,
            contents,
            visible,
            titlebar,
            tooltips,
            defaults_path: _,
            pending_writes,
        } = self;

        let mut arch = blueprint_archetypes::ViewBlueprint::new(class_identifier.as_str())
            .with_space_origin(space_origin)
            .with_visible(*visible)
            .with_titlebar(*titlebar);

        if let Some(tooltips) = tooltips {
            arch = arch.with_tooltips(*tooltips);
        }

        if let Some(display_name) = display_name {
            arch = arch.with_display_name(display_name.clone());
        }

        // Start with the pending writes, which explicitly filtered out the `ViewBlueprint`
        // components from the top level.
        let mut deltas = pending_writes.clone();

        // Add all the additional components from the archetype
        if let Ok(chunk) = Chunk::builder(id.as_entity_path())
            .with_archetype(RowId::new(), timepoint.clone(), &arch)
            .build()
        {
            deltas.push(chunk);
        }

        contents.save_to_blueprint_store(ctx);

        ctx.command_sender()
            .send_system(SystemCommand::AppendToStore {
                store_id: ctx.store_context.blueprint.store_id().clone(),
                chunks: deltas,
            });
    }

    /// Creates a new [`ViewBlueprint`] with the same contents, but a different [`ViewId`]
    ///
    /// Also duplicates all the queries in the view.
    pub fn duplicate(&self, store_context: &ActiveStoreContext<'_>, query: &LatestAtQuery) -> Self {
        let mut pending_writes = Vec::new();
        let blueprint = store_context.blueprint;
        let blueprint_engine = blueprint.storage_engine();

        let current_path = self.entity_path();
        let new_id = ViewId::random();
        let new_path = new_id.as_entity_path();

        // Create pending write operations to duplicate the entire subtree
        // TODO(jleibs): This should be a helper somewhere.
        let bp_engine = blueprint.storage_engine();
        if let Some(tree) = bp_engine.store().entity_tree().subtree(&current_path) {
            tree.visit_children_recursively(|path| {
                let sub_path: EntityPath =
                    std::iter::chain(new_path.iter(), &path[current_path.len()..])
                        .cloned()
                        .collect();

                let chunk = Chunk::builder(sub_path)
                    .with_row(
                        RowId::new(),
                        store_context.blueprint_timepoint_for_writes(),
                        blueprint_engine
                            .store()
                            .all_components_on_timeline(query.timeline().as_ref(), path)
                            .into_iter()
                            .flat_map(|v| v.into_iter())
                            // It's important that we don't include the ViewBlueprint's components
                            // since those will be updated separately and may contain different data.
                            .filter(|component| {
                                *path != current_path
                                    || !blueprint_archetypes::ViewBlueprint::all_component_identifiers()
                                        .contains(component)
                            })
                            .filter_map(|component| {
                                let array = blueprint_engine
                                    .cache()
                                    .latest_at(re_chunk_store::ChunkTrackingMode::Report, query, path, [component])
                                    .component_batch_raw(component)?;
                                let descriptor = blueprint_engine.schema().entity_component_descriptor(path, component)?;
                                Some((descriptor, array))
                            }),
                    )
                    .build();

                if let Ok(chunk) = chunk {
                    pending_writes.push(chunk);
                }
            });
        }

        // ViewContents is saved as an archetype in the view's entity hierarchy.
        // This means, that the above already copied the view contents!
        let contents = ViewContents::new(
            new_id,
            self.class_identifier,
            self.contents.entity_path_filter().clone(),
        );

        Self {
            id: new_id,
            display_name: self.display_name.clone(),
            class_identifier: self.class_identifier,
            space_origin: self.space_origin.clone(),
            contents,
            visible: self.visible,
            titlebar: self.titlebar,
            tooltips: self.tooltips,
            defaults_path: self.defaults_path.clone(),
            pending_writes,
        }
    }

    #[expect(deprecated)]
    pub fn clear(&self, ctx: &ViewerContext<'_>) {
        // We can't delete the entity, because we need to support undo.
        // TODO(#8249): configure blueprint GC to remove this entity if all that remains is the recursive clear.
        ctx.save_blueprint_archetype(
            self.entity_path(),
            &re_sdk_types::archetypes::Clear::recursive(),
        );
    }

    #[inline]
    pub fn set_display_name(&self, ctx: &ViewerContext<'_>, name: Option<String>) {
        if name != self.display_name {
            match name {
                Some(name) => {
                    let component = Name(name.into());
                    ctx.save_blueprint_component(
                        self.entity_path(),
                        &blueprint_archetypes::ViewBlueprint::descriptor_display_name(),
                        &component,
                    );
                }
                None => {
                    ctx.clear_blueprint_component(
                        self.entity_path(),
                        blueprint_archetypes::ViewBlueprint::descriptor_display_name(),
                    );
                }
            }
        }
    }

    #[inline]
    pub fn set_origin(&self, ctx: &ViewerContext<'_>, origin: &EntityPath) {
        if origin != &self.space_origin {
            let component = ViewOrigin(origin.into());
            ctx.save_blueprint_component(
                self.entity_path(),
                &blueprint_archetypes::ViewBlueprint::descriptor_space_origin(),
                &component,
            );
        }
    }

    #[inline]
    pub fn set_visible(&self, ctx: &ViewerContext<'_>, visible: bool) {
        if visible != self.visible {
            let component = Visible::from(visible);
            ctx.save_blueprint_component(
                self.entity_path(),
                &blueprint_archetypes::ViewBlueprint::descriptor_visible(),
                &component,
            );
        }
    }

    pub fn class_identifier(&self) -> ViewClassIdentifier {
        self.class_identifier
    }

    pub fn class<'a>(
        &self,
        view_class_registry: &'a re_viewer_context::ViewClassRegistry,
    ) -> &'a dyn ViewClass {
        view_class_registry.get_class_or_log_error(self.class_identifier)
    }

    #[inline]
    pub fn entity_path(&self) -> EntityPath {
        self.id.as_entity_path()
    }

    pub fn query_range(
        &self,
        blueprint: &EntityDb,
        blueprint_query: &LatestAtQuery,
        active_timeline: Option<&Timeline>,
        view_class_registry: &ViewClassRegistry,
        view_state: &dyn ViewState,
    ) -> QueryRange {
        re_tracing::profile_function!();

        // Visual time range works with regular overrides for the most part but it's a bit special:
        // * we need it for all entities unconditionally
        // * default does not vary per visualizer
        // * can't be specified in the chunk store
        // Here, we query the visual time range that serves as the default for all entities in this space.

        let property = ViewProperty::from_archetype_with_db::<
            blueprint_archetypes::VisibleTimeRanges,
        >(blueprint, blueprint_query, self.id);
        let ranges = property.component_array::<blueprint_components::VisibleTimeRange>(
            blueprint_archetypes::VisibleTimeRanges::descriptor_ranges().component,
        );

        let time_range = active_timeline.and_then(|active_timeline| {
            ranges
                .ok()??
                .iter()
                .find(|range| range.timeline.as_str() == active_timeline.name().as_str())
                .map(|range| range.range)
        });

        time_range.map_or_else(
            || {
                let view_class = view_class_registry.get_class_or_log_error(self.class_identifier);
                view_class.default_query_range(view_state)
            },
            QueryRange::TimeRange,
        )
    }

    pub fn bundle_context_with_states<'a>(
        &'a self,
        ctx: &'a ViewerContext<'a>,
        view_states: &'a mut ViewStates,
    ) -> ViewContext<'a> {
        let class = ctx
            .view_class_registry()
            .get_class_or_log_error(self.class_identifier());
        let view_state = view_states.get_mut_or_create(ctx.store_id(), self.id, class);
        self.bundle_context_with_state(ctx, view_state)
    }

    pub fn bundle_context_with_state<'a>(
        &'a self,
        ctx: &'a ViewerContext<'a>,
        view_state: &'a dyn ViewState,
    ) -> ViewContext<'a> {
        ViewContext {
            viewer_ctx: ctx,
            view_id: self.id,
            view_class_identifier: self.class_identifier,
            space_origin: &self.space_origin,
            view_state,
            query_result: ctx.lookup_query_result(self.id),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ahash::HashSet;
    use re_log_types::TimePoint;
    use re_log_types::example_components::{MyLabel, MyPoint, MyPoints};
    use re_sdk_types::blueprint::archetypes::EntityBehavior;
    use re_test_context::TestContext;
    use re_viewer_context::{
        PerVisualizerType, ViewClassPlaceholder, VisualizableEntities, VisualizableReason,
    };

    use super::*;

    #[test]
    fn view_defaults_include_components_without_visualizers() {
        let mut test_ctx = TestContext::new();
        test_ctx.register_view_class::<ViewClassPlaceholder>();
        let view = ViewBlueprint::new_with_root_wildcard(ViewClassPlaceholder::identifier());
        let label = MyLabel("default label".to_owned());
        let chunk = Chunk::builder(ViewBlueprint::defaults_path(view.id))
            .with_archetype(
                RowId::new(),
                TimePoint::STATIC,
                &MyPoints::default().with_labels([label.clone()]),
            )
            .build()
            .unwrap();
        test_ctx
            .active_blueprint()
            .add_chunk(&Arc::new(chunk))
            .unwrap();

        let result = update_overrides(&test_ctx, &view, &PerVisualizerType::default());
        assert_eq!(
            result
                .view_defaults
                .component_mono::<MyLabel>(MyPoints::descriptor_labels().component),
            Some(label),
        );
    }

    #[test]
    fn test_visible_interactive_overrides() {
        let mut test_ctx = TestContext::new();
        let mut visualizable_entities = PerVisualizerType::<VisualizableEntities>::default();

        // Set up a store DB with some entities.
        {
            let entity_paths: Vec<EntityPath> =
                ["parent", "parent/skipped/grandchild", "parent/child"]
                    .into_iter()
                    .map(Into::into)
                    .collect();
            for entity_path in &entity_paths {
                test_ctx.log_entity(entity_path.clone(), |builder| {
                    builder.with_component_batches(
                        RowId::new(),
                        TimePoint::STATIC,
                        [(
                            MyPoints::descriptor_points(),
                            &[MyPoint::new(1.0, 2.0)] as _,
                        )],
                    )
                });
            }

            // All of them are visualizable with some arbitrary visualizer.
            visualizable_entities
                .0
                .entry("Points3D".into())
                .or_insert_with(|| {
                    VisualizableEntities(
                        entity_paths
                            .into_iter()
                            .map(|ent| (ent, VisualizableReason::Always))
                            .collect(),
                    )
                });
        }

        // Basic blueprint - a single view that queries everything.
        test_ctx.register_view_class::<ViewClassPlaceholder>();
        let view = ViewBlueprint::new_with_root_wildcard(ViewClassPlaceholder::identifier());

        struct Scenario {
            base_overrides: Vec<(EntityPath, Box<dyn re_types_core::AsComponents>)>,
            expected_hidden: HashSet<EntityPath>,
            expected_non_interactive: HashSet<EntityPath>,
        }

        let scenarios: Vec<Scenario> = vec![
            // No overrides.
            Scenario {
                base_overrides: Vec::new(),
                expected_hidden: HashSet::default(),
                expected_non_interactive: HashSet::default(),
            },
            // Set a single individual.
            Scenario {
                base_overrides: vec![(
                    "parent".into(),
                    Box::new(
                        MyPoints::default().with_labels([MyLabel("parent_individual".to_owned())]),
                    ),
                )],
                expected_hidden: HashSet::default(),
                expected_non_interactive: HashSet::default(),
            },
            // Hide everything.
            Scenario {
                base_overrides: vec![(
                    "parent".into(),
                    Box::new(EntityBehavior::new().with_visible(false)),
                )],
                expected_hidden: [
                    "parent/skipped/grandchild".into(),
                    "parent/skipped".into(),
                    "parent/child".into(),
                    "parent".into(),
                ]
                .into_iter()
                .collect(),
                expected_non_interactive: HashSet::default(),
            },
            // Hide part of the tree.
            Scenario {
                base_overrides: vec![
                    (
                        "parent".into(),
                        Box::new(EntityBehavior::new().with_visible(false)),
                    ),
                    (
                        "parent/skipped".into(),
                        Box::new(EntityBehavior::new().with_visible(true)),
                    ),
                ],
                expected_hidden: ["parent".into(), "parent/child".into()]
                    .into_iter()
                    .collect(),
                expected_non_interactive: HashSet::default(),
            },
            // Make everything non-interactive.
            Scenario {
                base_overrides: vec![(
                    "parent".into(),
                    Box::new(EntityBehavior::new().with_interactive(false)),
                )],
                expected_hidden: HashSet::default(),
                expected_non_interactive: [
                    "parent/skipped/grandchild".into(),
                    "parent/skipped".into(),
                    "parent/child".into(),
                    "parent".into(),
                ]
                .into_iter()
                .collect(),
            },
            // Make part of the tree non-interactive.
            Scenario {
                base_overrides: vec![
                    (
                        "parent".into(),
                        Box::new(EntityBehavior::new().with_interactive(false)),
                    ),
                    (
                        "parent/skipped".into(),
                        Box::new(EntityBehavior::new().with_interactive(true)),
                    ),
                ],
                expected_hidden: HashSet::default(),
                expected_non_interactive: ["parent".into(), "parent/child".into()]
                    .into_iter()
                    .collect(),
            },
        ];

        for (
            i,
            Scenario {
                base_overrides,
                expected_hidden,
                expected_non_interactive,
            },
        ) in scenarios.into_iter().enumerate()
        {
            let blueprint_store = test_ctx.active_blueprint();

            // Reset blueprint store for each scenario.
            {
                let blueprint_entities = blueprint_store
                    .sorted_entity_paths()
                    .map(|path| (*path).clone())
                    .collect::<Vec<_>>();
                for entity_path in blueprint_entities {
                    blueprint_store.drop_entity_path(&entity_path);
                }
            };

            let mut add_to_blueprint =
                |path: &EntityPath, archetype: &dyn re_types_core::AsComponents| {
                    let chunk = Chunk::builder(path.clone())
                        .with_archetype(RowId::new(), TimePoint::STATIC, archetype)
                        .build()
                        .unwrap();

                    blueprint_store.add_chunk(&Arc::new(chunk)).unwrap();
                };

            // log override components as instructed.
            for (entity_path, batch) in base_overrides {
                let base_override_path =
                    ViewContents::base_override_path_for_entity(view.id, &entity_path);
                add_to_blueprint(&base_override_path, batch.as_ref());
            }

            let query_result = update_overrides(&test_ctx, &view, &visualizable_entities.as_ref());

            query_result.tree.visit(&mut |node| {
                let result = &node.data_result;

                assert_eq!(
                    result.is_visible(),
                    !expected_hidden.contains(&result.entity_path),
                    "Scenario {i}, {}",
                    result.entity_path
                );
                assert_eq!(
                    result.is_interactive(),
                    !expected_non_interactive.contains(&result.entity_path),
                    "Scenario {i}, {}",
                    result.entity_path
                );

                true
            });
        }
    }

    fn update_overrides(
        test_ctx: &TestContext,
        view: &ViewBlueprint,
        visualizable_entities: &PerVisualizerType<&VisualizableEntities>,
    ) -> re_viewer_context::DataQueryResult {
        let mut result = None;

        test_ctx.run_in_egui_central_panel(|ctx, _ui| {
            let mut view_states = ViewStates::default();
            let view_state = view_states.get_mut_or_create(
                ctx.store_id(),
                view.id,
                ctx.view_class_registry()
                    .class(view.class_identifier())
                    .expect("view class should be registered"),
            );

            let query_range = view.query_range(
                ctx.blueprint_db(),
                ctx.blueprint_query(),
                ctx.time_ctrl.timeline(),
                ctx.view_class_registry(),
                view_state,
            );

            result = Some(view.contents.build_data_result_tree(
                ctx.store_context,
                ctx.time_ctrl.timeline(),
                &test_ctx.view_class_registry,
                &test_ctx.blueprint_query,
                &query_range,
                visualizable_entities,
                ctx.indicated_entities_per_visualizer,
            ));
        });

        result.expect("result should be set with a processed query result")
    }
}
