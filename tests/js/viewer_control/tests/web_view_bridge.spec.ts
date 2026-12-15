import { expect, test, viewerButton } from "./fixtures";

test("trusted blueprint HTML can read its hosting viewer's state", async ({ viewer: page }) => {
  const viewer = await page.evaluateHandle(() => window.viewer);
  const viewId = "67e55044-10b1-426f-9247-bb680e5fe0c8";
  const containerId = "25a4a493-3bfc-4dcf-a580-50f0d7b39377";
  const html = `<output></output><script type="module">
    const client = await WebViewerClient.connect();
    const state = await client.getState();
    document.querySelector("output").textContent = client.view.viewId + " " + state.activeStoreId;
  </script>`;
  const recording = await viewer.evaluate(
    async (host, { viewId, containerId, html }) => {
      const view = `/view/${viewId}`;
      await host.setBlueprint(
        {
          "/viewport": { ViewportBlueprint: { root_container: containerId } },
          [`/container/${containerId}`]: {
            ContainerBlueprint: { container_kind: "Tabs", contents: [view] },
          },
          [view]: { ViewBlueprint: { class_identifier: "Web", space_origin: "/" } },
          [`${view}/WebViewContent`]: { WebViewContent: { html } },
        },
        { kind: "recording" },
      );
      return (await host.getState()).activeStoreId;
    },
    { viewId, containerId, html },
  );

  expect(recording).toBeTruthy();
  const trust = await viewerButton(viewer, "Trust this blueprint");
  const frame = page.locator("iframe[srcdoc]");
  await expect(frame).toHaveCount(0);
  await trust.click();
  await expect(frame.contentFrame().locator("output")).toHaveText(`${viewId} ${recording}`);
});
