// Driving statistics for the nuScenes example recording.
//
// The viewer injects `WebViewerClient` into blueprint HTML before page scripts run:
// https://ref.rerun.io/docs/js/main/web-viewer/classes/WebViewerClient.html
// All data comes from `client.view.latestAt(…)` at the time cursor:
// https://ref.rerun.io/docs/js/main/web-viewer/classes/ViewContext.html#latestat

const EGO = "/world/ego_vehicle";
const ANNOTATIONS = "/world/anns";
const LOAD_RETRY_MS = 100;
const COMPASS = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];

const byId = (id) => document.getElementById(id);
const lane = byId("lane");
const RADIUS_M = lane.height.baseVal.value;
const LANE_HALF_WIDTH_M = lane.width.baseVal.value / 2;
const radar = byId("objects");
const statusElement = byId("status");
const cards = createCards();

// Selected box indices as strings to match SVG data-instance values. "*" selects the whole entity.
const selected = new Set();
let client;
let retry;
let refreshing = false;
let pending = false;

async function main() {
  client = await WebViewerClient.connect();

  client.on("selection_change", updateSelection);
  updateSelection(await client.getSelection());

  client.on("time_update", refresh);
  client.on("timeline_change", refresh);

  // Playback can replace the box between pointerdown and click.
  radar.addEventListener("pointerdown", selectObject);

  await refresh();
}

async function refresh() {
  // One more read at the cursor covers all events during a refresh.
  if (refreshing) {
    pending = true;
    return;
  }
  refreshing = true;
  do {
    pending = false;
    clearTimeout(retry);
    try {
      await update();
    } catch (err) {
      showMessage(`Error: ${err.message}`);
    }
  } while (pending);
  refreshing = false;
}

async function update() {
  const view = client.view;
  // Without an explicit time or timeline, latestAt reads each component
  // at or before the cursor on the active timeline.
  const [ego, boxes] = await Promise.all([
    view.latestAt(EGO, [
      "Transform3D:translation",
      "Transform3D:quaternion",
      "GeoPoints:positions",
    ]),
    view.latestAt(ANNOTATIONS, [
      "AnnotationContext:context",
      "Boxes3D:centers",
      "Boxes3D:half_sizes",
      "Boxes3D:quaternions",
      "Boxes3D:class_ids",
    ]),
  ]);
  if (ego.awaitingData || boxes.awaitingData) {
    showMessage("Loading the recording…");
    // Loading can finish without a cursor event.
    retry = setTimeout(refresh, LOAD_RETRY_MS);
    return;
  }

  // Component values are arrays of instances. The ego vehicle has one pose,
  // while Boxes3D has one center per box.
  const [position] = ego.components["Transform3D:translation"] ?? [];
  const [rotation] = ego.components["Transform3D:quaternion"] ?? [];
  const [latLon] = ego.components["GeoPoints:positions"] ?? [];
  if (!position || !rotation) {
    showMessage("No vehicle pose at the cursor.");
    return;
  }

  const {
    "AnnotationContext:context": contexts,
    "Boxes3D:centers": centers,
    "Boxes3D:half_sizes": sizes,
    "Boxes3D:quaternions": rotations,
    "Boxes3D:class_ids": classIds,
  } = boxes.components;
  const labels = new Map();
  for (const entry of contexts?.[0] ?? []) {
    labels.set(entry.class_id, entry.class_description.info.label);
  }

  // Ego coordinates: `forward` along the vehicle, `left` to its left.
  const heading = yaw(rotation);
  const objects = (centers ?? [])
    .map(([x, y], i) => {
      const label = labels.get(classIds?.[i]) ?? "unknown";
      // `vehicle.bus.rigid` has the category `vehicle` and the name `bus`.
      const [category, name = category] = label.split(".");
      const dx = x - position[0];
      const dy = y - position[1];
      return {
        // Viewer selections use the box index before distance filtering and sorting.
        instance: i,
        category,
        name,
        halfSize: sizes?.[i] ?? [0.5, 0.5],
        distance: Math.hypot(dx, dy),
        forward: dx * Math.cos(heading) + dy * Math.sin(heading),
        left: -dx * Math.sin(heading) + dy * Math.cos(heading),
        angle: yaw(rotations?.[i] ?? [0, 0, 0, 1]) - heading,
      };
    })
    .filter((object) => object.distance <= RADIUS_M)
    .sort((a, b) => a.distance - b.distance);

  const closest = cards.map(({ matches }) => objects.find(matches));
  drawHeading(heading, latLon);
  closest.forEach(drawClosest);
  drawRadar(objects, closest);
  drawLegend(objects);
  document.body.classList.remove("empty");

  // Event times are numbers. The query preserves nanoseconds as a bigint.
  const { time, timeline, timeType } = ego.time ?? {};
  if (time === undefined) {
    statusElement.textContent = "Latest data";
  } else if (timeType === "timestamp") {
    const clock = new Date(Number(time / 1_000_000n)).toISOString().slice(11, 23);
    statusElement.textContent = `${clock} UTC`;
  } else {
    statusElement.textContent = `${timeline}: ${time}`;
  }
}

