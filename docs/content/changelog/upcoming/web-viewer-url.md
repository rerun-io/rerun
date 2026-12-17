---
title: "`WebViewerServer::server_url` returns a `Url`"
type: breaking
---

### `WebViewerServer::server_url` returns a `Url`

In Rust, `WebViewerServer::server_url` returns a `url::Url` instead of a `String`:

```rust
// Before
let server_url: String = server.server_url();

// After
let server_url: String = server.server_url().to_string(); // Now ends in `/`
```

`WebViewerServerError` has a new variant, `InvalidUrl`.

A web viewer server that listens on `[::]` now has `[::1]` in its URL, instead of `127.0.0.1`.

The new `WebViewerServer::viewer_url` has the URL to open in a browser, also when the server picks a free port.
In Python, `rr.serve_web_viewer()` now returns that URL.
