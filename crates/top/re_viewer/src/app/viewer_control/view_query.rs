//! `query_view_latest_at`: reads components of an entity the way a view sees them.

use std::borrow::Cow;

use re_chunk_store::LatestAtQuery;
use re_entity_db::EntityDb;
use re_log_channel::ViewerControlError;
use re_log_types::{EntityPath, TimeInt, TimelineName};
use re_protos::common::v1alpha1::TimeType as ProtoTimeType;
use re_protos::viewer_control::v1alpha1::{
    QueriedComponent, QueryViewLatestAtRequest, QueryViewLatestAtResponse, TimeCursor,
};
use re_sdk_types::blueprint::components::VisualizerInstructionId;
use re_types_core::ComponentIdentifier;
use re_viewer_context::{
    AppContext, DataResult, DragAndDropManager, ItemCollection, StoreHub, TimeControl, ViewContext,
    ViewStates, ViewerContext,
};
use re_viewport_blueprint::{ViewContents, ViewportBlueprint};

use crate::app::AppCore;

/// A parsed [`QueryViewLatestAtRequest`].
struct Request {
    view_id: re_viewer_context::ViewId,
    entity_path: EntityPath,
    components: Vec<ComponentIdentifier>,
    instruction_id: Option<VisualizerInstructionId>,
    timeline: Option<TimelineName>,
    time: Option<TimeInt>,
}

impl Request {
    /// Parses a [`QueryViewLatestAtRequest`] into a [`Request`].
    fn parse(request: QueryViewLatestAtRequest) -> Result<Self, ViewerControlError> {
        let QueryViewLatestAtRequest {
            view_id,
            entity_path,
            components,
            timeline,
            time,
            visualizer_instruction_id,
        } = request;

        let instruction_id = visualizer_instruction_id
            .map(|id| {
                uuid::Uuid::parse_str(&id.uuid)
                    .map(|uuid| VisualizerInstructionId(uuid.into()))
                    .map_err(|err| {
                        ViewerControlError::invalid_argument(format!(
                            "Invalid visualizer instruction UUID: {err}"
                        ))
                    })
            })
            .transpose()?;
        let view_id = uuid::Uuid::parse_str(&view_id).map_err(|err| {
            ViewerControlError::invalid_argument(format!("`view_id` is not a UUID: {err}"))
        })?;
        let entity_path = EntityPath::parse_strict(&entity_path).map_err(|err| {
            ViewerControlError::invalid_argument(format!("Invalid `entity_path`: {err}"))
        })?;
        let components = components
            .iter()
            .map(|component| {
                ComponentIdentifier::try_new(component).map_err(|err| {
                    ViewerControlError::invalid_argument(format!("Invalid component: {err}"))
                })
            })
            .collect::<Result<_, _>>()?;
        let timeline = timeline
            .map(|timeline| {
                TimelineName::try_new(&timeline.name).map_err(|err| {
                    ViewerControlError::invalid_argument(format!("Invalid `timeline`: {err}"))
                })
            })
            .transpose()?;

        Ok(Self {
            view_id: view_id.into(),
            instruction_id,
            entity_path,
            components,
            timeline,
            time: time.map(|time| TimeInt::saturated_temporal_i64(time.time)),
        })
    }
}

