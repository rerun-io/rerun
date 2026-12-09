---
title: A busy gRPC port is an error, except in Python where Rerun picks a free port
type: breaking
---

### A busy gRPC port is an error, except in Python where Rerun picks a free port

Before, when the gRPC port (9876 by default) was already in use, `serve_grpc` only logged an error, and all logged data was lost.
Now `serve_grpc` returns an error in Rust and C++, and so does `set_sinks` with a `GrpcServerSink` in Python and C++.

In Python, `rr.serve_grpc()` and `rr.serve_web_viewer()` without a port use a free port instead of 9876 and 9090, and log a warning.
With an explicit port, a busy port raises a `RuntimeError`.
Connect to the URI that `rr.serve_grpc()` returns, not to a fixed port:

```python
# Before
rr.serve_grpc()
rr.serve_web_viewer(connect_to="rerun+http://localhost:9876/proxy")

# After
server_uri = rr.serve_grpc()
rr.serve_web_viewer(connect_to=server_uri)
```

In Rust, the new `rerun::IfPortInUse` sets what a server does if its port is busy:

```rust
// Before
let sink = GrpcServerSink::new("0.0.0.0", 9876, ServerOptions::default())?;

// After
let sink = GrpcServerSink::new(
    "0.0.0.0",
    9876,
    IfPortInUse::Fail, // or `IfPortInUse::UseFreePort`
    ServerOptions::default(),
)?;
let uri = sink.uri(); // Has the port that the server listens on.
```

Other changes in Rust:

* `GrpcServerSink::new` returns a `GrpcServerSinkError`.
* `RecordingStreamError::InvalidAddress` is replaced by `RecordingStreamError::GrpcServerSink`, and `WebViewerSinkError::InvalidAddress` by `WebViewerSinkError::GrpcServer`.
* `rerun::web_viewer::new_sink` returns an error if the gRPC port is busy.
* `WebViewerConfig` has a new field, `if_port_in_use`.
  Use `..Default::default()` when you build a `WebViewerConfig`.
* `WebViewerServer::with_archive`, `WebViewerServer::with_data`, and `re_grpc_server::ServerListener::bind` take an `IfPortInUse`.
* `WebViewerServerError::CreateServerFailed::address` is a `SocketAddr`.
