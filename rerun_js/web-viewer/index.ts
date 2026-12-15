/**
 * @categoryDescription Viewer setup
 * Mount the viewer in a page with {@link WebViewer.start}.
 *
 * @categoryDescription Data sources and store IDs
 * Load a recording with {@link WebViewer.open}, or stream data with {@link WebViewer.openChannel}.
 *
 * @categoryDescription Viewer state and diagnostics
 * Read the current viewer state with {@link WebViewer.getState} and inspect log messages with {@link WebViewer.getLogs}.
 *
 * @categoryDescription Timelines and playback
 * Seek, switch timelines, or pause playback with {@link WebViewer.setTime}.
 *
 * @categoryDescription Events and selection
 * Subscribe to changes with {@link WebViewer.on}, or read the current selection with {@link WebViewer.getSelection}.
 *
 * @categoryDescription Schemas and transform graphs
 * Inspect a recording with {@link WebViewer.getRecordingSchema}, or query its spatial relationships with {@link WebViewer.getTransformGraph}.
 *
 * @categoryDescription Blueprints
 * Read the layout with {@link WebViewer.getBlueprint} and apply changes with {@link WebViewer.setBlueprint}.
 *
 * @categoryDescription Viewer UI
 * Control panels with {@link WebViewer.overridePanelState} or outline a region with {@link WebViewer.highlightRect}.
 *
 * @categoryDescription Screenshots
 * Capture the viewer or a single view as a PNG with {@link WebViewer.takeScreenshot}.
 *
 * @categoryDescription Command palette
 * Discover command palette commands with {@link WebViewer.listCommands} and invoke one with {@link WebViewer.runCommand}.
 *
 * @packageDocumentation
 */

import { normalizeOptions, withLegacyFields } from "./compat.js";
// @ts-ignore
import type { WebHandle, wasm_bindgen as wasmBindgen } from "./re_viewer.js";
import { fromBinary, toBinary } from "@bufbuild/protobuf";
import {
  GetStateResponseSchema,
  ViewerControlRequestSchema,
  ViewerControlResponseSchema,
  type ViewerControlRequest,
  type ViewerControlResponse,
} from "./proto/rerun/v1alpha1/viewer_control_pb.js";
import { parseStoreId } from "./store_id.js";
import {
  type BlueprintJson,
  type BlueprintTarget,
  type DatasetSchemaOptions,
  type ListCommandsOptions,
  type RecordingSchemaOptions,
  type RunCommandOptions,
  type ScreenRect,
  type ScreenshotOptions,
  type SetTimeOptions,
  type TimeValue,
  type TransformGraphOptions,
  type ViewerRecording,
  type ViewerTimeline,
  ViewerControlError,
  type ViewerControlErrorCode,
  type ViewerControlTransport,
  ViewerControls,
  type ViewerState,
  viewerStateOf,
} from "./viewer_controls.js";

export { WebViewerClient } from "./web_viewer_client.js";

export {
  parseStoreId,
  // oxlint-disable-next-line id-match, typescript/no-deprecated -- Deprecated public export.
  parse_store_id,
  type BlueprintStoreId,
  type RecordingStoreId,
  type StoreId,
  type StoreIdParts,
} from "./store_id.js";

export {
  type Blueprint,
  type BlueprintJson,
  type BlueprintRef,
  type BlueprintTarget,
  type CloseTarget,
  type CommandScope,
  type CommandTarget,
  type ComponentSchema,
  type DatasetAssetSchema,
  type DatasetSchema,
  type DatasetSchemaOptions,
  type EntitySchema,
  type EntryKind,
  type LatestAtOptions,
  type ListCommandsOptions,
  type OpenOptions,
  type OpenResult,
  type PlayState,
  type RecordingSchema,
  type RecordingSchemaOptions,
  type RunCommandOptions,
  type SchemaOptions,
  type ScreenRect,
  type ScreenshotOptions,
  type SelectedItem,
  type Selection,
  type SetTimeOptions,
  type SetTimeTarget,
  type TableColumnSchema,
  type TimeCursor,
  type TimeRange,
  type TimeType,
  type TimeValue,
  type TransformGraph,
  type TransformGraphOptions,
  type Uuid,
  ViewContext,
  type ViewLatestAt,
  type ViewerCommand,
  ViewerControlError,
  type ViewerControlErrorCode,
  type ViewerControlTransport,
  ViewerControls,
  type ViewerLoadingSource,
  type ViewerLogEntry,
  type ViewerLogLevel,
  type ViewerRecording,
  type ViewerReport,
  type ViewerServer,
  type ViewerServerEntry,
  type ViewerState,
  type ViewerTimeline,
  type ViewerView,
  type ViewerViewType,
} from "./viewer_controls.js";

/** A {@link ViewerControlError} for an error that the wasm viewer rejected with. */
function asViewerControlError(err: unknown): unknown {
  if (err instanceof Error && err.name === "ViewerControlError" && "code" in err) {
    return new ViewerControlError(err.code as ViewerControlErrorCode, err.message);
  }
  return err;
}

let getWasmBindgen: (() => typeof wasmBindgen) | null = null;
let wasmModule: WebAssembly.Module | null = null;

/**
 * Feature-detect WebAssembly SIMD (`simd128`).
 *
 * The viewer .wasm is compiled with `-Ctarget-feature=+simd128`, so a browser
 * without SIMD support will fail to instantiate the module with a cryptic
 * `CompileError`. We probe up-front and surface a clear error instead.
 *
 * The probe is a minimal module that uses the `v128.any_true` instruction.
 * Supported in: Chrome 91+, Firefox 89+, Safari 16.4+.
 */
function hasWasmSimd(): boolean {
  try {
    return WebAssembly.validate(
      new Uint8Array([
        0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0,
        253, 15, 253, 98, 11,
      ]),
    );
  } catch {
    return false;
  }
}

const UNSUPPORTED_BROWSER_MESSAGE =
  "Your browser is too old to run the Rerun Viewer. " +
  "The Viewer requires WebAssembly SIMD support, available in " +
  "Chrome 91+, Firefox 89+, Safari 16.4+, or any modern Chromium-based browser. " +
  "Please update your browser and try again.";

// The public export API uses streams so the private Wasm API can switch to incremental encoding
// without requiring a breaking JavaScript API change.
function exportStream(bytes: Uint8Array): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(bytes);
      controller.close();
    },
  });
}

async function fetchViewerJs(): Promise<() => typeof wasmBindgen> {
  // @ts-ignore
  return (await import("./re_viewer.js")).default;
}

async function fetchViewerWasm(
  baseUrl?: string,
  onProgress?: (received: number, total: number | null) => void,
): Promise<Response> {
  //!<INLINE-MARKER-OPEN>
  const url = baseUrl
    ? new URL("./re_viewer_bg.wasm", baseUrl)
    : new URL("./re_viewer_bg.wasm", import.meta.url);
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`Failed to fetch viewer Wasm: ${response.status} ${response.statusText}`);
  }
  return wrapFetchWithProgress(response, onProgress);
  //!<INLINE-MARKER-CLOSE>
}

/**
 * Estimates total uncompressed bytes for progress display.
 * This is a rough estimate — do NOT use for truncation detection.
 */
