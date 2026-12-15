// A web viewer started with the hidden `viewerControl` option, as `web_viewer/index.html` starts one
// for a link of `viewer_open_web`, subscribes to `ReverseViewerControlService` and answers it.

import http from "node:http";
import type { AddressInfo } from "node:net";
import type { Page } from "@playwright/test";

import { expect, test } from "./fixtures";

const SERVICE = "/rerun.reverse_viewer_control.v1alpha1.ReverseViewerControlService";
// In the form that `Secret` displays: a UUID as 32 lowercase hex digits.
const SECRET = "4f1c2d3e5a6b4c7d8e9f0a1b2c3d4e5f";

/** A gRPC-Web frame: a flag, the length, and the payload. The flag is `0x80` for trailers. */
function frame(payload: Uint8Array, flag = 0): Buffer {
  const header = Buffer.alloc(5);
  header.writeUInt8(flag, 0);
  header.writeUInt32BE(payload.length, 1);
  return Buffer.concat([header, payload]);
}

function trailers(status: number): Buffer {
  return frame(Buffer.from(`grpc-status:${status}\r\n`), 0x80);
}

/** The fields of a protobuf message by number: varints as numbers, length-delimited ones as bytes. */
function fields(message: Uint8Array): Map<number, (number | Uint8Array)[]> {
  const result = new Map<number, (number | Uint8Array)[]>();
  let at = 0;
  const varint = () => {
    let value = 0;
    for (let shift = 0; ; shift += 7) {
      const byte = message[at++];
      value += (byte & 0x7f) * 2 ** shift;
      if (byte < 0x80) {
        return value;
      }
    }
  };
  while (at < message.length) {
    const tag = varint();
    let value: number | Uint8Array;
    if (tag % 8 === 0) {
      value = varint();
    } else if (tag % 8 === 2) {
      const length = varint();
      value = message.subarray(at, at + length);
      at += length;
    } else {
      throw new Error(`unexpected wire type ${tag % 8}`);
    }
    result.set(tag >> 3, [...(result.get(tag >> 3) ?? []), value]);
  }
  return result;
}

/**
 * A stand-in for `rerun mcp`: serves `ReverseViewerControlService` over gRPC-Web on `127.0.0.1`,
 * sends `GetState` to each viewer that subscribes with the secret, and collects the answers.
 */
async function startController() {
  const answers: Uint8Array[] = [];
  const server = http.createServer((request, response) => {
    const headers = {
      "access-control-allow-origin": request.headers.origin ?? "*",
      "access-control-allow-headers": request.headers["access-control-request-headers"] ?? "*",
      "access-control-allow-methods": "POST",
      "access-control-allow-private-network": "true",
      "access-control-expose-headers": "grpc-status, grpc-message",
    };
    if (request.method === "OPTIONS") {
      response.writeHead(204, headers).end();
      return;
    }
    const body: Buffer[] = [];
    request.on("data", (chunk: Buffer) => body.push(chunk));
    request.on("end", () => {
      response.writeHead(200, { ...headers, "content-type": "application/grpc-web+proto" });
      if (request.headers["x-rerun-viewer-control-secret"] !== SECRET) {
        response.end(trailers(16)); // UNAUTHENTICATED
      } else if (request.url === `${SERVICE}/Subscribe`) {
        // `request_id: 1`, `viewer_control { get_state {} }`. The stream stays open.
        response.write(frame(Uint8Array.of(0x08, 0x01, 0x12, 0x02, 0x1a, 0x00)));
      } else if (request.url === `${SERVICE}/Respond`) {
        answers.push(Buffer.concat(body).subarray(5));
        response.end(Buffer.concat([frame(new Uint8Array()), trailers(0)]));
      } else {
        response.end(trailers(12)); // UNIMPLEMENTED
      }
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  return {
    endpoint: `http://127.0.0.1:${port}`,
    answers,
    close() {
      server.closeAllConnections();
      server.close();
    },
  };
}

/** Start `window.viewer` again, as `web_viewer/index.html` starts it for a link of `viewer_open_web`. */
async function startControlled(page: Page, viewerControl: { endpoint: string; secret: string }) {
  await page.evaluate(async (viewerControl) => {
    window.viewer.stop();
    const options = { hideWelcomeScreen: true, viewerControl };
    await window.viewer.start(
      null,
      document.getElementById("viewer")!,
      options as Parameters<typeof window.viewer.start>[2],
    );
  }, viewerControl);
}

test("a web viewer answers the controller that its link names", async ({ viewer }) => {
  const controller = await startController();
  try {
    await startControlled(viewer, { endpoint: controller.endpoint, secret: SECRET });
    await expect.poll(() => controller.answers.length, { timeout: 60_000 }).toBe(1);

    const answer = fields(controller.answers[0]);
    // `request_id`, and a `viewer_control` answer rather than an `error`.
    expect([...answer.keys()]).toEqual([1, 2]);
    expect(answer.get(1)).toEqual([1]);
    const [viewerControl] = answer.get(2) as Uint8Array[];
    expect([...fields(viewerControl).keys()]).toEqual([3]); // `get_state`
  } finally {
    controller.close();
  }
});

test("a web viewer refuses a controller on another machine", async ({ viewer }) => {
  const refused = viewer.waitForEvent("console", (msg) =>
    msg.text().includes("Only a controller on this machine may control this viewer"),
  );
  await startControlled(viewer, { endpoint: "http://example.com:1234", secret: SECRET });
  await refused;
});
