use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use re_log_types::{EntryId, StoreId, StoreKind};
use re_protos::cloud::v1alpha1::ext;
use re_protos::common::v1alpha1::TaskId;
use re_protos::common::v1alpha1::ext::{IfDuplicateBehavior, SegmentId};
use re_types_core::LayerName;
use url::Url;

use crate::store::{
    Error, InMemoryStore, LayerInfo, ResolvedStore, StoreSlotId, TASK_ID_SUCCESS, TaskResult,
};
#[cfg(target_arch = "wasm32")]
use re_web::fs;
#[cfg(not(target_arch = "wasm32"))]
use tokio::fs;

/// How much of a file [`guess_file_type`] reads.
const MAX_FILE_TYPE_PREFIX_LEN: u64 = 8 * 1024;

/// Return type of [`do_register_with_dataset`].
#[derive(Default)]
pub struct RegisterWithDatasetResult {
    /// Segment IDs, one per registered store, including stores whose registration task failed.
    pub segment_ids: Vec<SegmentId>,

    /// Layer name for each registered source.
    pub segment_layers: Vec<LayerName>,

    /// File format of each source (e.g. `"rrd"`).
    pub segment_types: Vec<ext::DataSourceKind>,

    /// Storage URL for each source.
    pub storage_urls: Vec<Url>,

    /// Task ID for each source; [`crate::store::TASK_ID_SUCCESS`] for successes,
    /// a unique ID for sources whose registration failed.
    pub task_ids: Vec<TaskId>,
}

/// A data source that has been validated (paths confirmed to exist, duplicates checked)
/// but not yet loaded into memory.
enum ValidatedSource {
    File(ValidatedFileSource),
    Memory {
        store_slot_id: StoreSlotId,
        resolved: ResolvedStore,
        segment_id: SegmentId,
        layer_info: Arc<LayerInfo>,
    },
}

/// One store of an RRD file, to register as one segment.
struct ValidatedFileSource {
    rrd_path: PathBuf,
    layer_info: Arc<LayerInfo>,
    storage_url: url::Url,

    /// `None` means that a file was registered outside any known storage location.
    storage_location: Option<ext::StorageLocationAlias>,
    store_id: StoreId,
    segment_id: SegmentId,
}

/// A data source that has been fully loaded and is ready to be added to the dataset.
struct ReadySource {
    store_slot_id: StoreSlotId,
    resolved: ResolvedStore,
    segment_id: SegmentId,
    layer_info: Arc<LayerInfo>,
    storage_url: Url,
    storage_location: Option<ext::StorageLocationAlias>,
}

// ---

pub async fn do_register_with_dataset(
    store: &mut InMemoryStore,
    dataset_id: EntryId,
    data_sources: Vec<ext::DataSource>,
    on_duplicate: IfDuplicateBehavior,
) -> tonic::Result<RegisterWithDatasetResult> {
    let validated = validate_sources(store, dataset_id, data_sources).await?;
    let ready = load_sources(validated).await?;
    register_sources(store, dataset_id, ready, on_duplicate).await
}

// ---

/// Phase 1: validate each data source, resolve memory URLs, and check for
/// intra-request duplicates.
///
/// Decides which store each source registers and the segment it becomes.
async fn validate_sources(
    store: &InMemoryStore,
    dataset_id: EntryId,
    data_sources: Vec<ext::DataSource>,
) -> tonic::Result<Vec<ValidatedSource>> {
    // `seen` tracks (layer_name, segment_id) → URLs to detect intra-request dups.
    // The `on_duplicate` flag only applies to cross-request conflicts.
    let mut seen: BTreeMap<(LayerName, SegmentId), Vec<url::Url>> = BTreeMap::new();
    let mut validated: Vec<ValidatedSource> = Vec::new();

    let store_kind = store.dataset(dataset_id)?.store_kind();

    for source in data_sources {
        let ext::DataSource {
            storage_url,
            is_prefix,
            layer,
            kind,
            storage_location,
            object_store_config: _,
            store_id,
            segment_id_override,
        } = source;

        // TODO(ab): Should some or all of these errors be returned as task error instead?
        // (No point in doing so unless this is tested in re_redap_tests.)
        if is_prefix {
            return Err(tonic::Status::internal(
                "register_with_dataset: prefix data sources should have been resolved already",
            ));
        }

        match kind {
            ext::DataSourceKind::Rrd => {}
        }

        let layer_name = if layer.is_empty() {
            LayerName::base()
        } else {
            layer
        };

        let layer_info = Arc::new(LayerInfo { name: layer_name });

        if storage_url.scheme() == "memory" {
            validated.push(validate_memory_source(
                store,
                store_kind,
                &storage_url,
                layer_info,
                store_id,
                segment_id_override,
                &mut seen,
            )?);
            continue;
        }

        validated.push(
            validate_file_source(
                store_kind,
                &storage_url,
                storage_location,
                layer_info,
                store_id,
                segment_id_override,
                &mut seen,
            )
            .await?,
        );
    }

    check_intra_request_duplicates(&seen)?;

    Ok(validated)
}

