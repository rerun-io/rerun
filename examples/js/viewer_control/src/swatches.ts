import type { WebViewer } from "@rerun-io/web-viewer";

const ENTITY = "/lidar/points";

/**
 * Builds legend rows from the first color of `/lidar/points` at the time cursor.
 * Each view gets one row per active `Points3D` instruction so its color overrides are visible.
 * If the blueprint omits the entity's instruction IDs, the query uses the view without an instruction.
 */
export async function readSwatches(viewer: WebViewer): Promise<HTMLElement[]> {
  const { views } = await viewer.getState();
  if (!views.length) return [];
  const { blueprint } = await viewer.getBlueprint();
  const rows: HTMLElement[] = [];

  for (const { viewId, name } of views) {
    const path = `/view/${viewId}/ViewContents/overrides${ENTITY}/visualizers`;
    const ids = blueprint[path]?.ActiveVisualizers?.instruction_ids;
    // With one instruction, `instruction_ids` is a UUID string; with several, it's an array of UUID strings.
    const instructions = Array.isArray(ids) ? ids : [ids];
    const view = viewer.viewContext(viewId);

    for (const id of instructions) {
      if (id !== undefined) {
        if (typeof id !== "string") continue;
        const instruction = blueprint[`${path}/${id}`]?.VisualizerInstruction;
        if (instruction?.visualizer_type !== "Points3D") continue;
      }

      const { components, awaitingData } = await view.latestAt(ENTITY, ["Points3D:colors"], {
        visualizerInstructionId: id,
      });
      const color = components["Points3D:colors"]?.[0];

      const row = document.createElement("span");
      const chip = document.createElement("i");
      if (typeof color === "string") chip.style.backgroundColor = color;
      const label = typeof color === "string" ? color : "no color";
      row.append(chip, `${name}: ${label}${awaitingData ? " (loading)" : ""}`);
      rows.push(row);
    }
  }
  return rows;
}
