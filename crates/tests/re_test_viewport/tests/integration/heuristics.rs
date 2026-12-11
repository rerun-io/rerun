use re_log_types::example_components::MyPoint;
use re_test_viewport::{TestSystem, TestView};
use re_viewer_context::{HeuristicsBlueprintCtx, ViewSpawnContext, suggest_view_for_each_entity};
use re_viewport_blueprint::ViewportBlueprint;

/// The heuristics enable themselves and spawn a view in a new blueprint, which doesn't count as
/// edited. The blueprint counts as edited once the user writes to it.
#[test]
fn heuristics_writes_dont_edit_blueprint() {
    use re_log_types::TimePoint;
    use re_test_context::TestContext;

    let mut test_context = TestContext::new_with_view_class::<TestView>();
    test_context.log_entity("points", |builder| {
        builder.with_archetype_auto_row(
            TimePoint::STATIC,
            &re_log_types::example_components::MyPoints::new([MyPoint::new(1.0, 2.0)]),
        )
    });
    let egui_ctx = egui::Context::default();
    let blueprint_id = test_context.active_blueprint().store_id().clone();
    let is_edited = |test_context: &TestContext| {
        test_context.with_blueprint_ctx(|_, hub| hub.is_blueprint_edited(&blueprint_id))
    };

    test_context.run(&egui_ctx, |ctx| {
        let viewport = ViewportBlueprint::from_db(ctx.blueprint_db(), ctx.blueprint_query);
        let heuristics_ctx = HeuristicsBlueprintCtx(ctx);
        viewport.set_auto_layout(true, &heuristics_ctx);
        viewport.set_auto_views(true, &heuristics_ctx);
        viewport.spawn_heuristic_views(ctx);
        viewport.save_to_blueprint_store(ctx);
    });
    test_context.handle_system_commands(&egui_ctx);

    let blueprint_query = test_context.blueprint_query.clone();
    let viewport = ViewportBlueprint::from_db(test_context.active_blueprint(), &blueprint_query);
    assert_eq!(viewport.views.len(), 1);
    assert!(!is_edited(&test_context));

    test_context.run(&egui_ctx, |ctx| {
        let viewport = ViewportBlueprint::from_db(ctx.blueprint_db(), ctx.blueprint_query);
        viewport.set_auto_layout(false, ctx);
    });
    test_context.handle_system_commands(&egui_ctx);

    assert!(is_edited(&test_context));
}

/// Property entities, including their descendants, must not trigger automatic recommendations,
/// but remain eligible when the user explicitly requests a view.
#[test]
fn suggest_view_for_each_entity_respects_spawn_context() {
    use re_log_types::{EntityPath, TimePoint};
    use re_test_context::TestContext;

    let mut test_context = TestContext::new_with_view_class::<TestView>();
    let entities = [
        EntityPath::properties(),
        EntityPath::properties().join(&"child".into()),
        EntityPath::from("points"),
    ];
    for entity in &entities {
        test_context.log_entity(entity.clone(), |builder| {
            builder.with_archetype_auto_row(
                TimePoint::STATIC,
                &re_log_types::example_components::MyPoints::new([MyPoint::new(1.0, 2.0)]),
            )
        });
    }

    test_context.run(&egui::Context::default(), |ctx| {
        let automatic =
            suggest_view_for_each_entity::<TestSystem>(ctx, ViewSpawnContext::Automatic).into_vec();
        assert_eq!(automatic.len(), 1);
        assert_eq!(automatic[0].origin, EntityPath::from("points"));

        let explicit_creation =
            suggest_view_for_each_entity::<TestSystem>(ctx, ViewSpawnContext::Explicit).into_vec();
        assert_eq!(explicit_creation.len(), entities.len());
        for entity in entities {
            assert!(explicit_creation.iter().any(|view| view.origin == entity));
        }
    });
}
