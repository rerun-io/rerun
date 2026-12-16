use re_sdk_types::blueprint::archetypes::WebViewContent;
use re_sdk_types::components::Text;
use re_test_context::TestContext;
use re_test_viewport::TestContextExt as _;
use re_view_web::WebView;
use re_viewer_context::{RecommendedView, ViewClass as _, ViewerReportSeverity};
use re_viewport_blueprint::{ViewBlueprint, ViewProperty};

#[test]
fn invalid_url_report_persists_until_url_is_removed() {
    let mut context = TestContext::new_with_view_class::<WebView>();
    let view_id = context.setup_viewport_blueprint(|ctx, blueprint| {
        let view = ViewBlueprint::new(WebView::identifier(), RecommendedView::root());
        ViewProperty::from_archetype_for_view::<WebViewContent>(ctx, view.id)
            .save_blueprint_component(
                ctx,
                &WebViewContent::descriptor_url(),
                &Text::from("about:blank"),
            );
        blueprint.add_view_at_root(view)
    });

    let egui_ctx = egui::Context::default();
    let render_frame = |context: &TestContext| {
        egui_ctx
            .run_ui(Default::default(), |ui| {
                context.run_with_single_view(ui, view_id);
            })
            .drop_without_applying_deltas();
    };
    for _ in 0..2 {
        render_frame(&context);
        let states = context.view_states.lock();
        let reports = states.view_reports(&context.recording_store_id, view_id);
        let [report] = reports else {
            panic!("expected one URL error, got {reports:?}")
        };
        assert_eq!(report.severity, ViewerReportSeverity::Error);
        assert_eq!(report.summary, "Invalid web view URL");
    }

    context.setup_viewport_blueprint(|ctx, _| {
        ViewProperty::from_archetype_for_view::<WebViewContent>(ctx, view_id)
            .clear_blueprint_component(ctx, WebViewContent::descriptor_url());
    });
    render_frame(&context);
    assert!(
        context
            .view_states
            .lock()
            .view_reports(&context.recording_store_id, view_id)
            .is_empty()
    );
}