impl AppCore {
    pub fn query_view_latest_at(
        &mut self,
        store_hub: &StoreHub,
        egui_ctx: &egui::Context,
        request: QueryViewLatestAtRequest,
    ) -> Result<QueryViewLatestAtResponse, ViewerControlError> {
        re_tracing::profile_function!();

        let request = Request::parse(request)?;

        let route = self.navigation.routes.current();

        let no_recording = || ViewerControlError::failed_precondition("No recording is shown");
        let time_ctrl = self
            .route_time_snapshot(store_hub, route)
            .ok_or_else(no_recording)?;
        let storage_context = store_hub.storage_context();
        let store_context = store_hub
            .active_store_context(route, &time_ctrl)
            .ok_or_else(no_recording)?;

        let render_ctx = crate::app::read_render_context(self.egui_renderer.as_deref())
            .ok_or_else(|| ViewerControlError::internal("The viewer has no render context"))?;

        let blueprint_query = self
            .stores
            .blueprint_query_for_viewer(&self.state.app_options, Some(store_context.blueprint));
        let reflection = self.registries.reflection.read();
        let drag_and_drop_manager = DragAndDropManager::new(ItemCollection::default()); // Can't drag and drop things during a logic step.
        let registering_files = Default::default(); // Can't register files during a logic step.

        // TODO(andreas): Share this and the following context-building steps when another caller needs them.
        //
        // The logic pass must keep renderer and reflection guards alive.
        // In contrast, `route_ui` (our main render routine) already holds those resources and
        // mutates panel state while borrowing other AppCore fields.
        // Borrowing all of AppCore for a shared constructor prevents those disjoint borrows.
        let app_ctx = AppContext {
            is_test: self.startup.app_env.is_test(),
            app_options: &self.state.app_options,
            reflection: &reflection,
            egui_ctx,
            render_ctx: &render_ctx,
            command_sender: &self.command_sender,
            connection_registry: &self.connections.registry,
            registering_files: &registering_files,
            last_loading_error: self.loading_errors.by_source(),
            storage_context: &storage_context,
            blueprint_undo_states: &self.stores.blueprint_undo_state,
            trusted_blueprints: &self.state.trusted_blueprints,
            active_store_context: Some(&store_context),
            app_caches: &self.app_caches,
            audio_output: self.audio_output.playback(),
            component_ui_registry: &self.registries.component_uis,
            view_class_registry: &self.registries.view_classes,
            component_fallback_registry: &self.registries.component_fallbacks,
            route,
            selection_state: &self.selection_state,
            focused_item: &self.focused_item,
            drag_and_drop_manager: &drag_and_drop_manager,
            connected_receivers: &self.rx_log,
            viewer_events: &self.event_dispatcher.events,
            auth_context: self.connections.auth.as_ref(),
            login_enabled: self.startup.options.login_enabled(),
            login_signed_in_url: self
                .startup
                .options
                .login
                .as_ref()
                .map(|login| &login.signed_in_url),
        };

        query_with_app_context(
            app_ctx,
            &blueprint_query,
            &self.stores.blueprint_time_control,
            &mut self.view_states,
            request,
        )
    }
}

fn query_with_app_context(
    app_ctx: AppContext<'_>,
    blueprint_query: &LatestAtQuery,
    blueprint_time_ctrl: &TimeControl,
    view_states: &mut ViewStates,
    request: Request,
) -> Result<QueryViewLatestAtResponse, ViewerControlError> {
    let store_context = app_ctx
        .active_store_context
        .ok_or_else(|| ViewerControlError::failed_precondition("No recording is shown"))?;
    let viewport = ViewportBlueprint::from_db(store_context.blueprint, blueprint_query);

    let view_id = request.view_id;
    let view = viewport.view(&view_id).ok_or_else(|| {
        ViewerControlError::not_found(format!("No view with id {}", view_id.uuid()))
    })?;
    let visualizable = store_context
        .caches
        .visualizable_entities_for_visualizer_systems();
    let indicated = store_context.caches.indicated_entities_per_visualizer();

    // Should have almost never any effect, but if we haven't drawn yet there may be no view state.
    view_states.ensure_state_exists(
        store_context.recording.store_id(),
        view.id,
        view.class(app_ctx.view_class_registry),
    );

    // Query results are cached per view across frames.
    let query_results = re_viewport_blueprint::query_results_for_views(
        store_context,
        app_ctx.app_caches,
        [view],
        app_ctx.view_class_registry,
        blueprint_query,
        view_states,
        &visualizable,
        &indicated,
    );
    let ctx = ViewerContext {
        app_ctx,
        store_context,
        time_ctrl: store_context.time_ctrl,
        blueprint_time_ctrl,
        blueprint_query,
        visualizable_entities_per_visualizer: &visualizable,
        indicated_entities_per_visualizer: &indicated,
        query_results: &query_results,
        active_tables: None,
    };
    let view_ctx = view.bundle_context_with_states(&ctx, view_states);
    query_with_view_context(&view_ctx, request)
}

