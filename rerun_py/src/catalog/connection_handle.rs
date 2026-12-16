use arrow::array::RecordBatch;
use arrow::datatypes::SchemaRef;
use arrow::error::ArrowError;
use arrow::ffi_stream::ArrowArrayStreamReader;
use futures::SinkExt as _;
use futures::channel::mpsc;
use itertools::Itertools as _;
use pyo3::exceptions::{PyOSError, PyRuntimeError, PyValueError};
use pyo3::{PyResult, Python};

use re_catalog_client::{CatalogClient, DatasetSelection, RegistrationHandle, StageOpt};
use re_log_types::{EntryId, EntryName, StoreId};
use re_protos::cloud::v1alpha1::ext as cloud_ext;
use re_protos::cloud::v1alpha1::ext::{
    ApplyDatasetPolicyResponse, DataSource, DatasetDetails, DatasetEntry, DatasetPolicy,
    EntryDetails, ObjectKey, StorageLocationAlias, TableDetails, TableEntry, VersionResponse,
};
use re_protos::cloud::v1alpha1::{DatasetQueryScope, EntryFilter};
use re_protos::common::v1alpha1::TaskId;
use re_protos::common::v1alpha1::ext::{IfDuplicateBehavior, SegmentId};
use re_redap_client::{ConnectionClient, ConnectionRegistryHandle, DatasetSchema, TraceId};
use re_types_core::LayerName;

use crate::catalog::table_entry::PyTableInsertModeInternal;
use crate::catalog::to_py_err;
use crate::utils::{get_tokio_runtime, wait_for_future};

fn stage_options(method: &str) -> PyResult<StageOpt> {
    Ok(match method {
        "auto" => StageOpt::default(),
        "single" => StageOpt::single(),
        "multipart" => StageOpt::multipart(),
        _ => {
            return Err(PyValueError::new_err(
                "upload_method must be 'auto', 'single', or 'multipart'",
            ));
        }
    })
}

/// Connection handle to a catalog service.
#[derive(Clone)]
pub(crate) struct PyConnectionHandle {
    inner: CatalogClient,
}

impl PyConnectionHandle {
    pub fn new(connection_registry: ConnectionRegistryHandle, origin: re_uri::Origin) -> Self {
        Self {
            inner: CatalogClient::new(
                connection_registry.connection_handle(origin),
                re_async::AsyncRuntimeHandle::new_native(get_tokio_runtime().handle().clone()),
            ),
        }
    }

    pub async fn client(&self) -> PyResult<ConnectionClient> {
        self.inner.client().await.map_err(to_py_err)
    }

    pub fn inner(&self) -> &CatalogClient {
        &self.inner
    }

    pub fn origin(&self) -> &re_uri::Origin {
        self.inner.origin()
    }
}

