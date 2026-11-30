//! Registering RRD files that hold several stores.

use std::collections::BTreeSet;

use arrow::array::StringArray;
use re_arrow_util::RecordBatchExt as _;
use re_log_types::{ApplicationId, EntityPath, StoreId, StoreKind};
use re_protos::cloud::v1alpha1::ext::{DataSource, QueryTasksDataframe, ScanSegmentTableDataframe};
use re_protos::cloud::v1alpha1::rerun_cloud_service_server::RerunCloudService;
use re_protos::cloud::v1alpha1::{ReadDatasetEntryRequest, RegisterWithDatasetRequest};
use re_protos::headers::RerunHeadersInjectorExt as _;
use re_sdk::external::re_log_encoding;
use re_types_core::SegmentId;

use super::common::{RerunCloudServiceExt as _, entry_name, wait_for_registration_tasks};
use super::segment_id_override::rrd_manifest;
use super::unregister_segment::scan_segment_table;

/// The entity paths of the chunks of `segment_id`.
///
/// The stores of [`crate::create_multi_store_recording_in`] each log to their own entity, so this
/// tells which of them a segment holds.
async fn segment_entity_paths(
    service: &impl RerunCloudService,
    dataset_name: &str,
    segment_id: &str,
) -> anyhow::Result<BTreeSet<EntityPath>> {
    let manifest = rrd_manifest(service, dataset_name, &SegmentId::from(segment_id)).await;
    Ok(manifest.col_chunk_entity_path_iter()?.collect())
}

/// The segments of a dataset.
async fn segment_ids(service: &impl RerunCloudService, dataset_name: &str) -> BTreeSet<String> {
    scan_segment_table(service, dataset_name)
        .await
        .try_get_column_as::<StringArray>(ScanSegmentTableDataframe::COLUMN_RERUN_SEGMENT_ID_NAME)
        .expect("a segment id column")
        .iter()
        .flatten()
        .map(str::to_owned)
        .collect()
}

/// Registers the RRD at `path` once as is and once under the segment id `my_segment`, and checks
/// that both segments hold the store that logs to `/{first_application_id}`, and that no other
/// store of the file was registered.
async fn assert_registers_first_store(
    service: &impl RerunCloudService,
    dataset_name: &str,
    path: &std::path::Path,
    first_application_id: &str,
    first_recording_id: &str,
) -> anyhow::Result<()> {
    let url = url::Url::from_file_path(path)
        .map_err(|()| anyhow::anyhow!("invalid file path: {}", path.display()))?;

    service.create_dataset_entry_with_name(dataset_name).await;

    let plain = DataSource::new_rrd_url(url.clone(), None);
    let overridden =
        DataSource::new_rrd_url(url, None).with_segment_id_override("my_segment".into());
    service
        .register_with_dataset_name_blocking(dataset_name, vec![plain.into(), overridden.into()])
        .await;

    assert_eq!(
        segment_ids(service, dataset_name).await,
        BTreeSet::from([first_recording_id.to_owned(), "my_segment".to_owned()]),
        "each data source must register a single store"
    );
    for segment_id in [first_recording_id, "my_segment"] {
        assert_eq!(
            segment_entity_paths(service, dataset_name, segment_id).await?,
            BTreeSet::from([EntityPath::from(format!("/{first_application_id}"))]),
            "segment {segment_id} must hold the first store of the file"
        );
    }

    Ok(())
}

/// A file with several recordings registers the first one in stream order, which is here not the
/// first in store id order. A segment id override applies to that store.
pub async fn register_multi_store_file(service: impl RerunCloudService) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store_ids = [
        StoreId::recording(ApplicationId::try_new("app_two")?, "recording_two"),
        StoreId::recording(ApplicationId::try_new("app_one")?, "recording_one"),
    ];
    let path =
        crate::create_multi_store_recording_in(710, "two_recordings", &store_ids, dir.path())?;

    assert_registers_first_store(
        &service,
        "dataset_multi_store_file",
        &path,
        "app_two",
        "recording_two",
    )
    .await
}

/// Two stores of a file that share a recording id cannot both be the segment of that name: the
/// first one in stream order is registered.
pub async fn register_file_with_shared_recording_id(
    service: impl RerunCloudService,
) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, _) = crate::create_recording_with_shared_recording_id_in(
        711,
        "shared_recording",
        &["app_two", "app_one"],
        dir.path(),
    )?;

    assert_registers_first_store(
        &service,
        "dataset_shared_recording_id",
        &path,
        "app_two",
        "shared_recording",
    )
    .await
}

