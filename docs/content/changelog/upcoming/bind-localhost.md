---
title: Servers listen on 127.0.0.1 by default
type: breaking
---

### Servers listen on 127.0.0.1 by default

Rerun servers now listen on `127.0.0.1` instead of `0.0.0.0` by default, so only the same machine can connect to them.
This applies to the Viewer, `rerun --serve-relay`, `rerun --serve-web`, `rerun server`, `--serve` and `--bind` in the Rust examples, and these SDK functions:
- Python: `rr.serve_relay`, `rr.serve_web_viewer`, `rr.start_web_viewer_server`, `rr.RelayServerSink`, and `rr.server.Server`.
- Rust: `serve_relay` and `WebViewerConfig`.
- C++: `serve_relay` and `RelayServerSink`.

SSH tunnels still work.
These connections now need the server to listen on `0.0.0.0`:
- From other machines.
- From the host into a container, through published ports.
- From a container, WSL2, or a VM to a Viewer on the host.

```sh
# Before
rerun --serve-web
rerun server

# After
rerun --serve-web --bind 0.0.0.0
rerun server --host 0.0.0.0
```

```python
# Before
rr.serve_grpc()
rr.serve_web_viewer()
rr.server.Server()

# After
rr.serve_relay(bind_ip="0.0.0.0")
rr.serve_web_viewer(bind_ip="0.0.0.0")
rr.server.Server(host="0.0.0.0")
```

In Rust, pass `"0.0.0.0"` as the `bind_ip` of `serve_relay_opts` or `WebViewerConfig`.
In C++, pass `"0.0.0.0"` as the `bind_ip` of `RecordingStream::serve_relay` or `RelayServerSink`.

See [Remote viewing](../log/remote-viewing.md) for details.