function estimateTotalBytes(response: Response): number | null {
  // When served with `rerun-final-length`, use that (set by `re_web_viewer_server`).
  const finalLength = response.headers.get("rerun-final-length");
  if (finalLength != null) return parseInt(finalLength, 10);

  // GCS custom metadata, needed since our wasm there is Brotli-compressed.
  const uncompressed = response.headers.get("x-goog-meta-uncompressed-size");
  if (uncompressed != null) return parseInt(uncompressed, 10);

  if (response.headers.get("content-encoding") === "gzip") {
    // Fall back to content-length * 3 (good empirical approximation for gzip'd wasm).
    const cl = response.headers.get("content-length");
    if (cl != null) return parseInt(cl, 10) * 3;
  }

  // Uncompressed: content-length is the exact size.
  const cl = response.headers.get("content-length");
  if (cl != null) return parseInt(cl, 10);

  return null;
}

/**
 * Wraps a fetch response to track download progress.
 */
function wrapFetchWithProgress(
  response: Response,
  onProgress?: (received: number, total: number | null) => void,
): Response {
  const totalBytes = estimateTotalBytes(response);

  if (!response.body) return response;

  let received = 0;
  const body = response.body;
  const tracked = new ReadableStream({
    async start(controller) {
      const reader = body.getReader();
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        received += value.byteLength;
        onProgress?.(received, totalBytes);
        controller.enqueue(value);
      }
      controller.close();
    },
  });

  return new Response(tracked, {
    status: response.status,
    statusText: response.statusText,
    headers: response.headers,
  });
}

function formatMib(bytes: number): string {
  return (bytes / (1024 * 1024)).toFixed(1) + " MiB";
}

async function load(
  baseUrl?: string,
  onProgress?: (received: number, total: number | null) => void,
): Promise<typeof wasmBindgen.WebHandle> {
  if (!hasWasmSimd()) {
    throw new Error(UNSUPPORTED_BROWSER_MESSAGE);
  }

  // instantiate wbg globals+module for every invocation of `load`,
  // but don't load the JS/Wasm source every time
  if (!getWasmBindgen || !wasmModule) {
    [getWasmBindgen, wasmModule] = await Promise.all([
      fetchViewerJs(),
      WebAssembly.compileStreaming(fetchViewerWasm(baseUrl, onProgress)),
    ]);
  }
  let bindgen = getWasmBindgen();
  await bindgen({ "module_or_path": wasmModule });
  return class extends bindgen.WebHandle {
    free() {
      super.free();
      // @ts-ignore
      bindgen.deinit();
    }
  };
}

let minimizeCurrentFullscreenViewer: (() => void) | null = null;

/** @category Viewer UI */
export type Panel = "top" | "blueprint" | "selection" | "time";
/** @category Viewer UI */
export type PanelState = "hidden" | "collapsed" | "expanded";
/** @category Viewer setup */
export type Backend = "webgpu" | "webgl";
/** @category Viewer setup */
export type VideoDecoder = "auto" | "prefer_software" | "prefer_hardware";

/** @inline */
interface LoginRedirects {
  /** URL to redirect to after successful OAuth login (e.g. "/signed-in" or "https://example.com/signed-in"). */
  signedInUrl?: string;
  /** @deprecated Since 0.43.0. Use `signedInUrl` instead. */
  "signed_in_url"?: string;
  /** URL to redirect to after logout (e.g. "/signed-out" or "https://example.com/signed-out"). */
  signedOutUrl?: string;
  /** @deprecated Since 0.43.0. Use `signedOutUrl` instead. */
  "signed_out_url"?: string;
}

/**
 * OAuth redirects, accepting either spelling of each required URL.
 *
 * @category Viewer setup
 */
export type LoginOptions = LoginRedirects &
  (
    | { signedInUrl: string }
    | { /** @deprecated Since 0.43.0. Use `signedInUrl` instead. */ "signed_in_url": string }
  ) &
  (
    | { signedOutUrl: string }
    | { /** @deprecated Since 0.43.0. Use `signedOutUrl` instead. */ "signed_out_url": string }
  );

// NOTE: When changing these options, consider how it affects the `web-viewer-react` package:
//       - Should this option be exposed?
//       - Should changing this option result in the viewer being restarted?
/** @category Viewer setup */
export interface WebViewerOptions {
  /** Url to the example manifest. Unused if `hideWelcomeScreen` is set to `true`. */
  manifestUrl?: string;
  /** @deprecated Since 0.43.0. Use `manifestUrl` instead. */
  "manifest_url"?: string;

  /** The render backend used by the viewer. Either "webgl" or "webgpu". Prefers "webgpu". */
  renderBackend?: Backend;
  /** @deprecated Since 0.43.0. Use `renderBackend` instead. */
  "render_backend"?: Backend;

  /** Video decoder config used by the viewer. Either "auto", "prefer_software" or "prefer_hardware". */
  videoDecoder?: VideoDecoder;
  /** @deprecated Since 0.43.0. Use `videoDecoder` instead. */
  "video_decoder"?: VideoDecoder;

  /**
   * An upper limit on how much memory the viewer uses, e.g. "500MiB" or "50%".
   *
   * When this limit is reached, the viewer drops the oldest data.
   * A percentage is relative to the 4 GiB a Wasm process can use.
   * The limit is capped at about 2.3 GiB, which is also the default.
   * If not set, uses the limit from the viewer settings.
   */
  memoryLimit?: string;
  /** @deprecated Since 0.43.0. Use `memoryLimit` instead. */
  "memory_limit"?: string;

  /** If set to `true`, hides the welcome screen, which contains our examples. Defaults to `false`. */
  hideWelcomeScreen?: boolean;
  /** @deprecated Since 0.43.0. Use `hideWelcomeScreen` instead. */
  "hide_welcome_screen"?: boolean;

  /**
   * Override whether the viewer checks for newer Rerun releases on startup.
   * Set to `false` to disable these checks.
   * If not set, uses the saved user preference (enabled by default).
   */
  checkForUpdatesOnStartup?: boolean;
  /** @deprecated Since 0.43.0. Use `checkForUpdatesOnStartup` instead. */
  "check_for_updates_on_startup"?: boolean;

  /**
   * Allow the viewer to handle fullscreen mode.
   * This option sets canvas style so is not recommended if you are doing anything custom,
   * or are embedding the viewer in an iframe.
   *
   * Defaults to `false`.
   */
  allowFullscreen?: boolean;
  /** @deprecated Since 0.43.0. Use `allowFullscreen` instead. */
  "allow_fullscreen"?: boolean;

  /**
   * Enable the history feature of the viewer.
   *
   * This is only relevant when `hideWelcomeScreen` is `false`,
   * as it's currently only used to allow going between the welcome screen and examples.
   *
   * Defaults to `false`.
   */
  enableHistory?: boolean;
  /** @deprecated Since 0.43.0. Use `enableHistory` instead. */
  "enable_history"?: boolean;

  /** The CSS width of the canvas. */
  width?: string;

  /** The CSS height of the canvas. */
  height?: string;

  /** The fallback token to use, if any.
   *
   * The fallback token behaves similarly to the `RERUN_DB_TOKEN` env variable. If set in the
   * enclosing notebook environment, it should be used to set the fallback token.
   */
  fallbackToken?: string;
  /** @deprecated Since 0.43.0. Use `fallbackToken` instead. */
  "fallback_token"?: string;

  /**
   * The color theme to use.
   *
   * If not set, the viewer uses the previously persisted theme preference or defaults to "system".
   */
  theme?: "dark" | "light" | "system";

  /**
   * Whether the viewer sends usage data to Rerun.
   *
   * - `"on"`: send usage data, and show a one-time notice about it in this browser.
   *   Nothing is sent during the first visit, so users can turn it off first.
   * - `"off"`: send nothing.
   *
   * Users can always turn usage data off in the viewer's settings, which overrides `"on"`.
   * If you leave it on, consider mentioning Rerun in your privacy policy.
   *
   * Defaults to `"on"`.
   */
  analytics?: "on" | "off";

