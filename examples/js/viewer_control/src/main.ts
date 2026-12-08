import {
  WebViewer,
  type SetTimeOptions,
  type ViewerRecording,
  type ViewerTimeline,
} from "@rerun-io/web-viewer";

import { readSwatches } from "./swatches";

const DEFAULT_RRD_URL = "https://app.rerun.io/version/0.39.0/examples/dna.rrd";

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

const playButton = $<HTMLButtonElement>("play");
const timelineLabel = $("timeline");
const timeSlider = $<HTMLInputElement>("time");
const timeLabel = $("time-label");
const log = $("log");
const screenshotButton = $<HTMLButtonElement>("screenshot");
const screenshotLink = $<HTMLAnchorElement>("screenshot-link");
const screenshotImage = $<HTMLImageElement>("screenshot-image");

// Resolve relative URLs, which the viewer doesn't accept.
const params = new URLSearchParams(location.search);
const showSwatches = params.has("view_queries");
const rrdUrl = new URL(
  showSwatches ? "./view_queries.rrd" : (params.get("url") ?? DEFAULT_RRD_URL),
  location.href,
).href;

const viewer = new WebViewer();
await viewer.start(rrdUrl, $("viewer"), {
  width: "100%",
  height: "100%",
  hideWelcomeScreen: true,
});

if (showSwatches) {
  const legend = $("legend");
  $("swatches-panel").hidden = false;
  const refreshLegend = async () => {
    try {
      if (document.hidden) return;
      const rows = await readSwatches(viewer);
      legend.replaceChildren(...rows);
      if (!rows.length) legend.textContent = "Waiting for views…";
    } catch (err) {
      legend.textContent = String(err);
    } finally {
      // Wait for the previous read before polling again, even when playback is paused.
      window.setTimeout(refreshLegend, 500);
    }
  };
  void refreshLegend();
}

function logEvent(text: string) {
  log.textContent += `${text}\n`;
  log.scrollTop = log.scrollHeight;
}

function logError(err: unknown) {
  logEvent(`error: ${String(err)}`);
}

/** Ask the viewer for its active recording, and the timeline its time cursor is on. */
async function getActive(): Promise<
  { recording: ViewerRecording; timeline?: ViewerTimeline } | undefined
> {
  const state = await viewer.getState();
  const recording = state.recordings.find((recording) => recording.storeId === state.activeStoreId);
  if (recording === undefined) {
    return undefined;
  }
  const timeline = recording.timelines.find((t) => t.name === recording.currentTime?.timeline);
  return { recording, timeline };
}

/**
 * Show the viewer's state in the controls.
 *
 * The viewer answers requests in order, so the last answer to arrive is the latest state.
 */
function refresh() {
  showState().catch(logError);
}

/** Show the active recording's playback in the controls. */
async function showState() {
  const active = await getActive();
  if (active === undefined) {
    return;
  }
  const { recording, timeline } = active;

  playButton.disabled = false;
  playButton.textContent = recording.playState === "paused" ? "Play" : "Pause";

  const cursor = recording.currentTime;
  timelineLabel.textContent = cursor?.timeline ?? "No timeline";

  const range = timeline?.timeRange;
  timeSlider.disabled = range === undefined;
  if (range !== undefined) {
    const time = String(cursor?.time ?? range.start);
    timeSlider.min = String(range.start);
    timeSlider.max = String(range.end);
    timeSlider.value = time;
    timeLabel.textContent = time;
  }
}

// Viewer → page
viewer.on("recording_open", (event) => {
  logEvent(`recording_open: ${event.applicationId} (${event.source})`);
  refresh();
});
viewer.on("play", () => {
  logEvent("play");
  refresh();
});
viewer.on("pause", () => {
  logEvent("pause");
  refresh();
});
viewer.on("timeline_change", (event) => {
  logEvent(`timeline_change: ${event.timeline}`);
  refresh();
});
viewer.on("time_update", refresh);
viewer.on("selection_change", (event) => {
  logEvent(`selection_change: ${JSON.stringify(event.items)}`);
});

// Page → viewer
//
// Each handler asks for the active recording afresh,
// since switching between open recordings need not emit any event.

async function togglePlaying() {
  const active = await getActive();
  if (active !== undefined) {
    const playState = active.recording.playState === "paused" ? "playing" : "paused";
    await viewer.setTime({ recording: active.recording.storeId, playState });
  }
}

async function seek(time: bigint) {
  const active = await getActive();
  if (active === undefined) {
    return;
  }

  // The slider works in the timeline's own unit: sequence indices, or nanoseconds.
  const at: SetTimeOptions =
    active.timeline?.timeType === "sequence"
      ? { sequence: time }
      : active.timeline?.timeType === "timestamp"
        ? { timestampNanos: time }
        : { durationNanos: time };
  await viewer.setTime({ ...at, recording: active.recording.storeId });
}

playButton.addEventListener("click", () => {
  togglePlaying().catch(logError);
});
timeSlider.addEventListener("input", () => {
  seek(BigInt(timeSlider.value)).catch(logError);
});

/** Take a screenshot of the viewer, and show it as a thumbnail that downloads it when clicked. */
async function takeScreenshot() {
  const png = await viewer.takeScreenshot({ maxSize: 1024 });
  if (screenshotLink.href) {
    URL.revokeObjectURL(screenshotLink.href);
  }
  const url = URL.createObjectURL(new Blob([new Uint8Array(png)], { type: "image/png" }));
  screenshotLink.href = url;
  screenshotImage.src = url;
  screenshotLink.hidden = false;
  logEvent(`screenshot: ${png.byteLength} bytes`);
}

screenshotButton.addEventListener("click", () => {
  takeScreenshot().catch(logError);
});
