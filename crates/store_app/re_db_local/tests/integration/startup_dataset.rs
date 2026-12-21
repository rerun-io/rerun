//! A dataset that the server loads when it starts keeps every recording of its files.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;

use itertools::Itertools as _;
use re_catalog_client::CatalogClient;
use re_db_local::{OnError, RerunCloudHandlerBuilder};
use re_log_types::{ApplicationId, StoreId};
use re_protos::EntryName;
use re_protos::common::v1alpha1::ext::IfDuplicateBehavior;
use re_redap_client::{Connection, ConnectionRegistry};

/// `RegisterWithDataset` registers a single store per data source, but a file of a startup
/// dataset becomes one segment per recording it holds.
#[tokio::test(flavor = "multi_thread")]
async fn startup_dataset_keeps_every_recording_of_a_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store_ids = [
        StoreId::recording(ApplicationId::from("app_two"), "recording_two"),
        StoreId::recording(ApplicationId::from("app_one"), "recording_one"),
    ];
    let path = re_redap_tests::create_multi_store_recording_in(
        741,
        "two_recordings",
        &store_ids,
        dir.path(),
    )
    .expect("recording");

    let dataset_name = EntryName::new("my_dataset").expect("valid entry name");
    let handler = RerunCloudHandlerBuilder::new(re_build_info::cargo_build_info!())
        .with_rrds_as_dataset(
            dataset_name.clone(),
            vec![path],
            IfDuplicateBehavior::Error,
            OnError::Abort,
        )
        .await
        .expect("dataset loads")
        .build()
        .expect("failed to build handler");
    let origin = re_uri::Origin::http_local_host(1);
    let registry = ConnectionRegistry::new_without_stored_credentials().with_internal(
        Connection::from_service(
            origin.clone(),
            Arc::new(handler),
            re_db_local::capabilities(),
            re_db_local::PROTOCOL_LEVEL,
        ),
        dir.path().to_path_buf(),
    );
    let catalog = CatalogClient::new(
        registry.connection_handle(origin),
        re_async::AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()
            .expect("test runtime is running"),
    );

    let dataset_id = catalog
        .find_or_create_dataset(&dataset_name)
        .await
        .expect("dataset exists");
    let segment_ids = catalog
        .get_dataset_segment_ids(dataset_id)
        .await
        .expect("segments are listed")
        .into_iter()
        .map(|segment_id| segment_id.to_string())
        .sorted()
        .collect_vec();
    assert_eq!(segment_ids, ["recording_one", "recording_two"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_dataset_counts_one_segment_per_recording() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store_ids = [
        StoreId::recording(ApplicationId::from("app_two"), "recording_two"),
        StoreId::recording(ApplicationId::from("app_one"), "recording_one"),
    ];
    let path = re_redap_tests::create_multi_store_recording_in(
        741,
        "two_recordings",
        &store_ids,
        dir.path(),
    )
    .expect("recording");

    let handler = RerunCloudHandlerBuilder::new(re_build_info::cargo_build_info!())
        .with_rrds_as_dataset(
            EntryName::new("my_dataset").expect("valid entry name"),
            vec![path],
            IfDuplicateBehavior::Error,
            OnError::Abort,
        )
        .await
        .expect("dataset loads")
        .build()
        .expect("failed to build handler");

    assert_eq!(handler.num_recording_segments(), 2);
}