fn validate_memory_source(
    store: &InMemoryStore,
    expected_store_kind: StoreKind,
    storage_url: &url::Url,
    layer_info: Arc<LayerInfo>,
    requested_store_id: Option<StoreId>,
    segment_id_override: Option<SegmentId>,
    seen: &mut BTreeMap<(LayerName, SegmentId), Vec<url::Url>>,
) -> tonic::Result<ValidatedSource> {
    let store_slot_id = parse_memory_url(storage_url)?;
    let resolved = store.resolve_store(&store_slot_id).ok_or_else(|| {
        tonic::Status::not_found(format!("store not found for memory URL: {storage_url}"))
    })?;
    let store_id = resolved.store_id();
    if store_id.kind() != expected_store_kind {
        return Err(tonic::Status::invalid_argument(format!(
            "memory store has kind {:?}, expected {expected_store_kind:?}",
            store_id.kind()
        )));
    }
    if let Some(requested_store_id) = requested_store_id
        && requested_store_id != store_id
    {
        return Err(tonic::Status::invalid_argument(format!(
            "memory store is {store_id:?}, not the requested {requested_store_id:?}\n\
             URL: {storage_url}"
        )));
    }
    let segment_id =
        segment_id_override.unwrap_or_else(|| SegmentId::new(store_id.recording_id().to_string()));
    seen.entry((layer_info.name.clone(), segment_id.clone()))
        .or_default()
        .push(storage_url.clone());
    Ok(ValidatedSource::Memory {
        store_slot_id,
        resolved,
        segment_id,
        layer_info,
    })
}

/// Validates a file source, which registers the one store that [`select_store`] picks.
async fn validate_file_source(
    store_kind: StoreKind,
    storage_url: &url::Url,
    storage_location: Option<ext::StorageLocationAlias>,
    layer_info: Arc<LayerInfo>,
    requested_store_id: Option<StoreId>,
    segment_id_override: Option<SegmentId>,
    seen: &mut BTreeMap<(LayerName, SegmentId), Vec<url::Url>>,
) -> tonic::Result<ValidatedSource> {
    let rrd_path = rrd_path_from_url(storage_url)?;
    let metadata = fs::metadata(&rrd_path)
        .await
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => tonic::Status::not_found(format!(
                "RRD file not found, file does not exist: {rrd_path:?}"
            )),
            _ => tonic::Status::internal(format!(
                "Failed to check whether RRD file exists: {err:#}\nFile path: {rrd_path:?}"
            )),
        })?;
    if !metadata.is_file() {
        return Err(tonic::Status::not_found(format!(
            "RRD file not found, path is not a file: {rrd_path:?}"
        )));
    }

    let store_id = select_store(&rrd_path, storage_url, store_kind, requested_store_id).await?;

    let segment_id =
        segment_id_override.unwrap_or_else(|| SegmentId::from(store_id.recording_id()));
    seen.entry((layer_info.name.clone(), segment_id.clone()))
        .or_default()
        .push(storage_url.clone());

    Ok(ValidatedSource::File(ValidatedFileSource {
        rrd_path,
        layer_info,
        storage_url: storage_url.clone(),
        storage_location,
        store_id,
        segment_id,
    }))
}

