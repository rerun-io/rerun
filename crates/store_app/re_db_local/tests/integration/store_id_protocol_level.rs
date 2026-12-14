//! A client names the store to register only to a server at the protocol level that registers one.

#![cfg(not(target_arch = "wasm32"))]

use std::assert_matches;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use re_catalog_client::{CatalogClient, Upload, WriteError, WriteHandle};
use re_db_local::{RerunCloudHandlerBuilder, ServerBuilder, ServerHandle};
use re_log_types::{EntityPath, EntryId, StoreId, StoreKind};
use re_protos::EntryName;
use re_protos::cloud::v1alpha1::ext::DataSource;
use re_protos::cloud::v1alpha1::rerun_cloud_service_server::RerunCloudServiceServer;
use re_protos::common::v1alpha1::ext::{IfDuplicateBehavior, SegmentId};
use re_protos::protocol_level::ProtocolLevel;
use re_redap_client::{ApiErrorKind, Connection, ConnectionRegistry};
use re_types_core::LayerName;

/// Writes an RRD of two stores that share the recording id `shared_recording` to `dir`, and
/// returns its path and the id of the second store.
///
/// Each store logs to the entity named after its application id, `/app_one` or `/app_two`.
fn two_store_rrd(dir: &Path) -> (PathBuf, StoreId) {
    let (path, store_ids) = re_redap_tests::create_recording_with_shared_recording_id_in(
        740,
        "shared_recording",
        &["app_one", "app_two"],
        dir,
    )
    .expect("recording");
    (path, store_ids[1].clone())
}

/// Writes the RRD of [`two_store_rrd`] to `dir`, and returns a data source that names its second
/// store.
fn second_store_of_a_two_store_rrd(dir: &Path) -> DataSource {
    let (path, store_id) = two_store_rrd(dir);
    let url = url::Url::from_file_path(&path).expect("absolute path");
    DataSource::new_rrd_url(url, None).with_store_id(store_id)
}

fn runtime() -> re_async::AsyncRuntimeHandle {
    re_async::AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()
        .expect("test runtime is running")
}

/// A client of an in-process server that advertises the level below `REGISTER_STORE_ID`.
///
/// The server issues no write access grant, so an upload to it fails.
fn client_of_a_server_below_the_level(storage_dir: &Path) -> CatalogClient {
    let handler = RerunCloudHandlerBuilder::new_temporary(re_build_info::cargo_build_info!())
        .build()
        .expect("failed to build handler");
    let origin = re_uri::Origin::http_local_host(1);
    let registry = ConnectionRegistry::new_without_stored_credentials().with_internal(
        Connection::from_service(
            origin.clone(),
            Arc::new(handler),
            re_db_local::capabilities(),
            ProtocolLevel::CHUNK_SEGMENT_FROM_REQUEST,
        ),
        storage_dir.to_path_buf(),
    );
    CatalogClient::new(registry.connection_handle(origin), runtime())
}

/// A server that accepts uploads, and a client that learns its protocol level from its `/WhoAmI`.
///
/// The server stops when its handle is dropped.
async fn remote_server_and_its_client() -> (ServerHandle, CatalogClient) {
    let (handler, write_upload_route) =
        RerunCloudHandlerBuilder::new_temporary(re_build_info::cargo_build_info!())
            .build_with_write_access()
            .expect("failed to build handler");
    let server = ServerBuilder::bind((std::net::Ipv4Addr::LOCALHOST, 0).into())
        .expect("bind")
        .with_service(RerunCloudServiceServer::new(handler))
        .with_http_route("/upload/{grant}", write_upload_route)
        .build()
        .start(&runtime())
        .await
        .expect("server starts");
    let origin = format!("rerun+http://{}", server.connect_addr())
        .parse()
        .expect("origin");
    let catalog = CatalogClient::new(
        ConnectionRegistry::new_without_stored_credentials().connection_handle(origin),
        runtime(),
    );
    (server, catalog)
}

async fn create_dataset(catalog: &CatalogClient) -> EntryId {
    let dataset_name = EntryName::new("my_dataset").expect("valid entry name");
    catalog
        .find_or_create_dataset(&dataset_name)
        .await
        .expect("dataset is created")
}

/// The entities of the segment `shared_recording`, which tell the store of [`two_store_rrd`] that
/// the segment holds.
async fn entity_paths_of_shared_recording(
    catalog: &CatalogClient,
    dataset_id: EntryId,
) -> BTreeSet<EntityPath> {
    let schema = catalog
        .get_segment_schema(dataset_id, SegmentId::from("shared_recording"), None)
        .await
        .expect("segment schema is fetched");
    schema
        .fields()
        .iter()
        .filter_map(|field| {
            // Fails for the row id column, which belongs to no entity.
            re_sorbet::ColumnDescriptor::try_from_arrow_field(None, field)
                .ok()?
                .entity_path()
                .cloned()
        })
        .collect()
}

/// Writes the second store of [`two_store_rrd`] as a segment of a new dataset.
async fn write_second_store(
    catalog: &CatalogClient,
    dir: &Path,
    upload: Upload,
) -> (EntryId, Result<WriteHandle, Box<WriteError>>) {
    let (path, store_id) = two_store_rrd(dir);
    let dataset_id = create_dataset(catalog).await;
    let written = catalog
        .write_segment_path(
            dataset_id,
            StoreKind::Recording,
            path,
            Some(store_id),
            upload,
            None,
            None,
            LayerName::base(),
            None,
            IfDuplicateBehavior::Error,
        )
        .await;
    (dataset_id, written)
}

