import * as protobuf from "@bufbuild/protobuf";
import type { ViewerEvent } from "./viewer_events.js";
import {
  ViewerControlRequestSchema,
  ViewerControlResponseSchema,
  type ViewerControlRequest,
  type ViewerControlResponse,
} from "./proto/rerun/v1alpha1/viewer_control_pb.js";
import {
  type ViewContext,
  ViewerControlError,
  type ViewerControlErrorCode,
  type ViewerControlTransport,
  ViewerControls,
  viewerEventFromJson,
} from "./viewer_controls.js";

// Give the viewer time to return its own request timeout first.
const REPLY_TIMEOUT_MS = 10_000;

/**
 * `id` is the request ID, not the view ID. The `rerun:connect` reply uses ID 0
 * and carries the hosting view's UUID in `result`. For later calls, the viewer
 * echoes the ID assigned by this client, starting at 1, even on error.
 */
type Reply =
  | { id: number; result: protobuf.JsonValue }
  | { id: number; error: { code: ViewerControlErrorCode; message: string } };

interface BlueprintWindow extends Window {
  ipc?: { postMessage(message: string): void };
}

/** Carries viewer control requests over the IPC channel injected into blueprint HTML. */
class IpcTransport implements ViewerControlTransport {
  #ipc: NonNullable<BlueprintWindow["ipc"]>;
  #pending = new Map<number, (reply: Reply) => void>();
  #nextId = 1;
  #onEvent?: (event: ViewerEvent) => void;

  constructor() {
    const { ipc } = window as BlueprintWindow;
    if (!ipc) {
      throw new Error("The viewer bridge is available only in Rerun web views with an HTML source");
    }
    this.#ipc = ipc;
  }

  /** Listen before posting the handshake; detach the listener if the handshake fails. */
  async connect(): Promise<string> {
    const onReply = (event: Event) => {
      const reply = (event as CustomEvent<Reply | { event: unknown }>).detail;
      if ("event" in reply) {
        this.#onEvent?.(viewerEventFromJson(reply.event));
      } else {
        this.#pending.get(reply.id)?.(reply);
      }
    };
    window.addEventListener("rerun:reply", onReply);
    try {
      const viewId = await this.#sendAndWaitForReply(0, "rerun:connect");
      if (typeof viewId !== "string") {
        throw new Error("Missing hosting view ID");
      }
      return viewId;
    } catch (err) {
      window.removeEventListener("rerun:reply", onReply);
      throw err;
    }
  }

  subscribe(callback: (event: ViewerEvent) => void): () => void {
    this.#onEvent = callback;
    this.#ipc.postMessage("rerun:subscribe");
    return () => {
      this.#onEvent = undefined;
      this.#ipc.postMessage("rerun:unsubscribe");
    };
  }

  async call(request: ViewerControlRequest): Promise<ViewerControlResponse> {
    const requestJson = protobuf.toJson(ViewerControlRequestSchema, request);
    const id = this.#nextId++;
    const value = await this.#sendAndWaitForReply(id, JSON.stringify({ id, request: requestJson }));
    return protobuf.fromJson(ViewerControlResponseSchema, value);
  }

  async #sendAndWaitForReply(id: number, message: string): Promise<protobuf.JsonValue> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const reply = await new Promise<Reply>((resolve, reject) => {
        // A reply can arrive before postMessage returns.
        this.#pending.set(id, resolve);
        timer = setTimeout(
          () => reject(new ViewerControlError("INTERNAL", "The viewer did not answer")),
          REPLY_TIMEOUT_MS,
        );
        this.#ipc.postMessage(message);
      });
      if ("error" in reply) {
        throw new ViewerControlError(reply.error.code, reply.error.message);
      }
      return reply.result;
    } finally {
      clearTimeout(timer);
      this.#pending.delete(id);
    }
  }
}

/**
 * Connect blueprint HTML to its hosting Rerun viewer.
 *
 * In blueprint HTML, the viewer provides `window.WebViewerClient` and `window.ipc` before page scripts run.
 * Call `WebViewerClient.connect()` directly; no import or IPC setup is needed.
 * Pages loaded from a URL do not support this connection.
 *
 * You can subscribe to any {@link ViewerEvent}, but not to the {@link LocalEvents} emitted by {@link WebViewer}.
 *
 * The viewer closes the page when its view is hidden for a full frame, such as when you switch tabs.
 * When the view becomes visible again, the viewer loads the page from scratch.
 *
 * @category Viewer state and diagnostics
 */
export class WebViewerClient extends ViewerControls {
  static #connection?: Promise<WebViewerClient>;
  readonly view: ViewContext;

  /** Connect to the viewer. Repeated calls share the page's connection. */
  static connect(): Promise<WebViewerClient> {
    return (this.#connection ??= this.#open().catch((err) => {
      this.#connection = undefined;
      throw err;
    }));
  }

  static async #open(): Promise<WebViewerClient> {
    const transport = new IpcTransport();
    const viewId = await transport.connect();
    return new WebViewerClient(viewId, transport);
  }

  private constructor(viewId: string, transport: IpcTransport) {
    super(transport);
    this.view = this.viewContext(viewId);
  }
}
