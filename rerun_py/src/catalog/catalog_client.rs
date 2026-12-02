use std::sync::Arc;

use arrow::datatypes::Schema;
use arrow::pyarrow::PyArrowType;
use pyo3::exceptions::{PyLookupError, PyRuntimeError, PyValueError};
use pyo3::types::{PyAnyMethods as _, PyBytes, PyDict};
use pyo3::{IntoPyObject, Py, PyAny, PyErr, PyResult, Python, pyclass, pyfunction, pymethods};
use re_log_types::EntryName;
use re_protos::cloud::v1alpha1::{EntryFilter, EntryKind};

use re_datafusion::{NoOpObjectStoreAuthenticator, ObjectStoreAuthenticator};

use crate::catalog::chunk_indexing_policy::{PyNameSelection, to_policy};
use crate::catalog::datafusion_catalog::PyDataFusionCatalogProviderList;
use crate::catalog::errors::NotFoundError;
use crate::catalog::{
    AnyObjectStoreAuthenticator, PyConnectionHandle, PyDatasetEntryInternal, PyEntryId,
    PyRerunHtmlTable, PyTableEntryInternal, to_py_err,
};
use crate::trace_context::read_trace_context_from_python;
use crate::utils::wait_for_future;

/// (version, cloud_provider, cloud_region, features), as returned by `version_info`.
type VersionInfoTuple = (String, Option<String>, Option<String>, Vec<String>);

#[derive(IntoPyObject)]
struct StorageLocationDict {
    alias: String,
    display_name: Option<String>,
    region: String,
    bucket_name: String,
    prefix: Option<String>,
    read_only: bool,
}

#[derive(IntoPyObject)]
struct StorageLocationsDict {
    locations: Vec<StorageLocationDict>,
    default_alias: String,
}

/// (storage URL, expiry, method, request URL, headers).
type WriteAccessGrantTuple = (String, String, String, String, Vec<(String, Py<PyBytes>)>);

/// Client for a remote Rerun catalog server.
#[pyclass(
    name = "CatalogClientInternal",
    module = "rerun_bindings.rerun_bindings"
)]

pub struct PyCatalogClientInternal {
    connection: PyConnectionHandle,

    // If this isn't set, it means datafusion wasn't found
    datafusion_ctx: Option<Py<PyAny>>,

    /// Authentication for direct object store fetches made by dataframe queries.
    object_store_auth: Arc<dyn ObjectStoreAuthenticator>,

    /// The token the client was created with, for processes that must reconnect as this client.
    token: Option<String>,
}

impl PyCatalogClientInternal {
    pub(crate) fn connection(&self) -> &PyConnectionHandle {
        &self.connection
    }

    pub(crate) fn object_store_auth(&self) -> &Arc<dyn ObjectStoreAuthenticator> {
        &self.object_store_auth
    }
}

/// Used for testing only.
#[pyfunction]
#[pyo3(signature = (client, *, key, size_bytes))]
pub fn _get_write_access_grant(
    client: Py<PyCatalogClientInternal>,
    py: Python<'_>,
    key: String,
    size_bytes: Option<u64>,
) -> PyResult<WriteAccessGrantTuple> {
    use re_protos::cloud::v1alpha1::UploadMethod;
    use re_protos::cloud::v1alpha1::ext::{
        GetWriteAccessGrantRequest, HttpRequest, ObjectKey, Redemption, UrlSigning,
    };

    let _span = read_trace_context_from_python(py, "_get_write_access_grant").entered();
    let connection = client.borrow(py).connection.clone();
    let key = ObjectKey::try_new(key).map_err(|err| PyValueError::new_err(err.to_string()))?;
    let response = wait_for_future(py, async {
        connection
            .client()
            .await?
            .get_write_access_grant(GetWriteAccessGrantRequest {
                key,
                storage_location: None,
                size_bytes,
                supported_upload_methods: vec![UploadMethod::SingleRequest],
                signing: UrlSigning::Signed,
            })
            .await
            .map_err(to_py_err)
    })?;
    let request = match response.grant.redemption {
        Redemption::HttpRequest(request) => request,
        Redemption::MultipartSession(_) => {
            return Err(PyRuntimeError::new_err(
                "server returned a multipart grant, which this client did not accept",
            ));
        }
    };
    let (method, url, headers) = match request {
        HttpRequest::External {
            method,
            url,
            headers,
        } => (method, url, headers),
        HttpRequest::SameOrigin {
            method,
            path_and_query,
            headers,
        } => {
            let url = url::Url::parse(&connection.origin().as_url())
                .and_then(|base| base.join(path_and_query.as_str()))
                .map_err(to_py_err)?;
            (method, url, headers)
        }
    };
    Ok((
        response.storage_url.to_string(),
        response.grant.expires_at.to_string(),
        method.to_string(),
        url.to_string(),
        headers
            .iter()
            .map(|(name, value)| {
                (
                    name.to_string(),
                    PyBytes::new(py, value.as_bytes()).unbind(),
                )
            })
            .collect(),
    ))
}