  /**
   * Enable OAuth login in the viewer.
   *
   * When set, the viewer shows login UI and uses the provided URLs for OAuth redirects.
   *
   * To use this:
   * 1. Host the `signed-in.html` and `signed-out.html` pages alongside your viewer.
   *    Templates can be found at:
   *    - https://github.com/rerun-io/rerun/blob/main/crates/top/re_web_viewer_server/web_viewer/signed-in.html
   *    - https://github.com/rerun-io/rerun/blob/main/crates/top/re_web_viewer_server/web_viewer/signed-out.html
   * 2. Set the URLs to those pages here.
   * 3. Contact your Rerun representative to have the redirect URLs
   *    and origin whitelisted in the OAuth configuration.
   *
   * When not set (default), login UI is hidden. Token-based auth still works.
   */
  login?: LoginOptions;
}

// `AppOptions` and `WebViewerOptions` must be compatible
// otherwise we need to restructure how we pass options to the viewer

/**
 * The public interface is @see {WebViewerOptions}. This adds a few additional, internal options.
 *
 * @private
 */
export interface AppOptions extends WebViewerOptions {
  /** The url that's used when sharing web viewer urls
   *
   * If not set, the viewer will use the url of the page it is embedded in.
   */
  viewerBaseUrl?: string;
  /** @deprecated Since 0.43.0. Use `viewerBaseUrl` instead. */
  "viewer_base_url"?: string;

  /** Whether the viewer is running in a notebook. */
  notebook?: boolean;

  url?: string;
  panelStateOverrides?: Partial<{
    [K in Panel]: PanelState;
  }>;
  /** @deprecated Since 0.43.0. Use `panelStateOverrides` instead. */
  "panel_state_overrides"?: Partial<{
    [K in Panel]: PanelState;
  }>;
  onViewerEvent?: (eventJson: string) => void;
  /** @deprecated Since 0.43.0. Use `onViewerEvent` instead. */
  "on_viewer_event"?: (eventJson: string) => void;
  fullscreen?: FullscreenOptions;
}

// Types are based on `crates/top/re_viewer/src/event.rs`.
// Important: The event names defined here are `snake_case` versions
// of their `PascalCase` counterparts on the Rust side.
/**
 * An event produced in the Viewer.
 *
 * @category Events and selection
 */
export type ViewerEvent =
  | PlayEvent
  | PauseEvent
  | TimeUpdateEvent
  | TimelineChangeEvent
  | SelectionChangeEvent
  | RecordingOpenEvent;

/**
 * Properties available on all {@link ViewerEvent} types.
 *
 * @category Events and selection
 */
export interface ViewerEventBase {
  applicationId: string;
  /** @deprecated Since 0.43.0. Use `applicationId` instead. */
  "application_id": string;
  recordingId: string;
  /** @deprecated Since 0.43.0. Use `recordingId` instead. */
  "recording_id": string;
  /** The segment of the recording's dataset, if it was opened from a Rerun server. */
  segmentId?: string;
  /** @deprecated Since 0.43.0. Use `segmentId` instead. */
  "segment_id"?: string;
  /** @deprecated Since 0.43.0. Use `segmentId` instead. */
  "partition_id"?: string;
}

/**
 * Fired when the timeline starts playing.
 *
 * @category Events and selection
 */
export interface PlayEvent extends ViewerEventBase {
  type: "play";
}

/**
 * Fired when the timeline stops playing.
 *
 * @category Events and selection
 */
export interface PauseEvent extends ViewerEventBase {
  type: "pause";
}

/**
 * Fired when the timepoint changes.
 *
 * @category Events and selection
 */
export interface TimeUpdateEvent extends ViewerEventBase {
  type: "time_update";
  time: number;
}

/**
 * Fired when a different timeline is selected.
 *
 * @category Events and selection
 */
export interface TimelineChangeEvent extends ViewerEventBase {
  type: "timeline_change";
  timeline: string;
  time: number;
}

/**
 * Fired when the selection changes.
 *
 * This event is fired each time any part of the event payload changes,
 * this includes for example clicking on different parts of the same
 * entity in a 2D or 3D view.
 *
 * @category Events and selection
 */
export interface SelectionChangeEvent extends ViewerEventBase {
  type: "selection_change";
  items: SelectionChangeItem[];
}

/**
 * Fired when a new recording is opened in the Viewer.
 *
 * For `rrd` file or stream, a recording is considered "open" after
 * enough information about the recording, such as its ID and source,
 * is received.
 *
 * Contains some basic information about the origin of the recording.
 *
 * @category Events and selection
 */
export interface RecordingOpenEvent extends ViewerEventBase {
  type: "recording_open";

  /**
   * Where the recording came from.
   *
   * The value should be considered unstable, which is why we don't
   * list the possible values here.
   */
  source: string;

  /**
   * Version of the SDK used to create this recording.
   *
   * Uses semver format.
   */
  version?: string;
}

// A bit of TypeScript metaprogramming to automatically produce a
// mapping of event names to event payloads given the above type
// definitions.

// Yield the event with type `K`.
type GetViewerEvent<K> = Extract<ViewerEvent, { type: K }>;

// `ViewerEvent` is a union of all events, so its `type` field
// is a union of all `type` fields.
type ViewerEventNames = ViewerEvent["type"];

// For every event, get its payload type.
type ViewerEventMap = {
  [K in ViewerEventNames]: GetViewerEvent<K>;
};

/**
 * Selected an entity, or an instance of an entity.
 *
 * If the entity was selected within a view, then this also
 * includes the view's name.
 *
 * If the entity was selected within a 2D or 3D space view,
 * then this also includes the position.
 *
 * @category Events and selection
 */
export interface EntityItem {
  type: "entity";

  entityPath: string;
  /** @deprecated Since 0.43.0. Use `entityPath` instead. */
  "entity_path": string;
  instanceId?: number;
  /** @deprecated Since 0.43.0. Use `instanceId` instead. */
  "instance_id"?: number;
  viewName?: string;
  /** @deprecated Since 0.43.0. Use `viewName` instead. */
  "view_name"?: string;
  position?: [number, number, number];
}

/**
 * Selected a view.
 *
 * @category Events and selection
 */
export interface ViewItem {
  type: "view";
  viewId: string;
  /** @deprecated Since 0.43.0. Use `viewId` instead. */
  "view_id": string;
  viewName: string;
  /** @deprecated Since 0.43.0. Use `viewName` instead. */
  "view_name": string;
}

/**
 * Selected a container.
 *
 * @category Events and selection
 */
export interface ContainerItem {
  type: "container";
  containerId: string;
  /** @deprecated Since 0.43.0. Use `containerId` instead. */
  "container_id": string;
  containerName: string;
  /** @deprecated Since 0.43.0. Use `containerName` instead. */
  "container_name": string;
}

/**
 * A single item in a selection.
 *
 * @category Events and selection
 */
export type SelectionChangeItem = EntityItem | ViewItem | ContainerItem;

interface FullscreenCallbacks {
  getState?: () => boolean;
  /** @deprecated Since 0.43.0. Use `getState` instead. */
  "get_state"?: () => boolean;
  onToggle?: () => void;
  /** @deprecated Since 0.43.0. Use `onToggle` instead. */
  "on_toggle"?: () => void;
}

