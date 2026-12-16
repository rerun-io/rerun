import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInThisContext } from "node:vm";

const bundleUrl = new URL("../../crates/views/re_view_web/src/bridge_client.js", import.meta.url);
const bundle = readFileSync(bundleUrl, "utf8");
const viewId = "67e55044-10b1-426f-9247-bb680e5fe0c8";

// Run the same script the viewer injects into blueprint HTML. Each execution installs a fresh
// WebViewerClient on the supplied window, so tests don't share a cached connection.
function injectClient(window) {
  globalThis.window = window;
  runInThisContext(bundle);
  return window.WebViewerClient;
}

// The test plays the viewer: it receives the client's IPC messages and chooses when to send
// each reply back as a window event. ID 0 answers the handshake with the hosting view's ID;
// later replies echo the request ID, even on error.
function blueprintPage(postMessage, page = new EventTarget()) {
  const send = (detail) => page.dispatchEvent(new CustomEvent("rerun:reply", { detail }));
  const reply = (id, result) => send({ id, result });
  const reject = (id, error) => send({ id, error });
  page.ipc = { postMessage: (message) => postMessage(message, reply, reject) };
  return injectClient(page);
}

test("a hosted page cannot connect by posting to its parent", async () => {
  const page = new EventTarget();
  page.parent = { postMessage: () => assert.fail("unexpected parent message") };
  await assert.rejects(injectClient(page).connect(), /only in Rerun web views with an HTML source/);
});

test("connect is lazy and repeated calls share the handshake", async () => {
  const messages = [];
  const bridge = blueprintPage((message, reply) => {
    messages.push(message);
    reply(0, viewId);
  });

  assert.deepEqual(messages, []);
  const client = await bridge.connect();
  assert.equal(await bridge.connect(), client);
  assert.deepEqual(messages, ["rerun:connect"]);
});

test("a failed handshake can be retried", async () => {
  let attempts = 0;
  const bridge = blueprintPage((message, reply) => {
    assert.equal(message, "rerun:connect");
    reply(0, ++attempts === 1 ? null : viewId);
  });

  await assert.rejects(bridge.connect(), /Missing hosting view ID/);
  assert.equal((await bridge.connect()).view.viewId, viewId);
});

test("an out-of-order error rejects only the matching request", async () => {
  const requests = [];
  const bridge = blueprintPage((message, reply, reject) => {
    if (message === "rerun:connect") {
      reply(0, viewId);
      return;
    }

    const { id, request } = JSON.parse(message);
    requests.push({
      request,
      respond: (result) => reply(id, result),
      fail: (err) => reject(id, err),
    });
  });

  const client = await bridge.connect();
  const points = client.view.latestAt("/points", ["Points3D:positions"]);
  const state = client.getState();

  assert.deepEqual(
    requests.map(({ request }) => request),
    [
      { queryViewLatestAt: { viewId, entityPath: "/points", components: ["Points3D:positions"] } },
      { getState: {} },
    ],
  );
  requests[1].fail({ code: "INTERNAL", message: "Could not read viewer state" });
  await assert.rejects(state, {
    name: "ViewerControlError",
    code: "INTERNAL",
    message: "Could not read viewer state",
  });
  requests[0].respond({ "query_view_latest_at": { "awaiting_data": true } });
  assert.equal((await points).awaitingData, true);
});

test("the bridge stops forwarding events after the last listener unsubscribes", async () => {
  const page = new EventTarget();
  const sent = [];
  const bridge = blueprintPage((message, reply) => {
    sent.push(message);
    if (message === "rerun:connect") reply(0, viewId);
  }, page);
  const deliver = (detail) => page.dispatchEvent(new CustomEvent("rerun:reply", { detail }));
  const client = await bridge.connect();

  const seen = [];
  const onTime = (event) => seen.push([event.recordingId, event.recording_id, event.time]);
  const unsubscribeTime = client.on("time_update", onTime);
  const unsubscribePause = client.on("pause", () => assert.fail("unexpected pause"));
  const event = { type: "time_update", "recording_id": "rec", time: 12 };
  deliver({ event });
  unsubscribeTime();
  deliver({ event });
  assert.deepEqual(seen, [["rec", "rec", 12]]);
  assert.deepEqual(sent, ["rerun:connect", "rerun:subscribe"]);
  unsubscribePause();
  assert.equal(sent.at(-1), "rerun:unsubscribe");
});
