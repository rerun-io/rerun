use pyo3::exceptions::PyValueError;
use pyo3::types::{
    PyAnyMethods as _, PyDict, PyDictMethods as _, PyModule, PyModuleMethods as _, PyString,
    PyStringMethods as _,
};
use pyo3::{Bound, PyResult, Python, pyclass, pymethods};
use re_db_local::{self, Args as ServerArgs, NamedPathCollection};

#[pyclass(name = "_ServerInternal", module = "rerun_bindings.rerun_bindings")]
pub struct PyServerInternal {
    handle: Option<re_db_local::ServerHandle>,
    host: std::net::IpAddr,
    origin: re_uri::Origin,
}

#[pymethods]
impl PyServerInternal {
    #[new]
    #[pyo3(
        text_signature = "(self, host, port, datasets, dataset_prefixes, tables, storage, read_only_storage, temporary)"
    )]
    pub fn new(
        py: Python<'_>,
        host: &str,
        port: u16,
        datasets: &Bound<'_, PyDict>,
        dataset_prefixes: &Bound<'_, PyDict>,
        tables: &Bound<'_, PyDict>,
        storage: std::collections::BTreeMap<String, std::path::PathBuf>,
        read_only_storage: std::collections::BTreeMap<String, std::path::PathBuf>,
        temporary: bool,
    ) -> PyResult<Self> {
        let datasets = extract_named_collections(datasets);
        let dataset_prefixes = extract_named_paths(dataset_prefixes);
        let tables = extract_named_paths(tables);
        let storage_location = |(alias, path): (String, std::path::PathBuf)| {
            re_db_local::LocalStorageLocation::new(
                re_protos::cloud::v1alpha1::ext::StorageLocationAlias::try_new(alias)?,
                path,
            )
        };

        // we can re-use the CLI argument to construct the server
        let args = ServerArgs {
            host: host.to_owned(),
            port,
            datasets,
            dataset_prefixes,
            tables,
            default_storage: None,
            temporary,
            storage: storage
                .into_iter()
                .map(storage_location)
                .collect::<Result<_, _>>()
                .map_err(|err| PyValueError::new_err(err.to_string()))?,
            read_only_storage: read_only_storage
                .into_iter()
                .map(storage_location)
                .collect::<Result<_, _>>()
                .map_err(|err| PyValueError::new_err(err.to_string()))?,
            latency_ms: 0, // no artificial latency
            bandwidth_limit: None,
            cors_allow_origin: vec![],
        };

        let host: std::net::IpAddr = host
            .parse()
            .map_err(|err| PyValueError::new_err(format!("Invalid IP: {host:?}: {err}")))?;

        crate::utils::wait_for_future(py, async {
            let handle = args
                .create_server_handle(re_build_info::build_info!())
                .await
                .map_err(|err| {
                    PyValueError::new_err(format!("Failed to start Rerun server: {err:#}"))
                })?;

            // Ask the running server for the address to connect to:
            // the requested port may have been 0, in which case the OS picked a free port for us,
            // and an unspecified host (`0.0.0.0`/`::`) is remapped to localhost.
            let origin = re_uri::Origin::from_scheme_and_socket_addr(
                re_uri::Scheme::RerunHttp,
                handle.connect_addr(),
            );

            Ok(Self {
                handle: Some(handle),
                host,
                origin,
            })
        })
    }

    /// The address of the server to which clients can connect.
    pub fn url(&self) -> String {
        self.origin.to_string()
    }

    /// Get the IP that we've bound the server to.
    pub fn host(&self) -> String {
        self.host.to_string()
    }

    pub fn shutdown(&mut self, py: Python<'_>) -> PyResult<()> {
        if let Some(handle) = self.handle.take() {
            crate::utils::wait_for_future(py, async {
                handle.shutdown_and_wait().await;
                Ok(())
            })
        } else {
            Err(PyValueError::new_err(
                "Server is not running or has already been shut down",
            ))
        }
    }

    pub fn is_running(&self) -> bool {
        self.handle.is_some()
    }

    /// Test hook: make the given gRPC method fail with a `NotFound` error.
    ///
    /// The `method` is the gRPC method name, e.g. `"FetchChunks"`.
    pub fn inject_error(&self, method: &str) -> PyResult<()> {
        let handle = self.handle.as_ref().ok_or_else(|| {
            PyValueError::new_err("Server is not running or has already been shut down")
        })?;
        handle.injected_errors().inject(method);
        Ok(())
    }

    /// Stop failing a previously injected endpoint.
    pub fn clear_injected_error(&self, method: &str) -> PyResult<()> {
        let handle = self.handle.as_ref().ok_or_else(|| {
            PyValueError::new_err("Server is not running or has already been shut down")
        })?;
        handle.injected_errors().clear(method);
        Ok(())
    }
}

fn extract_named_paths(dict: &Bound<'_, PyDict>) -> Vec<re_db_local::NamedPath> {
    dict.iter()
        .filter_map(|(k, v)| {
            let name = k.cast::<PyString>().ok()?;
            let path = v.extract::<&str>().ok()?;

            Some(re_db_local::NamedPath {
                name: Some(name.to_string_lossy().to_string()),
                path: std::path::PathBuf::from(path),
            })
        })
        .collect()
}

fn extract_named_collections(dict: &Bound<'_, PyDict>) -> Vec<NamedPathCollection> {
    dict.iter()
        .filter_map(|(k, v)| {
            let name = k.cast::<PyString>().ok()?;
            let paths: Vec<String> = v.extract().ok()?;

            let entry_name =
                re_log_types::EntryName::new(name.to_string_lossy().to_string()).ok()?;

            Some(NamedPathCollection {
                name: entry_name,
                paths: paths.into_iter().map(std::path::PathBuf::from).collect(),
            })
        })
        .collect()
}

/// Register the `rerun.server` module.
pub fn register(_py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyServerInternal>()?;

    Ok(())
}
