import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { test } from "node:test";

// Run after `npm run build:js`: this checks the bundled output, not `index.ts`.
const bundle = fs.readFileSync(new URL("./index.js", import.meta.url), "utf-8");

const relativeImports = [
  ...bundle.matchAll(/(?:\bfrom\s*|\bimport\s*\(?\s*)["'](\.\.?\/[^"']*)["']/g),
].map((match) => match[1]);

const packedFiles = new Set(
  JSON.parse(
    execFileSync("npm", ["pack", "--dry-run", "--json", "--ignore-scripts"], {
      cwd: new URL(".", import.meta.url),
      encoding: "utf-8",
    }),
  )[0].files.map((file) => file.path),
);

test("constructing a viewer in Node reports the browser requirement", async () => {
  const { WebViewer } = await import("./index.js");
  assert.throws(() => new WebViewer(), {
    name: "Error",
    message:
      "WebViewer requires a browser document and canvas. " +
      "In Node.js, use Playwright to run the viewer in a browser, or launch the native headless viewer with `rerun --headless`.",
  });
});

test("latestAt sends the requested time and preserves exact component values", async () => {
  const { ViewContext } = await import("./index.js");
  const viewId = "67e55044-10b1-426f-9247-bb680e5fe0c8";
  const instructionId = "d7e55044-10b1-426f-9247-bb680e5fe0c8";
  const view = new ViewContext(viewId, async (request) => {
    assert.equal(request.viewId, viewId);
    assert.equal(request.entityPath, "/clock");
    assert.equal(request.visualizerInstructionId.uuid, instructionId);
    assert.deepEqual(request.components, ["clock"]);
    assert.equal(request.timeline.name, "frame");
    assert.equal(request.time.time, 7n);
    return {
      time: { timeline: { name: "frame" }, timeType: 1, time: { time: 7n } },
      components: [{ component: "clock", json: "[9007199254740993]" }],
      awaitingData: true,
    };
  });
  const result = await view.latestAt("/clock", ["clock"], {
    timeline: "frame",
    sequence: 7,
    visualizerInstructionId: instructionId,
  });
  assert.deepEqual(result.time, { timeline: "frame", timeType: "sequence", time: 7n });
  assert.equal(result.time["time_type"], result.time.timeType);
  assert.deepEqual(result.components.clock, [9007199254740993n]);
  assert.equal(result.components["toString"], undefined);
  assert.equal(result.awaitingData, true);
});

test("the bundle has relative imports to check", () => {
  assert.notEqual(relativeImports.length, 0);
});

// Browsers resolve module specifiers literally, so an import that only a bundler can resolve
// breaks anyone serving the package as plain static files.
test("relative imports name a .js file that is published with the package", () => {
  for (const specifier of relativeImports) {
    assert.match(specifier, /\.js$/, `import of ${specifier} has no .js extension`);
    const path = new URL(specifier, "file:///").pathname.slice(1);
    assert.ok(packedFiles.has(path), `${path} is not in the npm package`);
  }
});

test("the wasm that re_viewer.js loads is published with the package", () => {
  assert.ok(packedFiles.has("re_viewer_bg.wasm"));
});
