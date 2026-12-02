//! Staging and registration are separate operations: uploading an RRD must not register it.

#![cfg(not(target_arch = "wasm32"))]

use std::assert_matches;

use std::time::Duration;

use re_catalog_client::{CatalogClient, StagingError};
use re_chunk::{Chunk, RowId, TimePoint, Timeline};
use re_db_local::{RerunCloudHandlerBuilder, ServerBuilder};
use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo, StoreSource};
use re_log_types::example_components::{MyPoint, MyPoints};
use re_log_types::{EntityPath, EntryName, StoreId, StoreKind};
use re_protos::cloud::v1alpha1::ext::{DataSource, ObjectKey};
use re_protos::cloud::v1alpha1::rerun_cloud_service_server::RerunCloudServiceServer;
use re_protos::common::v1alpha1::ext::IfDuplicateBehavior;
use re_redap_client::ConnectionRegistry;

const REGISTRATION_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test(flavor = "multi_thread")]
async fn stage_and_register_roundtrip() -> anyhow::Result<()> {
    let rrd = bytes::Bytes::from(encode_rrd()?);
    let runtime = re_async::AsyncRuntimeHandle::from_current_tokio_runtime_or_wasmbindgen()?;

    let listener = re_grpc_server::ServerListener::bind((std::net::Ipv4Addr::LOCALHOST, 0).into())?;
    let (handler, write_upload_route) =
        RerunCloudHandlerBuilder::new(re_build_info::cargo_build_info!())
            .build_with_write_access()?;
    let handle = ServerBuilder::default()
        .with_listener(listener)
        .with_service(RerunCloudServiceServer::new(handler))
        .with_http_route("/upload/{grant}", write_upload_route)
        .build()
        .start(&runtime)
        .await?;

    let origin = format!("rerun+http://{}", handle.connect_addr()).parse()?;
    let catalog_client = CatalogClient::new(
        ConnectionRegistry::new_without_stored_credentials().connection_handle(origin),
        runtime,
    );

    let dataset_name = EntryName::new("uploads")?;
    let dataset_id = catalog_client.find_or_create_dataset(&dataset_name).await?;

    let key = ObjectKey::try_new("user/project/recording.rrd")?;
    let (storage_url, alias) = catalog_client.stage(key.clone(), rrd.clone()).await?;
    assert_eq!(alias, None);
    assert!(
        catalog_client
            .get_dataset_segment_ids(dataset_id)
            .await?
            .is_empty()
    );
    assert_matches!(
        catalog_client.stage(key, rrd).await,
        Err(StagingError::Api(err)) if err.kind == re_redap_client::ApiErrorKind::AlreadyExists
    );

    let segment_ids = catalog_client
        .register_with_dataset(
            dataset_id,
            vec![DataSource::new_rrd_url(storage_url, None)],
            IfDuplicateBehavior::Overwrite,
        )
        .await?
        .wait(REGISTRATION_TIMEOUT)
        .await?;
    assert_eq!(segment_ids.len(), 1);

    handle.shutdown_and_wait().await;
    Ok(())
}

fn encode_rrd() -> anyhow::Result<Vec<u8>> {
    let store_id = StoreId::random(StoreKind::Recording, "staging_test");
    let points = MyPoint::from_iter(0..1);
    let chunk = Chunk::builder(EntityPath::from("/test/entity"))
        .with_sparse_component_batches(
            RowId::new(),
            TimePoint::STATIC.with(Timeline::new_sequence("frame"), 0),
            [(MyPoints::descriptor_points(), Some(&points as _))],
        )
        .build()?;

    let mut bytes = Vec::new();
    let mut encoder = re_log_encoding::Encoder::new_eager(
        re_build_info::CrateVersion::LOCAL,
        re_log_encoding::EncodingOptions::PROTOBUF_COMPRESSED,
        &mut bytes,
    )?;
    encoder.append(&LogMsg::SetStoreInfo(SetStoreInfo {
        row_id: *RowId::ZERO,
        info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
    }))?;
    encoder.append(&LogMsg::ArrowMsg(store_id, chunk.to_arrow_msg()?))?;
    encoder.finish()?;
    drop(encoder);
    Ok(bytes)
}
