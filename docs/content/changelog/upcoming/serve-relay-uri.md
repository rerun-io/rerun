---
title: "`serve_relay` reports the port it uses in Rust and C++"
type: misc
---

### `serve_relay` reports the port it uses in Rust and C++

In Rust, `RecordingStream::serve_relay` and `serve_relay_opts` return the URI of the server.
With port `0`, the URI that C++ `serve_relay` returns has the real port, and the C function `rr_recording_stream_serve_grpc` returns that port.
