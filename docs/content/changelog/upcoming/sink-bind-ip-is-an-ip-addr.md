---
title: The Rust SDK takes `bind_ip` as an `IpAddr`
type: breaking
---

### The Rust SDK takes `bind_ip` as an `IpAddr`

In the Rust SDK, `serve_relay_opts`, `RelayServerSink::new`, and `web_viewer::new_sink` now take `bind_ip` as an `impl Into<std::net::IpAddr>` instead of text.
The same holds for their deprecated names, `serve_grpc_opts` and `GrpcServerSink::new`.
`RelayServerSinkError::InvalidAddress` is removed, because these functions no longer parse an address.

```rust
// Before
rec.serve_relay_opts("0.0.0.0", port, server_options)?;

// After
rec.serve_relay_opts([0, 0, 0, 0], port, server_options)?;
```

If you have the address as text, parse it first: `text.parse()?`.

A program that uses `rerun::clap::RerunArgs` now rejects a `--bind` value that is not an IP address when it parses its arguments.
Before, it did so only when it started to serve.
