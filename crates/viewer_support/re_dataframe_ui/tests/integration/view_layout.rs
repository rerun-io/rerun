//! Test the view layout of the `DataFusionTableWidget`.

use crate::common;

use std::sync::Arc;

use arrow::array::{
    Array as _, ArrayRef, FixedSizeListArray, Float32Array, Float64Array, ListArray, StringArray,
};
use arrow::buffer::OffsetBuffer;
use arrow::datatypes::{DataType, Field, Schema};
use datafusion::prelude::SessionContext;
use egui_kittest::kittest::Queryable as _;
use re_async::AsyncRuntimeHandle;
use re_chunk_store::external::re_chunk::Chunk;
use re_dataframe_ui::{DataFusionTableWidget, TableBlueprints};
use re_log_types::{EntityPath, StoreId, StoreKind};
use re_sdk_types::archetypes::Points2D;
use re_sdk_types::blueprint::archetypes::{
    ActiveVisualizers, TableBlueprint, ViewBlueprint, ViewContents, ViewLayout,
    VisualizerInstruction,
};
use re_sdk_types::blueprint::components::{TableLayoutKind, VisualizerInstructionId};
use re_sdk_types::blueprint::encodings::VisualizerComponentMapping;
use re_test_context::TestContext;
use re_viewer_context::{TableReference, ViewId, blueprint_timepoint_for_writes};

use common::run_async_harness;

/// A 2D view in the view layout draws one point per record, placed by the `position` column.
#[tokio::test(flavor = "multi_thread")] // `multi_thread` required because `ConnectionRegistryHandle::credentials` uses `block_in_place`.
async fn test_view_layout_positions() {
    let position = position_column(&[[0.0, 1.0], [1.0, 3.0], [2.5, 2.0], [4.0, 4.0]]);
    run_view_layout_test("view_layout_positions", None, Arc::new(position)).await;
}

/// The point radii come from a column through a component mapping.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_radii_from_column() {
    let position = position_column(&[[0.0, 1.0], [1.0, 3.0], [2.5, 2.0], [4.0, 4.0]]);
    run_view_layout_test(
        "view_layout_radii_from_column",
        Some("size"),
        Arc::new(position),
    )
    .await;
}

/// The position column holds a list per record, and the list of one record is empty.
/// That record draws no point.
#[tokio::test(flavor = "multi_thread")]
async fn test_view_layout_empty_position() {
    let values = position_column(&[[1.0, 1.0], [3.0, 2.0], [4.0, 4.0]]);
    let field = Arc::new(Field::new("item", values.data_type().clone(), false));
    let position = ListArray::new(
        field,
        OffsetBuffer::new(vec![0, 1, 1, 2, 3].into()),
        Arc::new(values),
        None,
    );
    run_view_layout_test("view_layout_empty_position", None, Arc::new(position)).await;
}

async fn run_view_layout_test(
    snapshot_name: &str,
    radius_column: Option<&str>,
    position: ArrayRef,
) {
    let (session_context, table_ref) = setup_test_table(position);
    let test_context = TestContext::new_with_view_class::<re_view_spatial::SpatialView2D>();
    let runtime_handle = AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()
        .expect("the test runs on a tokio runtime");
    let table_reference = TableReference::local(table_ref);
    let table_blueprints = setup_table_blueprint(&test_context, &table_reference, radius_column);

    let mut harness = test_context
        .setup_kittest_for_rendering_3d([600.0, 500.0])
        .build_ui(|ui| {
            test_context.run_recording(&ui.ctx().clone(), |ctx| {
                ui.set_style(ui.ctx().global_style());
                DataFusionTableWidget::new(
                    Arc::clone(&session_context),
                    table_ref,
                    table_reference.clone(),
                )
                .show(
                    ctx.app_ctx,
                    &runtime_handle,
                    ui,
                    &table_blueprints,
                    &mut test_context.view_states.lock(),
                );
            });
        });
    run_async_harness(&test_context, &mut harness).await;
    harness.run();

    assert!(harness.query_by_label("2D view").is_some());
    harness.snapshot(snapshot_name);
}