fn setup_datafusion_context(py: Python<'_>) -> PyResult<Py<PyAny>> {
    let df_module = py.import("datafusion")?;

    let config_options = PyDict::new(py);
    // TODO(RR-6101): share these options with `ordered_record_batch_stream` in `dataset_selection.rs`.
    config_options.set_item("datafusion.execution.coalesce_batches", "false")?;

    if let Some(cores) = re_datafusion::rerun_sdk_num_cpus() {
        config_options.set_item("datafusion.execution.target_partitions", cores.to_string())?;
    }

    let session_config = df_module.call_method1("SessionConfig", (config_options,))?;
    let datafusion_ctx = df_module.call_method1("SessionContext", (session_config,))?;

    let html_renderer = PyRerunHtmlTable::new(None, None);
    let format_fn = df_module
        .getattr("dataframe_formatter")
        .and_then(|df_formatter| df_formatter.getattr("set_formatter"));

    if let Ok(format_fn) = format_fn {
        let _ = format_fn.call1((html_renderer,))?;
    }

    Ok(datafusion_ctx.unbind())
}

#[pymethods]
impl PyCatalogClientInternal {
    #[staticmethod]
    pub fn datafusion_major_version() -> u64 {
        datafusion_ffi::version()
    }

    /// Create a new catalog client object.
    ///
    /// `client_name` overrides the client name this connection reports in `x-rerun-client-version`.
    #[new]
    #[pyo3(signature = (url, token=None, object_store_auth=None, client_name=None))]
    #[pyo3(text_signature = "(self, url, token=None, object_store_auth=None, client_name=None)")]
    fn new(
        py: Python<'_>,
        url: String,
        token: Option<String>,
        object_store_auth: Option<AnyObjectStoreAuthenticator>,
        client_name: Option<String>,
    ) -> PyResult<Self> {
        let _span = read_trace_context_from_python(py, "CatalogClient.__new__").entered();

        // NOTE: The entire TLS stack expects this global variable to be set. It doesn't matter
        // what we set it to. But we have to set it, or we will crash at runtime, as soon as
        // anything tries to do anything TLS-related.
        // This used to be implicitly done by `object_store`, just by virtue of depending on it,
        // but we removed that unused dependency, so now we must do it ourselves.
        _ = rustls::crypto::ring::default_provider().install_default();

        let origin = url.as_str().parse::<re_uri::Origin>().map_err(to_py_err)?;

        let mut connection_registry =
            re_redap_client::ConnectionRegistry::new_with_stored_credentials();
        if let Some(client_name) = client_name {
            connection_registry = connection_registry.with_client_name(client_name);
        }

        let credentials = match token
            .clone()
            .map(TryFrom::try_from)
            .transpose()
            .map_err(to_py_err)?
        {
            Some(token) => re_redap_client::Credentials::Token(token),
            None => re_redap_client::Credentials::Stored,
        };
        connection_registry.set_credentials(&origin, credentials);

        let connection = PyConnectionHandle::new(connection_registry, origin);

        let datafusion_ctx = setup_datafusion_context(py).ok();

        let object_store_auth = object_store_auth.map_or_else(
            || {
                Arc::new(NoOpObjectStoreAuthenticator::default())
                    as Arc<dyn ObjectStoreAuthenticator>
            },
            |auth| auth.into_authenticator(py),
        );

        let ret = Self {
            connection,
            datafusion_ctx,
            object_store_auth,
            token,
        };

        ret.register_catalog_provider_list(py)?;

        Ok(ret)
    }

    /// Get the URL of the catalog (a `rerun+http` URL).
    #[getter]
    pub fn url(&self) -> String {
        self.connection.origin().to_string()
    }

    /// The token this client was created with, if any.
    #[getter]
    pub fn token(&self) -> Option<String> {
        self.token.clone()
    }

