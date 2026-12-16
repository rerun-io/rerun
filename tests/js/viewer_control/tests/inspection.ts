/**
 * Playwright cannot locate individual egui widgets in the DOM because they share a canvas.
 * The `viewerButton` helper reads their bounds from the viewer's AccessKit tree instead.
 * Playwright still sends the click through the browser.
 */
import { decode, encode } from "@msgpack/msgpack";
import type { WebViewer } from "@rerun-io/web-viewer";

/**
 * The part of `egui_inspection::protocol::Response::Tree` used for hit testing.
 * MessagePack encodes these Rust structs as arrays. Keep the tuple positions in sync
 * with `accesskit::TreeUpdate` and `accesskit::Node`, including fields we skip.
 * Each `GetTree` returns a full snapshot, or `null` for the update before the first tree.
 */
interface TreeResponse {
  Tree: [step: number, pixelsPerPoint: number, accesskit: [nodes: NodeEntry[]] | null];
}

type NodeEntry = [
  id: number,
  node: [
    role: string,
    actions: number,
    childActions: number,
    flags: number,
    properties: Properties,
  ],
];

interface Properties {
  label?: string;
  bounds?: [left: number, top: number, right: number, bottom: number];
}

/**
 * Center of the button with this exact label, in CSS pixels from the canvas's top left.
 * Returns `undefined` until the tree contains the button and its bounds, so Playwright
 * can poll with `waitForFunction`. Throws if more than one button matches.
 */
export async function buttonCenter(viewer: WebViewer, label: string) {
  const { Tree } = decode(await viewer["_inspect"](encode("GetTree"))) as TreeResponse;
  const [, pixelsPerPoint, update] = Tree;
  if (!update) {
    return undefined;
  }

  const [nodes] = update;
  const buttons = nodes.flatMap(([, [role, , , , props]]) =>
    role === "button" && props.label === label ? [props] : [],
  );
  if (buttons.length > 1) {
    throw new Error(`Multiple viewer buttons named "${label}"`);
  }
  const bounds = buttons[0]?.bounds;
  if (!bounds) {
    return undefined;
  }

  // Both ratios use physical pixels as the numerator. Their quotient includes egui's zoom.
  const scale = pixelsPerPoint / window.devicePixelRatio;
  const [left, top, right, bottom] = bounds;
  return { x: ((left + right) / 2) * scale, y: ((top + bottom) / 2) * scale };
}