fn query_with_view_context(
    view_ctx: &ViewContext<'_>,
    request: Request,
) -> Result<QueryViewLatestAtResponse, ViewerControlError> {
    let ctx = view_ctx.viewer_ctx;
    let (query, time_cursor) = resolve_time(
        ctx.recording(),
        ctx.time_ctrl,
        request.timeline,
        request.time,
    )?;
    let data_result = data_result_for_entity(view_ctx, request.entity_path);
    let instruction =
        resolve_visualizer_instruction(&data_result, request.instruction_id, view_ctx.view_id)?;

    let results = re_view::latest_at_with_blueprint_resolved_data(
        view_ctx,
        &query,
        &data_result,
        request.components.iter().copied(),
        instruction,
    );

    let components = encode_components(&results, request.components, ctx.reflection())?;
    Ok(QueryViewLatestAtResponse {
        time: Some(time_cursor),
        components,
        awaiting_data: results.any_missing_chunks(),
    })
}

fn data_result_for_entity<'a>(
    view_ctx: &ViewContext<'a>,
    entity_path: EntityPath,
) -> Cow<'a, DataResult> {
    if let Some(result) = view_ctx
        .query_result
        .tree
        .lookup_result_by_path(entity_path.hash())
    {
        return Cow::Borrowed(result);
    }

    // Outside the tree, view defaults still apply, but there is no visualizer assignment.
    Cow::Owned(DataResult {
        override_base_path: ViewContents::base_override_path_for_entity(
            view_ctx.view_id,
            &entity_path,
        ),
        entity_path,
        any_visualizers_available: false,
        visualizer_instructions: Vec::new(),
        tree_prefix_only: false,
        visible: true,
        interactive: false,
        query_range: re_viewer_context::QueryRange::LatestAt,
    })
}

fn resolve_visualizer_instruction(
    data_result: &DataResult,
    instruction_id: Option<VisualizerInstructionId>,
    view_id: re_viewer_context::ViewId,
) -> Result<Option<&re_viewer_context::VisualizerInstruction>, ViewerControlError> {
    let Some(id) = instruction_id else {
        return Ok(None);
    };
    let instruction = data_result
        .visualizer_instructions
        .iter()
        .find(|instruction| instruction.id == id)
        .ok_or_else(|| {
            ViewerControlError::not_found(format!(
                "No instruction {id} for {} in view {}",
                data_result.entity_path,
                view_id.uuid()
            ))
        })?;
    Ok(Some(instruction))
}

fn encode_components(
    results: &re_view::BlueprintResolvedLatestAtResults<'_>,
    components: Vec<ComponentIdentifier>,
    reflection: &re_types_core::reflection::Reflection,
) -> Result<Vec<QueriedComponent>, ViewerControlError> {
    let mut encoded = Vec::new();
    for component in components {
        let Some((source, chunk)) = results.get_unit_chunk_with_source(component, true) else {
            continue;
        };
        let chunk = match chunk {
            Ok(Some(chunk)) => chunk,
            // TODO(RR-3840): Include viewer heuristics when resolving the default source.
            Ok(None) => continue,
            Err(err) if err.is_data_temporarily_unavailable() => continue,
            Err(err) => {
                return Err(ViewerControlError::internal(format!(
                    "Failed to resolve {component}: {err}"
                )));
            }
        };
        let Some(descriptor) = chunk.components().get_descriptor(component) else {
            continue;
        };
        let Some(batch) = chunk.component_batch_raw(component) else {
            continue;
        };

        // Remapping casts the data to the target type but leaves the chunk descriptor untyped.
        let descriptor = if let re_viewer_context::VisualizerComponentSource::Sources(_) = source
            && !source.is_identity_mapping(component)
            && let Some(target) = reflection.component_identifiers.get(&component)
        {
            target.descriptor()
        } else {
            descriptor
        };
        // TODO(RR-6626): Support non-JSON gRPC replies and native typed arrays in JavaScript for large batches.
        let instances = re_arrow_json::json_instances_from_component_batch(
            descriptor,
            batch,
            &reflection.components,
        )
        .map_err(|err| {
            ViewerControlError::internal(format!("Failed to encode {component} as JSON: {err}"))
        })?;

        encoded.push(QueriedComponent {
            component: component.to_string(),
            json: serde_json::Value::Array(instances).to_string(),
        });
    }

    Ok(encoded)
}