fn rrd_path_from_url(storage_url: &url::Url) -> tonic::Result<PathBuf> {
    // A host in a `file://` uri is refused on every platform. `Url::to_file_path` reads it as the
    // server of a UNC path on Windows, which would take uris that no other platform reads.
    if storage_url.scheme() == "file" && storage_url.host().is_some() {
        return Err(tonic::Status::not_found(format!(
            "RRD file not found, file URI should not have a host: {storage_url} \
             (this may be caused by invalid relative-path URI)"
        )));
    }

    let rrd_path = cfg_select! {
        target_arch = "wasm32" => {
            // NOTE: `Url::to_file_path` is not available on browser Wasm targets, so keep the
            // Wasm conversion here in sync with native file-URL semantics.
            if storage_url.scheme() == "file" && storage_url.host().is_none() {
                let path = storage_url.path().strip_prefix('/').ok_or(());
                path.and_then(|path| {
                    use percent_encoding::percent_decode;
                    let mut bytes = Vec::with_capacity(storage_url.path().len());
                    for segment in path.split('/') {
                        bytes.push(b'/');
                        bytes.extend(percent_decode(segment.as_bytes()));
                    }

                    String::from_utf8(bytes)
                        .map(PathBuf::from)
                        // relint: allow(map_err_dropped): mirrors `Url::to_file_path`, whose error is `()`
                        .map_err(|_err| ())
                })
            } else {
                Err(())
            }
        }
        _ => storage_url.to_file_path(),
    };

    // TODO(RR-6744): report an unsupported scheme such as `s3://` as such, not as a missing file.
    let Ok(rrd_path) = rrd_path else {
        return Err(tonic::Status::not_found(format!(
            "RRD file not found, could not load URI: {storage_url}"
        )));
    };

    Ok(rrd_path)
}