type FullscreenOptions = FullscreenCallbacks &
  (
    | { getState: () => boolean }
    | { /** @deprecated Since 0.43.0. Use `getState` instead. */ "get_state": () => boolean }
  ) &
  (
    | { onToggle: () => void }
    | { /** @deprecated Since 0.43.0. Use `onToggle` instead. */ "on_toggle": () => void }
  );

/** @category Events and selection */
export interface WebViewerEvents extends ViewerEventMap {
  fullscreen: boolean;
  ready: void;
}

// This abomination is a mapped type with key filtering, and is used to split the events
// into those which take no value in their callback, and those which do.
// https://www.typescriptlang.org/docs/handbook/2/mapped-types.html#key-remapping-via-as
/** @category Events and selection */
export type EventsWithValue = {
  [K in keyof WebViewerEvents as WebViewerEvents[K] extends void
    ? never
    : K]: WebViewerEvents[K] extends any[] ? WebViewerEvents[K] : [WebViewerEvents[K]];
};

/** @category Events and selection */
export type EventsWithoutValue = {
  [K in keyof WebViewerEvents as WebViewerEvents[K] extends void ? K : never]: WebViewerEvents[K];
};

function delay(ms: number) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** `value` with every object key in camelCase. Viewer events have no user-defined keys. */
function camelCaseKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(camelCaseKeys);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(
    Object.entries(value).map(([key, child]) => [
      key.replace(/_([a-z0-9])/g, (_, c: string) => c.toUpperCase()),
      camelCaseKeys(child),
    ]),
  );
}

/** Resolve a potentially relative URL against the current origin. */
function resolveAbsoluteUrl(url: string): string {
  return new URL(url, window.location.href).toString();
}

/** Runs operations in the wasm viewer of a {@link WebViewer}. */
class WasmTransport implements ViewerControlTransport {
  handle: WebHandle | null = null;

  async call(request: ViewerControlRequest): Promise<ViewerControlResponse> {
    if (!this.handle) {
      throw new ViewerControlError(
        "FAILED_PRECONDITION",
        "attempted to control a stopped web viewer",
      );
    }

    let responseBytes;
    try {
      responseBytes = await this.handle.viewer_control(
        toBinary(ViewerControlRequestSchema, request),
      );
    } catch (err) {
      throw asViewerControlError(err);
    }
    return fromBinary(ViewerControlResponseSchema, responseBytes);
  }
}

/**
 * Rerun Web Viewer
 *
 * ```ts
 * const viewer = new WebViewer();
 * await viewer.start();
 * ```
 *
 * Data may be provided to the Viewer as:
 * - An HTTP file URL, e.g. `viewer.start("https://app.rerun.io/version/0.38.1/examples/dna.rrd")`
 * - A Rerun gRPC URL, e.g. `viewer.start("rerun+http://127.0.0.1:9876/relay")`
 * - A stream of log messages, via {@link WebViewer.openChannel}.
 *
 * Callbacks may be attached for various events using {@link WebViewer.on}:
 *
 * ```ts
 * viewer.on("time_update", (time) => console.log(`current time: {time}`));
 * ```
 *
 * For the full list of available events, see {@link ViewerEvent}.
 *
 * Methods that read or drive the Viewer, like {@link WebViewer.getState} and {@link WebViewer.setTime},
 * return promises, because the Viewer handles each request on its next frame.
 * Some requests take even longer, such as a screenshot, or opening a URL, which waits for the data to load.
 * They are all async so that they work the same way.
 *
 * @groupDescription Embed the viewer
 * Mount the viewer in a page, set credentials, check readiness, and release its resources when finished.
 *
 * @groupDescription Load and save data
 * Open or close recordings, stream data through a channel, or save the active recording as an RRD file.
 *
 * @groupDescription Navigate the viewer
 * Read or change the current location without loading new data.
 *
 * @groupDescription Inspect viewer state
 * Read a snapshot of the open recordings and views, or retrieve log messages for diagnostics.
 *
 * @groupDescription Control playback
 * Seek, switch timelines, or pause, play, and follow incoming data with {@link WebViewer.setTime}.
 *
 * @groupDescription Handle events and selection
 * Listen for viewer changes or read the current selection without waiting for an event.
 *
 * @groupDescription Inspect schemas and transform graphs
 * Inspect the structure of recordings, datasets, and tables, or query spatial relationships at the current time.
 *
 * @groupDescription Edit blueprints
 * Read, save, or replace a blueprint and list the view types it can contain.
 *
 * @groupDescription Control the viewer UI
 * Override panel visibility, switch to fullscreen, or highlight a region until the user clicks.
 *
 * @groupDescription Take screenshots
 * Capture the viewer or a single view as a PNG.
 *
 * @groupDescription Run commands
 * Discover command palette commands and run one by its ID.
 *
 * @category Viewer setup
 */
export class WebViewer extends ViewerControls {
  #wasm: WasmTransport;