    fn get_storage_locations(self_: Py<Self>, py: Python<'_>) -> PyResult<StorageLocationsDict> {
        use re_protos::cloud::v1alpha1::ext::{StorageLocation, StorageLocations};

        let _span =
            read_trace_context_from_python(py, "CatalogClient.get_storage_locations").entered();
        let connection = self_.borrow(py).connection.clone();
        let StorageLocations {
            locations,
            default_alias,
        } = connection.get_storage_locations(py)?;
        Ok(StorageLocationsDict {
            locations: locations
                .into_iter()
                .map(|location| {
                    let StorageLocation {
                        alias,
                        display_name,
                        region,
                        bucket_name,
                        prefix,
                        read_only,
                    } = location;
                    StorageLocationDict {
                        alias: alias.into(),
                        display_name,
                        region: region.into(),
                        bucket_name: bucket_name.into(),
                        prefix: prefix.map(Into::into),
                        read_only,
                    }
                })
                .collect(),
            default_alias: default_alias.into(),
        })
    }

    /// Returns version and deployment information as (version, cloud_provider, cloud_region, features).
    fn version_info(self_: Py<Self>, py: Python<'_>) -> PyResult<VersionInfoTuple> {
        let _span = read_trace_context_from_python(py, "CatalogClient.version_info").entered();
        let connection = self_.borrow(py).connection.clone();
        let info = connection.version_info(py)?;
        Ok((
            info.version,
            info.cloud_provider,
            info.cloud_region,
            info.features,
        ))
    }

    fn rtt_seconds(self_: Py<Self>, py: Python<'_>, num_pings: usize) -> PyResult<f64> {
        let _span = read_trace_context_from_python(py, "CatalogClient.rtt_seconds").entered();
        let connection = self_.borrow(py).connection.clone();
        Ok(connection.rtt(py, num_pings)?.as_secs_f64())
    }

    fn bandwidth_bytes_per_sec(
        self_: Py<Self>,
        py: Python<'_>,
        num_bytes: u64,
        rtt_seconds: f64,
    ) -> PyResult<Option<f64>> {
        let _span =
            read_trace_context_from_python(py, "CatalogClient.bandwidth_bytes_per_sec").entered();
        let connection = self_.borrow(py).connection.clone();
        let rtt = std::time::Duration::try_from_secs_f64(rtt_seconds)
            .map_err(|err| PyValueError::new_err(format!("invalid rtt_seconds: {err}")))?;
        connection.bandwidth_bytes_per_sec(py, num_bytes, rtt)
    }

    // TODO(RR-6055): Negotiate server support before exposing storage_location for staging.
    #[pyo3(signature = (path, *, key, upload_method))]
    fn stage_file(
        self_: Py<Self>,
        py: Python<'_>,
        path: String,
        key: String,
        upload_method: &str,
    ) -> PyResult<(String, Option<String>)> {
        let _span = read_trace_context_from_python(py, "CatalogClient.stage").entered();
        let connection = self_.borrow(py).connection.clone();
        connection.stage_file(py, path.into(), key, upload_method)
    }

    // TODO(RR-6055): Negotiate server support before exposing storage_location for staging.
    #[pyo3(signature = (data, *, key, upload_method))]
    fn stage_bytes(
        self_: Py<Self>,
        py: Python<'_>,
        data: Vec<u8>,
        key: String,
        upload_method: &str,
    ) -> PyResult<(String, Option<String>)> {
        let _span = read_trace_context_from_python(py, "CatalogClient.stage").entered();
        let connection = self_.borrow(py).connection.clone();
        connection.stage_bytes(py, &data, key, upload_method)
    }

    /// Get a list of all dataset entries in the catalog.
    fn datasets(
        self_: Py<Self>,
        py: Python<'_>,
        include_hidden: bool,
    ) -> PyResult<Vec<Py<PyDatasetEntryInternal>>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.datasets").entered();
        let connection = self_.borrow(py).connection.clone();

        let entry_details = connection.find_entries(
            py,
            EntryFilter {
                id: None,
                name: None,
                // Passing the deprecated `entry_kind` as None for
                // compatibility with older Rerun DB versions.
                //
                // With this setting legacy Rerun DB versions will return
                // return all known entry kinds, which we'll need to filter below.
                // See RR-5186.
                entry_kind: None,
                entry_kinds: vec![
                    EntryKind::Dataset as i32,
                    EntryKind::BlueprintDataset as i32,
                    EntryKind::AssetDataset as i32,
                ],
            },
        )?;

