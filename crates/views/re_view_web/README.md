# re_view_web

Part of the [`rerun`](https://github.com/rerun-io/rerun) family of crates.

[![Latest version](https://img.shields.io/crates/v/re_view_web.svg)](https://crates.io/crates/re_view_web)
[![Documentation](https://docs.rs/re_view_web/badge.svg)](https://docs.rs/re_view_web)
![MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Apache](https://img.shields.io/badge/license-Apache-blue.svg)

A view that shows a web page, using [`egui_webview`](https://github.com/rerun-io/egui_crates/tree/main/crates/egui_webview).
On the web it shows the page in an `<iframe>`, and on macOS and Windows in the webview of the system (`WKWebView`, `WebView2`).
On Linux it uses CEF (Chromium), which the view offers to download when it is missing.

When a view is hidden for a full frame, for example when you switch tabs, the viewer closes its page.
When the view becomes visible again, the viewer loads the page from scratch.

The viewer asks you to trust the blueprint before loading its pages.
Only approve it if you trust those pages too.

Where the native viewer uses CEF, it runs it without Chromium's sandbox.
A page that exploits a Chromium bug could read or change files you have access to.

The build needs nothing from CEF.
On Linux, and on macOS and Windows with `EGUI_WEBVIEW_BACKEND=cef`, the viewer downloads CEF into the `cef` folder of Rerun's cache directory, or into `RERUN_CEF_PATH` if set.
Delete that folder to see the download again.

### Communicate with the viewer

Connect to read recording data with the hosting view’s blueprint settings:

```js
const client = await WebViewerClient.connect();
const { recordings, views } = await client.getState();
const { components } = await client.view.latestAt("/points", ["Points3D:positions"]);
```

Blueprint HTML includes `WebViewerClient` before page scripts run.
The client exposes all `ViewerControls` operations, including `getState()`, `setTime(…)`, and `setLocation(…)`.
Use `client.view` for the hosting view, or `client.viewContext(viewId)` for another view whose ID you know.
Calls can complete out of order; if a query depends on a change, `await` the change before sending the query.
Use `const unsubscribe = client.on("time_update", callback)` to follow the viewer’s time cursor.
Call `unsubscribe()` or `client.off("time_update", callback)` to remove the listener.
Use `client.once("time_update", callback)` for the next update only.
Unlike `WebViewer`, `WebViewerClient` does not emit `ready` or `fullscreen`.

Pages configured through `WebViewContent.url` are display-only: they cannot connect, query recording data, or receive viewer replies.

Only use blueprint HTML you trust to control the viewer and read its data.
In the Web Viewer, reloading blueprint HTML creates a new document that must call `WebViewerClient.connect()` again.
The bridge does not support navigation to another document, including through redirects.
Do not rely on navigation to revoke access.

### Blueprint HTML bridge protocol

The client sends `rerun:connect` via `window.ipc.postMessage`; the viewer returns the hosting view UUID in `{"id":0,"result":"<uuid>"}`.
Requests are JSON strings such as `{"id":1,"request":{"getState":{}}}`.
For requests, `rerun:reply` carries the matching `id` and either a [protobuf JSON result](../../store/re_protos/proto/rerun/v1alpha1/viewer_control.proto) or `error: {code, message}` in `event.detail`.

The client sends `rerun:subscribe` for its first listener and `rerun:unsubscribe` when it removes the last one.
While subscribed, it receives each viewer event in `event.detail.event` on the same `rerun:reply` channel, without a request ID.

On the web, `egui_webview` adds a script receiver to blueprint HTML so the viewer can deliver replies.
Do not copy that receiver into a hosted page: it executes JavaScript supplied by its parent window, and a hosted page can have a different embedder.

Building the web viewer JS package (`pixi run js-build-base-debug` from `rerun/`) also regenerates the embedded client.
Commit the updated bundle with the source change.
