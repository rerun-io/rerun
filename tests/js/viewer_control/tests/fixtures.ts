import { expect, test as base, type JSHandle, type Page } from "@playwright/test";
import type { WebViewer } from "@rerun-io/web-viewer";

/** A page whose `window.viewer` has loaded `example.rrd`, and that fails the test on a page error. */
export const test = base.extend<{ viewer: Page }>({
  viewer: async ({ page }, use) => {
    const errors: string[] = [];
    page.on("pageerror", (err) => errors.push(err.message));

    // Forward the browser's warnings and errors, so that a failure on CI shows why.
    // Not everything: the viewer logs a lot at debug level.
    page.on("console", (msg) => {
      if (msg.type() === "warning" || msg.type() === "error") {
        console.log(`[browser ${msg.type()}] ${msg.text()}`);
      }
    });

    await page.goto("/");
    // Loading the Wasm and the recording takes a while on a software rasterizer.
    // Wait for the whole recording and the views of its default blueprint, not just its first chunk.
    await expect
      .poll(
        () =>
          page.evaluate(async () => {
            if (!window.viewer?.ready) {
              return false;
            }
            const state = await window.viewer.getState();
            return (
              state.activeStoreId !== undefined &&
              0 < (state.recordings[0]?.timelines.length ?? 0) &&
              state.loading.length === 0 &&
              0 < state.views.length
            );
          }),
        { timeout: 120_000 },
      )
      .toBe(true);

    await use(page);

    expect(errors).toEqual([]);
  },
});

export { expect };

export async function viewerButton(viewer: JSHandle<WebViewer>, label: string) {
  const canvas = await viewer.evaluateHandle((viewer) => {
    if (!viewer.canvas) {
      throw new Error("The viewer has no canvas");
    }
    return viewer.canvas;
  });
  const frame = await canvas.ownerFrame();
  if (!frame) {
    throw new Error("The viewer canvas is detached");
  }
  const center = await frame.waitForFunction(
    async ({ viewer, label, moduleUrl }) => {
      const { buttonCenter }: typeof import("./inspection") = await import(moduleUrl);
      return buttonCenter(viewer, label);
    },
    { viewer, label, moduleUrl: "/tests/inspection.ts" },
  );
  const position = await center.jsonValue();
  return { click: () => canvas.click({ position }) };
}

/**
 * The `code` of the `ViewerControlError` that `call` rejects with, or `"resolved"` if it doesn't reject.
 *
 * Fails if `call` rejects with anything else.
 */
export async function errorCode(page: Page, call: string): Promise<string> {
  return page.evaluate(async (call) => {
    const run = new Function("viewer", "rerun", `return (async () => (${call}))();`);
    try {
      await run(window.viewer, window.rerun);
      return "resolved";
    } catch (err) {
      if (err instanceof window.rerun.ViewerControlError && err.name === "ViewerControlError") {
        return err.code;
      }
      return `not a ViewerControlError: ${err}`;
    }
  }, call);
}
