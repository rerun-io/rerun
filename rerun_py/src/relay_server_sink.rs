//! The `RelayServerSink` Python class: a description of a Rerun Relay that `set_sinks` starts.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;

#[cfg(feature = "server")]
#[pyclass(
    frozen,
    eq,
    hash,
    name = "RelayServerSink",
    module = "rerun_bindings.rerun_bindings"
)]
pub struct PyRelayServerSink {
    bind_ip: String,
    port: u16,
    server_memory_limit: String,
    newest_first: bool,
    cors_allow_origin: Vec<String>,

    /// The port to connect to: `port`, until `set_sinks` starts a server on a free port.
    bound_port: std::sync::atomic::AtomicU16,
}

#[cfg(feature = "server")]
impl PyRelayServerSink {
    /// What the user set: the only things that equality and hashing look at.
    fn config(&self) -> (&str, u16, &str, bool, &[String]) {
        let Self {
            bind_ip,
            port,
            server_memory_limit,
            newest_first,
            cors_allow_origin,
            bound_port: _,
        } = self;
        (
            bind_ip,
            *port,
            server_memory_limit,
            *newest_first,
            cors_allow_origin,
        )
    }
}

#[cfg(feature = "server")]
impl PyRelayServerSink {
    /// Starts the server, after which [`Self::uri`] has the port that it listens on.
    pub fn start_server(&self) -> PyResult<re_sdk::relay_server::RelayServerSink> {
        let server_options = crate::python_bridge::server_options(
            &self.server_memory_limit,
            self.newest_first,
            &self.cors_allow_origin,
        )?;
        let server_sink = re_sdk::relay_server::RelayServerSink::new(
            crate::python_bridge::parse_bind_ip(&self.bind_ip)?,
            self.port,
            re_sdk::IfPortInUse::Fail,
            server_options,
        )
        .map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
        self.bound_port.store(
            server_sink.uri().origin.port,
            std::sync::atomic::Ordering::Relaxed,
        );
        Ok(server_sink)
    }
}

#[cfg(feature = "server")]
impl PartialEq for PyRelayServerSink {
    fn eq(&self, other: &Self) -> bool {
        self.config() == other.config()
    }
}

#[cfg(feature = "server")]
impl std::hash::Hash for PyRelayServerSink {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.config().hash(state);
    }
}

#[cfg(feature = "server")]
#[pymethods]
impl PyRelayServerSink {
    #[new]
    #[pyo3(signature = (bind_ip="127.0.0.1".to_owned(), port=9876, *, server_memory_limit="1GiB".to_owned(), newest_first=false, cors_allow_origin=None))]
    #[pyo3(
        text_signature = "(self, bind_ip='127.0.0.1', port=9876, *, server_memory_limit='1GiB', newest_first=False, cors_allow_origin=None)"
    )]
    fn new(
        bind_ip: String,
        port: u16,
        server_memory_limit: String,
        newest_first: bool,
        cors_allow_origin: Option<Vec<String>>,
    ) -> Self {
        Self {
            bind_ip,
            port,
            server_memory_limit,
            newest_first,
            cors_allow_origin: cors_allow_origin.unwrap_or_default(),
            bound_port: port.into(),
        }
    }

    /// URI that a Rerun Viewer can use to connect to this server.
    ///
    /// With `port=0`, the server uses a free port,
    /// and the URI has that port once [`rerun.RecordingStream.set_sinks`][] has started the server.
    #[getter]
    fn uri(&self) -> String {
        let port = self.bound_port.load(std::sync::atomic::Ordering::Relaxed);
        format!("rerun+http://{}:{port}/relay", self.bind_ip)
    }

    fn __repr__(&self) -> String {
        let Self {
            bind_ip,
            port,
            server_memory_limit,
            newest_first,
            cors_allow_origin,
            bound_port: _,
        } = self;

        format!(
            "RelayServerSink(bind_ip={bind_ip:?}, port={port}, server_memory_limit={server_memory_limit:?}, newest_first={newest_first}, cors_allow_origin={cors_allow_origin:?})"
        )
    }
}

#[cfg(not(feature = "server"))] // relint: allow(non_additive_feature): stub class when server feature is disabled
#[pyclass(name = "RelayServerSink", module = "rerun_bindings.rerun_bindings")] // relint: allow(pyclass_eq): stub that always fails to construct
pub struct PyRelayServerSink;

#[cfg(not(feature = "server"))] // relint: allow(non_additive_feature): stub methods when server feature is disabled
#[pymethods]
impl PyRelayServerSink {
    /// Create a sink that hosts a Rerun Relay.
    #[new]
    #[pyo3(signature = (bind_ip="127.0.0.1".to_owned(), port=9876, *, server_memory_limit="1GiB".to_owned(), newest_first=false, cors_allow_origin=None))]
    #[pyo3(
        text_signature = "(self, bind_ip='127.0.0.1', port=9876, *, server_memory_limit='1GiB', newest_first=False, cors_allow_origin=None)"
    )]
    fn new(
        bind_ip: String,
        port: u16,
        server_memory_limit: String,
        newest_first: bool,
        cors_allow_origin: Option<Vec<String>>,
    ) -> PyResult<Self> {
        let _ = (
            bind_ip,
            port,
            server_memory_limit,
            newest_first,
            cors_allow_origin,
        );
        Err(PyRuntimeError::new_err(
            "The Rerun SDK was not compiled with the 'server' feature",
        ))
    }

    /// URI that a Rerun Viewer can use to connect to this server.
    ///
    /// With `port=0`, the server uses a free port,
    /// and the URI has that port once [`rerun.RecordingStream.set_sinks`][] has started the server.
    #[getter]
    fn uri(&self) -> PyResult<String> {
        let _ = self;
        Err(PyRuntimeError::new_err(
            "The Rerun SDK was not compiled with the 'server' feature",
        ))
    }
}