/// Writes a table blueprint with a view layout, selected by default.
///
/// The view is a 2D view of `/rows`, with `Points2D:positions` mapped from the `position` column
/// and a default radius large enough to see each point.
/// With a `radius_column`, the radii of the points read that column instead.
fn setup_table_blueprint(
    test_context: &TestContext,
    table_ref: &TableReference,
    radius_column: Option<&str>,
) -> TableBlueprints {
    let blueprint_id = StoreId::random(StoreKind::Blueprint, "view-layout-blueprint-test");
    let mut store_hub = test_context.store_hub.lock();
    let store = store_hub.store_bundle_mut().blueprint_entry(&blueprint_id);
    let timepoint = blueprint_timepoint_for_writes(store);
    let mut log = |path: EntityPath, archetype: &dyn re_types_core::AsComponents| {
        let chunk = Chunk::builder(path)
            .with_archetype_auto_row(timepoint.clone(), archetype)
            .build()
            .expect("blueprint chunk should build");
        store
            .add_chunk(&Arc::new(chunk))
            .expect("blueprint chunk should be added");
    };

    let view_id = ViewId::hashed_from_str("view_layout");
    let view_path = view_id.as_entity_path();
    log(
        view_path.clone(),
        &ViewBlueprint::new("2D").with_space_origin("/rows"),
    );
    log(
        view_path.join(&"ViewContents".into()),
        &ViewContents::new(["+ /rows"]),
    );
    log(
        view_path.join(&"defaults".into()),
        &Points2D::update_fields().with_radii([0.1]),
    );

    let mapping = |target: re_types_core::ComponentDescriptor, column: &str| {
        VisualizerComponentMapping::new_column(target.component.as_str(), column)
    };
    let mappings = std::iter::chain(
        [mapping(Points2D::descriptor_positions(), "position")],
        radius_column.map(|column| mapping(Points2D::descriptor_radii(), column)),
    );
    let rows = EntityPath::from("/rows");
    let instruction_id = VisualizerInstructionId::new_deterministic(&rows, 0);
    let base_path = ViewContents::blueprint_base_visualizer_path_for_entity(view_id.uuid(), &rows);
    log(
        base_path.join(&EntityPath::from_single_string(instruction_id.to_string())),
        &VisualizerInstruction::new("Points2D").with_component_map(mappings),
    );
    log(base_path, &ActiveVisualizers::new([instruction_id]));

    log(
        "table/layouts/view".into(),
        &ViewLayout::new(view_path.to_string()),
    );
    log(
        "table".into(),
        &TableBlueprint::update_fields().with_layout(TableLayoutKind::View),
    );

    let mut table_blueprints = TableBlueprints::default();
    table_blueprints
        .set_default_blueprint(table_ref, &blueprint_id, &mut store_hub)
        .expect("default table blueprint should be set");
    table_blueprints
}

/// A column of 2D positions, one per record.
fn position_column(positions: &[[f32; 2]]) -> FixedSizeListArray {
    FixedSizeListArray::new(
        Arc::new(Field::new("item", DataType::Float32, false)),
        2,
        Arc::new(Float32Array::from_iter_values(
            positions.iter().flatten().copied(),
        )),
        None,
    )
}

/// A table with four records, with the `position` column, a size column and a name column.
fn setup_test_table(position: ArrayRef) -> (Arc<SessionContext>, &'static str) {
    let schema = Arc::new(Schema::new_with_metadata(
        vec![
            Field::new("position", position.data_type().clone(), false),
            Field::new("size", DataType::Float64, false),
            Field::new("name", DataType::Utf8, false),
        ],
        Default::default(),
    ));
    common::register_test_table(
        "view_layout_table",
        schema,
        vec![
            position,
            Arc::new(Float64Array::from(vec![0.1, 0.2, 0.4, 0.3])),
            Arc::new(StringArray::from(vec!["a", "b", "c", "d"])),
        ],
    )
}