impl PyConnectionHandle {
    #[tracing::instrument(level = "info", skip_all)]
    pub fn stage_file(
        &self,
        py: Python<'_>,
        path: std::path::PathBuf,
        key: String,
        upload_method: &str,
        storage_location: Option<String>,
    ) -> PyResult<(String, Option<String>)> {
        let key = ObjectKey::try_new(key).map_err(|err| PyValueError::new_err(err.to_string()))?;
        let opt = stage_options(upload_method)?;
        let storage_location = super::dataset_entry::parse_storage_location(storage_location)?;

        wait_for_future(py, async move {
            let file = std::fs::File::open(&path).map_err(|err| {
                PyOSError::new_err(format!(
                    "failed to open source: {err}\nFile path: {}",
                    path.display()
                ))
            })?;
            let (url, alias) = Box::pin(self.inner.stage_opt(key, file, storage_location, opt))
                .await
                .map_err(to_py_err)?;
            Ok((url.to_string(), alias.map(Into::into)))
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn stage_bytes(
        &self,
        py: Python<'_>,
        bytes: &[u8],
        key: String,
        upload_method: &str,
        storage_location: Option<String>,
    ) -> PyResult<(String, Option<String>)> {
        let key = ObjectKey::try_new(key).map_err(|err| PyValueError::new_err(err.to_string()))?;
        let opt = stage_options(upload_method)?;
        let storage_location = super::dataset_entry::parse_storage_location(storage_location)?;
        let bytes = bytes::Bytes::copy_from_slice(bytes);

        wait_for_future(py, async move {
            let (url, alias) = Box::pin(self.inner.stage_opt(key, bytes, storage_location, opt))
                .await
                .map_err(to_py_err)?;
            Ok((url.to_string(), alias.map(Into::into)))
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn version_info(&self, py: Python<'_>) -> PyResult<VersionResponse> {
        wait_for_future(py, async {
            self.client().await?.version_info().await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn rtt(&self, py: Python<'_>, num_pings: usize) -> PyResult<std::time::Duration> {
        wait_for_future(py, async {
            self.client().await?.rtt(num_pings).await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn bandwidth_bytes_per_sec(
        &self,
        py: Python<'_>,
        num_bytes: u64,
        rtt: std::time::Duration,
    ) -> PyResult<Option<f64>> {
        wait_for_future(py, async {
            self.client()
                .await?
                .bandwidth_bytes_per_sec(num_bytes, rtt)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn get_storage_locations(&self, py: Python<'_>) -> PyResult<cloud_ext::StorageLocations> {
        wait_for_future(py, async {
            self.inner.get_storage_locations().await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn find_entries(&self, py: Python<'_>, filter: EntryFilter) -> PyResult<Vec<EntryDetails>> {
        wait_for_future(py, async {
            self.inner.find_entries(filter).await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn delete_entry(&self, py: Python<'_>, entry_id: EntryId) -> PyResult<()> {
        wait_for_future(py, async {
            self.inner.delete_entry(entry_id).await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn update_entry(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        entry_details_update: cloud_ext::EntryDetailsUpdate,
    ) -> PyResult<cloud_ext::EntryDetails> {
        wait_for_future(py, async {
            self.inner
                .update_entry(entry_id, entry_details_update)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn create_dataset(
        &self,
        py: Python<'_>,
        name: String,
        policy: Option<re_protos::cloud::v1alpha1::ext::DatasetPolicy>,
    ) -> PyResult<DatasetEntry> {
        let name = EntryName::new(name).map_err(|err| PyValueError::new_err(err.to_string()))?;
        wait_for_future(py, async {
            self.inner
                .create_dataset(name, policy)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn read_dataset(&self, py: Python<'_>, entry_id: EntryId) -> PyResult<DatasetEntry> {
        wait_for_future(py, async {
            self.inner.read_dataset(entry_id).await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn update_dataset(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        dataset_details: DatasetDetails,
    ) -> PyResult<DatasetEntry> {
        wait_for_future(py, async {
            self.inner
                .update_dataset(entry_id, dataset_details)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn apply_dataset_policy(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        policy: DatasetPolicy,
    ) -> PyResult<ApplyDatasetPolicyResponse> {
        wait_for_future(py, async {
            self.inner
                .apply_dataset_policy(entry_id, policy)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn get_dataset_segment_ids(
        &self,
        py: Python<'_>,
        selection: impl Into<DatasetSelection>,
    ) -> PyResult<Vec<String>> {
        let selection = selection.into();
        wait_for_future(py, async {
            Ok(self
                .inner
                .get_dataset_segment_ids(selection)
                .await
                .map_err(to_py_err)?
                .into_iter()
                .map(String::from)
                .collect())
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn get_assets_for_segment(
        &self,
        py: Python<'_>,
        asset_dataset: EntryId,
        segment_id: String,
    ) -> PyResult<Vec<String>> {
        wait_for_future(py, async {
            Ok(self
                .inner
                .get_assets_for_segment(asset_dataset, Some(&SegmentId::from(segment_id)))
                .await
                .map_err(to_py_err)?
                .iter()
                .map(|id| id.to_string())
                .collect())
        })
    }

    /// Read one segment's mutable properties as a single-row record batch, plus its revision.
    ///
    /// `None` means the segment has no properties.
    #[tracing::instrument(level = "info", skip_all)]
    pub fn get_segment_properties(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        segment_id: String,
    ) -> PyResult<Option<(RecordBatch, u64)>> {
        wait_for_future(py, async {
            self.inner
                .get_segment_properties(entry_id, SegmentId::from(segment_id))
                .await
                .map_err(to_py_err)
        })
    }

    /// Replace one segment's mutable properties, returning the new revision.
    ///
    /// With `expected_revision` set the write only lands if the stored revision matches. `0` means
    /// "only if the segment has no properties yet".
    #[tracing::instrument(level = "info", skip_all)]
    pub fn set_segment_properties(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        segment_id: String,
        properties: &RecordBatch,
        expected_revision: Option<u64>,
    ) -> PyResult<u64> {
        wait_for_future(py, async {
            self.inner
                .set_segment_properties(
                    entry_id,
                    SegmentId::from(segment_id),
                    properties,
                    expected_revision,
                )
                .await
                .map_err(to_py_err)
        })
    }

    /// Delete the mutable properties of several segments.
    #[tracing::instrument(level = "info", skip_all)]
    pub fn delete_segment_properties(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        segment_ids: Vec<String>,
    ) -> PyResult<()> {
        wait_for_future(py, async {
            self.inner
                .delete_segment_properties(
                    entry_id,
                    segment_ids.into_iter().map(SegmentId::from).collect(),
                )
                .await
                .map_err(to_py_err)
        })
    }

    #[expect(deprecated)] // TODO(RR-6671): Remove together with `CatalogClient.register_table`.
    #[tracing::instrument(level = "info", skip_all)]
    pub fn register_table(
        &self,
        py: Python<'_>,
        name: EntryName,
        url: url::Url,
    ) -> PyResult<TableEntry> {
        wait_for_future(py, async {
            self.inner
                .register_table(name, url)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn create_table_entry(
        &self,
        py: Python<'_>,
        name: &EntryName,
        schema: SchemaRef,
        url: Option<url::Url>,
    ) -> PyResult<TableEntry> {
        let entry_id = wait_for_future(py, async {
            self.inner
                .create_table(name.clone(), url, schema)
                .await
                .map_err(to_py_err)
        })?;

        self.read_table(py, entry_id.details.id)
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn read_table(&self, py: Python<'_>, entry_id: EntryId) -> PyResult<TableEntry> {
        wait_for_future(py, async {
            self.inner.read_table(entry_id).await.map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn update_table(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        table_details: TableDetails,
    ) -> PyResult<TableEntry> {
        wait_for_future(py, async {
            self.inner
                .update_table(entry_id, table_details)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn write_table(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        reader: ArrowArrayStreamReader,
        insert_mode: PyTableInsertModeInternal,
    ) -> PyResult<()> {
        wait_for_future(py, async {
            let (mut batches_tx, batches_rx) = mpsc::channel(0);

            // `reader` blocks until its next batch is ready, which may depend on another request
            // to the same server. The HTTP/2 client first polls the body of a request on the task
            // that sends every request of the connection, so the body must never wait on `reader`.
            let read = tokio::task::spawn_blocking(move || {
                for batch in reader {
                    let sent = futures::executor::block_on(batches_tx.send(batch?));
                    if sent.is_err() || batches_tx.is_closed() {
                        break;
                    }
                }
                Ok::<(), ArrowError>(())
            });

            // When the write fails, `read` is left to end on its own: it only does so once
            // `reader` returns from its current batch, which can take arbitrarily long.
            self.inner
                .write_table(batches_rx, entry_id, insert_mode.into())
                .await
                .map_err(to_py_err)?;

            read.await
                .map_err(|err| {
                    PyRuntimeError::new_err(format!("Failed to read the batches to write: {err}"))
                })?
                .map_err(|err| {
                    PyValueError::new_err(format!(
                        "Failed to read the batches to write (those read before the failure were written): {err}"
                    ))
                })
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn get_dataset_schema(
        &self,
        py: Python<'_>,
        entry_id: EntryId,
        scope: DatasetQueryScope,
    ) -> PyResult<DatasetSchema> {
        wait_for_future(py, async {
            self.inner
                .get_dataset_schema(entry_id, scope)
                .await
                .map_err(to_py_err)
        })
    }

    /// Initiate registration of the provided recording URIs with a dataset and return the
    /// corresponding task descriptors.
    ///
    /// Custom layers can be specified via `recording_layers`:
    /// * When empty, this defaults to `["base"]`.
    /// * If longer than `recording_uris`, `recording_layers` will be truncated.
    /// * If shorter than `recording_uris`, `recording_layers` will be extended by repeating its last value.
    ///   I.e. an empty `recording_layers` will result in `"base"` begin repeated `len(recording_layers)` times.
    ///
    /// `segment_ids` and `store_ids`, when set, must have the same length as `recording_uris`.
    /// A `None` in `store_ids` registers the first store of the dataset's kind in that RRD.
    ///
    /// NOTE: The server may pool multiple registrations into a single task. The result always has
    /// the same length as the output, so task ids may be duplicated.
    #[tracing::instrument(level = "info", skip_all)]
    #[expect(clippy::too_many_arguments)]
    pub fn register_with_dataset(
        &self,
        py: Python<'_>,
        dataset_id: EntryId,
        recording_uris: Vec<String>,
        recording_layers: Vec<LayerName>,
        segment_ids: Option<Vec<SegmentId>>,
        store_ids: Option<Vec<Option<StoreId>>>,
        on_duplicate: IfDuplicateBehavior,
        storage_location: Option<StorageLocationAlias>,
    ) -> PyResult<RegistrationHandle> {
        if let Some(segment_ids) = &segment_ids
            && segment_ids.len() != recording_uris.len()
        {
            return Err(PyValueError::new_err(format!(
                "`segment_id` must have the same length as `recording_uri`, got {} and {}",
                segment_ids.len(),
                recording_uris.len(),
            )));
        }
        if let Some(store_ids) = &store_ids
            && store_ids.len() != recording_uris.len()
        {
            return Err(PyValueError::new_err(format!(
                "`store` must have the same length as `recording_uri`, got {} and {}",
                store_ids.len(),
                recording_uris.len(),
            )));
        }

        let last_layer = recording_layers
            .last()
            .cloned()
            .unwrap_or_else(LayerName::base);

        let segment_ids: Vec<Option<SegmentId>> = match segment_ids {
            Some(ids) => ids.into_iter().map(Some).collect(),
            None => vec![None; recording_uris.len()],
        };
        let store_ids = store_ids.unwrap_or_else(|| vec![None; recording_uris.len()]);

        let data_sources = itertools::izip!(
            &recording_uris,
            std::iter::chain(
                recording_layers,
                std::iter::repeat_with(|| last_layer.clone()),
            ),
            segment_ids,
            store_ids,
        )
        .map(|(url, layer, segment_id, store_id)| {
            DataSource::new_rrd_layer(layer, url, storage_location.clone()).map(|ds| DataSource {
                segment_id_override: segment_id,
                store_id,
                ..ds
            })
        })
        .try_collect()
        .map_err(to_py_err)?;

        wait_for_future(py, async {
            self.inner
                .register_with_dataset(dataset_id, data_sources, on_duplicate)
                .await
                .map_err(to_py_err)
        })
    }

    /// Unregisters segments and layers from the dataset.
    ///
    /// This is an asynchronous operation, and returns a list of task ids.
    ///
    /// This method acts as a *product* filter:
    /// * empty `segments_to_drop` + empty `layers_to_drop`: invalid argument error
    /// * empty `segments_to_drop` + non-empty `layers_to_drop`: remove specified layers for *all* segments
    /// * non-empty `segments_to_drop` + empty `layers_to_drop`: remove *all* layers for specified segments
    /// * non-empty `segments_to_drop` + non-empty `layers_to_drop`: delete *all* specified layers for *all* specified segments
    ///
    /// If `force`, deletion will go through regardless of the segments/layers' current statuses.
    /// This is only useful in the very specific, catatrophic scenario where the contents of the
    /// task queue were lost and some tasks are now stuck in `status=pending` forever.
    /// Do not use this unless you know exactly what you're doing.
    #[tracing::instrument(level = "info", skip_all)]
    pub fn unregister_from_dataset(
        &self,
        py: Python<'_>,
        dataset_id: EntryId,
        segments_to_drop: Vec<SegmentId>,
        layers_to_drop: Vec<LayerName>,
        force: bool,
    ) -> PyResult<(Option<TraceId>, Vec<TaskId>)> {
        wait_for_future(py, async {
            self.inner
                .unregister_from_dataset(dataset_id, segments_to_drop, layers_to_drop, force)
                .await
                .map_err(to_py_err)
        })
    }

    /// Initiate registration of all the recordings within provided object store prefix (aka directory)
    /// and return the corresponding task descriptors.
    ///
    /// A custom layer can be specified via `recordings_layer`:
    /// * When empty, this defaults to `["base"]`.
    #[tracing::instrument(level = "info", skip_all)]
    pub fn register_with_dataset_prefix(
        &self,
        py: Python<'_>,
        dataset_id: EntryId,
        recordings_prefix: String,
        recordings_layer: LayerName,
        on_duplicate: IfDuplicateBehavior,
        storage_location: Option<StorageLocationAlias>,
    ) -> PyResult<RegistrationHandle> {
        let data_source =
            DataSource::new_rrd_layer_prefix(recordings_layer, recordings_prefix, storage_location)
                .map_err(to_py_err)?;
        let data_sources = vec![data_source];

        wait_for_future(py, async {
            self.inner
                .register_with_dataset(dataset_id, data_sources, on_duplicate)
                .await
                .map_err(to_py_err)
        })
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub fn do_global_maintenance(&self, py: Python<'_>) -> PyResult<()> {
        wait_for_future(py, async {
            self.client()
                .await?
                .do_global_maintenance()
                .await
                .map_err(to_py_err)
        })
    }
}