/// The query for the requested timeline and time, and where it reads, for the response.
///
/// What the request leaves out comes from the time cursor.
fn resolve_time(
    recording: &EntityDb,
    time_ctrl: &TimeControl,
    timeline: Option<TimelineName>,
    time: Option<TimeInt>,
) -> Result<(LatestAtQuery, TimeCursor), ViewerControlError> {
    let name = timeline.unwrap_or_else(|| *time_ctrl.timeline_name());
    let time_type = recording.storage_engine().schema().time_column_type(&name);
    // Direct reads deliver one manifest per segment layer, so a later layer can introduce the timeline.
    // Therefore, recording.is_downloading_first_part_of_manifest is not enough.
    if timeline.is_some() && time_type.is_none() && !recording.is_downloading_manifest() {
        return Err(ViewerControlError::not_found(format!(
            "The recording has no timeline {name:?}"
        )));
    }
    let time = time.or_else(|| time_ctrl.time_for_timeline(name).map(|time| time.floor()));

    let time_cursor = TimeCursor {
        timeline: Some(name.into()),
        time_type: time_type.map(|typ| ProtoTimeType::from(typ) as i32),
        time: time.map(|time| time.as_i64().into()),
    };
    // Without a time, read the latest data.
    let query = LatestAtQuery::new(name, time.unwrap_or(TimeInt::MAX));
    Ok((query, time_cursor))
}

#[cfg(test)]
mod tests {
    use re_log_channel::ViewerControlErrorCode;
    use re_log_types::{TimePoint, build_frame_nr};
    use re_protos::viewer_control::v1alpha1::Uuid;
    use re_sdk_types::archetypes::{Points2D, SeriesLines};
    use re_sdk_types::components::Color;
    use re_test_context::{TestContext, VisualizerBlueprintContext as _};
    use re_test_viewport::TestContextExt as _;
    use re_view_spatial::SpatialView2D;
    use re_viewer_context::{BlueprintContext as _, ViewClass as _, ViewId};
    use re_viewport_blueprint::ViewBlueprint;

    use serde_json::json;

    use super::*;

    fn points_request(view_id: ViewId) -> QueryViewLatestAtRequest {
        QueryViewLatestAtRequest {
            view_id: view_id.uuid().to_string(),
            entity_path: "points".to_owned(),
            components: [
                "Points2D:positions",
                "Points2D:colors",
                "Points2D:radii",
                "SeriesLines:colors",
            ]
            .map(str::to_owned)
            .into(),
            ..Default::default()
        }
    }

    fn query(
        test_context: &TestContext,
        request: QueryViewLatestAtRequest,
    ) -> Result<QueryViewLatestAtResponse, ViewerControlError> {
        let request = Request::parse(request)?;
        test_context.run_once_in_egui_central_panel(|ctx, _ui| {
            query_with_app_context(
                ctx.app_ctx.clone(),
                ctx.blueprint_query,
                ctx.blueprint_time_ctrl,
                &mut test_context.view_states.lock(),
                request,
            )
        })
    }

    fn values(response: &QueryViewLatestAtResponse) -> Vec<(&str, serde_json::Value)> {
        response
            .components
            .iter()
            .map(|component| {
                (
                    component.component.as_str(),
                    serde_json::from_str(&component.json)
                        .expect("component instances must be JSON"),
                )
            })
            .collect()
    }

