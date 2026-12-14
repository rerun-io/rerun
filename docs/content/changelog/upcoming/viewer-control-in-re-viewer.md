---
title: Custom Rust viewers serve ViewerControlService themselves
type: breaking
---

### Custom Rust viewers serve `ViewerControlService` themselves

`re_relay_server::spawn_with_recv` no longer serves `ViewerControlService`, so `rerun mcp` and `rr.Viewer` cannot drive a custom Rust viewer that only calls it.
The service now lives in `re_viewer` as `ViewerControlHandler`.
`spawn_with_recv_and_services` is now `spawn_with_services`: it takes the sender of the viewer's log channel, and returns only the server handle.

To keep viewer control in a custom viewer:

```rust
let listener = re_relay_server::ServerListener::bind(addr, re_relay_server::IfPortInUse::Fail)?;
let (log_tx, log_rx) = re_log_channel::log_channel(listener.log_source());

let mut loopback_services = re_relay_server::LoopbackServices::default();
loopback_services.add_service(re_viewer::ViewerControlHandler::grpc_service(log_tx.clone()));

let _server_handle = re_relay_server::spawn_with_services(
    listener,
    Default::default(),
    re_relay_server::shutdown::never(),
    loopback_services,
    log_tx,
);
// Give `log_rx` to the viewer, as before.
```