        entry_details
            .into_iter()
            .filter(|details| {
                matches!(
                    details.kind,
                    EntryKind::Dataset | EntryKind::BlueprintDataset | EntryKind::AssetDataset
                ) && (include_hidden || !details.name.is_hidden())
            })
            .filter_map(|details| match connection.read_dataset(py, details.id) {
                Ok(dataset_entry) => Some(Py::new(
                    py,
                    PyDatasetEntryInternal::new(self_.clone_ref(py), dataset_entry),
                )),
                Err(err) if err.is_instance_of::<NotFoundError>(py) => None,
                Err(err) => Some(Err(err)),
            })
            .collect()
    }

    /// Get a list of all table entries in the catalog.
    fn tables(
        self_: Py<Self>,
        py: Python<'_>,
        include_hidden: bool,
    ) -> PyResult<Vec<Py<PyTableEntryInternal>>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.tables").entered();
        let connection = self_.borrow(py).connection.clone();

        // `with_entry_kind` is deprecated and kept for compatibility with Rerun DB
        // older than 0.15. Drop when all customers are on 0.15 or newer.
        #[expect(deprecated)]
        let entry_details = connection.find_entries(
            py,
            EntryFilter::new()
                .with_entry_kind(EntryKind::Table)
                .with_entry_kinds([EntryKind::Table]),
        )?;

        entry_details
            .into_iter()
            .filter(|details| include_hidden || !details.name.is_hidden())
            .filter_map(|details| match connection.read_table(py, details.id) {
                Ok(table_entry) => Some(Py::new(
                    py,
                    PyTableEntryInternal::new(self_.clone_ref(py), table_entry),
                )),
                Err(err) if err.is_instance_of::<NotFoundError>(py) => None,
                Err(err) => Some(Err(err)),
            })
            .collect()
    }

    // ---

    /// Get a dataset by name or id.
    fn get_dataset(
        self_: Py<Self>,
        id: Py<PyEntryId>,
        py: Python<'_>,
    ) -> PyResult<Py<PyDatasetEntryInternal>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.get_dataset").entered();
        let connection = self_.borrow(py).connection.clone();
        let dataset_entry = connection.read_dataset(py, id.borrow(py).id)?;

        Py::new(
            py,
            PyDatasetEntryInternal::new(self_.clone_ref(py), dataset_entry),
        )
    }

    /// Get a table by name or id.
    ///
    /// Note: the entry table is named `__entries`.
    fn get_table(
        self_: Py<Self>,
        py: Python<'_>,
        id: Py<PyEntryId>,
    ) -> PyResult<Py<PyTableEntryInternal>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.get_table").entered();
        let connection = self_.borrow(py).connection.clone();
        let table_entry = connection.read_table(py, id.borrow(py).id)?;

        Py::new(
            py,
            PyTableEntryInternal::new(self_.clone_ref(py), table_entry),
        )
    }

    // ---

    /// Create a new dataset with the provided name.
    #[pyo3(signature = (name, chunk_indexing_policy = None))]
    fn create_dataset(
        self_: Py<Self>,
        py: Python<'_>,
        name: &str,
        chunk_indexing_policy: Option<(PyNameSelection, PyNameSelection)>,
    ) -> PyResult<Py<PyDatasetEntryInternal>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.create_dataset").entered();
        let connection = self_.borrow_mut(py).connection.clone();

        let policy = chunk_indexing_policy
            .map(|(entity_paths, timelines)| to_policy(entity_paths, timelines))
            .transpose()?
            .map(
                |chunk_indexing_policy| re_protos::cloud::v1alpha1::ext::DatasetPolicy {
                    chunk_indexing_policy: Some(chunk_indexing_policy),
                },
            );
        let dataset_entry = connection.create_dataset(py, name.to_owned(), policy)?;

        Py::new(
            py,
            PyDatasetEntryInternal::new(self_.clone_ref(py), dataset_entry),
        )
    }

    fn register_table(
        self_: Py<Self>,
        py: Python<'_>,
        name: String,
        url: String,
    ) -> PyResult<Py<PyTableEntryInternal>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.register_table").entered();
        let connection = self_.borrow_mut(py).connection.clone();

        let url = url
            .parse::<url::Url>()
            .map_err(|err| PyValueError::new_err(format!("Invalid URL: {err}")))?;

        let name = EntryName::new(name).map_err(|err| PyValueError::new_err(err.to_string()))?;
        let table_entry = connection.register_table(py, name, url)?;

        Py::new(
            py,
            PyTableEntryInternal::new(self_.clone_ref(py), table_entry),
        )
    }

    /// Create a table entry.
    ///
    /// NOTE: when provided, `url` is a _prefix_ for the table location, and we must ensure that
    /// the actual url is unique by inserting a UUID in the path. This is different from the
    /// semantics of the layers below ([`re_redap_client::ConnectionClient::create_table_entry`] and
    /// redap), which expect a full url that we must guarantee is free to use.
    fn create_table(
        self_: Py<Self>,
        py: Python<'_>,
        name: String,
        schema: PyArrowType<Schema>,
        url: Option<String>,
    ) -> PyResult<Py<PyTableEntryInternal>> {
        let _span = read_trace_context_from_python(py, "CatalogClient.create_table").entered();
        let connection = self_.borrow_mut(py).connection.clone();

        // Verify we have a valid table name
        let dialect = datafusion::logical_expr::sqlparser::dialect::GenericDialect;
        let _ = datafusion::logical_expr::sqlparser::parser::Parser::new(&dialect)
            .try_with_sql(name.as_str())
            .and_then(|mut parser| parser.parse_multipart_identifier())
            .map_err(|err| PyValueError::new_err(format!("Invalid table name. {err}")))?;

        let url = url
            .map(|url| {
                let mut url = url
                    .parse::<url::Url>()
                    .map_err(|err| PyValueError::new_err(format!("Invalid URL: {err}")))?;

                if url.cannot_be_a_base() {
                    return Err(PyValueError::new_err(format!(
                        "URL cannot be a base: {url}"
                    )));
                }
                url.path_segments_mut()
                    .expect("just checked with cannot_be_a_base()")
                    .push(&re_tuid::Tuid::new().to_string());
                Ok::<_, PyErr>(url)
            })
            .transpose()?;

        let schema = Arc::new(schema.0);
        let name = EntryName::new(name).map_err(|err| PyValueError::new_err(err.to_string()))?;
        let table_entry = connection.create_table_entry(py, &name, schema, url)?;

        Py::new(
            py,
            PyTableEntryInternal::new(self_.clone_ref(py), table_entry),
        )
    }

    // ---

    /// Perform global maintenance tasks on the server.
    fn do_global_maintenance(self_: Py<Self>, py: Python<'_>) -> PyResult<()> {
        let _span =
            read_trace_context_from_python(py, "CatalogClient.do_global_maintenance").entered();
        let connection = self_.borrow_mut(py).connection.clone();

        connection.do_global_maintenance(py)
    }

    // ---

    /// The DataFusion context (if available).
    pub fn ctx(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        if let Some(datafusion_ctx) = &self.datafusion_ctx {
            Ok(datafusion_ctx.clone_ref(py))
        } else {
            Err(PyRuntimeError::new_err(
                "DataFusion context not available (the `datafusion` package may need to be installed)".to_owned(),
            ))
        }
    }

    fn __repr__(&self) -> String {
        format!("CatalogClient({})", self.connection.origin())
    }

    // ---

    fn _entry_id_from_entry_name(
        self_: Py<Self>,
        py: Python<'_>,
        name: String,
    ) -> PyResult<Py<PyEntryId>> {
        let _span =
            read_trace_context_from_python(py, "CatalogClient._entry_id_from_entry_name").entered();
        let connection = self_.borrow(py).connection.clone();

        let entry_details = connection.find_entries(py, EntryFilter::new().with_name(&name))?;

        if entry_details.is_empty() {
            return Err(PyLookupError::new_err(format!(
                "No entry found with name {name:?}"
            )));
        }

        Py::new(py, PyEntryId::from(entry_details[0].id))
    }
}

impl PyCatalogClientInternal {
    /// Install a single lazy [`PyDataFusionCatalogProviderList`] on the session context. The
    /// list resolves catalogs on demand, so this call performs no gRPC; subsequent SQL
    /// planning never fans out to wildcard `FindEntries` either.
    #[tracing::instrument(skip_all)]
    fn register_catalog_provider_list(&self, py: Python<'_>) -> Result<(), PyErr> {
        let Some(ctx) = self.datafusion_ctx.as_ref() else {
            return Ok(());
        };

        let connection = wait_for_future(py, self.connection.inner().connection().connection())
            .map_err(to_py_err)?;
        let provider_list =
            PyDataFusionCatalogProviderList::new(connection.client, connection.analytics);

        ctx.call_method1(py, "register_catalog_provider_list", (provider_list,))?;
        Ok(())
    }
}
