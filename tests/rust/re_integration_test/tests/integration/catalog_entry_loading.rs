//! Which catalog RPCs the viewer needs to list entries and open an entry.

use std::sync::Arc;

use arrow::array::{RecordBatch, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use egui_kittest::kittest::Queryable as _;
use re_integration_test::{TestServer, ViewerHarnessExt as _};
use re_protos::cloud::v1alpha1::ext::TableInsertMode;
use re_viewer::viewer_test_utils::{self, HarnessOptions};

#[tokio::test(flavor = "multi_thread")]
async fn open_dataset_after_listing_without_detail_rpcs() {
    let (server, segment) = TestServer::spawn().await.with_test_data().await;
    server.injected_errors().inject("ReadDatasetEntry");
    server.injected_errors().inject("GetSegmentTableSchema");
    let mut harness = viewer_test_utils::viewer_harness(&HarnessOptions {
        startup_url: Some(format!("rerun+http://localhost:{}", server.port())),
        ..Default::default()
    });
    viewer_test_utils::step_until("the dataset is listed", &mut harness, |harness| {
        harness.has_label("my_dataset")
    });

    server.injected_errors().clear_all();
    harness
        .get_all_by_label("my_dataset")
        .next()
        .expect("listed dataset")
        .click();
    viewer_test_utils::step_until(
        "the selected dataset's segment table is loaded",
        &mut harness,
        |harness| harness.has_label(segment.as_str()),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn open_table_after_listing_without_detail_rpcs() {
    let server = TestServer::spawn().await;
    create_table(&server, "my_table", "first_row").await;
    server.injected_errors().inject("ReadTableEntry");
    server.injected_errors().inject("GetTableSchema");
    let mut harness = viewer_test_utils::viewer_harness(&HarnessOptions {
        startup_url: Some(format!("rerun+http://localhost:{}", server.port())),
        ..Default::default()
    });
    viewer_test_utils::step_until("the table is listed", &mut harness, |harness| {
        harness.has_label("my_table")
    });

    server.injected_errors().clear_all();
    harness
        .get_all_by_label("my_table")
        .next()
        .expect("listed table")
        .click();
    viewer_test_utils::step_until(
        "the selected table's rows are loaded",
        &mut harness,
        |harness| harness.query_by_label_contains("first_row").is_some(),
    );
}

async fn create_table(server: &TestServer, name: &str, row: &str) {
    let schema = Arc::new(Schema::new_with_metadata(
        vec![Field::new("name", DataType::Utf8, false)],
        Default::default(),
    ));
    let batch = RecordBatch::try_new_with_options(
        schema.clone(),
        vec![Arc::new(StringArray::from(vec![row.to_owned()]))],
        &Default::default(),
    )
    .expect("Failed to create record batch");

    let mut client = server.client().await.expect("Failed to connect to server");
    let table = client
        .create_table_entry(
            re_log_types::EntryName::new(name).expect("Failed to create entry name"),
            None,
            schema,
        )
        .await
        .expect("Failed to create table");
    client
        .write_table(
            futures::stream::once(async { batch }),
            table.details.id,
            TableInsertMode::Append,
        )
        .await
        .expect("Failed to write the table");
}
