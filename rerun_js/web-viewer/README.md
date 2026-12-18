<h1 align="center">
  <a href="https://rerun.com/">
    <img width="1000" height="200" alt="Banner with Rerun logo" src="https://static.rerun.io/d0f5443d4803cac65c73fcc064936c09f5e7f208_rerun_banner.png" />
  </a>
</h1>

<p align="center">
  <a href="https://www.npmjs.com/package/@rerun-io/web-viewer"><img alt="Latest version" src="https://img.shields.io/npm/v/@rerun-io/web-viewer.svg"></a>
  <a href="https://github.com/rerun-io/rerun/blob/main/LICENSE-MIT"><img alt="MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <a href="https://discord.gg/Gcm8BbTaAj"><img alt="Rerun Discord" src="https://img.shields.io/discord/1062300748202921994?label=Rerun%20Discord"></a>
</p>

# Rerun web viewer

[Rerun](https://rerun.com/) is the data layer for physical AI: log, query, and visualize multimodal data such as images, point clouds, and time series.

Embed the Rerun Viewer in a web page to explore a recording or watch a live stream from a Rerun SDK.
The package works without a framework and includes TypeScript types.
For React, use [`@rerun-io/web-viewer-react`](https://www.npmjs.com/package/@rerun-io/web-viewer-react).

## Install

```sh
npm i @rerun-io/web-viewer
```

## Open a recording

Serve a recording at `/recording.rrd` alongside your app, or use the absolute URL of a [recording hosted on another origin](https://rerun.com/docs/visualize/extend#cors).

```js
import { WebViewer } from "@rerun-io/web-viewer";

const rrd = new URL("/recording.rrd", window.location.href).href;
const parentElement = document.body;

const viewer = new WebViewer();
await viewer.start(rrd, parentElement, {});
```

<p align="center">
  <a href="https://static.rerun.io/pointcloud/80cc95c74b1fbab26af9b0d3547387352f932914/full.png">
    <picture>
      <source media="(max-width: 480px)" srcset="https://static.rerun.io/pointcloud/80cc95c74b1fbab26af9b0d3547387352f932914/480w.png">
      <source media="(max-width: 768px)" srcset="https://static.rerun.io/pointcloud/80cc95c74b1fbab26af9b0d3547387352f932914/768w.png">
      <source media="(max-width: 1024px)" srcset="https://static.rerun.io/pointcloud/80cc95c74b1fbab26af9b0d3547387352f932914/1024w.png">
      <source media="(max-width: 1200px)" srcset="https://static.rerun.io/pointcloud/80cc95c74b1fbab26af9b0d3547387352f932914/1200w.png">
      <img src="https://static.rerun.io/pointcloud/80cc95c74b1fbab26af9b0d3547387352f932914/full.png" alt="Full-size view of a fountain rendered as a 3D point cloud in the Rerun Viewer">
    </picture>
  </a>
</p>

`start` adds a canvas to `parentElement`.
Call `viewer.stop()` when you remove the Viewer from your app to release its resources and remove the canvas.

## Data sources

Pass a URL to `start` to open one recording, or an array of URLs to open several.
Each URL can point to:
- A hosted `.rrd` file, such as <https://app.rerun.io/version/0.38.1/examples/dna.rrd>
- A Rerun Relay started with the SDK's [`serve_relay`](https://rerun.com/docs/log/sinks-and-modes#serve_relay) API, such as `rerun+http://127.0.0.1:9876/relay`

Pass `null` instead of a URL to start on the welcome screen.
To hide it, set `hideWelcomeScreen: true` in the options of `viewer.start`.

## Controlling the Viewer

The Viewer emits events, and can be driven from code:

```js
viewer.on("selection_change", (event) => {
  for (const item of event.items) {
    if (item.type === "entity") {
      console.log(item.entityPath);
    }
  }
});

await viewer.setTime({ timeline: "frame", sequence: 42, playState: "playing" });
```

The methods that drive the Viewer are experimental, and may change between releases.
See how to control playback and listen for events in the [TypeScript example source](https://github.com/rerun-io/rerun/blob/main/examples/js/viewer_control/src/main.ts).

## Usage data

By default, the Viewer sends usage data to Rerun, and shows a one-time notice about it.
Nothing is sent during a browser's first visit, so users can turn it off first.
To send nothing, set `analytics: "off"` in the options of `viewer.start`:

```js
await viewer.start(rrd, parentElement, { analytics: "off" });
```

Users can always turn usage data off in the Viewer's settings, which overrides `"on"`.
If your app leaves usage data on, consider mentioning Rerun in your privacy policy.
See the [Rerun privacy policy](https://rerun.com/privacy) for what is collected.

## Compatibility

The package version matches the Rerun SDK version.
The Viewer reads `.rrd` files written by the same SDK version, and by any older version from `0.23` on.
A Viewer is not guaranteed to read data from a newer SDK, so keep the package at least as new as the SDK that writes your data.
See [RRD file backwards compatibility](https://rerun.com/docs/log/tutorial#rrd-file-backwards-compatibility) for details.

The package targets recent browsers.
The [viewer control example](https://github.com/rerun-io/rerun/tree/main/examples/js/viewer_control) shows how to serve the Viewer with Vite.

## Resources

- [Embedding guide](https://rerun.com/docs/integrations/embed-web#using-the-javascript-package)
- [Example project](https://github.com/rerun-io/web-viewer-example)
- [Viewer control example in TypeScript](https://github.com/rerun-io/rerun/tree/main/examples/js/viewer_control)
- [Troubleshooting](https://rerun.com/docs/getting-started/install-rerun#troubleshooting)
- [Discord](https://discord.gg/Gcm8BbTaAj)
