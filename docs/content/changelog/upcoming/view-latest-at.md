---
title: Read component values for a view
type: feature
---

### Read component values for a view

The web Viewer API can read an entity’s component values with a view’s blueprint defaults, at the cursor or at an explicit time, without moving the cursor.

```js
const view = viewer.viewContext(viewId);
const { components, awaitingData } = await view.latestAt("/lidar/points", ["Points3D:colors"]);
if (!awaitingData) console.log(components["Points3D:colors"]?.[0]);
```

See the [usage guide](../integrations/embed-web.md#reading-component-values-for-a-view) and the [runnable view color demo](https://github.com/rerun-io/rerun/tree/main/examples/js/viewer_control).

With a connected Viewer, the [Rerun MCP server](../agents/mcp.md) exposes the same query as `viewer_query_view_latest_at`.

This API works with external Viewer instrumentation today and will soon be available in [experimental web views](changeset-0-45.md#experimental-web-view) inside the Viewer!
