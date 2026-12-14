---
title: The message proxy is now the Rerun Relay
type: breaking
---

### The message proxy is now the Rerun Relay

The server that buffers log data from SDKs and relays it to Viewers is now called the Rerun Relay.

- gRPC: `MessageProxyService` is now `MessageRelayService`.
  Servers serve both names, and the SDKs and the Viewer still call `MessageProxyService`, so that they work with older servers.
  A gRPC client of your own keeps working, but should switch to `MessageRelayService`.
- URLs: `rerun+http://…/proxy` is now `rerun+http://…/relay`.
  `serve_grpc()` and the URLs that the SDKs and the CLI print now end in `/relay`, so code that looks for `/proxy` in them must change.
  `/proxy` still works, so old links and scripts keep working.
  Viewers older than 0.47 cannot open `/relay` URLs: change `/relay` to `/proxy`, or give the port to `rerun --connect`.
- CLI: `rerun --serve-grpc` is now `rerun --serve-relay`.
  `--serve-grpc` still works, but logs a deprecation warning.
- Rust: the crates `re_grpc_server` and `re_grpc_client` are now `re_relay_server` and `re_relay_client`, and `MessageProxy` and `MessageProxyHandle` are now `MessageRelay` and `MessageRelayHandle`.
  In `re_uri`, `ProxyUri` is now `RelayUri`, `DEFAULT_PROXY_PORT` is now `DEFAULT_RELAY_PORT`, and `RedapUri::Proxy` is now `RedapUri::Relay`.
  In `re_sdk`, `RecordingStreamError::NotAProxyEndpoint` is now `NotARelayEndpoint`.
  `rerun::external::re_grpc_server`, `rerun::external::re_grpc_client`, `ProxyUri`, and `DEFAULT_PROXY_PORT` still work, but using them gives a deprecation warning.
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
