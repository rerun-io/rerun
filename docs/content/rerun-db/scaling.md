---
title: Scaling and performance
order: 800
description: How to size Rerun DB for registration and queries, and choose how much of a dataset to index
---

A petabyte of existing recordings that a few people browse occasionally creates a different workload from a petabyte that grows daily and feeds many training workers.
Inside Rerun DB, writers build dataset indexes and queriers use them to locate [chunks](../data-model/chunks.md).
Indexing capacity and query capacity can grow independently.
The recordings stay in [your object store](overview.md#from-robot-to-dataset).

<figure class="hub-capacity capacity-overview" id="writers-and-queriers">
  <figcaption>Writers and queriers scale independently</figcaption>
  <div class="overview-map" role="img" aria-label="Dataset queries go to Rerun DB queriers, which load persistent dataset indexes to locate matching chunks. Writers publish those indexes after reading RRD footers and recording properties from your object store.">
    <div class="query-input">Dataset queries</div>
    <div class="panel overview-db">
      <div class="db-owner"><strong>Rerun DB</strong><small>Managed by Rerun</small></div>
      <span class="inlet query-inlet"></span>
      <div class="instance process-stack queriers"><strong>Queriers</strong><small>Locate chunks</small></div>
      <span class="index-arrow load"></span>
      <div class="instance indexes"><strong>Persistent dataset indexes</strong></div>
      <div class="instance process-stack writers"><strong>Writers</strong><small>Index recordings</small></div>
      <span class="index-arrow publish"></span>
      <span class="inlet store-inlet"></span>
    </div>
    <div class="metadata-read">Read RRD footers</div>
    <div class="object-store">
      <strong>Your object store</strong>
      <small><span><code>.rrd</code> recordings</span><span><code>.rbl</code> blueprints</span></small>
    </div>
  </div>
</figure>

## A small deployment

Suppose your team uses the Viewer to compare software versions in `lab_runs` and investigate failures in `field_runs`.
A training job reads a third [dataset](../manage/catalog-object-model.md#datasets), `training_clips`, with the [dataloader](../train/dataloader.md).

In this example, one writer indexes incoming recordings for all three datasets.
One querier uses those indexes to find chunks for both the Viewer and the training job.

<style>
.hub-capacity {
  container-type: inline-size;
  --ink: var(--color-fg, CanvasText);
  --paper: var(--color-bg, Canvas);
  --hub: var(--color-token-keyword, light-dark(#4e4ba0, #bcb7ff));
  --customer: var(--color-token-string, light-dark(#126b57, #83dfbf));
  --hub-bg: color-mix(in srgb, var(--hub) 6%, var(--paper));
  margin: 1.3rem 0 1.75rem;
}
.hub-capacity figcaption { margin: 0 0 .8rem; color: var(--ink); font-size: 1rem; font-weight: 600; }
.hub-capacity code { font-family: var(--font-mono, ui-monospace, monospace); }
.hub-capacity figcaption code { color: var(--ink); }
.hub-capacity .drawing {
  --columns: 2;
  --gap: 1rem;
  --pad: .7rem;
  --rail: .5rem;
  --arm: 1.15rem;
  --heading: 2.3rem;
  --port: 1.1rem;
  --bus: 1.95rem;
  color: var(--ink);
  font-family: system-ui, sans-serif;
}
.hub-capacity .shared { --columns: 3; --heading: 2.85rem; }
.hub-capacity .read-pair { --columns: 2; }
.hub-capacity .callers, .hub-capacity .lanes { display: grid; grid-template-columns: repeat(var(--columns), minmax(0, 1fr)); column-gap: var(--gap); }
.hub-capacity .callers { grid-template-rows: auto auto; grid-auto-flow: column; padding-inline: calc(var(--pad) + 1px); }
.hub-capacity .shared .callers { grid-template-columns: 1fr; }
.hub-capacity .caller { justify-self: start; align-self: end; padding: .35rem .65rem; border: 1px solid var(--customer); border-radius: 5px; background: color-mix(in srgb, var(--customer) 6%, var(--paper)); font-size: .93rem; font-weight: 650; line-height: 1.25; }
.hub-capacity .action { position: relative; align-content: center; min-height: 2.2rem; padding: .3rem 0 .3rem calc(var(--rail) + .55rem); font-size: .85rem; font-weight: 550; line-height: 1.25; }
.hub-capacity .panel { position: relative; padding: 0 var(--pad) var(--pad); border: 1px solid var(--hub); border-radius: 5px; background: var(--hub-bg); }
.hub-capacity .panel-title { position: absolute; left: calc(var(--pad) + var(--rail) + var(--arm)); top: .4rem; font-size: 1.08rem; line-height: 1.35; font-weight: 650; }
.hub-capacity .lane { position: relative; min-width: 0; padding-top: var(--heading); }
.hub-capacity .branch { position: relative; padding: 0 0 .55rem calc(var(--rail) + var(--arm)); }
.hub-capacity .branch:last-child { padding-bottom: 0; }
.hub-capacity .action::before, .hub-capacity .lane::before, .hub-capacity .branch::before { content: ""; position: absolute; left: var(--rail); top: 0; bottom: 0; border-left: 1.5px solid var(--hub); }
.hub-capacity .lane::before { top: -1px; bottom: auto; height: calc(var(--heading) + 1px); }
.hub-capacity .branch:last-child::before { bottom: auto; height: var(--port); }
.hub-capacity .shared .lane:not(:first-child)::before { top: var(--bus); height: calc(var(--heading) - var(--bus)); }
.hub-capacity .shared .lane:not(:last-child)::after { content: ""; position: absolute; top: var(--bus); left: var(--rail); width: calc(100% + var(--gap)); border-top: 1.5px solid var(--hub); }
.hub-capacity .branch::after {
  content: "";
  position: absolute;
  left: var(--rail); top: calc(var(--port) - 4px); width: var(--arm); height: 8px;
  background: var(--hub);
  clip-path: polygon(0 40%, calc(100% - 6px) 40%, calc(100% - 6px) 0, 100% 50%, calc(100% - 6px) 100%, calc(100% - 6px) 60%, 0 60%);
}
.hub-capacity .instance { min-width: 0; padding: .45rem .65rem .6rem; border: 1px solid var(--hub); border-radius: 5px; background: var(--paper); }
.hub-capacity .instance-title { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 0 .35rem; }
.hub-capacity .instance-title strong { color: var(--ink); font-size: 1rem; font-weight: 650; line-height: 1.35; }
.hub-capacity .instance dt, .hub-capacity .instance dd small { color: var(--color-muted, GrayText); font-size: .8rem; line-height: 1.3; }
.hub-capacity .instance dl { margin: .35rem 0 0; }
.hub-capacity .instance dt { margin: 0 0 .15rem; font-weight: 550; }
.hub-capacity .instance dd { margin: .08rem 0 0; padding: .12rem .25rem; line-height: 1.2; }
.hub-capacity .instance dd.clips { background: var(--hub-bg); }
.hub-capacity .instance dd code { color: var(--ink); font-size: .85rem; line-height: 1.3; }
.hub-capacity .instance dd small { display: block; }
@container (width > 34rem) {
  .hub-capacity .shared .lanes { grid-auto-flow: column; grid-template-rows: auto; row-gap: .55rem; }
  .hub-capacity .shared .lanes:has(.branch + .branch) { grid-template-rows: auto auto; }
  .hub-capacity .shared .lane { display: grid; grid-row: 1 / -1; grid-template-rows: subgrid; }
  .hub-capacity .shared .branch { display: grid; padding-bottom: 0; }
  .hub-capacity .shared .branch:not(:last-child)::before { bottom: -.55rem; }
}
@container (max-width: 34rem) {
  .hub-capacity .drawing { --gap: .5rem; --pad: .4rem; --rail: .2rem; --arm: .75rem; }
  .hub-capacity .caller { padding: .3rem .4rem; }
  .hub-capacity .instance { padding: .45rem .35rem; }
  .hub-capacity .instance dd { padding-inline: .1rem; }
  .hub-capacity .instance dd code { font-size: .8rem; }
  .hub-capacity .shared .lanes { grid-template-columns: 1fr; }
  .hub-capacity .shared .lane { padding-top: 0; }
  .hub-capacity .shared .lane:first-child { padding-top: 2.3rem; }
  .hub-capacity .shared .lane:first-child::before { height: calc(2.3rem + 1px); }
  .hub-capacity .shared .lane:not(:first-child)::before, .hub-capacity .shared .lane::after { display: none; }
  .hub-capacity .shared .lane:not(:last-child) .branch:last-child { padding-bottom: .55rem; }
  .hub-capacity .shared .lane:not(:last-child) .branch:last-child::before { height: 100%; }
  .hub-capacity .shared .instance { display: grid; grid-template-columns: minmax(5.5rem, 1fr) 1.5fr; gap: .4rem; }
  .hub-capacity .shared .instance-title { flex-direction: column; justify-content: start; align-items: start; }
  .hub-capacity .shared .instance dl { margin: 0; }
}
.capacity-overview {
  --pad: clamp(.85rem, 2.5cqi, 1rem);
  --index-overlap: 1rem;
  max-width: 34rem; margin-inline: auto; scroll-margin-top: calc(var(--header-height, 4rem) + 1rem);
  color: var(--ink); font-family: system-ui, sans-serif;
}
.capacity-overview .overview-map {
  display: grid;
  grid-template-columns: var(--pad) [process] minmax(0, 1.15fr) [process-mid] minmax(0, 1.15fr)
    [link] clamp(3rem, 12cqi, 5rem) [index] minmax(0, 1fr) [index-mid] minmax(0, 1fr) [inside-end] var(--pad);
}
.capacity-overview :is(.query-input, .object-store, .inlet, .process-stack) { grid-column: process / link; }
.capacity-overview .object-store {
  justify-self: center; position: relative; width: calc(100% + 2 * var(--pad)); max-width: 16rem; padding: 1.15rem .3rem .6rem;
  border: 1px solid var(--customer); border-radius: 50% / .45rem;
  background: color-mix(in srgb, var(--customer) 5%, var(--paper)); text-align: center;
}
.capacity-overview .object-store::before { content: ""; position: absolute; inset: -1px -1px auto; height: .85rem; border: 1px solid var(--customer); border-radius: 50%; }
.capacity-overview strong { color: var(--ink); font-size: max(1rem, 16px); font-weight: 650; line-height: 1.35; }
.capacity-overview small { display: block; color: var(--color-muted, GrayText); font-size: max(.85rem, 14px); line-height: 1.35; }
.capacity-overview .object-store strong { display: block; }
.capacity-overview .object-store small { display: flex; flex-wrap: wrap; justify-content: center; gap: .05rem .65rem; }
.capacity-overview .object-store code { padding: 0; color: inherit; background: none; font-size: 1em; }
.capacity-overview .query-input { display: grid; justify-items: center; gap: .25rem; font-weight: 600; text-align: center; }
.capacity-overview .query-input::after { content: ""; height: .9rem; border-left: 1.5px solid var(--hub); }
.capacity-overview .metadata-read {
  grid-column: process-mid / inside-end; border-left: 1.5px solid var(--customer); padding: .6rem .55rem;
  font-size: max(.85rem, 14px); font-weight: 550; line-height: 1.25;
}
.capacity-overview .overview-db {
  grid-column: 1 / -1; display: grid; grid-template-columns: subgrid; padding: 0;
  grid-template-rows: [heading] auto [reads] 1fr [indexes] minmax(1.5rem, auto) [writes] 1fr [footers] var(--pad);
}
.capacity-overview .db-owner {
  grid-row: heading; grid-column: link / inside-end;
  display: flex; flex-wrap: wrap; align-items: baseline; justify-content: flex-end; gap: .05rem .5rem;
  padding: .6rem 0 1rem; text-align: right;
}
.capacity-overview .process-stack {
  --back-card: -4px -4px 0 -1px var(--paper), -4px -4px 0 var(--hub);
  display: flex; flex-direction: column; justify-content: center; gap: .15rem; padding: .6rem .2rem; text-align: center; box-shadow: var(--back-card);
}
.capacity-overview .queriers { grid-row: reads; box-shadow: var(--back-card), -8px -8px 0 -1px var(--paper), -8px -8px 0 var(--hub); }
.capacity-overview .writers { grid-row: writes; }
.capacity-overview .indexes {
  grid-row: indexes; grid-column: index / inside-end; display: grid; place-items: center;
  margin-block: calc(-1 * var(--index-overlap)); padding: .55rem .3rem; text-align: center; text-wrap: balance;
}
.capacity-overview .inlet { position: relative; justify-self: center; border-left: 1.5px solid var(--wire); }
.capacity-overview .query-inlet { grid-row: heading; --wire: var(--hub); margin: -1px 0 8px; }
.capacity-overview .store-inlet { grid-row: footers; --wire: var(--customer); margin-bottom: -1px; }
.capacity-overview .inlet::after, .capacity-overview .index-arrow::after {
  content: ""; position: absolute; width: 0; height: 0; border: 4px solid transparent;
}
.capacity-overview .query-inlet::after { bottom: 0; left: -.5px; translate: -50% 0; border-top: 6px solid var(--wire); border-bottom: 0; }
.capacity-overview .store-inlet::after { top: 0; left: -.5px; translate: -50% 0; border-bottom: 6px solid var(--wire); border-top: 0; }
.capacity-overview .index-arrow { position: relative; grid-column: link / index-mid; }
.capacity-overview .index-arrow::before { content: ""; position: absolute; border: solid var(--hub); }
.capacity-overview .load { grid-row: reads; }
.capacity-overview .load::before { inset: 50% 0 var(--index-overlap); border-width: 1.5px 1.5px 0 0; border-top-right-radius: 4px; }
.capacity-overview .load::after { left: 0; top: 50%; translate: 0 -50%; border-right: 6px solid var(--hub); border-left: 0; }
.capacity-overview .publish { grid-row: writes; }
.capacity-overview .publish::before { inset: var(--index-overlap) 0 50%; border-width: 0 1.5px 1.5px 0; border-bottom-right-radius: 4px; }
.capacity-overview .publish::after { right: 0; top: var(--index-overlap); translate: 50% 0; border-bottom: 6px solid var(--hub); border-top: 0; }
</style>

<figure class="hub-capacity">
  <figcaption>Three datasets share one writer and one querier</figcaption>
  <div class="drawing" role="img" aria-label="Ingestion workers register URLs. Writer 1 indexes lab_runs, training_clips, and field_runs. The Rerun SDK and Viewer ask Querier 1 to find matching chunks using the same three dataset indexes. Both processes run inside Rerun DB.">
    <div class="callers">
      <span class="caller">Ingestion workers</span>
      <span class="action">Register URLs</span>
      <span class="caller">Rerun SDK and Viewer</span>
      <span class="action">Find matching chunks</span>
    </div>
    <div class="panel">
      <span class="panel-title">Rerun DB</span>
      <div class="lanes">
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Writer 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd class="clips"><code>training_clips</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd class="clips"><code>training_clips</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</figure>

## Scaling reads

Several training jobs now read `training_clips` at once.
Two queriers can share these requests because both load the same dataset indexes.
Either can locate the chunks a training worker needs.
The worker reads those chunks directly from your object store.

<figure class="hub-capacity">
  <figcaption>Two queriers serve the same three datasets</figcaption>
  <div class="drawing shared read-pair" role="img" aria-label="The SDK and Viewer query Rerun DB. Either querier can locate matching chunks in lab_runs, training_clips, or field_runs.">
    <div class="callers">
      <span class="caller">Rerun SDK and Viewer</span>
      <span class="action">Find matching chunks</span>
    </div>
    <div class="panel">
      <span class="panel-title">Rerun DB</span>
      <div class="lanes">
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd class="clips"><code>training_clips</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 2</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd class="clips"><code>training_clips</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</figure>

## Scaling writes

Next, your team needs to register a year of archived recordings in `training_clips`.
In the example below, one writer indexes the backfill while another continues indexing new recordings in `lab_runs` and `field_runs`.

<figure class="hub-capacity">
  <figcaption>Backfill and ongoing ingestion run in parallel</figcaption>
  <div class="drawing" role="img" aria-label="Writer 1 indexes new recordings in lab_runs and field_runs. Writer 2 indexes archived recordings in training_clips. Querier 1 serves the first two datasets. Queriers 2 and 3 share queries for training_clips.">
    <div class="callers">
      <span class="caller">Ingestion workers</span>
      <span class="action">Register URLs</span>
      <span class="caller">Rerun SDK and Viewer</span>
      <span class="action">Find matching chunks</span>
    </div>
    <div class="panel">
      <span class="panel-title">Rerun DB</span>
      <div class="lanes">
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Writer 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Writer 2</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 2</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code></dd>
              </dl>
            </div>
          </div>
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 3</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code></dd>
              </dl>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</figure>

Partitioning lets multiple writers index a single dataset in parallel.
For the larger backfill shown below, the `training_clips` index has two *partitions*, each covering a different set of recordings.
Your ingestion workers keep registering recordings with the same dataset.

<figure class="hub-capacity">
  <figcaption>Two writers index <code>training_clips</code> in parallel</figcaption>
  <div class="drawing shared" role="img" aria-label="Ingestion workers register recording URLs with Rerun DB. Writer 1 indexes lab_runs and field_runs. Writer 2 indexes partition 1 of training_clips, and Writer 3 indexes partition 2.">
    <div class="callers">
      <span class="caller">Ingestion workers</span>
      <span class="action">Register URLs</span>
    </div>
    <div class="panel">
      <span class="panel-title">Rerun DB</span>
      <div class="lanes">
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Writer 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Writer 2</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code> <small>Partition 1</small></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Writer 3</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code> <small>Partition 2</small></dd>
              </dl>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</figure>

## Reading a partitioned dataset

Training jobs still query `training_clips` as one dataset.
Queriers locate matching chunks across its partitions.
The diagram shows two queriers sharing requests for each training partition, while one querier serves both `lab_runs` and `field_runs`.

<figure class="hub-capacity">
  <figcaption>Two queriers per <code>training_clips</code> partition serve concurrent reads</figcaption>
  <div class="drawing shared" role="img" aria-label="The SDK and Viewer ask Rerun DB to find matching chunks. Querier 1 serves both lab_runs and field_runs. For training_clips, queriers 2 and 3 serve partition 1 and queriers 4 and 5 serve partition 2.">
    <div class="callers">
      <span class="caller">Rerun SDK and Viewer</span>
      <span class="action">Find matching chunks</span>
    </div>
    <div class="panel">
      <span class="panel-title">Rerun DB</span>
      <div class="lanes">
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 1</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd><code>lab_runs</code></dd>
                <dd><code>field_runs</code></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 2</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code> <small>Partition 1</small></dd>
              </dl>
            </div>
          </div>
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 3</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code> <small>Partition 1</small></dd>
              </dl>
            </div>
          </div>
        </div>
        <div class="lane">
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 4</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code> <small>Partition 2</small></dd>
              </dl>
            </div>
          </div>
          <div class="branch">
            <div class="instance">
              <div class="instance-title"><strong>Querier 5</strong></div>
              <dl>
                <dt>Datasets</dt>
                <dd class="clips"><code>training_clips</code> <small>Partition 2</small></dd>
              </dl>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</figure>

## Tiered indexing

When estimating indexing capacity, check which timelines and entity paths your jobs actually query across recordings.
Leaving the rest out of the dataset index can lower your deployment cost.
All recorded data stays in the original RRDs in your bucket, and you can widen or narrow the index as your workloads change.
See [Tiered indexing](tiered-indexing.md) to choose what to index and read data outside that selection.

<a id="sizing-your-hub"></a>

## Sizing your deployment

Use these estimates to discuss capacity with the Rerun team, both for your initial deployment and when planning a backfill or a new training workload.

| Workload | What to estimate | Why it matters |
| --- | --- | --- |
| Initial registration | Recording count, [typical chunks per recording](../convert/optimize-chunks.md#test-chunk-optimization-on-one-recording), and when the backlog needs to be queryable | Writers build index entries as they register recordings. |
| Ongoing ingestion | Recordings added per hour, including peak bursts | Writers need to keep up with new arrivals after the backfill finishes. |
| Interactive queries | Simultaneous users and the [segments, entities, and time ranges](../process/query_performance_tuning.md#where-a-query-runs) they usually query | Queriers use the index to locate data for each request. |
| Training | Concurrent jobs and workers per job, which sensors they read, and required throughput | Both query capacity and reads from your bucket contribute to the time it takes to deliver a batch. |