/// A server below `REGISTER_STORE_ID` ignores `DataSource.store_id` and registers another store,
/// so the client must refuse to send one to it.
#[tokio::test(flavor = "multi_thread")]
async fn client_refuses_to_name_a_store_to_a_server_below_the_level() {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_source = second_store_of_a_two_store_rrd(dir.path());
    let catalog = client_of_a_server_below_the_level(dir.path());
    let dataset_id = create_dataset(&catalog).await;

    let Err(err) = catalog
        .register_with_dataset(dataset_id, vec![data_source], IfDuplicateBehavior::Error)
        .await
    else {
        panic!("the client must refuse to name a store to this server");
    };
    assert_eq!(err.kind, ApiErrorKind::Unimplemented, "{err}");
    assert!(
        catalog
            .get_dataset_segment_ids(dataset_id)
            .await
            .expect("segments are listed")
            .is_empty(),
        "the refused request must not reach the server"
    );
}

/// A verbatim write leaves the choice of the store to the server, and uploads the file before it
/// registers it, so the client must refuse to name a store before it uploads anything.
#[tokio::test(flavor = "multi_thread")]
async fn client_refuses_a_verbatim_write_of_a_named_store_to_a_server_below_the_level() {
    let dir = tempfile::tempdir().expect("temp dir");
    let catalog = client_of_a_server_below_the_level(dir.path());

    let (dataset_id, written) = write_second_store(&catalog, dir.path(), Upload::Verbatim).await;
    let Err(err) = written else {
        panic!("the client must refuse to name a store to this server");
    };
    // An upload to this server fails as `WriteError::Upload`, so this variant shows that the
    // client attempted none.
    assert_matches!(
        *err,
        WriteError::NameStore { ref source, .. } if source.kind == ApiErrorKind::Unimplemented
    );
    assert!(
        catalog
            .get_dataset_segment_ids(dataset_id)
            .await
            .expect("segments are listed")
            .is_empty(),
        "the refused write must not register anything"
    );
}

/// An optimized write uploads the named store alone and names none to the server, so the client
/// has no reason to refuse it to a server of any level.
#[tokio::test(flavor = "multi_thread")]
async fn client_attempts_an_optimized_write_of_a_named_store_to_a_server_below_the_level() {
    let dir = tempfile::tempdir().expect("temp dir");
    let catalog = client_of_a_server_below_the_level(dir.path());

    let (_dataset_id, written) = write_second_store(&catalog, dir.path(), Upload::Optimized).await;
    let Err(err) = written else {
        panic!("this server accepts no upload");
    };
    // The upload comes after the checks of what the server supports.
    assert_matches!(*err, WriteError::Upload(_));
}

/// A store of another kind than the dataset registers can never be registered, so the client must
/// refuse it before it uploads anything.
#[tokio::test(flavor = "multi_thread")]
async fn client_refuses_a_write_of_a_store_of_another_kind() {
    let dir = tempfile::tempdir().expect("temp dir");
    let catalog = client_of_a_server_below_the_level(dir.path());
    let (path, store_id) = two_store_rrd(dir.path());
    let dataset_id = create_dataset(&catalog).await;

    for upload in [Upload::Verbatim, Upload::Optimized] {
        let Err(err) = catalog
            .write_segment_path(
                dataset_id,
                StoreKind::Blueprint,
                path.clone(),
                Some(store_id.clone()),
                upload,
                None,
                None,
                LayerName::base(),
                None,
                IfDuplicateBehavior::Error,
            )
            .await
        else {
            panic!("the client must refuse a store of another kind");
        };
        // An upload to this server fails as `WriteError::Upload`, so this variant shows that the
        // client attempted none.
        assert_matches!(
            *err,
            WriteError::StoreKindMismatch {
                expected: StoreKind::Blueprint,
                ..
            }
        );
    }
}

/// The client learns the protocol level of a remote server from its `/WhoAmI`, and the server
/// advertises one at which it registers the named store.
#[tokio::test(flavor = "multi_thread")]
async fn client_names_a_store_to_a_remote_server() {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_source = second_store_of_a_two_store_rrd(dir.path());
    let (_server, catalog) = remote_server_and_its_client().await;
    let dataset_id = create_dataset(&catalog).await;

    let segment_ids = catalog
        .register_with_dataset(dataset_id, vec![data_source], IfDuplicateBehavior::Error)
        .await
        .expect("registration is accepted")
        .wait(Duration::from_secs(60))
        .await
        .expect("registration succeeds");
    assert_eq!(segment_ids, [SegmentId::from("shared_recording")]);
    assert_eq!(
        entity_paths_of_shared_recording(&catalog, dataset_id).await,
        BTreeSet::from([EntityPath::from("/app_two")]),
        "the segment must hold the store that was named"
    );
}

/// A write that names a store registers that store of the file, however it uploads it.
async fn client_writes_a_named_store_to_a_remote_server(upload: Upload) {
    let dir = tempfile::tempdir().expect("temp dir");
    let (_server, catalog) = remote_server_and_its_client().await;

    let (dataset_id, written) = write_second_store(&catalog, dir.path(), upload).await;
    let segment_ids = written
        .expect("write is accepted")
        .wait(Duration::from_secs(60))
        .await
        .expect("registration succeeds");
    assert_eq!(segment_ids, [SegmentId::from("shared_recording")]);
    assert_eq!(
        entity_paths_of_shared_recording(&catalog, dataset_id).await,
        BTreeSet::from([EntityPath::from("/app_two")]),
        "the segment must hold the store that was named"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn client_writes_a_named_store_verbatim_to_a_remote_server() {
    client_writes_a_named_store_to_a_remote_server(Upload::Verbatim).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn client_writes_a_named_store_optimized_to_a_remote_server() {
    client_writes_a_named_store_to_a_remote_server(Upload::Optimized).await;
}