/// A file with no store of the dataset's kind cannot be registered.
pub async fn register_file_without_store_of_dataset_kind(
    service: impl RerunCloudService,
) -> anyhow::Result<()> {
    let dataset_name = "dataset_without_store_of_its_kind";
    let path = crate::create_simple_blueprint(712, "my_blueprint")?;
    let url = url::Url::from_file_path(path.as_path())
        .map_err(|()| anyhow::anyhow!("invalid file path: {}", path.display()))?;

    service.create_dataset_entry_with_name(dataset_name).await;

    let status = service
        .register_with_dataset(
            tonic::Request::new(RegisterWithDatasetRequest {
                data_sources: vec![DataSource::new_rrd_url(url, None).into()],
                on_duplicate: re_protos::common::v1alpha1::IfDuplicateBehavior::Error as i32,
            })
            .with_entry_name(entry_name(dataset_name)),
        )
        .await
        .expect_err("a blueprint file has no recording to register");
    assert_eq!(status.code(), tonic::Code::InvalidArgument, "{status}");

    Ok(())
}

/// A data source that names a store registers that store, whichever its place in the file. Two
/// stores that share a recording id can both be registered, under distinct segment ids.
pub async fn register_store_by_id(service: impl RerunCloudService) -> anyhow::Result<()> {
    let dataset_name = "dataset_register_store_by_id";
    let dir = tempfile::tempdir()?;
    let (path, store_ids) = crate::create_recording_with_shared_recording_id_in(
        730,
        "shared_recording",
        &["app_one", "app_two"],
        dir.path(),
    )?;
    let [app_one, app_two] =
        <[StoreId; 2]>::try_from(store_ids).unwrap_or_else(|_| panic!("two store ids"));
    let url = url::Url::from_file_path(&path)
        .map_err(|()| anyhow::anyhow!("invalid file path: {}", path.display()))?;

    service.create_dataset_entry_with_name(dataset_name).await;

    let second = DataSource::new_rrd_url(url.clone(), None).with_store_id(app_two);
    let first = DataSource::new_rrd_url(url, None)
        .with_store_id(app_one)
        .with_segment_id_override("other_segment".into());
    service
        .register_with_dataset_name_blocking(dataset_name, vec![second.into(), first.into()])
        .await;

    assert_eq!(
        segment_entity_paths(&service, dataset_name, "shared_recording").await?,
        BTreeSet::from([EntityPath::from("/app_two")]),
        "the segment named after the recording id must hold the store that was named"
    );
    assert_eq!(
        segment_entity_paths(&service, dataset_name, "other_segment").await?,
        BTreeSet::from([EntityPath::from("/app_one")]),
        "the overridden segment must hold the store that was named"
    );

    Ok(())
}

/// A data source of a blueprint dataset names a blueprint store, as one of a recording dataset
/// names a recording.
pub async fn register_blueprint_store_by_id(service: impl RerunCloudService) -> anyhow::Result<()> {
    let dataset = service
        .create_dataset_entry_with_name("dataset_register_blueprint_store_by_id")
        .await;
    let blueprint_dataset_id = dataset
        .dataset_details
        .blueprint_dataset
        .ok_or_else(|| anyhow::anyhow!("a recording dataset has a blueprint dataset"))?;
    let blueprint_dataset_name = service
        .read_dataset_entry(
            tonic::Request::new(ReadDatasetEntryRequest {}).with_entry_id(blueprint_dataset_id),
        )
        .await?
        .into_inner()
        .dataset
        .and_then(|dataset| dataset.details)
        .and_then(|details| details.name)
        .ok_or_else(|| anyhow::anyhow!("the blueprint dataset has a name"))?;

    // The named store is not the first one of the file, which naming no store would register.
    let dir = tempfile::tempdir()?;
    let blueprint = |application_id: &str, recording_id: &str| {
        anyhow::Ok(StoreId::new(
            StoreKind::Blueprint,
            ApplicationId::try_new(application_id)?,
            recording_id,
        ))
    };
    let store_ids = [
        blueprint("app_one", "blueprint_one")?,
        blueprint("app_two", "blueprint_two")?,
    ];
    let path =
        crate::create_multi_store_recording_in(734, "two_blueprints", &store_ids, dir.path())?;
    let url = url::Url::from_file_path(&path)
        .map_err(|()| anyhow::anyhow!("invalid file path: {}", path.display()))?;

    let [_, second] = store_ids;
    let data_source = DataSource::new_rrd_url(url, None).with_store_id(second);
    service
        .register_with_dataset_name_blocking(&blueprint_dataset_name, vec![data_source.into()])
        .await;

    assert_eq!(
        segment_ids(&service, &blueprint_dataset_name).await,
        BTreeSet::from(["blueprint_two".to_owned()]),
        "the blueprint dataset must hold the named store alone"
    );
    assert_eq!(
        segment_entity_paths(&service, &blueprint_dataset_name, "blueprint_two").await?,
        BTreeSet::from([EntityPath::from("/app_two")]),
        "the segment must hold the store that was named"
    );

    Ok(())
}

/// Rewrites the RRD at `path` without the chunks of `store_id`: the file still announces the
/// store with a `SetStoreInfo`, but holds no data for it.
fn drop_chunks_of(path: &std::path::Path, store_id: &StoreId) -> anyhow::Result<()> {
    use re_sdk::external::re_log_msg::LogMsg;

    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let messages = re_log_encoding::DecoderApp::decode_eager(file)?
        .filter(|msg| !matches!(msg, Ok(LogMsg::ArrowMsg(id, _)) if id == store_id))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = re_log_encoding::Encoder::encode(messages.into_iter().map(Ok))?;
    std::fs::write(path, bytes)?;

    Ok(())
}