    /// An unscoped query ignores instruction overrides but returns view defaults, even for
    /// components that no visualizer in the view reads.
    #[test]
    fn only_the_assigned_instruction_applies_its_color_override() {
        let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
        test_context.log_entity("points", |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &Points2D::new([(1.0, 2.0)]).with_colors([Color::from_rgb(255, 0, 0)]),
            )
        });
        let instruction = VisualizerInstructionId::new_deterministic(&"points".into(), 0);
        let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
            let view = ViewBlueprint::new_with_root_wildcard(SpatialView2D::identifier());
            ctx.save_visualizers(
                &"points".into(),
                view.id,
                [&Points2D::update_fields().with_colors([Color::from_rgb(0, 255, 0)])],
            );
            let blue = Color::from_rgb(0, 0, 255);
            ctx.save_blueprint_archetype(
                view.defaults_path.clone(),
                &Points2D::update_fields().with_colors([blue]),
            );
            ctx.save_blueprint_archetype(
                view.defaults_path.clone(),
                &SeriesLines::update_fields().with_colors([blue]),
            );
            blueprint.add_view_at_root(view)
        });

        let mut request = points_request(view_id);
        let response = query(&test_context, request.clone()).unwrap();
        assert!(!response.awaiting_data);
        assert_eq!(
            values(&response),
            [
                ("Points2D:positions", json!([[1.0, 2.0]])),
                ("Points2D:colors", json!(["#ff0000"])),
                ("SeriesLines:colors", json!(["#0000ff"])),
            ]
        );

        request.visualizer_instruction_id = Some(Uuid {
            uuid: instruction.to_string(),
        });
        let scoped = query(&test_context, request.clone()).unwrap();
        assert!(values(&scoped).contains(&("Points2D:colors", json!(["#00ff00"]))));

        request.visualizer_instruction_id = Some(Uuid {
            uuid: VisualizerInstructionId::new_random().to_string(),
        });
        assert_eq!(
            query(&test_context, request).unwrap_err().code,
            ViewerControlErrorCode::NotFound
        );
    }

    /// The view filter controls visualizer assignment, not access to recorded values or view defaults.
    #[test]
    fn entity_outside_view_reads_recording_and_defaults_without_an_instruction() {
        let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
        test_context.log_entity("points", |builder| {
            builder.with_archetype_auto_row(TimePoint::STATIC, &Points2D::new([(1.0, 2.0)]))
        });
        let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
            let view = ViewBlueprint::new(
                SpatialView2D::identifier(),
                re_viewer_context::RecommendedView::new_subtree("elsewhere"),
            );
            ctx.save_blueprint_archetype(
                view.defaults_path.clone(),
                &Points2D::update_fields().with_colors([Color::from_rgb(0, 255, 0)]),
            );
            blueprint.add_view_at_root(view)
        });
        let mut request = points_request(view_id);
        let response = query(&test_context, request.clone()).unwrap();
        assert_eq!(
            values(&response),
            [
                ("Points2D:positions", json!([[1.0, 2.0]])),
                ("Points2D:colors", json!(["#00ff00"])),
            ]
        );
        assert!(!response.awaiting_data);

        request.visualizer_instruction_id = Some(Uuid {
            uuid: VisualizerInstructionId::new_deterministic(&"points".into(), 0).to_string(),
        });
        assert_eq!(
            query(&test_context, request).unwrap_err().code,
            ViewerControlErrorCode::NotFound
        );
    }

    #[test]
    fn pending_manifest_then_pending_ancestor_annotations() {
        use re_sdk_types::archetypes::AnnotationContext;

        let mut ctx = TestContext::new_with_view_class::<SpatialView2D>();
        ctx.log_entity("/", |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &AnnotationContext::new([(1, "inherited")]),
            )
        });
        ctx.log_entity("scene/points", |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &Points2D::new([(1.0, 2.0)]).with_class_ids([1]),
            )
        });
        let view_id = ctx.setup_viewport_blueprint(|ctx, blueprint| {
            let view = ViewBlueprint::new_with_root_wildcard(SpatialView2D::identifier());
            ctx.save_visualizers(&"scene/points".into(), view.id, [&Points2D::default()]);
            blueprint.add_view_at_root(view)
        });
        // The root label is loaded. The partial manifest lists a nearer context at /scene, but its chunk is not loaded.
        let ancestor = re_chunk::Chunk::builder("scene")
            .with_archetype_auto_row(TimePoint::STATIC, &AnnotationContext::new([(1, "one")]))
            .build()
            .unwrap();
        ctx.add_rrd_manifest_part(
            re_chunk_index::RrdManifest::build_in_memory_from_chunks(
                ctx.active_store_id(),
                [&ancestor].into_iter(),
            )
            .unwrap(),
        );

        // A partial manifest cannot rule out the requested timeline.
        let mut request = points_request(view_id);
        request.entity_path = "scene/points".to_owned();
        request.components = vec!["Points2D:positions".to_owned()];
        request.timeline = Some(TimelineName::from_static_str("unknown").into());
        assert!(query(&ctx, request.clone()).unwrap().awaiting_data);

        // Once the manifest is complete, the unknown timeline must return NOT_FOUND.
        ctx.store_hub
            .get_mut()
            .entity_db_mut(&ctx.recording_store_id)
            .unwrap()
            .mark_rrd_manifest_complete();
        assert_eq!(
            query(&ctx, request.clone()).unwrap_err().code,
            ViewerControlErrorCode::NotFound
        );

        // On the default timeline, positions do not depend on the missing context.
        request.timeline = None;
        request.visualizer_instruction_id = Some(Uuid {
            uuid: VisualizerInstructionId::new_deterministic(&"scene/points".into(), 0).to_string(),
        });
        assert!(!query(&ctx, request.clone()).unwrap().awaiting_data);

        // The label inherits the root value, but remains pending and requests the nearer context.
        request.components = vec!["Points2D:labels".to_owned()];
        let pending = query(&ctx, request.clone()).unwrap();
        assert!(pending.awaiting_data);
        assert_eq!(
            values(&pending),
            [("Points2D:labels", json!(["inherited"]))]
        );
        {
            let hub = ctx.store_hub.get_mut();
            let db = hub.entity_db(&ctx.recording_store_id).unwrap();
            let engine = db.storage_engine();
            let store = engine.store();
            assert!(
                store
                    .tracked_chunk_ids()
                    .missing_virtual
                    .keys()
                    .any(|id| { store.find_root_chunks(id).contains(&ancestor.id()) })
            );
        }

        // Loading /scene replaces the inherited label and clears the pending flag.
        ctx.add_chunks(std::iter::once(ancestor));
        let loaded = query(&ctx, request).unwrap();
        assert!(!loaded.awaiting_data);
        assert_eq!(values(&loaded), [("Points2D:labels", json!(["one"]))]);
    }

    /// A chunk listed in the manifest but not loaded is pending; a loaded chunk after the query time is not.
    #[test]
    fn a_mapped_source_without_data_does_not_hide_other_components() {
        use re_sdk_types::VisualizableArchetype as _;
        use re_sdk_types::blueprint::encodings::VisualizerComponentMapping;

        let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
        test_context.log_entity("points", |builder| {
            builder.with_archetype_auto_row(TimePoint::STATIC, &Points2D::new([(1.0, 2.0)]))
        });
        let colors = re_chunk::Chunk::builder("points")
            .with_archetype_auto_row(
                [build_frame_nr(5)],
                &SeriesLines::update_fields().with_colors([Color::from_rgb(0, 255, 0)]),
            )
            .build()
            .unwrap();
        test_context.add_rrd_manifest(
            re_chunk_index::RrdManifest::build_in_memory_from_chunks(
                test_context.active_store_id(),
                std::iter::once(&colors),
            )
            .unwrap(),
        );
        let instruction = VisualizerInstructionId::new_deterministic(&"points".into(), 0);
        let view_id = test_context.setup_viewport_blueprint(|ctx, blueprint| {
            let view = ViewBlueprint::new_with_root_wildcard(SpatialView2D::identifier());
            ctx.save_visualizers(
                &"points".into(),
                view.id,
                [Points2D::default().visualizer().with_mappings([
                    VisualizerComponentMapping::new_source_component(
                        "Points2D:colors",
                        "SeriesLines:colors",
                    )
                    .into(),
                ])],
            );
            blueprint.add_view_at_root(view)
        });
        let query_frame = |ctx: &TestContext, frame: i64| {
            query(
                ctx,
                QueryViewLatestAtRequest {
                    timeline: Some(TimelineName::from_static_str("frame_nr").into()),
                    time: Some(frame.into()),
                    visualizer_instruction_id: Some(Uuid {
                        uuid: instruction.to_string(),
                    }),
                    ..points_request(view_id)
                },
            )
            .unwrap()
        };
        let pending = query_frame(&test_context, 5);
        assert_eq!(
            values(&pending),
            [("Points2D:positions", json!([[1.0, 2.0]]))]
        );
        assert!(pending.awaiting_data);

        test_context.add_chunks(std::iter::once(colors));
        let before = query_frame(&test_context, 2);
        assert_eq!(values(&before), values(&pending));
        assert!(!before.awaiting_data);
        let loaded = query_frame(&test_context, 5);
        assert_eq!(
            values(&loaded),
            [
                ("Points2D:positions", json!([[1.0, 2.0]])),
                ("Points2D:colors", json!(["#00ff00"])),
                ("SeriesLines:colors", json!(["#00ff00"]))
            ]
        );
        assert!(!loaded.awaiting_data);
    }

    /// The response reports the requested or cursor time, not the timestamp of the sample.
    /// Without either time, the query returns the latest sample and leaves the response time unset.
    #[test]
    fn reads_latest_without_a_cursor_and_prefers_requested_time_to_cursor_time() {
        let mut test_context = TestContext::new_with_view_class::<SpatialView2D>();
        for (frame, color) in [
            (1, Color::from_rgb(255, 0, 0)),
            (5, Color::from_rgb(0, 255, 0)),
        ] {
            test_context.log_entity("points", |builder| {
                builder.with_archetype_auto_row(
                    [build_frame_nr(frame)],
                    &Points2D::new([(1.0, 2.0)]).with_colors([color]),
                )
            });
        }
        let view_id = test_context.setup_viewport_blueprint(|_ctx, blueprint| {
            blueprint.add_view_at_root(ViewBlueprint::new_with_root_wildcard(
                SpatialView2D::identifier(),
            ))
        });
        let timeline = TimelineName::from_static_str("frame_nr");
        let mut request = QueryViewLatestAtRequest {
            components: vec!["Points2D:colors".to_owned()],
            timeline: Some(timeline.into()),
            ..points_request(view_id)
        };
        let assert_sample = |request, time: Option<i64>, color: &str| {
            let response = query(&test_context, request).unwrap();
            assert_eq!(
                response.time,
                Some(TimeCursor {
                    timeline: Some(timeline.into()),
                    time_type: Some(ProtoTimeType::Sequence as i32),
                    time: time.map(Into::into),
                })
            );
            assert_eq!(values(&response), [("Points2D:colors", json!([color]))]);
        };
        assert_sample(request.clone(), None, "#00ff00");

        test_context.set_active_timeline(timeline);
        test_context.set_time(2_i64);
        request.timeline = None;
        assert_sample(request.clone(), Some(2), "#ff0000");

        request.time = Some(6.into());
        assert_sample(request, Some(6), "#00ff00");

        let err = query(
            &test_context,
            QueryViewLatestAtRequest {
                timeline: Some(TimelineName::from_static_str("unknown").into()),
                ..points_request(view_id)
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ViewerControlErrorCode::NotFound);
    }

    /// An invalid UUID is a request error, distinct from a valid ID with no matching instruction.
    #[test]
    fn malformed_instruction_id_is_an_invalid_argument() {
        let request = QueryViewLatestAtRequest {
            visualizer_instruction_id: Some(Uuid {
                uuid: "not-a-uuid".to_owned(),
            }),
            ..points_request(ViewId::random())
        };
        let Err(err) = Request::parse(request) else {
            panic!("accepted malformed instruction ID")
        };
        assert_eq!(err.code, ViewerControlErrorCode::InvalidArgument);
    }

    /// A valid view ID must resolve in the blueprint before the query can return component data.
    #[test]
    fn an_unknown_view_is_not_found() {
        let test_context = TestContext::new_with_view_class::<SpatialView2D>();
        let err = query(&test_context, points_request(ViewId::random())).unwrap_err();
        assert_eq!(err.code, ViewerControlErrorCode::NotFound);
    }
}
