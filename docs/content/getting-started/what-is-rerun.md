---
title: What is Rerun
order: 150
description: The problem Rerun solves, how your data moves through it, and what the Rerun SDK and Rerun DB each do
---

Rerun is the open-source interface to robotics data and the scalable database behind it. <!-- TODO(RR-6462): confirm against the signed-off product messaging -->
Robots produce multi-rate, multimodal data: camera frames, point clouds, joint states, transforms and text, each on its own clock, spread across many recordings and file formats.
Rerun holds all of it in one data model, from the first log call to a training batch.
These docs follow your data through that journey, in the same order as the sidebar.
To try it first, follow the [Quickstart](quickstart.md).

## How your data moves through Rerun

<figure class="recording-flow" style="max-width: 24rem; margin: 1.5rem auto">
  <svg xmlns="http://www.w3.org/2000/svg" viewBox="-180 -175 360 350" role="img" aria-labelledby="recording-flow-title" aria-describedby="recording-flow-desc" style="display: block; width: 100%; height: auto; font: 15px system-ui, sans-serif; color: var(--color-muted, GrayText)">
    <title id="recording-flow-title">From robot data and existing files to recordings and datasets</title>
    <desc id="recording-flow-desc">Log from a robot or import files to create recordings. Work with individual recordings or group them into datasets. You can view recordings, curate datasets, query sensor data by time range, transform recordings, or load training samples from a dataset.</desc>
    <defs>
      <marker id="recording-flow-arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto">
        <path d="m2 1 5 3-5 3" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>
      </marker>
    </defs>
    <g fill="none" stroke="currentColor" stroke-width="1.3" marker-end="url(#recording-flow-arrow)">
      <path d="M140 0H32" transform="rotate(-121.47)"/>
      <path d="M140 0H32" transform="rotate(-58.53)"/>
      <path d="M54 0H133" transform="rotate(149.91)"/>
      <path d="M32 0H140" transform="rotate(121.86)"/>
      <path d="M0 27V143"/>
      <path d="M34 0H139" transform="rotate(53.59)"/>
      <path d="M57 0H132" transform="rotate(26.25)"/>
    </g>
    <g text-anchor="middle" dominant-baseline="central" fill="var(--color-fg, CanvasText)" font-weight="500">
      <text x="-83.54" y="-136.46">Log from a robot</text>
      <text x="83.54" y="-136.46">Import existing files</text>
      <text font-weight="600" fill="color-mix(in srgb, var(--color-token-string, currentColor) 65%, var(--color-fg, CanvasText))"><tspan x="0" y="-9">Recordings</tspan> <tspan x="0" y="9">and datasets</tspan></text>
      <text x="-138.44" y="80.22">View</text>
      <text x="-84.45" y="135.9">Curate</text>
      <text x="0" y="160">Query</text>
      <text x="94.97" y="128.76">Transform</text>
      <text x="143.5" y="70.76">Train</text>
    </g>
  </svg>
</figure>

1. **[Data model](../data-model/overview.md).**
   Everything in Rerun is an entity with components, on one or more timelines.
   The same model holds live logs, converted files and the recordings in a catalog.
2. **[Logging](../log/tutorial.md).**
   The SDK logs data from your Python, Rust or C++ code, streamed live to the Viewer, saved to `.rrd` files, or both.
3. **[Data conversion](../convert/open-any-file.md).**
   Data you already have, such as MCAP, LeRobot datasets, URDF and MJCF, is imported or converted to `.rrd`, and reshaped with lenses and the chunk processing API.
4. **[Visualization](../visualize/organization.md).**
   The Viewer shows one recording or browses a whole dataset, natively or in the browser, laid out with blueprints from the UI or from code.
5. **[Data management](../manage/catalog-object-model.md).**
   A catalog organizes recordings into datasets of segments, with properties, layers and tables.
   Curate a dataset by [tagging segments](../manage/properties-and-segments.md) and [selecting a subset](../manage/sub_dataset.md).
6. **[Data processing](../process/tutorial.md).**
   Dataframe queries pull exactly the columns and time ranges you need from one recording or a whole dataset, aligned and resampled across sensors.
7. **[Training](../train/tutorial.md).**
   A PyTorch dataloader streams training samples straight from the catalog, and datasets export to LeRobot.

## The parts of Rerun

The Rerun SDK and Rerun DB share the same [data model](../data-model/overview.md). <!-- TODO(RR-6462): update the SDK and database descriptions here and in the diagram below to the new branding -->
You can open an `.rrd` file directly in the Viewer or register recordings in a database to query them together.