/// The message that a server refuses to register `data_source` with.
///
/// A server refuses either the call, with `InvalidArgument`, or the task that the call starts.
async fn refusal_message(
    service: &impl RerunCloudService,
    dataset_name: &str,
    data_source: DataSource,
) -> anyhow::Result<String> {
    let response = service
        .register_with_dataset(
            tonic::Request::new(RegisterWithDatasetRequest {
                data_sources: vec![data_source.into()],
                on_duplicate: re_protos::common::v1alpha1::IfDuplicateBehavior::Error as i32,
            })
            .with_entry_name(entry_name(dataset_name)),
        )
        .await;

    let response = match response {
        Ok(response) => response.into_inner(),
        Err(err) => {
            anyhow::ensure!(err.code() == tonic::Code::InvalidArgument, "{err}");
            return Ok(err.message().to_owned());
        }
    };

    let response = response
        .data
        .ok_or_else(|| anyhow::anyhow!("a registration response has data"))?
        .try_into()?;
    let mut failures = Vec::new();
    for batch in &wait_for_registration_tasks(service, &response).await {
        let QueryTasksDataframe {
            exec_status, msgs, ..
        } = QueryTasksDataframe::try_from(batch)?;
        for (status, message) in
            std::iter::zip(exec_status.into_iter_owned(), msgs.into_iter_owned())
        {
            if status != "success" {
                failures.push(message.unwrap_or_default());
            }
        }
    }

    match <[String; 1]>::try_from(failures) {
        Ok([message]) => Ok(message),
        Err(failures) => anyhow::bail!("expected one failed task, got {failures:?}"),
    }
}

/// A data source cannot name a store that its file does not hold, one that its file holds no data
/// for, nor one of another kind than the dataset's.
///
/// A store of another kind is refused by the call. The other two need the file, so a server may
/// leave them to the task.
pub async fn register_store_by_id_rejects_unusable_store(
    service: impl RerunCloudService,
) -> anyhow::Result<()> {
    let dataset_name = "dataset_register_store_by_id_rejects";
    let file_url = |path: &std::path::Path| {
        url::Url::from_file_path(path)
            .map_err(|()| anyhow::anyhow!("invalid file path: {}", path.display()))
    };

    let dir = tempfile::tempdir()?;
    let (recordings_path, _) = crate::create_recording_with_shared_recording_id_in(
        731,
        "shared_recording",
        &["app_one", "app_two"],
        dir.path(),
    )?;
    let absent = StoreId::recording(ApplicationId::try_new("app_three")?, "shared_recording");

    // The other store of the file has data, so that the file has a footer with manifests.
    let (without_data_path, without_data_stores) =
        crate::create_recording_with_shared_recording_id_in(
            733,
            "store_without_data",
            &["app_with_data", "app_without_data"],
            dir.path(),
        )?;
    let without_data = without_data_stores[1].clone();
    drop_chunks_of(&without_data_path, &without_data)?;

    // The blueprint store is one the file holds, so that only its kind can get it refused.
    let blueprint_path = crate::create_simple_blueprint(732, "my_blueprint")?;
    let blueprint =
        re_log_encoding::enumerate_rrd_stores(&std::fs::File::open(blueprint_path.as_path())?)
            .await?
            .into_iter()
            .find(StoreId::is_blueprint)
            .ok_or_else(|| anyhow::anyhow!("the blueprint file must hold a blueprint store"))?;

    service.create_dataset_entry_with_name(dataset_name).await;

    for (url, store_id, case) in [
        (file_url(&recordings_path)?, absent, "absent store"),
        (
            file_url(&without_data_path)?,
            without_data,
            "store without data",
        ),
    ] {
        let application_id = store_id.application_id().to_string();
        let data_source = DataSource::new_rrd_url(url, None).with_store_id(store_id);
        let message = refusal_message(&service, dataset_name, data_source)
            .await
            .map_err(|err| err.context(case))?;
        assert!(
            message.contains(&application_id),
            "{case}: the refusal must name the store: {message}"
        );
    }

    let data_source =
        DataSource::new_rrd_url(file_url(blueprint_path.as_path())?, None).with_store_id(blueprint);
    let status = service
        .register_with_dataset(
            tonic::Request::new(RegisterWithDatasetRequest {
                data_sources: vec![data_source.into()],
                on_duplicate: re_protos::common::v1alpha1::IfDuplicateBehavior::Error as i32,
            })
            .with_entry_name(entry_name(dataset_name)),
        )
        .await
        .expect_err("blueprint store");
    assert_eq!(
        status.code(),
        tonic::Code::InvalidArgument,
        "blueprint store: {status}"
    );

    assert_eq!(
        segment_ids(&service, dataset_name).await,
        BTreeSet::new(),
        "a refused data source registers no segment"
    );

    Ok(())
}
