<!--[metadata]
title = "Web view latest-at queries"
description = "Read recording data from a custom web view with `latestAt`, and show live driving statistics for a nuScenes scene."
tags = ["Blueprint", "Javascript", "Viewer"]
-->

Shows live driving statistics for the [nuScenes example](https://github.com/rerun-io/rerun/tree/main/examples/python/nuscenes_dataset) in a custom [web view](https://ref.rerun.io/docs/python/stable/blueprint_views#rerun.blueprint.views.WebView).
The native Viewer first opens the published recording with its original blueprint.
The script applies the updated blueprint when `viewer.open()` returns, which can take up to about 10 seconds even if the scene is still loading.
You'll then see Drive stats on the right.
The blueprint combines the [layout](web_view_latest_at/custom_web_view.html), [styles](web_view_latest_at/custom_web_view.css), and [script](web_view_latest_at/custom_web_view.js) into one self-contained page.

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6a4673200078be3e55b8c54/1200w.png">
  <img src="https://static.rerun.io/web-view-latest-at/ef3235d4947971f7d6bnma4673200078be3e55b8c54/full.png" alt="Drive stats shows the vehicle heading, distances to nearby objects, and a radar alongside the nuScenes map, point cloud, and camera views.">
</picture>

## Follow the time cursor

The Viewer injects [`WebViewerClient`](https://ref.rerun.io/docs/js/main/web-viewer/classes/WebViewerClient.html) into the HTML supplied by the blueprint.
The page subscribes to Viewer events before its first read so it won't miss a change while the queries run.

```js
const client = await WebViewerClient.connect();
const view = client.view;
client.on("time_update", refresh);
client.on("timeline_change", refresh);
await refresh();
```

## Read component values with `latestAt`

Each refresh runs two [`latestAt` queries](https://rerun.com/docs/data-model/query-semantics#latest-at-queries) in parallel.
Here's the one that reads the car's pose and GPS position:

```js
const ego = await view.latestAt("/world/ego_vehicle", [
  "Transform3D:translation",
  "Transform3D:quaternion",
  "GeoPoints:positions",
]);
```

Omit the time and timeline to get each component's most recent value at or before the cursor on the active timeline.
If the cursor is unset, the query returns the latest available values.
The page reads the query time from `ego.time` to preserve nanosecond precision.

The second query reads `Boxes3D` and `AnnotationContext` from `/world/anns` to match each box's class ID to a label.
The boxes and the car share a world coordinate frame, so the page uses the car's pose to draw the radar relative to the driver.

If either result has `awaitingData` set, the page retries after a short delay because data can finish loading without a cursor event.

## Highlight selected boxes

Hover over a radar box to highlight it locally, or click it to select the corresponding box in the Viewer.
<!-- TODO(RR-6726): Describe client.setSelection() instead of the intra-recording link. -->
The page opens an intra-recording link such as `recording://world/anns[#3]` with `client.open()` to select instance 3.

Selection also works in reverse: select a box in the 3D view to see a blue outline around it on the radar.
The page reads the Viewer's selection with `getSelection()` on startup, then listens for `selection_change` events.
It matches each selected `/world/anns` instance to its original box index, not its position in the distance-sorted list.
Selecting the whole entity highlights all boxes within radar range.

## Run the code

Use a Viewer that supports `WebViewerClient.on` (not the one bundled with SDK 0.46.1).

```bash
pip install -e examples/python/web_view_latest_at
python -m web_view_latest_at
```

When prompted, trust the blueprint to let the page read the recording and control the Viewer.
