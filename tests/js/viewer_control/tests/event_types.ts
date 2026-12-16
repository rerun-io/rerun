// Compile-time test: `npm test` runs `tsc` before Playwright. These functions never run.
// Each `@ts-expect-error` also fails the test if TypeScript accepts the next line.
import type {
  TimeUpdateEvent,
  ViewerControls,
  WebViewer,
  WebViewerClient,
} from "@rerun-io/web-viewer";

function commonEvents(controls: ViewerControls) {
  const listener = (event: TimeUpdateEvent) => event.time;
  controls.on("time_update", listener)();
  controls.once("time_update", (event) => listener(event));
  controls.off("time_update", listener);
  // @ts-expect-error Selection events do not carry a time cursor.
  controls.on("selection_change", listener);
}

export function viewerEvents(viewer: WebViewer, client: WebViewerClient) {
  commonEvents(viewer);
  commonEvents(client);
  viewer.once("ready", (...args: []) => {});
  // @ts-expect-error The ready callback has no payload.
  viewer.on("ready", (value: boolean) => value);
  viewer.on("fullscreen", (active: boolean) => active);
  // @ts-expect-error Only the embedded viewer has a ready event.
  client.once("ready", () => {});
  // @ts-expect-error The blueprint client does not own the fullscreen state.
  client.on("fullscreen", () => {});
  // @ts-expect-error Removing a listener uses the same event names as registration.
  client.off("fullscreen", () => {});
}
