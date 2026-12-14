---
title: The message proxy is now the Rerun Relay
type: breaking
---

### The message proxy is now the Rerun Relay

The server that buffers log data from SDKs and relays it to Viewers is now called the Rerun Relay.

- gRPC: `MessageProxyService` is now `MessageRelayService`.
  Servers serve both names, and the SDKs and the Viewer still call `MessageProxyService`, so that they work with older servers.
  A gRPC client of your own keeps working, but should switch to `MessageRelayService`.
- Rust: the crates `re_grpc_server` and `re_grpc_client` are now `re_relay_server` and `re_relay_client`, and `MessageProxy` and `MessageProxyHandle` are now `MessageRelay` and `MessageRelayHandle`.
  `rerun::external::re_grpc_server` and `rerun::external::re_grpc_client` still work, but importing them gives a deprecation warning.
  A direct dependency on `re_grpc_server` or `re_grpc_client` needs the new crate name:

```toml
# Before
re_grpc_server = "0.46"

# After
re_relay_server = "0.47"
```

```rust
// Before
use rerun::external::re_grpc_server;

// After
use rerun::external::re_relay_server;
```