<style>
.product-stack {
  container-type: inline-size;
  --paper: var(--color-bg, Canvas);
  --ink: var(--color-fg, CanvasText);
  --muted: var(--color-muted, GrayText);
  --storage: color-mix(in srgb, var(--color-token-string, #398d75) 55%, var(--ink));
  --software: color-mix(in srgb, var(--color-token-keyword, #8575c2) 55%, var(--ink));
  --software-bg: color-mix(in srgb, var(--software) 5%, var(--paper));
  max-width: 35rem; margin: 1.5rem auto 1.75rem;
  color: var(--ink); font-family: system-ui, sans-serif; line-height: 1.3;
}
.product-stack .map {
  --gap: clamp(.65rem, 4cqi, 1.65rem);
  display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); column-gap: var(--gap);
  padding-inline: clamp(.7rem, 3.5cqi, 1.3rem); text-align: center;
}
.product-stack .sdk {
  grid-column: 1 / -1; display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: .55rem;
  padding: .65rem clamp(.45rem, 2cqi, .85rem) .8rem;
  border: 1px solid var(--software); border-radius: .4rem; background: var(--software-bg);
}
.product-stack .sdk-title, .product-stack .database strong { color: var(--ink); font-size: clamp(1rem, 3.7cqi, 1.2rem); font-weight: 680; }
.product-stack .sdk-title { grid-column: 1 / -1; }
.product-stack .sdk-part {
  display: grid; align-content: center; gap: .2rem; padding: .55rem .2rem;
  border: 1px solid color-mix(in srgb, var(--software) 35%, var(--paper)); border-radius: .25rem; background: var(--paper);
}
.product-stack .sdk-part strong, .product-stack .store strong { color: var(--ink); font-size: 1rem; font-weight: 600; }
.product-stack small { display: block; color: var(--muted); font-size: .875rem; text-wrap: balance; }
.product-stack .files { grid-column: 1 / -1; display: grid; justify-items: center; font-weight: 600; }
.product-stack .files::before, .product-stack .files::after { content: ""; height: .7rem; border-left: 1.5px solid var(--storage); }
.product-stack .files span { padding-block: .1rem; }
.product-stack .files code { padding: 0; color: inherit; background: none; font-size: 1em; }
.product-stack .fork {
  grid-column: 1 / -1; height: .68rem; margin-inline: calc((100% - var(--gap)) / 4);
  border: solid var(--storage); border-width: 1.5px 1.5px 0; border-radius: .3rem .3rem 0 0;
}
.product-stack .cylinder {
  position: relative; display: grid; align-content: center; justify-items: center; gap: .25rem; min-width: 0;
  padding: 1.2rem .35rem .65rem; border: 1px solid var(--rim); border-radius: 50% / .45rem; text-wrap: balance;
}
.product-stack .cylinder::before { content: ""; position: absolute; inset: -1px -1px auto; height: .8rem; border: 1px solid var(--rim); border-radius: 50%; }
.product-stack .store { --rim: var(--storage); background: var(--paper); }
.product-stack .lookup { position: relative; height: 2.25rem; }
.product-stack .lookup::before { content: ""; position: absolute; top: 0; bottom: 0; left: 50%; border-left: 1.5px solid var(--software); }
.product-stack .lookup::after {
  content: ""; position: absolute; left: 50%; top: 0; translate: -50% 0;
  border: 4px solid transparent; border-top: 0; border-bottom: 6px solid var(--software);
}
.product-stack .database { --rim: var(--software); background: var(--software-bg); padding-block: 1.4rem .9rem; }
</style>

<figure class="product-stack">
  <div class="map" role="img" aria-label="The Rerun SDK includes the Viewer and libraries for Python, Rust, and C++. Rerun manages Rerun DB for .rrd recordings in object storage. The SDK includes Rerun DB Local for recordings on local disk.">
    <div class="sdk">
      <strong class="sdk-title">Rerun SDK</strong>
      <div class="sdk-part"><strong>Libraries</strong><small>Python, Rust, C++</small></div>
      <div class="sdk-part"><strong>Viewer</strong><small>Explore recordings</small></div>
    </div>
    <div class="files"><span><code>.rrd</code> recordings</span></div>
    <span class="fork"></span>
    <div class="cylinder store"><strong>Object storage</strong></div>
    <div class="cylinder store"><strong>Local disk</strong></div>
    <span class="lookup" aria-hidden="true"></span>
    <span class="lookup" aria-hidden="true"></span>
    <div class="cylinder database"><strong>Rerun DB</strong><small>Managed by Rerun</small></div>
    <div class="cylinder database"><strong>Rerun DB Local</strong><small>Part of the SDK</small></div>
  </div>
</figure>

* **The Rerun SDK** is the open-source interface to robotics data, for Python, Rust and C++.
  It logs, converts and processes data, queries it, and loads it for training.
  It includes [the Viewer](../visualize/organization.md), which you run with `rerun` or in the browser at [rerun.io/viewer](https://rerun.io/viewer), and [Rerun DB Local](../manage/rerun-db-local.md) (`rerun server`), a local version of Rerun DB for local development and small setups.
* **[Rerun DB](../rerun-db/overview.md)** is the database for robotics data at scale, and our commercial offering: a persistent, multi-user catalog that indexes recordings in place in your own object storage. <!-- TODO(RR-6462): confirm against the signed-off product messaging -->
  The [Rerun DB section](../rerun-db/object-stores.md) covers running it for a team.

[Agents](../agents/agent-panel.md) work with all of these: the Viewer's agent panel, an MCP server and skills for coding agents.
[How Rerun works](how-does-rerun-work.md) explains how the parts connect.
