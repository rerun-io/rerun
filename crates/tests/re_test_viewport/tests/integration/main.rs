mod heuristics;
mod show_hide_in_all_views;
mod time_axis;
mod view_query_tests;

/// Test that `TestContext::edit_selection` works as expected, aka. its side effects are visible
/// from `TestContext::run`.
#[test]
fn test_edit_selection() {
    let test_context = re_test_context::TestContext::new();

    let item = re_viewer_context::Item::InstancePath(re_entity_db::InstancePath::entity_all(
        "/entity/path",
    ));

    test_context.edit_selection(|selection_state| {
        selection_state.set_selection(item.clone());
    });

    test_context.run_in_egui_central_panel(|ctx, _| {
        assert_eq!(
            ctx.selection_state().selected_items().single_item(),
            Some(&item)
        );
    });
}
