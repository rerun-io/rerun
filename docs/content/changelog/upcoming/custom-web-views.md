---
title: Build interactive web views with WebViewerClient
type: feature
---

### Build interactive web views with WebViewerClient

You can now show a dashboard or an HTML report alongside your recording in both the native and web Viewers without a custom build.
Add a [`WebView`](https://ref.rerun.io/docs/python/stable/blueprint_views#rerun.blueprint.views.WebView) to your blueprint and give it a URL or [embed HTML directly](https://github.com/rerun-io/rerun/blob/main/docs/snippets/all/views/web.py).

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/1200w.png">
  <img src="https://static.rerun.io/custom-web-view/0bdbb2ab310738368c83485052d96877fcadd4a2/full.png" alt="An xkcd comic displayed in a custom web view in Rerun">
</picture>

The new [`WebViewerClient`](../agents/mcp.md#viewer-tools) JavaScript API lets you read recording data and control the Viewer from embedded HTML.
For example, you can build a chart that moves the time cursor when you click a point.
The chart can also follow the time cursor or selection without polling.
Use `const unsubscribe = client.on("time_update", callback)` to follow playback, or `client.once("time_update", callback)` for just the next update.
Call `unsubscribe()` or `client.off("time_update", callback)` to remove the listener.

In the agent panel, you can ask the agent to build a custom visualization for your recording.

In this example, the “Drive stats” view uses `client.view.latestAt(…)` to show nearby objects at the current time in the [nuScenes demo](https://github.com/rerun-io/rerun/tree/main/examples/python/nuscenes_dataset):

<!-- TODO(andreas): Push the `web_view_latest_at` example that this screenshot shows, then link it here. -->
<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/1200w.png">
  <img src="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/full.png" alt="A custom web view next to a nuScenes drive, showing the heading, the closest objects, and a bird's-eye radar of nearby objects">
</picture>

The Viewer asks you to trust the blueprint before loading its pages.
Only embedded HTML can access the API.
URL pages are display-only, and sites that block iframes won't load in the web Viewer.

Web views are experimental and may change.
On macOS and Windows, the native Viewer shows pages with the system's webview (`WKWebView`, `WebView2`).
On Linux, it offers to download Chromium (CEF) if needed and runs it without Chromium’s sandbox.
Only load pages you trust.