// nuScenes poses are in a z-up world frame with x east and y north,
// and the ego vehicle's x axis points forward.
function yaw([x, y, z, w]) {
  return Math.atan2(2 * (w * z + x * y), 1 - 2 * (y * y + z * z));
}

function updateSelection({ items }) {
  selected.clear();
  for (const item of items) {
    if (item.type === "entity" && item.entityPath === ANNOTATIONS) {
      // Events use instanceId, getSelection uses instance, and neither is set for the whole entity.
      selected.add(String(item.instanceId ?? item.instance ?? "*"));
    }
  }
  highlightSelection();
}

function highlightSelection() {
  for (const box of radar.children) {
    box.classList.toggle("selected", selected.has("*") || selected.has(box.dataset.instance));
  }
}

async function selectObject(event) {
  const { instance } = event.target.dataset;
  if (event.button !== 0 || instance === undefined) return;

  try {
    // TODO(RR-6726): Use client.setSelection() instead of an intra-recording link.
    await client.open(`recording:/${ANNOTATIONS}[#${instance}]`);
  } catch (err) {
    statusElement.textContent = err.message;
  }
}

function showMessage(message) {
  document.body.classList.add("empty");
  statusElement.textContent = message;
}

function createCards() {
  return Object.entries({
    "Ahead in lane": (o) => o.forward > 0 && Math.abs(o.left) < LANE_HALF_WIDTH_M,
    Pedestrian: (o) => o.category === "human",
    Vehicle: (o) => o.category === "vehicle",
  }).map(([title, matches]) => {
    const card = document.createElement("div");
    card.className = "card";
    card.innerHTML = `<h2>${title}</h2><div class="distance"></div><div class="name"></div>`;
    byId("closest").append(card);
    return {
      matches,
      distance: card.querySelector(".distance"),
      name: card.querySelector(".name"),
    };
  });
}

function drawHeading(heading, latLon) {
  // A compass bearing turns clockwise from north, a yaw counterclockwise from east.
  const bearing = Math.round(450 - (heading * 180) / Math.PI) % 360;
  byId("needle").setAttribute("transform", `rotate(${bearing})`);
  byId("bearing").textContent = `${bearing}° ${COMPASS[Math.round(bearing / 45) % 8]}`;
  byId("position").textContent = latLon ? `${latLon[0].toFixed(5)}, ${latLon[1].toFixed(5)}` : "";
}

function drawClosest(object, index) {
  const { distance, name } = cards[index];
  distance.textContent = object ? `${object.distance.toFixed(1)} m` : "none";
  name.textContent = object ? object.name.replaceAll("_", " ") : "";
  name.style.setProperty("--color", object ? `var(--${object.category})` : "transparent");
}

function appendSvg(parent, tag, attributes) {
  const element = document.createElementNS(parent.namespaceURI, tag);
  for (const [name, value] of Object.entries(attributes)) {
    element.setAttribute(name, value);
  }
  parent.append(element);
}

function drawRadar(objects, marked) {
  radar.replaceChildren();

  // On the radar, forward points up and left points left.
  for (const object of objects) {
    const [length, width] = object.halfSize;
    // The box's x axis points along `angle` from forward; SVG angles turn clockwise from +x.
    const degrees = -90 - (object.angle * 180) / Math.PI;
    appendSvg(radar, "rect", {
      "data-instance": object.instance,
      x: -length,
      y: -width,
      width: 2 * length,
      height: 2 * width,
      rx: 0.3,
      fill: `var(--${object.category})`,
      opacity: object.category === "movable_object" ? 0.5 : 0.9,
      transform: `translate(${-object.left} ${-object.forward}) rotate(${degrees})`,
    });
  }
  highlightSelection();

  // Rings mark the objects in the distance cards.
  const rings = byId("rings");
  rings.replaceChildren();
  for (const { left, forward } of new Set(marked.filter(Boolean))) {
    appendSvg(rings, "circle", { cx: -left, cy: -forward, r: 2.2 });
  }
}

function drawLegend(objects) {
  const groups = Object.values(Object.groupBy(objects, (o) => o.name));
  const legend = byId("legend");
  legend.replaceChildren();
  for (const group of groups.sort((a, b) => b.length - a.length)) {
    const { name, category } = group[0];
    const chip = document.createElement("span");
    chip.className = "chip";
    chip.textContent = `${group.length} ${name.replaceAll("_", " ")}`;
    chip.style.setProperty("--color", `var(--${category})`);
    legend.append(chip);
  }
}

try {
  await main();
} catch (err) {
  showMessage(`Failed to start Drive stats: ${err.message}`);
}
