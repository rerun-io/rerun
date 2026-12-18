---
title: Embed Rerun in Web pages
order: 400
description: Embed the web Viewer via iframe, JavaScript package, or Gradio
---

For the full JavaScript API, see the [Web Viewer API reference](https://ref.rerun.io/docs/js/).

You can embed the Viewer with an [iframe](#embedding-apprerunio-using-an-iframe) or with the [JavaScript package](#using-the-javascript-package).

## Embedding `app.rerun.io` using an `<iframe>`

An iframe needs only a URL, but your page cannot control the web viewer from code.

```html
<iframe src="https://app.rerun.io/version/{RERUN_VERSION}/index.html?url={RRD_URL}"></iframe>
```

To implement this, fill in the placeholders:
- `RRD_URL` - The URL of the recording to display in the viewer, URL-encoded.
- `RERUN_VERSION` - A Rerun release, such as `0.38.1`, or `latest` for the newest release.

The `RRD_URL` can be a file served over `http` (e.g. `https://app.rerun.io/version/latest/examples/dna.rrd`), or a connection to an SDK using our [`serve_relay`](../log/sinks-and-modes.md#serve_relay) API (e.g. `rerun+http://localhost:9876/relay`).
See [Open a file by URL](../visualize/extend.md#open-a-file-by-url) for URL-encoding and the CORS headers that the file host must send.
For gRPC connections, see [Connecting to a gRPC server from another origin](#connecting-to-a-grpc-server-from-another-origin-cors).

For instance:

```html
<iframe src="https://app.rerun.io/version/latest/?url=https%3A%2F%2Fapp.rerun.io%2Fversion%2Flatest%2Fexamples%2Fdna.rrd"></iframe>
```

Choose a Viewer version that can read your recordings.
RRD files written by Rerun 0.23 or later can be opened by any newer Viewer (see [RRD file backwards compatibility](../log/tutorial.md#rrd-file-backwards-compatibility)).
`latest` changes with every release, so pin a version if the files you show will not be regenerated.

### Matching the host page's theme

By default, the embedded viewer follows the user's OS theme (`prefers-color-scheme`).
If your host page has its own theme toggle, pin the viewer to match by passing `theme=dark`, `theme=light`, or `theme=system`:

```html
<iframe src="https://app.rerun.io/version/{RERUN_VERSION}/?url={RRD_URL}&theme=dark"></iframe>
```

## Using the JavaScript package

We offer JavaScript bindings to the Rerun Viewer via NPM. This method provides control over the Viewer but requires a JavaScript web application setup with a bundler.

Various packages are available:
- [@rerun-io/web-viewer](https://www.npmjs.com/package/@rerun-io/web-viewer): Suitable for JS apps without a framework or frameworks without dedicated packages.
- [@rerun-io/web-viewer-react](https://www.npmjs.com/package/@rerun-io/web-viewer-react): Designed specifically for React apps.

> [!NOTE]
> The package version matches the Rerun SDK version.
> The Viewer in the package reads `.rrd` files written by the same SDK version, or by any older version from 0.23 on, as described in [RRD file backwards compatibility](../log/tutorial.md#rrd-file-backwards-compatibility).

### Basic example

To begin, install the package ([@rerun-io/web-viewer](https://www.npmjs.com/package/@rerun-io/web-viewer)) from NPM:

```
npm i @rerun-io/web-viewer
```

> [!NOTE]
> This package is compatible only with recent browser versions. If your target browser lacks support for Wasm imports or top-level await, additional plugins may be required for your bundler setup. For instance, if you're using [Vite](https://vitejs.dev/), you'll need to install [vite-plugin-wasm](https://www.npmjs.com/package/vite-plugin-wasm) and [vite-plugin-top-level-await](https://www.npmjs.com/package/vite-plugin-top-level-await) and integrate them into your `vite.config.js`.

Once installed and configured, import and use it within your application:

```js
import { WebViewer } from "@rerun-io/web-viewer";

const rrdUrl = null;
const parentElement = document.body;

const viewer = new WebViewer();
await viewer.start(rrdUrl, parentElement);
```

The Viewer creates a `<canvas>` on the provided `parentElement` and executes within it.

The first argument for `start` determines the recordings to open in the viewer. It can be:
- `null` for an initially empty viewer
- a URL string to open a single recording
- an array of strings to open multiple recordings

Each URL can be either a file served over `http` or a connection to an SDK using our [`serve_relay`](../log/sinks-and-modes.md#serve_relay) API. See [web-viewer-serve-example](https://github.com/rerun-io/web-viewer-serve-example) for a full example of how to log data from our Python SDK to an embedded Rerun Viewer.

### Controlling the canvas

By default, the web viewer attempts to expand the canvas to occupy all available space. You can customize its dimensions by placing it within a container:

```html,id=embed-web-viewer-canvas-control-html
<body>
  <div id="viewer-container"></div>
</body>
```

```css,id=embed-web-viewer-canvas-control-css
#viewer-container {
  position: relative;
  height: 640px;
  width: 100%;
}
```

```js,id=embed-web-viewer-canvas-control-js
const parentElement = document.getElementById("viewer-container");

const viewer = new WebViewer();
await viewer.start(null, parentElement);
```

### Viewer API

Use the [data loading and streaming API](https://ref.rerun.io/docs/js/main/web-viewer/classes/WebViewer.html#load-and-save-data) to open and close recordings:

```js,id=embed-web-viewer-api-js-open-close
const rrdUrl = "https://app.rerun.io/version/latest/examples/dna.rrd";

// Open a recording, and wait for it to load:
const { storeIds } = await viewer.open(rrdUrl);

// Later on…
await viewer.close(rrdUrl);
```

Once finished with the Viewer, you can stop it and release all associated resources:

```js,id=embed-web-viewer-api-js-stop
viewer.stop();
```

This action also removes the canvas from the page.

You can `start` and `stop` the same `WebViewer` instance multiple times.

### Reading and driving the Viewer

The Viewer can report what it shows, and be driven from code:

```js,id=embed-web-viewer-control
// What the Viewer shows: the open recordings, their timelines, and time cursors.
const state = await viewer.getState();

// On a duration timeline, seek the active recording to one second, and play from there.
await viewer.setTime({ durationNanos: 1_000_000_000n, playState: "playing" });

// Show another open recording.
await viewer.setLocation(state.recordings[0].location);
```

Each of these methods returns a promise, because the Viewer handles each request on its next frame.
Some requests take even longer, such as a screenshot, or opening a URL, which waits for the data to load.
They are all async so that they work the same way.

A failed call rejects with a `ViewerControlError`, whose `code` is a gRPC status code such as `NOT_FOUND`.
This API is experimental, and may change between releases.

For a runnable TypeScript example that controls playback and listens to Viewer events, see [`examples/js/viewer_control`](https://github.com/rerun-io/rerun/tree/main/examples/js/viewer_control).

#### Reading component values for a view

`viewContext(viewId).latestAt()` reads component values as that view would: it uses the recording and fills in missing values from [view defaults](../visualize/customize-views.md#set-a-default-for-a-view).
Pass `visualizerInstructionId` to also apply that [component mappings](../visualize/component-mappings.md) and [overrides](../visualize/customize-views.md#set-a-value-for-one-entity) for a given visualizer.

The query reads at the current time cursor unless you specify a time (it does not move the cursor).

```js
const [view] = (await viewer.getState()).views;
if (view) {
  const result = await viewer.viewContext(view.viewId).latestAt("/points", ["Points3D:positions"], {
    timeline: "frame",
    sequence: 42,
  });
  if (!result.awaitingData) console.log(result.components["Points3D:positions"]);
}
```

Note that the result omits missing components rather than supplying heuristic fallback values - in a future version this will also fill in all aspects of the view/visualizer's defaults.

If `awaitingData` is true some data is still pending download. Query again after the data loads.

The [view queries demo](https://github.com/rerun-io/rerun/blob/main/examples/js/viewer_control/src/swatches.ts) shows how to get a visualizer instruction’s UUID from the blueprint and pass it to `latestAt()`.

### Callbacks

The Viewer API also allows registering callbacks for certain events.

For example, here is how you would react to entities being selected in the Viewer:
```js
viewer.on("selection_change", (event) => {
  for (const item of event.items) {
    if (item.type === "entity") {
      console.log(item.entityPath);
    }
  }
});
```

## Connecting to a gRPC server from another origin (CORS)

A web Viewer that connects to a gRPC server (`serve_relay`, `rerun --serve-relay`, or `rerun server`) sends its requests from the origin of the page it runs on.
By default, the server only accepts requests from pages on `localhost`, `127.0.0.1`, `[::1]`, `rerun.com`, `rerun.io`, and their subdomains such as `app.rerun.io`.
If your page is served from another origin, allow it on the server:

```python
rr.serve_relay(cors_allow_origin=["https://my-app.example.com"])
```

```sh
rerun --serve-relay --cors-allow-origin "https://my-app.example.com"
rerun server --cors-allow-origin "https://my-app.example.com"
```

Patterns can use `*` as a wildcard, for example `"https://*.example.com"` or `"https://example.com:*"`.

This is for gRPC servers. For `.rrd` files that you load over `http`, the file host must allow your page's origin instead (see [CORS for files](../visualize/extend.md#cors)).

## Authentication

The Viewer authenticates to Rerun servers with a bearer token (a JWT).
In the JavaScript package, pass it as the `fallbackToken` option of `start`, or set it later with `viewer.setCredentials(accessToken, email)`.
The `login` option enables the OAuth login UI for Rerun DB.

You cannot add arbitrary HTTP headers, such as cookies or custom auth headers, to the Viewer's requests (see [missing features](../development/roadmap.md#missing-features)).
To show files that need other credentials, give the Viewer presigned URLs instead.

## Memory and performance

The web Viewer is the same Viewer as the native one, compiled to WebAssembly.
It runs in the browser tab, so it is slower than the native Viewer, and has less memory: a WebAssembly process can use at most 4 GiB, and the Viewer limits itself to about 2.3 GiB by default.
Use the `memoryLimit` option of `start` to lower that limit.
When the limit is reached, the Viewer drops the oldest data.

## Gradio

To show the Viewer in a [Gradio](https://www.gradio.app/) app, use the [`gradio_rerun`](https://github.com/rerun-io/gradio-rerun-viewer) component:

```sh
pip install gradio_rerun
```

It embeds the web Viewer, so the memory and performance limits above apply.
See its README for examples of streaming data to it from a Gradio app.