fn check_intra_request_duplicates(
    seen: &BTreeMap<(LayerName, SegmentId), Vec<url::Url>>,
) -> tonic::Result<()> {
    let duplicates: Vec<_> = seen.iter().filter(|(_, urls)| urls.len() > 1).collect();
    if duplicates.is_empty() {
        return Ok(());
    }

    let details: Vec<String> = duplicates
        .iter()
        .map(|((layer, segment_id), urls)| {
            let uri_lines = urls
                .iter()
                .map(|u| format!("    {u}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("  segment id: {segment_id}, layer name: {layer}\n{uri_lines}")
        })
        .collect();

    Err(tonic::Status::invalid_argument(format!(
        "duplicate segment layers in request:\n{}",
        details.join("\n")
    )))
}

// ---

/// Phase 2: load file-backed sources and unify them with already-registered sources.
async fn load_sources(validated: Vec<ValidatedSource>) -> tonic::Result<Vec<ReadySource>> {
    let mut ready: Vec<ReadySource> = Vec::new();

    for source in validated {
        match source {
            ValidatedSource::Memory {
                store_slot_id,
                resolved,
                segment_id,
                layer_info,
            } => {
                let storage_url =
                    Url::parse(&format!("memory:///store/{store_slot_id}")).map_err(|err| {
                        tonic::Status::internal(format!("failed to build memory URL: {err}"))
                    })?;
                ready.push(ReadySource {
                    store_slot_id,
                    resolved,
                    segment_id,
                    layer_info,
                    storage_url,
                    storage_location: None,
                });
            }

            ValidatedSource::File(ValidatedFileSource {
                rrd_path,
                layer_info,
                storage_url,
                storage_location,
                store_id,
                segment_id,
            }) => {
                re_log::info!("Loading {rrd_path:?}…");

                let resolved = ResolvedStore::load_rrd_store(&rrd_path, &store_id)
                    .await?
                    .ok_or_else(|| {
                        tonic::Status::internal(format!(
                            "store {store_id:?} was found when validating the RRD, but not when \
                             loading it\nFile path: {rrd_path:?}"
                        ))
                    })?;

                ready.push(ReadySource {
                    store_slot_id: StoreSlotId::new(),
                    resolved,
                    segment_id,
                    layer_info,
                    storage_url,
                    storage_location,
                });
            }
        }
    }

    Ok(ready)
}

// ---

/// Phase 3: register stores in the pool and add sources to the dataset.
async fn register_sources(
    store: &mut InMemoryStore,
    dataset_id: EntryId,
    ready: Vec<ReadySource>,
    on_duplicate: IfDuplicateBehavior,
) -> tonic::Result<RegisterWithDatasetResult> {
    let mut result = RegisterWithDatasetResult::default();
    let mut failed_task_results: Vec<(TaskId, TaskResult)> = vec![];

    for source in &ready {
        store.register_store_with_id(source.store_slot_id, &source.resolved);
    }

    {
        let dataset = store.dataset_mut(dataset_id)?;

        for source in ready {
            let add_result = dataset
                .add_source(
                    source.segment_id.clone(),
                    source.layer_info.clone(),
                    source.store_slot_id,
                    source.resolved,
                    source.storage_url.clone(),
                    source.storage_location,
                    jiff::Timestamp::now(),
                    on_duplicate,
                )
                .await;

            match add_result {
                Ok(()) => {
                    result.segment_ids.push(source.segment_id);
                    result.segment_layers.push(source.layer_info.name.clone());
                    result.segment_types.push(ext::DataSourceKind::Rrd);
                    result.storage_urls.push(source.storage_url);
                    result.task_ids.push(TaskId {
                        id: TASK_ID_SUCCESS.to_owned(),
                    });
                }

                // Per-segment rejections fail just this source's task, matching how Rerun DB
                // reports them during registration. The other sources in the request are
                // unaffected.
                Err(
                    Error::SchemaConflict(msg)
                    | Error::SegmentRejected(msg)
                    | Error::SegmentLimitReached(msg),
                ) => {
                    push_failed_source(
                        &mut result,
                        &mut failed_task_results,
                        source.segment_id,
                        source.layer_info.name.clone(),
                        source.storage_url,
                        &msg,
                    );
                }
                Err(Error::LayerAlreadyExists(_)) => {
                    push_failed_source(
                        &mut result,
                        &mut failed_task_results,
                        source.segment_id,
                        source.layer_info.name.clone(),
                        source.storage_url,
                        "already exists",
                    );
                }

                // Everything else aborts the batch.
                Err(other_err) => {
                    return Err(other_err.into());
                }
            }
        }
    }

    // Register all task results now that the mutable borrow of dataset is done
    for (task_id, task_result) in failed_task_results {
        store.task_registry().register_failure(task_id, task_result);
    }

    Ok(result)
}

/// Records a source whose registration failed: its response row carries a fresh task id, and
/// that task settles as failed with the same message shape Rerun DB uses.
fn push_failed_source(
    result: &mut RegisterWithDatasetResult,
    failed_task_results: &mut Vec<(TaskId, TaskResult)>,
    segment_id: SegmentId,
    layer_name: LayerName,
    storage_url: Url,
    reason: &str,
) {
    let message = format!(
        "Registration failed for the segments/layers listed below.\n- Segment {:?}, layer {:?}: {reason}",
        segment_id.as_str(),
        layer_name.as_str(),
    );

    result.segment_ids.push(segment_id);
    result.segment_layers.push(layer_name);
    result.segment_types.push(ext::DataSourceKind::Rrd);
    result.storage_urls.push(storage_url);

    let task_id = TaskId::new();
    result.task_ids.push(task_id.clone());
    failed_task_results.push((task_id, TaskResult::failed(message)));
}

// ---

/// The store that a data source registers out of the RRD file at `rrd_path`, without loading
/// chunk data.
///
/// With `requested_store_id`, that is this store, which the file must hold and which must be of
/// kind `store_kind`.
///
/// Without it, that is the first store of kind `store_kind` that the file announces, in stream
/// order. A file with no such store is refused.
async fn select_store(
    rrd_path: &Path,
    storage_url: &url::Url,
    store_kind: StoreKind,
    requested_store_id: Option<StoreId>,
) -> tonic::Result<StoreId> {
    let file = cfg_select! {
        target_arch = "wasm32" => re_web::fs::File::open(rrd_path).await.map_err(|err| {
            tonic::Status::internal(format!(
                "Failed to open RRD file: {err:#}\nFile path: {rrd_path:?}"
            ))
        })?,
        _ => {
            // TODO(tokio-rs/tokio#1529): positional reads block the reactor; use `std::fs::File`
            // until an async positional file API lands (or push reads to `spawn_blocking`).
            std::fs::File::open(rrd_path).map_err(|err| {
                tonic::Status::internal(format!(
                    "Failed to open RRD file: {err:#}\nFile path: {rrd_path:?}"
                ))
            })?
        }
    };

    let store_ids: BTreeSet<StoreId> = match re_log_encoding::enumerate_rrd_stores(&file).await {
        Ok(store_ids) => store_ids.into_iter().collect(),
        Err(err) => return Err(enumerate_error_status(err, &file, rrd_path).await),
    };

    if let Some(store_id) = requested_store_id {
        if store_id.kind() != store_kind {
            return Err(tonic::Status::invalid_argument(format!(
                "cannot register store {store_id:?} of kind {} in a dataset of kind {store_kind}\n\
                 URL: {storage_url}",
                store_id.kind(),
            )));
        }
        if !store_ids.contains(&store_id) {
            return Err(tonic::Status::invalid_argument(format!(
                "store {store_id:?} not found in the RRD\nURL: {storage_url}"
            )));
        }
        return Ok(store_id);
    }

    let no_store = || {
        tonic::Status::invalid_argument(format!(
            "no {store_kind} store found in the RRD\nURL: {storage_url}"
        ))
    };

    let candidate_count = store_ids
        .iter()
        .filter(|store_id| store_id.kind() == store_kind)
        .count();

    // Checked first, because not finding a store means reading every message header of the file.
    if candidate_count == 0 {
        return Err(no_store());
    }

    let first = re_log_encoding::find_first_rrd_store(&file, |store_id| {
        store_id.kind() == store_kind && store_ids.contains(store_id)
    })
    .await;
    match first {
        Ok(Some(info)) => {
            let store_id = info.store_id;
            if candidate_count > 1 {
                re_log::warn!(
                    "Registering only {store_id:?}, the first of the {candidate_count} {store_kind} stores of the RRD: name a store in the data source to register another one\nURL: {storage_url}"
                );
            }
            Ok(store_id)
        }
        Ok(None) => Err(no_store()),
        Err(err) => Err(enumerate_error_status(err, &file, rrd_path).await),
    }
}

/// Classifies a failure to enumerate the stores of the RRD file at `rrd_path`.
async fn enumerate_error_status(
    err: re_log_encoding::CodecError,
    file: &impl re_async::AsyncReadAt,
    rrd_path: &Path,
) -> tonic::Status {
    match err {
        re_log_encoding::CodecError::NotAnRrd(err) => {
            let file_type = guess_file_type(file).await;
            tonic::Status::invalid_argument(format!(
                "{err} (detected file type: {file_type})\nFile path: {rrd_path:?}"
            ))
        }
        err @ (re_log_encoding::CodecError::IncompatibleRerunVersion { .. }
        | re_log_encoding::CodecError::InvalidOptions(
            re_log_encoding::rrd::OptionsError::RemovedMsgPackSerializer,
        )
        | re_log_encoding::CodecError::OldRrdVersion) => {
            tonic::Status::failed_precondition(format!(
                "Failed to enumerate RRD stores: {err:#}: the .rrd was written by an unsupported version of Rerun: re-export it with a supported version"
            ))
        }
        err => {
            let code = match &err {
                re_log_encoding::CodecError::Io(err)
                    if err.kind() != std::io::ErrorKind::UnexpectedEof =>
                {
                    tonic::Code::Internal
                }
                re_log_encoding::CodecError::DecompressionAllocation(_) => tonic::Code::Internal,
                _ => tonic::Code::InvalidArgument,
            };
            tonic::Status::new(code, format!("Failed to enumerate RRD stores: {err:#}"))
        }
    }
}

/// Guess what a file is from its magic bytes, e.g. `image/png (.png)`, or `unknown`.
async fn guess_file_type(file: &impl re_async::AsyncReadAt) -> String {
    let prefix = match file.size().await {
        Ok(size) => file
            .read_exact_at(re_span::Span::from_start_len(
                0,
                size.min(MAX_FILE_TYPE_PREFIX_LEN),
            ))
            .await
            .ok(),
        Err(_err) => None,
    };

    prefix.and_then(|prefix| infer::get(&prefix)).map_or_else(
        || "unknown".to_owned(),
        |kind| format!("{} (.{})", kind.mime_type(), kind.extension()),
    )
}

/// Parses a `memory:///store/{store_slot_id}` URL and returns the [`StoreSlotId`].
fn parse_memory_url(url: &url::Url) -> tonic::Result<StoreSlotId> {
    let path = url.path();
    let slot_id_str = path.strip_prefix("/store/").ok_or_else(|| {
        tonic::Status::invalid_argument(format!(
            "invalid memory URL format, expected memory:///store/{{store_slot_id}}: {url}"
        ))
    })?;
    slot_id_str.parse::<StoreSlotId>().map_err(|err| {
        tonic::Status::invalid_argument(format!(
            "invalid store slot ID in memory URL '{url}': {err}"
        ))
    })
}
