---
title: Tiered indexing
order: 850
description: Choose which entity paths and timelines Rerun DB indexes across a dataset, and read the rest from individual recordings
---

Tiered indexing lets you choose which [entity paths](../data-model/entities.md) and [timelines](../data-model/timelines.md) Rerun DB indexes for queries across recordings.
An RRD stores samples in [chunks](../data-model/chunks.md), each holding component data for one entity path.
For each chunk it indexes, Rerun DB records its location in the file and the time range it covers on each selected timeline it contains.

Every recorded sample stays in [your object store](object-stores.md) as you change the index.
When you select a particular recording, Rerun DB can also look up its chunks in the RRD's footer.

<a id="what-does-the-hub-index-by-default"></a>

## What does Rerun DB index by default?

By default, Rerun DB indexes **every recorded entity path and timeline**, including new ones that appear in later recordings.
The diagrams follow one example RRD that supplies the `base` [layer](../manage/layers.md) of a segment.
Its six temporal chunks interleave camera exposures, joint angles, and diagnostics.
Each sample has [two timestamps](../data-model/timelines.md#several-timelines-at-once) on the same clock.
`capture_time` tells you when the sensor took the measurement, so you can align readings from different sensors.
`processing_time` tells you when the robot finished processing that measurement, so you can investigate delays.

Read the chunks from top to bottom in file order.
Each table shows two rows from the RRD, with a check beside each timeline whose range is in the dataset index.
For example, chunk 1 holds two camera exposures, 3.0 and 3.1 ms.
Rerun DB can locate that chunk by its capture range of 0–40 ms or its processing range of 8–49 ms.

<style>
@media (max-width: 72rem) {
  article:has(.rrd-file) pre code { white-space: pre-wrap; }
  article:has(.rrd-file) pre .token.punctuation { display: inline-block; }
}
.rrd-file {
  --file-ink: var(--color-fg, CanvasText);
  --file-paper: var(--color-bg, Canvas);
  --file-muted: color-mix(in srgb, var(--file-ink) 65%, var(--file-paper));
  --outside-ink: color-mix(in srgb, var(--file-ink) 40%, var(--file-paper));
  --file-rule: color-mix(in srgb, var(--file-ink) 22%, var(--file-paper));
  --file-camera: color-mix(in srgb, var(--color-token-keyword, light-dark(#5149a1, #c5baff)) 80%, var(--file-ink));
  --file-joints: color-mix(in srgb, var(--color-token-string, light-dark(#086653, #82debc)) 75%, var(--file-ink));
  --file-diagnostics: light-dark(#86500d, #f0c181);
  max-width: 25rem;
  margin: 1.1rem auto 1.7rem;
  color: var(--file-ink);
  font: .9rem/1.4 system-ui, sans-serif;
}
.rrd-file figcaption { display: grid; gap: .1rem; margin: 0 0 .4rem; color: var(--file-ink); font-size: 1rem; font-weight: 650; }
.rrd-file figcaption span, .rrd-file .file-id span, .rrd-file .file-unit { color: var(--file-muted); font-size: .8rem; font-weight: 450; }
.rrd-file code { padding: 0; background: none; color: inherit; font: .96em var(--font-mono, ui-monospace, monospace); }
.rrd-file .file-frame { border: 1px solid var(--file-rule); border-radius: 6px; background: color-mix(in srgb, var(--file-ink) 3%, var(--file-paper)); }
.rrd-file .file-id { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: .2rem .8rem; padding: .45rem .65rem; border-bottom: 1px solid var(--file-rule); }
.rrd-file .file-id strong { color: var(--file-ink); font-size: .95rem; }
.rrd-file .file-sequence { display: flex; flex-direction: column; gap: .45rem; margin: 0; padding: .55rem; list-style: none; }
.rrd-file .file-sequence li {
  --card-ink: var(--file-ink);
  --cap-ink: var(--card-ink);
  --proc-ink: var(--card-ink);
  --cap-fill: color-mix(in srgb, var(--accent) 9%, var(--file-paper));
  --proc-fill: var(--cap-fill);
  min-width: 0; margin: 0; padding: 0;
  border: 1px solid color-mix(in srgb, var(--accent) 38%, var(--file-paper));
  border-left: 3px solid var(--accent); border-radius: 4px;
  background: var(--file-paper);
}
.rrd-file .camera { --accent: var(--file-camera); }
.rrd-file .joints { --accent: var(--file-joints); }
.rrd-file .diagnostics { --accent: var(--file-diagnostics); }
.rrd-file.capture-only .file-sequence li {
  --proc-ink: var(--outside-ink); --proc-fill: transparent; --proc-on: none; --proc-off: inline;
}
.rrd-file.sensors .file-sequence .diagnostics {
  --accent: var(--outside-ink); --card-ink: var(--outside-ink); --number-ink: var(--outside-ink);
  --file-rule: color-mix(in srgb, var(--file-ink) 9%, var(--file-paper));
  --cap-fill: transparent; --proc-fill: transparent;
  --card-on: none; --card-off: inline; --cap-on: none; --cap-off: inline; --proc-on: none; --proc-off: inline;
  border: 1px dashed color-mix(in srgb, var(--file-ink) 22%, var(--file-paper)); border-left-width: 3px; background: transparent;
}
@media (prefers-contrast: more) {
  .rrd-file { --outside-ink: var(--file-muted); }
}
.rrd-file .file-sequence svg { display: block; width: 100%; height: auto; margin: 0; }
.rrd-file .file-unit { margin: 0; padding: 0 .65rem .45rem; }
.rrd-file-defs { position: absolute; width: 0; height: 0; overflow: hidden; pointer-events: none; }
.rrd-chunk-number, .rrd-chunk-status { font: 600 11px system-ui, sans-serif; }
.rrd-chunk-number { fill: var(--number-ink, var(--file-muted)); }
.rrd-chunk-status { fill: var(--accent); text-anchor: end; }
.rrd-chunk-path { fill: var(--accent); font: 650 13.5px var(--font-mono, ui-monospace, monospace); }
.rrd-chunk-field, .rrd-chunk-row { font-family: var(--font-mono, ui-monospace, monospace); }
.rrd-chunk-field { font-size: 11.5px; }
.rrd-chunk-row { font-size: 13px; }
</style>

<svg class="rrd-file-defs" xmlns="http://www.w3.org/2000/svg" width="0" height="0" aria-hidden="true" focusable="false">
  <defs>
    <g id="ti-chunk-grid">
      <rect x="0" y="25" width="106" height="62" fill="var(--cap-fill)"/>
      <rect x="106" y="25" width="127" height="62" fill="var(--proc-fill)"/>
      <path d="M0 25h336 M0 47h336 M0 67h336 M106 25v62 M233 25v62" fill="none" stroke="var(--file-rule)" stroke-width=".7"/>
      <g class="rrd-chunk-status">
        <text x="327" y="17" style="display:var(--card-on,inline)">✓ Indexed</text>
        <text x="327" y="17" fill="var(--file-muted)" style="display:var(--card-off,none)">− Outside index</text>
      </g>
      <g class="rrd-chunk-field">
        <text x="6" y="40" fill="var(--accent)" style="display:var(--cap-on,inline)">✓</text>
        <text x="6" y="40" fill="var(--cap-ink)" style="display:var(--cap-off,none)">−</text>
        <text x="18" y="40" fill="var(--cap-ink)">capture_time</text>
        <text x="112" y="40" fill="var(--accent)" style="display:var(--proc-on,inline)">✓</text>
        <text x="112" y="40" fill="var(--proc-ink)" style="display:var(--proc-off,none)">−</text>
        <text x="124" y="40" fill="var(--proc-ink)">processing_time</text>
      </g>
    </g>
    <desc id="ti-rows-1">Captured at 0 ms, processed at 8 ms, exposure_ms [3.0]. Captured at 40 ms, processed at 49 ms, exposure_ms [3.1].</desc>
    <g id="ti-chunk-1">
      <use href="#ti-chunk-grid"/>
      <text class="rrd-chunk-number" x="8" y="17">Chunk 1</text>
      <text class="rrd-chunk-path" x="59" y="17">/camera/front</text>
      <text class="rrd-chunk-field" x="242" y="40" fill="var(--card-ink)">exposure_ms</text>
      <g class="rrd-chunk-row" transform="translate(0 61)"><text x="96" text-anchor="end" fill="var(--cap-ink)">0</text><text x="223" text-anchor="end" fill="var(--proc-ink)">8</text><text x="242" fill="var(--card-ink)">[3.0]</text></g>
      <g class="rrd-chunk-row" transform="translate(0 81)"><text x="96" text-anchor="end" fill="var(--cap-ink)">40</text><text x="223" text-anchor="end" fill="var(--proc-ink)">49</text><text x="242" fill="var(--card-ink)">[3.1]</text></g>
    </g>
    <desc id="ti-rows-2">Captured at 0 ms, processed at 3 ms, angle_rad [0.40]. Captured at 20 ms, processed at 23 ms, angle_rad [0.42].</desc>
    <g id="ti-chunk-2">
      <use href="#ti-chunk-grid"/>
      <text class="rrd-chunk-number" x="8" y="17">Chunk 2</text>
      <text class="rrd-chunk-path" x="59" y="17">/robot/joints</text>
      <text class="rrd-chunk-field" x="242" y="40" fill="var(--card-ink)">angle_rad</text>
      <g class="rrd-chunk-row" transform="translate(0 61)"><text x="96" text-anchor="end" fill="var(--cap-ink)">0</text><text x="223" text-anchor="end" fill="var(--proc-ink)">3</text><text x="242" fill="var(--card-ink)">[0.40]</text></g>
      <g class="rrd-chunk-row" transform="translate(0 81)"><text x="96" text-anchor="end" fill="var(--cap-ink)">20</text><text x="223" text-anchor="end" fill="var(--proc-ink)">23</text><text x="242" fill="var(--card-ink)">[0.42]</text></g>
    </g>
    <desc id="ti-rows-3">Captured at 0 ms, processed at 5 ms, voltage [24.5]. Captured at 50 ms, processed at 56 ms, voltage [24.4].</desc>
    <g id="ti-chunk-3">
      <use href="#ti-chunk-grid"/>
      <text class="rrd-chunk-number" x="8" y="17">Chunk 3</text>
      <text class="rrd-chunk-path" x="59" y="17">/diagnostics</text>
      <text class="rrd-chunk-field" x="242" y="40" fill="var(--card-ink)">voltage</text>
      <g class="rrd-chunk-row" transform="translate(0 61)"><text x="96" text-anchor="end" fill="var(--cap-ink)">0</text><text x="223" text-anchor="end" fill="var(--proc-ink)">5</text><text x="242" fill="var(--card-ink)">[24.5]</text></g>
      <g class="rrd-chunk-row" transform="translate(0 81)"><text x="96" text-anchor="end" fill="var(--cap-ink)">50</text><text x="223" text-anchor="end" fill="var(--proc-ink)">56</text><text x="242" fill="var(--card-ink)">[24.4]</text></g>
    </g>
    <desc id="ti-rows-4">Captured at 80 ms, processed at 109 ms, exposure_ms [3.1]. Captured at 120 ms, processed at 153 ms, exposure_ms [3.2].</desc>
    <g id="ti-chunk-4">
      <use href="#ti-chunk-grid"/>
      <text class="rrd-chunk-number" x="8" y="17">Chunk 4</text>
      <text class="rrd-chunk-path" x="59" y="17">/camera/front</text>
      <text class="rrd-chunk-field" x="242" y="40" fill="var(--card-ink)">exposure_ms</text>
      <g class="rrd-chunk-row" transform="translate(0 61)"><text x="96" text-anchor="end" fill="var(--cap-ink)">80</text><text x="223" text-anchor="end" fill="var(--proc-ink)">109</text><text x="242" fill="var(--card-ink)">[3.1]</text></g>
      <g class="rrd-chunk-row" transform="translate(0 81)"><text x="96" text-anchor="end" fill="var(--cap-ink)">120</text><text x="223" text-anchor="end" fill="var(--proc-ink)">153</text><text x="242" fill="var(--card-ink)">[3.2]</text></g>
    </g>
    <desc id="ti-rows-5">Captured at 40 ms, processed at 45 ms, angle_rad [0.44]. Captured at 60 ms, processed at 68 ms, angle_rad [0.46].</desc>
    <g id="ti-chunk-5">
      <use href="#ti-chunk-grid"/>
      <text class="rrd-chunk-number" x="8" y="17">Chunk 5</text>
      <text class="rrd-chunk-path" x="59" y="17">/robot/joints</text>
      <text class="rrd-chunk-field" x="242" y="40" fill="var(--card-ink)">angle_rad</text>
      <g class="rrd-chunk-row" transform="translate(0 61)"><text x="96" text-anchor="end" fill="var(--cap-ink)">40</text><text x="223" text-anchor="end" fill="var(--proc-ink)">45</text><text x="242" fill="var(--card-ink)">[0.44]</text></g>
      <g class="rrd-chunk-row" transform="translate(0 81)"><text x="96" text-anchor="end" fill="var(--cap-ink)">60</text><text x="223" text-anchor="end" fill="var(--proc-ink)">68</text><text x="242" fill="var(--card-ink)">[0.46]</text></g>
    </g>
    <desc id="ti-rows-6">Captured at 100 ms, processed at 112 ms, voltage [24.1]. Captured at 150 ms, processed at 162 ms, voltage [23.8].</desc>
    <g id="ti-chunk-6">
      <use href="#ti-chunk-grid"/>
      <text class="rrd-chunk-number" x="8" y="17">Chunk 6</text>
      <text class="rrd-chunk-path" x="59" y="17">/diagnostics</text>
      <text class="rrd-chunk-field" x="242" y="40" fill="var(--card-ink)">voltage</text>
      <g class="rrd-chunk-row" transform="translate(0 61)"><text x="96" text-anchor="end" fill="var(--cap-ink)">100</text><text x="223" text-anchor="end" fill="var(--proc-ink)">112</text><text x="242" fill="var(--card-ink)">[24.1]</text></g>
      <g class="rrd-chunk-row" transform="translate(0 81)"><text x="96" text-anchor="end" fill="var(--cap-ink)">150</text><text x="223" text-anchor="end" fill="var(--proc-ink)">162</text><text x="242" fill="var(--card-ink)">[23.8]</text></g>
    </g>
  </defs>
</svg>

<figure class="rrd-file">
  <figcaption><strong>Default index</strong><span>6 of 6 temporal chunks indexed</span></figcaption>
  <div class="file-frame">
    <div class="file-id"><strong>Example RRD</strong><span>Segment layer <code>base</code></span></div>
    <ol class="file-sequence" aria-label="Temporal chunks in file order">
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 1, /camera/front, indexed on capture_time and processing_time" aria-describedby="ti-rows-1"><use href="#ti-chunk-1"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 2, /robot/joints, indexed on capture_time and processing_time" aria-describedby="ti-rows-2"><use href="#ti-chunk-2"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 3, /diagnostics, indexed on capture_time and processing_time" aria-describedby="ti-rows-3"><use href="#ti-chunk-3"/></svg></li>
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 4, /camera/front, indexed on capture_time and processing_time" aria-describedby="ti-rows-4"><use href="#ti-chunk-4"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 5, /robot/joints, indexed on capture_time and processing_time" aria-describedby="ti-rows-5"><use href="#ti-chunk-5"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 6, /diagnostics, indexed on capture_time and processing_time" aria-describedby="ti-rows-6"><use href="#ti-chunk-6"/></svg></li>
    </ol>
    <p class="file-unit">Timestamps are in milliseconds after 12:00:00 UTC.</p>
  </div>
</figure>

## Which data do you need across recordings?

Suppose you align camera exposures with joint readings for every recording session in a dataset.
You check voltage only when investigating a single session.
For this workload, index only the `capture_time` timeline and the two entity paths `/camera/front` and `/robot/joints`.

To change a dataset's indexing policy, you need [write access](users-and-access.md) and Rerun Python SDK [0.43.0](https://github.com/rerun-io/rerun/releases/tag/0.43.0) or later.
Connect a [Rerun DB client](onboarding.md#run-the-examples-on-rerun-db) and use your dataset's name for `dataset_name`.
Inspect the dataset's full schema to find the path and timeline names in your recordings.

snippet: howto/tiered_indexing[inspect]

Set `entity_paths` and `timelines` together in a `ChunkIndexingPolicy`.
Rerun DB indexes each selected path on each selected timeline that its chunks contain.

snippet: howto/tiered_indexing[apply]

Rerun DB reindexes existing recordings in the background and uses the new policy for subsequent registrations.
During the update, dataset-wide indexed queries can use the paths and timelines the two policies share.
When `wait()` returns, the new index is ready.

The index now covers camera chunks 1 and 4 and joint chunks 2 and 5, with one time range each.
The two diagnostics chunks and the `processing_time` column are gray because they are outside the index.
Storing fewer chunk locations and time ranges can lower your deployment cost.

<figure class="rrd-file sensors capture-only">
  <figcaption><strong>Align sensors on <code>capture_time</code></strong><span>4 of 6 temporal chunks indexed</span></figcaption>
  <div class="file-frame">
    <div class="file-id"><strong>Example RRD</strong><span>Segment layer <code>base</code></span></div>
    <ol class="file-sequence" aria-label="Temporal chunks in file order">
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 1, /camera/front, indexed on capture_time" aria-describedby="ti-rows-1"><use href="#ti-chunk-1"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 2, /robot/joints, indexed on capture_time" aria-describedby="ti-rows-2"><use href="#ti-chunk-2"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 3, /diagnostics, outside the index" aria-describedby="ti-rows-3"><use href="#ti-chunk-3"/></svg></li>
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 4, /camera/front, indexed on capture_time" aria-describedby="ti-rows-4"><use href="#ti-chunk-4"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 5, /robot/joints, indexed on capture_time" aria-describedby="ti-rows-5"><use href="#ti-chunk-5"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 6, /diagnostics, outside the index" aria-describedby="ti-rows-6"><use href="#ti-chunk-6"/></svg></li>
    </ol>
    <p class="file-unit">Timestamps are in milliseconds after 12:00:00 UTC.</p>
  </div>
</figure>

## What happens when you query outside the index?

### Query scopes

`INDEXED` exposes the indexed paths and timelines.
`FULL` exposes the full recorded schema and still uses the index when it covers the query.
To read unindexed data with `FULL`, select the segments you need.
Rerun DB then looks up chunks in those recordings’ footers, which can make the query slower.

### In the Viewer

**Opening one recording.**
Open a recording from the dataset’s [**Segments** tab](../visualize/browse-datasets.md#find-and-compare-segments).
Even if the dataset index excludes both `/diagnostics` and `processing_time`, you can select that timeline, play or scrub through the recording, and see the voltage readings.

**Querying the whole dataset from the Agent panel.**
In Viewer 0.44 or later, the [**Agent panel**](../agents/agent-panel.md) shows an error inline in the conversation if a query across the whole dataset needs an unindexed path or timeline.
Expand the tool call marked with a red dot to see which paths or timelines are outside the index.
You can keep using the open recording while you inspect the error.
Ask the agent to retry with specific segment IDs, or [widen the index](#when-should-you-widen-the-index) to run the query across all recordings.

### In the Python SDK

Open your dataset and inspect its indexed schema to see which paths and timelines you can query across recordings.
This example lists both, then reads up to five samples on `capture_time`.

snippet: howto/tiered_indexing[indexed]

- **Excluded timeline.** Asking for a recorded timeline outside the index raises `ChunkNotIndexedError` when you create an indexed reader.
- **Excluded entity path.** On an indexed timeline, asking for an excluded path alone can raise a DataFusion execution error when you collect the rows, for example with `.to_arrow_table()`.
  If you ask for a mix of indexed and excluded paths, the reader can return just the indexed columns.

For a particular recording, set `segment_id` to its `rerun_segment_id` from the [segment table](../manage/properties-and-segments.md#querying-the-segment-table).
The example below reads `/camera/front` on a recorded timeline named `processing_time`.
If the timeline is outside the index, the `FULL` retry reads the camera samples from that same recording.
If both the path and timeline are indexed, the first call succeeds.

snippet: howto/tiered_indexing[fallback]

If you already know the data is outside the index, select the segment and use the reader's default scope, `FULL`.
For example, you can read a recording's `/diagnostics` data on `processing_time` even when both are excluded.

snippet: howto/tiered_indexing[segment]

For data outside the index, a full-scope request across the whole dataset fails at execution and asks for specific segments.
Pass one or more IDs to `filter_segments()`.
A [row limit](../process/query_performance_tuning.md#where-a-query-runs) such as `.limit(5)` only caps the output.
If the number or combined size of the RRD footers exceeds your deployment's read limit, request fewer segments at a time.
If one segment still exceeds the limit, or you need to search the whole dataset for these samples, [add their path and timeline to the index](#when-should-you-widen-the-index) or [restore full indexing](#reindex-the-whole-dataset).

## When should you widen the index?

### Investigate processing delays

Suppose you want to search the whole dataset for camera samples that finished processing between 100 and 110 ms.
In the example recording, chunk 4 contains a sample captured at 80 ms that finished processing at 109 ms.
To find it by completion time, add `processing_time`.
Each policy update replaces the previous selection, so keep the two sensor paths and `capture_time`.

snippet: howto/tiered_indexing[widen]

The same four chunks now have two indexed ranges each.
Chunk 4's processing range of 109–153 ms overlaps the query window, and the client can read the exposure at 109 ms.

<figure class="rrd-file sensors">
  <figcaption><strong>Add <code>processing_time</code></strong><span>4 of 6 temporal chunks indexed</span></figcaption>
  <div class="file-frame">
    <div class="file-id"><strong>Example RRD</strong><span>Segment layer <code>base</code></span></div>
    <ol class="file-sequence" aria-label="Temporal chunks in file order">
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 1, /camera/front, indexed on capture_time and processing_time" aria-describedby="ti-rows-1"><use href="#ti-chunk-1"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 2, /robot/joints, indexed on capture_time and processing_time" aria-describedby="ti-rows-2"><use href="#ti-chunk-2"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 3, /diagnostics, outside the index" aria-describedby="ti-rows-3"><use href="#ti-chunk-3"/></svg></li>
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 4, /camera/front, indexed on capture_time and processing_time" aria-describedby="ti-rows-4"><use href="#ti-chunk-4"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 5, /robot/joints, indexed on capture_time and processing_time" aria-describedby="ti-rows-5"><use href="#ti-chunk-5"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 6, /diagnostics, outside the index" aria-describedby="ti-rows-6"><use href="#ti-chunk-6"/></svg></li>
    </ol>
    <p class="file-unit">Timestamps are in milliseconds after 12:00:00 UTC.</p>
  </div>
</figure>

### Monitor diagnostics across recording sessions

If you start checking voltage regularly across the dataset, add `/diagnostics` to the two sensor paths and keep both timelines.

snippet: howto/tiered_indexing[diagnostics]

Chunks 3 and 6 are now in the dataset index on both timelines.
All six temporal chunks in this file are covered, and future recordings use the three paths named in the policy.

<figure class="rrd-file">
  <figcaption><strong>Include <code>/diagnostics</code></strong><span>6 of 6 temporal chunks indexed</span></figcaption>
  <div class="file-frame">
    <div class="file-id"><strong>Example RRD</strong><span>Segment layer <code>base</code></span></div>
    <ol class="file-sequence" aria-label="Temporal chunks in file order">
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 1, /camera/front, indexed on capture_time and processing_time" aria-describedby="ti-rows-1"><use href="#ti-chunk-1"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 2, /robot/joints, indexed on capture_time and processing_time" aria-describedby="ti-rows-2"><use href="#ti-chunk-2"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 3, /diagnostics, indexed on capture_time and processing_time" aria-describedby="ti-rows-3"><use href="#ti-chunk-3"/></svg></li>
      <li class="camera"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 4, /camera/front, indexed on capture_time and processing_time" aria-describedby="ti-rows-4"><use href="#ti-chunk-4"/></svg></li>
      <li class="joints"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 5, /robot/joints, indexed on capture_time and processing_time" aria-describedby="ti-rows-5"><use href="#ti-chunk-5"/></svg></li>
      <li class="diagnostics"><svg viewBox="0 0 336 88" role="img" aria-label="Chunk 6, /diagnostics, indexed on capture_time and processing_time" aria-describedby="ti-rows-6"><use href="#ti-chunk-6"/></svg></li>
    </ol>
    <p class="file-unit">Timestamps are in milliseconds after 12:00:00 UTC.</p>
  </div>
</figure>

## Choose a policy for your dataset

Start with the timeline you use to align samples and the paths you regularly query across recordings.
For a whole subtree, match path rules against the dataset's full schema.
This example includes the cameras and robot joints on `capture_time` and skips the debug cameras.

snippet: howto/tiered_indexing[subtree]

`match()` expands the rules to the paths present when you call it.
If you add a new camera, match the rules again and apply the result.

To set the starting policy, pass it when you create the dataset.
This example creates a dataset with an empty chunk index.

snippet: howto/tiered_indexing[create_empty_index]

To include new paths or timelines automatically as recordings arrive, use `"all"` for the corresponding selector.

[Rerun DB Local](../manage/rerun-db-local.md) accepts the same API calls and always indexes every entity path and timeline.
If your deployment reports that it only supports indexing everything, contact Rerun about enabling partial indexing.

As data volume grows, a focused index may still take longer to build or serve than your workload allows.
Additional writers handle more incoming recordings, and additional queriers serve more concurrent reads.
See [Scaling and performance](scaling.md) for deployment options.

## Reindex the whole dataset

Open the dataset with a [Rerun DB client](onboarding.md#run-the-examples-on-rerun-db) that has write access.
Pass `None` to restore the default policy, which indexes every recorded entity path and timeline.

snippet: howto/tiered_indexing[restore]

Rerun DB rebuilds the index from the RRDs you already registered.
When `wait()` returns, you can query the previously excluded data across the dataset.
Future registrations also get full coverage, including any new entity paths or timelines they introduce.