  // NOTE: Using the handle requires wrapping all calls to its methods in try/catch.
  //       On failure, call `this.stop` to prevent a memory leak, then re-throw the error.
  get #handle(): WebHandle | null {
    return this.#wasm.handle;
  }

  set #handle(handle: WebHandle | null) {
    this.#wasm.handle = handle;
  }

  #cachedViewerState: ViewerState | null = null;
  #canvas: HTMLCanvasElement | null = null;
  #loader: HTMLDivElement | null = null;
  #state: "ready" | "starting" | "stopped" = "stopped";
  #fullscreen = false;
  #allowFullscreen = false;

  /** @group Embed the viewer */
  constructor() {
    const wasm = new WasmTransport();
    super(wasm);
    this.#wasm = wasm;

    if (typeof window === "undefined" || typeof document === "undefined") {
      throw new Error(
        "WebViewer requires a browser document and canvas. " +
          "In Node.js, use Playwright to run the viewer in a browser, or launch the native headless viewer with `rerun --headless`.",
      );
    }
    injectStyle();
    setupGlobalEventListeners();
  }

  /**
   * Start the viewer.
   *
   * @param rrd URLs to `.rrd` files or gRPC connections to our SDK.
   * @param parent The element to attach the canvas onto.
   * @param options Web Viewer configuration.
   *
   * @group Embed the viewer
   */
  async start(
    rrd: string | string[] | null,
    parent: HTMLElement | null,
    options: WebViewerOptions | null,
  ): Promise<void> {
    parent ??= document.body;
    options = normalizeOptions(options ?? {});

    this.#allowFullscreen = options.allowFullscreen || false;

    if (this.#state !== "stopped") return;
    this.#state = "starting";
    this.#clearLoader();

    this.#canvas = document.createElement("canvas");
    this.#canvas.style.width = options.width ?? "640px";
    this.#canvas.style.height = options.height ?? "360px";
    parent.append(this.#canvas);

    // Show loading progress bar
    this.#loader = document.createElement("div");
    this.#loader.innerHTML = `
      <div style="display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; background-color: #1c1c1c; font-family: sans-serif; color: white;">
        <div style="margin-bottom: 16px;">Loading Rerun\u2026</div>
        <div style="width: 200px;">
          <div style="background: #333; border-radius: 4px; height: 6px; overflow: hidden;">
            <div class="rerun-progress-bar" style="background: white; height: 100%; width: 0%; transition: width 0.2s;"></div>
          </div>
          <div class="rerun-progress-text" style="margin-top: 6px; font-size: 12px; color: #999;"></div>
        </div>
      </div>
    `;
    this.#loader.style.position = "absolute";
    this.#loader.style.inset = "0";
    parent.style.position = "relative";
    parent.append(this.#loader);

    const progressBar = this.#loader.querySelector(".rerun-progress-bar") as HTMLElement;
    const progressText = this.#loader.querySelector(".rerun-progress-text") as HTMLElement;

    const onProgress = (received: number, total: number | null) => {
      if (total != null && total > 0) {
        const pct = Math.min((received / total) * 100, 100);
        progressBar.style.width = pct.toFixed(1) + "%";
        progressText.textContent = `${Math.round(pct)}%`;
      } else {
        progressText.textContent = formatMib(received);
      }
    };

    // This yield appears to be necessary to ensure that the canvas is attached to the DOM
    // and visible. Without it we get occasionally get a panic about a failure to find a canvas
    // element with the given ID.
    await delay(0);

    let baseUrl: string | undefined = (options as any)?.baseUrl;
    if (baseUrl) {
      delete (options as any).baseUrl;
    }

    let WebHandleClass: typeof wasmBindgen.WebHandle;
    try {
      WebHandleClass = await load(baseUrl, onProgress);
    } catch (e) {
      this.#clearLoader();
      this.#fail("Failed to load rerun", String(e));
      throw e;
    }
    if (this.#state !== "starting") {
      this.#clearLoader();
      return;
    }

    const fullscreen = this.#allowFullscreen
      ? {
          getState: () => this.#fullscreen,
          onToggle: () => this.toggleFullscreen(),
        }
      : undefined;

    const onViewerEvent = (eventJson: string) => {
      // for notebooks/gradio, we can avoid a whole layer
      // of serde by sending over the raw json directly,
      // which will be deserialized in Python instead
      this.#dispatchRawEvent(eventJson);

      // for JS users, we dispatch the parsed event
      let event = withLegacyFields(camelCaseKeys(JSON.parse(eventJson))) as ViewerEvent;
      this.#dispatchEvent(event.type as any, event);
    };

    const login = options.login
      ? {
          signedInUrl: resolveAbsoluteUrl(options.login.signedInUrl!),
          signedOutUrl: resolveAbsoluteUrl(options.login.signedOutUrl!),
        }
      : undefined;

    this.#handle = new WebHandleClass({ ...options, login, fullscreen, onViewerEvent });
    try {
      await this.#handle.start(this.#canvas);
    } catch (e) {
      this.#clearLoader();
      this.#fail("Failed to start", String(e));
      throw e;
    }
    if (this.#state !== "starting") {
      this.#clearLoader();
      return;
    }

    this.#clearLoader();
    this.#state = "ready";
    this.#dispatchEvent("ready");

    if (rrd) {
      this.#addReceivers(rrd);
    }

    const checkForPanic = () => {
      if (this.#handle?.has_panicked()) {
        this.#fail("Rerun has crashed.", this.#handle?.panic_message());
      } else {
        let delayMs = 1000;
        setTimeout(checkForPanic, delayMs);
      }
    };

    checkForPanic();

    return;
  }

  #rawEvents: Set<(eventJson: string) => void> = new Set();
  #dispatchRawEvent(eventJson: string) {
    for (const callback of this.#rawEvents) {
      callback(eventJson);
    }
  }

  /**
   * For tests only. Sends a MessagePack-encoded `egui_inspection` request to the running
   * viewer and returns the encoded response. Tests use `GetTree` to locate widgets on the canvas.
   */
  private async "_inspect"(request: Uint8Array): Promise<Uint8Array> {
    const handle = this.#handle;
    if (!handle) {
      throw new ViewerControlError("FAILED_PRECONDITION", "Cannot inspect a stopped web viewer");
    }

    try {
      return await handle.inspect(request);
    } catch (err) {
      if (this.#handle === handle) {
        this.stop();
      }
      throw err;
    }
  }

  /** Internal interface */
  // NOTE: Callbacks passed to this function must NOT invoke any viewer methods!
  //       The `setTimeout` is omitted to avoid the 1-tick delay, as it is unnecessary,
  //       because this is only meant to be used for sending events to Jupyter/Gradio.
  //
  // Do not change this without searching for grepping for usage!
  private "_on_raw_event"(callback: (event: string) => void): () => void {
    this.#rawEvents.add(callback);
    return () => this.#rawEvents.delete(callback);
  }

  #eventMap: Map<keyof WebViewerEvents, Map<(...args: any[]) => void, { once: boolean }>> =
    new Map();

  #dispatchEvent<E extends keyof EventsWithValue>(event: E, ...args: EventsWithValue[E]): void;
  #dispatchEvent<E extends keyof EventsWithoutValue>(event: E): void;
  #dispatchEvent(event: any, ...args: any[]): void {
    // Dispatch events on next tick.
    // This is necessary because we may have been called somewhere deep within the viewer's call stack,
    // which means that `app` may be locked. The event will not actually be dispatched until the
    // full call stack has returned or the current task has yielded to the event loop. It does not
    // guarantee that we will be able to acquire the lock here, but it makes it a lot more likely.
    setTimeout(() => {
      const callbacks = this.#eventMap.get(event);
      if (callbacks) {
        for (const [callback, { once }] of Array.from(callbacks)) {
          callback(...args);
          if (once) callbacks.delete(callback);
        }
      }
    }, 0);
  }

  /**
   * Register an event listener.
   *
   * Returns a function which removes the listener when called.
   *
   * See {@link ViewerEvent} for a full list of available events.
   *
   * @group Handle events and selection
   */
  on<E extends keyof EventsWithValue>(
    event: E,
    callback: (...args: EventsWithValue[E]) => void,
  ): () => void;
  on<E extends keyof EventsWithoutValue>(event: E, callback: () => void): () => void;
  on(event: any, callback: any): () => void {
    const callbacks = this.#eventMap.get(event) ?? new Map();
    callbacks.set(callback, { once: false });
    this.#eventMap.set(event, callbacks);
    return () => callbacks.delete(callback);
  }

  /**
   * Register an event listener which runs only once.
   *
   * Returns a function which removes the listener when called.
   *
   * See {@link ViewerEvent} for a full list of available events.
   *
   * @group Handle events and selection
   */
  once<E extends keyof EventsWithValue>(
    event: E,
    callback: (value: EventsWithValue[E]) => void,
  ): () => void;
  once<E extends keyof EventsWithoutValue>(event: E, callback: () => void): () => void;
  once(event: any, callback: any): () => void {
    const callbacks = this.#eventMap.get(event) ?? new Map();
    callbacks.set(callback, { once: true });
    this.#eventMap.set(event, callbacks);
    return () => callbacks.delete(callback);
  }

  /**
   * Unregister an event listener.
   *
   * The event emitter relies on referential equality to store callbacks.
   * The `callback` passed in must be the exact same _instance_ of the function passed in to `on` or `once`.
   *
   * See {@link ViewerEvent} for a full list of available events.
   *
   * @group Handle events and selection
   */
  off<E extends keyof EventsWithValue>(
    event: E,
    callback: (value: EventsWithValue[E]) => void,
  ): void;
  off<E extends keyof EventsWithoutValue>(event: E, callback: () => void): void;
  off(event: any, callback: any): void {
    const callbacks = this.#eventMap.get(event);
    if (callbacks) {
      callbacks.delete(callback);
    } else {
      console.warn(
        "Attempted to call `WebViewer.off` with an unregistered callback. Are you passing in the same function instance?",
      );
    }
  }

  /**
   * The underlying canvas element.
   *
   * @group Embed the viewer
   */
  get canvas() {
    return this.#canvas;
  }

  /**
   * Returns `true` if the viewer is ready to connect to data sources.
   *
   * @group Embed the viewer
   */
  get ready() {
    return this.#state === "ready";
  }

  /** Start loading from `rrd`, without waiting for it. */
  #addReceivers(rrd: string | string[]) {
    if (!this.#handle) {
      throw new Error(`attempted to open \`${String(rrd)}\` in a stopped viewer`);
    }

    const urls = Array.isArray(rrd) ? rrd : [rrd];
    for (const url of urls) {
      try {
        this.#handle.add_receiver(url);
      } catch (e) {
        this.#fail("Failed to open recording", String(e));
        throw e;
      }
    }
  }

  /**
   * Save the active recording as an `.rrd` byte stream.
   *
   * The snapshot is selected when this method is called.
   * Concatenate all stream byte sequences to obtain one valid file.
   * An individual sequence is not independently accepted by {@link WebViewer.openChannel}.
   *
   * @throws If the viewer is stopped or has no active recording.
   *
   * @group Load and save data
   */
  saveRecording(): ReadableStream<Uint8Array> {
    if (!this.#handle) {
      throw new Error(`attempted to save recording in a stopped web viewer`);
    }

    const bytes = this.#handle.save_recording();
    return exportStream(bytes);
  }

  /**
   * Save the active blueprint as an `.rbl` byte stream.
   *
   * The snapshot is selected when this method is called.
   * Concatenate all stream byte sequences to obtain one valid file.
   * An individual sequence is not independently accepted by {@link WebViewer.openChannel}.
   *
   * @throws If the viewer is stopped or has no active blueprint.
   *
   * @group Edit blueprints
   */
  saveBlueprint(): ReadableStream<Uint8Array> {
    if (!this.#handle) {
      throw new Error(`attempted to save blueprint in a stopped web viewer`);
    }

    const bytes = this.#handle.save_blueprint();
    return exportStream(bytes);
  }

  /**
   * Stop the viewer, freeing all associated memory.
   *
   * The same viewer instance may be started multiple times.
   *
   * @group Embed the viewer
   */
  stop() {
    if (this.#state === "stopped") return;
    if (this.#allowFullscreen && this.#canvas && this.#fullscreen) {
      this.#minimize();
    }

    this.#state = "stopped";

    this.#canvas?.remove();
    this.#clearLoader();

    try {
      this.#handle?.destroy();
      this.#handle?.free();
    } catch (e) {
      this.#handle = null;
      throw e;
    }

    this.#canvas = null;
    this.#handle = null;
    this.#loader = null;
    this.#fullscreen = false;
    this.#allowFullscreen = false;
  }

  #fail(message: string, errorMessage?: string) {
    console.error("WebViewer failure:", message, errorMessage);
    if (this.canvas?.parentElement) {
      const parent = this.canvas.parentElement;
      parent.innerHTML = `
        <div style="display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; color: white; font-family: sans-serif; background-color: #1c1c1c;">
          <h1 class="rerun-fail-message"></h1>
          <pre class="rerun-fail-error" style="text-align: left; white-space: pre-wrap; word-break: break-word; max-width: 90vw;"></pre>
          <button class="rerun-fail-clear-cache">Clear caches and reload</button>
        </div>
      `;

      parent.querySelector(".rerun-fail-message")!.textContent = message;

      const errorEl = parent.querySelector(".rerun-fail-error")!;
      if (errorMessage) {
        errorEl.textContent = errorMessage;
      } else {
        errorEl.remove();
      }

      parent.querySelector(".rerun-fail-clear-cache")!.addEventListener("click", async () => {
        if ("caches" in window) {
          const keys = await caches.keys();
          await Promise.all(keys.map((key) => caches.delete(key)));
        }
        window.location.reload();
      });
    }

    this.stop();
  }

  #clearLoader() {
    this.#loader?.remove();
    this.#loader = null;
  }

  /**
   * Opens a new channel for sending log messages.
   *
   * The channel can be used to incrementally push `rrd` chunks into the viewer.
   *
   * @param channelName used to identify the channel.
   *
   * @group Load and save data
   */
  openChannel(channelName: string = "rerun-io/web-viewer"): LogChannel {
    if (!this.#handle) {
      throw new Error(`attempted to open channel "${channelName}" in a stopped web viewer`);
    }

    const id = crypto.randomUUID();

    try {
      this.#handle.open_channel(id, channelName);
    } catch (e) {
      this.#fail("Failed to open channel", String(e));
      throw e;
    }

    const onSend = (/** @type {Uint8Array} */ data: Uint8Array) => {
      if (!this.#handle) {
        throw new Error(
          `attempted to send data through channel "${channelName}" to a stopped web viewer`,
        );
      }

      try {
        this.#handle.send_rrd_to_channel(id, data);
      } catch (e) {
        this.#fail("Failed to send data", String(e));
        throw e;
      }
    };

    const onSendTable = (/** @type {Uint8Array} */ data: Uint8Array) => {
      if (!this.#handle) {
        throw new Error(
          `attempted to send data through channel "${channelName}" to a stopped web viewer`,
        );
      }

      try {
        this.#handle.send_table_to_channel(id, data);
      } catch (e) {
        this.#fail("Failed to send table", String(e));
        throw e;
      }
    };

    const onClose = () => {
      if (!this.#handle) {
        throw new Error(
          `attempted to send data through channel "${channelName}" to a stopped web viewer`,
        );
      }

      try {
        this.#handle.close_channel(id);
      } catch (e) {
        this.#fail("Failed to close channel", String(e));
        throw e;
      }
    };

    const getState = () => this.#state;

    return new LogChannel(onSend, onSendTable, onClose, getState);
  }

  /**
   * Force a panel to a specific state.
   *
   * @param panel which panel to configure
   * @param state which state to force the panel into
   *
   * @group Control the viewer UI
   */
  overridePanelState(panel: Panel, state: PanelState | undefined | null) {
    if (!this.#handle) {
      throw new Error(`attempted to set ${panel} panel to ${state} in a stopped web viewer`);
    }

    try {
      this.#handle.override_panel_state(panel, state);
    } catch (e) {
      this.#fail("Failed to override panel state", String(e));
      throw e;
    }
  }

  /**
   * Toggle panel overrides set via `overridePanelState`.
   *
   * @param value set to a specific value. Toggles the previous value if not provided.
   *
   * @group Control the viewer UI
   */
  togglePanelOverrides(value?: boolean | null) {
    if (!this.#handle) {
      throw new Error(`attempted to toggle panel overrides in a stopped web viewer`);
    }

    try {
      this.#handle.toggle_panel_overrides(value as boolean | undefined);
    } catch (e) {
      this.#fail("Failed to toggle panel overrides", String(e));
      throw e;
    }
  }

  /**
   * Get the active recording id.
   *
   * @deprecated Use the `activeStoreId` of {@link WebViewer.getState} instead.
   */
  "get_active_recording_id"(): string | null {
    if (!this.#handle) {
      throw new Error(`attempted to get active recording id in a stopped web viewer`);
    }

    const storeId = this.#viewerState()?.activeStoreId;
    return storeId === undefined ? null : parseStoreId(storeId).recordingId;
  }

  /**
   * Set the active recording id.
   *
   * This is the same as clicking on the recording in the Viewer's left panel.
   *
   * @deprecated Use {@link WebViewer.setLocation} with the recording's `location` from {@link WebViewer.getState} instead.
   */
  "set_active_recording_id"(value: string) {
    if (!this.#handle) {
      throw new Error(`attempted to set active recording id to ${value} in a stopped web viewer`);
    }

    const recording = this.#recording(value);
    if (recording) {
      this.#logFailure("setLocation", this.setLocation(recording.location));
    }
  }

  /**
   * Get the play state.
   *
   * This always returns `false` if the recording can't be found.
   *
   * @deprecated Use the recording's `playState` from {@link WebViewer.getState} instead.
   */
  "get_playing"(recordingId: string): boolean {
    if (!this.#handle) {
      throw new Error(`attempted to get play state in a stopped web viewer`);
    }

    return this.#recording(recordingId)?.playState === "playing";
  }

  /**
   * Set the play state.
   *
   * This does nothing if the recording can't be found.
   *
   * @deprecated Use {@link WebViewer.setTime} with `playState` instead.
   */
  "set_playing"(recordingId: string, value: boolean) {
    if (!this.#handle) {
      throw new Error(
        `attempted to set play state to ${value ? "playing" : "paused"} in a stopped web viewer`,
      );
    }

    const recording = this.#recording(recordingId);
    if (recording) {
      this.#logFailure(
        "setTime",
        this.setTime({ recording: recording.storeId, playState: value ? "playing" : "paused" }),
      );
    }
  }

  /**
   * Get the current time.
   *
   * The interpretation of time depends on what kind of timeline it is:
   *
   * - For time timelines, this is the time in nanoseconds.
   * - For sequence timelines, this is the sequence number.
   *
   * This always returns `0` if the recording or timeline can't be found.
   * The time is a whole number.
   *
   * @deprecated Use the timeline's `currentTime` from {@link WebViewer.getState} instead.
   */
  "get_current_time"(recordingId: string, timeline: string): number {
    if (!this.#handle) {
      throw new Error(`attempted to get current time in a stopped web viewer`);
    }

    return Number(this.#timeline(recordingId, timeline)?.currentTime ?? 0);
  }

  /**
   * Set the current time.
   *
   * Equivalent to clicking on the timeline in the time panel at the specified `time`.
   * The interpretation of `time` depends on what kind of timeline it is:
   *
   * - For time timelines, this is the time in nanoseconds.
   * - For sequence timelines, this is the sequence number.
   *
   * This does nothing if the recording or timeline can't be found.
   * A fractional time is rounded down.
   *
   * @deprecated Use {@link WebViewer.setTime} instead.
   */
  "set_current_time"(recordingId: string, timeline: string, time: number) {
    if (!this.#handle) {
      throw new Error(`attempted to set current time to ${time} in a stopped web viewer`);
    }

    const recording = this.#recording(recordingId);
    if (recording && Number.isFinite(time)) {
      const value = BigInt(Math.floor(time));
      const timeType = recording.timelines.find((t) => t.name === timeline)?.timeType;
      const at: TimeValue =
        timeType === "timestamp"
          ? { timestampNanos: value }
          : timeType === "duration"
            ? { durationNanos: value }
            : { sequence: value };
      this.#logFailure("setTime", this.setTime({ recording: recording.storeId, timeline, ...at }));
    }
  }

  /**
   * Get the active timeline.
   *
   * This always returns `null` if the recording can't be found.
   *
   * @deprecated Use the recording's `currentTime.timeline` from {@link WebViewer.getState} instead.
   */
  "get_active_timeline"(recordingId: string): string | null {
    if (!this.#handle) {
      throw new Error(`attempted to get active timeline in a stopped web viewer`);
    }

    return this.#recording(recordingId)?.currentTime?.timeline ?? null;
  }

  /**
   * Set the active timeline.
   *
   * This does nothing if the recording or timeline can't be found.
   *
   * @deprecated Use {@link WebViewer.setTime} with `timeline` instead.
   */
  "set_active_timeline"(recordingId: string, timeline: string) {
    if (!this.#handle) {
      throw new Error(`attempted to set active timeline to ${timeline} in a stopped web viewer`);
    }

    const recording = this.#recording(recordingId);
    if (recording) {
      this.#logFailure("setTime", this.setTime({ recording: recording.storeId, timeline }));
    }
  }

  /**
   * Get the time range for a timeline.
   *
   * This always returns `null` if the recording or timeline can't be found.
   *
   * @deprecated Use the timeline's `timeRange` from {@link WebViewer.getState} instead.
   */
  "get_time_range"(recordingId: string, timeline: string): { min: number; max: number } | null {
    if (!this.#handle) {
      throw new Error(`attempted to get time range in a stopped web viewer`);
    }

    const range = this.#timeline(recordingId, timeline)?.timeRange;
    return range ? { min: Number(range.start), max: Number(range.end) } : null;
  }

  /**
   * The viewer state, read right away, for the deprecated synchronous getters.
   *
   * Read at most once per task, since getters are called in bursts and a read is not cheap.
   * `null` while the viewer is busy painting a frame, when the old getters found nothing either.
   */
  #viewerState(): ViewerState | null {
    if (!this.#handle) {
      throw new Error(`attempted to get the viewer state of a stopped web viewer`);
    }
    if (this.#cachedViewerState === null) {
      try {
        this.#cachedViewerState = viewerStateOf(
          fromBinary(GetStateResponseSchema, this.#handle.viewer_state()),
        );
      } catch {
        return null;
      }
      queueMicrotask(() => {
        this.#cachedViewerState = null;
      });
    }
    return this.#cachedViewerState;
  }

  /** The open recording with this recording id, if any. */
  #recording(recordingId: string): ViewerRecording | undefined {
    return this.#viewerState()?.recordings.find(
      (recording) => parseStoreId(recording.storeId).recordingId === recordingId,
    );
  }

  /** The timeline of the open recording with this recording id, if any. */
  #timeline(recordingId: string, timeline: string): ViewerTimeline | undefined {
    return this.#recording(recordingId)?.timelines.find((candidate) => candidate.name === timeline);
  }

  /** Run what a deprecated setter started, which has no way to report a failure, and log one instead. */
  #logFailure(method: string, call: Promise<void>) {
    call.catch((err) => {
      console.warn(`WebViewer.${method} failed:`, err);
    });
  }

  /**
   * Toggle fullscreen mode.
   *
   * This does nothing if `allowFullscreen` was not set to `true` when starting the viewer.
   *
   * Fullscreen mode works by updating the underlying `<canvas>` element's `style`:
   * - `position` to `fixed`
   * - width/height/top/left to cover the entire viewport
   *
   * When fullscreen mode is toggled off, the style is restored to its previous values.
   *
   * When fullscreen mode is toggled on, any other instance of the viewer on the page
   * which is already in fullscreen mode is toggled off. This means that it doesn't
   * have to be tracked manually.
   *
   * This functionality can also be directly accessed in the viewer:
   * - The maximize/minimize top panel button
   * - The `Toggle fullscreen` UI command (accessible via the command palette, CTRL+P)
   *
   * @group Control the viewer UI
   */
  toggleFullscreen() {
    if (!this.#allowFullscreen) return;

    if (!this.#handle || !this.#canvas) {
      throw new Error(`attempted to toggle fullscreen mode in a stopped web viewer`);
    }

    if (this.#fullscreen) {
      this.#minimize();
    } else {
      this.#maximize();
    }
  }

  /** @group Embed the viewer */
  setCredentials(accessToken: string, email: string) {
    if (!this.#handle) {
      throw new Error(`attempted to set credentials in a stopped web viewer`);
    }
    this.#handle.set_credentials(accessToken, email);
  }

  #minimize = () => {};

  #maximize = () => {
    minimizeCurrentFullscreenViewer?.();

    const canvas = this.#canvas!;
    const rect = canvas.getBoundingClientRect();

    const syncStyleToRect = () => {
      canvas.style.left = rect.left + "px";
      canvas.style.top = rect.top + "px";
      canvas.style.width = rect.width + "px";
      canvas.style.height = rect.height + "px";
    };
    const undoStyle = () => canvas.removeAttribute("style");
    const transition = (callback: () => void) =>
      setTimeout(() => requestAnimationFrame(callback), transitionDelayMs);

    canvas.classList.add(classes.fullscreenBase, classes.fullscreenRect);
    syncStyleToRect();
    requestAnimationFrame(() => {
      if (!this.#fullscreen) return;
      canvas.classList.add(classes.transition);
      transition(() => {
        if (!this.#fullscreen) return;
        undoStyle();

        document.body.classList.add(classes.hideScrollbars);
        document.documentElement.classList.add(classes.hideScrollbars);
        this.#dispatchEvent("fullscreen", true);
      });
    });

    this.#minimize = () => {
      document.body.classList.remove(classes.hideScrollbars);
      document.documentElement.classList.remove(classes.hideScrollbars);

      syncStyleToRect();
      canvas.classList.remove(classes.fullscreenRect);
      transition(() => {
        if (this.#fullscreen) return;

        undoStyle();
        canvas.classList.remove(classes.fullscreenBase, classes.transition);
      });

      minimizeCurrentFullscreenViewer = null;
      this.#fullscreen = false;
      this.#dispatchEvent("fullscreen", false);
    };

    minimizeCurrentFullscreenViewer = () => this.#minimize();
    this.#fullscreen = true;
  };

  /** @deprecated Since 0.43.0. Use {@link WebViewer.saveRecording} instead. */
  "save_recording"() {
    return this.saveRecording();
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.saveBlueprint} instead. */
  "save_blueprint"() {
    return this.saveBlueprint();
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.openChannel} instead. */
  "open_channel"(channelName: string = "rerun-io/web-viewer") {
    return this.openChannel(channelName);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.overridePanelState} instead. */
  "override_panel_state"(panel: Panel, state: PanelState | undefined | null) {
    return this.overridePanelState(panel, state);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.togglePanelOverrides} instead. */
  "toggle_panel_overrides"(value?: boolean | null) {
    return this.togglePanelOverrides(value);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getState} instead. */
  "get_state"() {
    return this.getState();
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.setTime} instead. */
  "set_time"(options: SetTimeOptions) {
    return this.setTime(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getLocation} instead. */
  "get_location"() {
    return this.getLocation();
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.setLocation} instead. */
  "set_location"(location: string) {
    return this.setLocation(location);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getLogs} instead. */
  "get_logs"(afterSequence?: number | bigint | string) {
    return this.getLogs(afterSequence);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getRecordingSchema} instead. */
  "get_recording_schema"(options: RecordingSchemaOptions = {}) {
    return this.getRecordingSchema(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getDatasetSchema} instead. */
  "get_dataset_schema"(options: DatasetSchemaOptions = {}) {
    return this.getDatasetSchema(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getDatasetAssetsSchema} instead. */
  "get_dataset_assets_schema"(options: DatasetSchemaOptions = {}) {
    return this.getDatasetAssetsSchema(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getTableSchema} instead. */
  "get_table_schema"(tableUrl?: string) {
    return this.getTableSchema(tableUrl);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getBlueprint} instead. */
  "get_blueprint"(target?: BlueprintTarget) {
    return this.getBlueprint(target);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.setBlueprint} instead. */
  "set_blueprint"(blueprint: BlueprintJson, target: BlueprintTarget) {
    return this.setBlueprint(blueprint, target);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.getTransformGraph} instead. */
  "get_transform_graph"(options: TransformGraphOptions = {}) {
    return this.getTransformGraph(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.takeScreenshot} instead. */
  "take_screenshot"(options: ScreenshotOptions = {}) {
    return this.takeScreenshot(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.highlightRect} instead. */
  "highlight_rect"(rect: ScreenRect | null, label?: string) {
    return this.highlightRect(rect, label);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.listCommands} instead. */
  "list_commands"(options: ListCommandsOptions = {}) {
    return this.listCommands(options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.runCommand} instead. */
  "run_command"(id: string, options: RunCommandOptions = {}) {
    return this.runCommand(id, options);
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.toggleFullscreen} instead. */
  "toggle_fullscreen"() {
    return this.toggleFullscreen();
  }

  /** @deprecated Since 0.43.0. Use {@link WebViewer.setCredentials} instead. */
  "set_credentials"(accessToken: string, email: string) {
    return this.setCredentials(accessToken, email);
  }
}

/** @category Data sources and store IDs */
export class LogChannel {
  #onSend;
  #onSendTable;
  #onClose;
  #getState;
  #closed = false;

  /**
   * @param onSend
   * @param onClose
   * @param getState
   */
  constructor(
    onSend: (data: Uint8Array) => void,
    onSendTable: (data: Uint8Array) => void,
    onClose: () => void,
    getState: () => "ready" | "starting" | "stopped",
  ) {
    this.#onSend = onSend;
    this.#onSendTable = onSendTable;
    this.#onClose = onClose;
    this.#getState = getState;
  }

  get ready() {
    return !this.#closed && this.#getState() === "ready";
  }

  /**
   * Send an `rrd` containing log messages to the viewer.
   *
   * Does nothing if `!this.ready`.
   *
   * @param rrdBytes Is an rrd file stored in a byte array, received via some other side channel.
   */
  sendRrd(rrdBytes: Uint8Array) {
    if (!this.ready) return;
    this.#onSend(rrdBytes);
  }

  sendTable(tableBytes: Uint8Array) {
    if (!this.ready) return;
    this.#onSendTable(tableBytes);
  }

  /**
   * Close the channel.
   *
   * Does nothing if `!this.ready`.
   */
  close() {
    if (!this.ready) return;
    this.#onClose();
    this.#closed = true;
  }

  /** @deprecated Since 0.43.0. Use {@link LogChannel.sendRrd} instead. */
  "send_rrd"(rrdBytes: Uint8Array) {
    return this.sendRrd(rrdBytes);
  }

  /** @deprecated Since 0.43.0. Use {@link LogChannel.sendTable} instead. */
  "send_table"(tableBytes: Uint8Array) {
    return this.sendTable(tableBytes);
  }
}

const classes = {
  hideScrollbars: "rerun-viewer-hide-scrollbars",
  fullscreenBase: "rerun-viewer-fullscreen-base",
  fullscreenRect: "rerun-viewer-fullscreen-rect",
  transition: "rerun-viewer-transition",
};

const transitionDelayMs = 100;

const css = `
  html.${classes.hideScrollbars},
  body.${classes.hideScrollbars} {
    scrollbar-gutter: auto !important;
    overflow: hidden !important;
  }

  .${classes.fullscreenBase} {
    position: fixed;
    z-index: 99999;
  }

  .${classes.transition} {
    transition: all ${transitionDelayMs / 1000}s linear;
  }

  .${classes.fullscreenRect} {
    left: 0;
    top: 0;
    width: 100%;
    height: 100%;
  }
`;

function injectStyle() {
  const ID = "__rerun_viewer_style";

  if (document.getElementById(ID)) {
    // already injected
    return;
  }

  const style = document.createElement("style");
  style.id = ID;
  style.appendChild(document.createTextNode(css));
  document.head.appendChild(style);
}

function setupGlobalEventListeners() {
  window.addEventListener("keyup", (e) => {
    if (e.code === "Escape") {
      minimizeCurrentFullscreenViewer?.();
    }
  });
}
