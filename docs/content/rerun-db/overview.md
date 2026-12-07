---
title: Overview
order: 0
description: How Rerun DB indexes recordings in your object storage for visualization, queries, and training at scale
---

Rerun DB is a managed database for robotics and physical AI data. <!-- TODO(RR-6462): update this Rerun DB description and the architecture diagram below to the new branding -->
From your first recording to petabytes of data, the files stay in your object storage.
Rerun DB indexes the [chunks](../data-model/chunks.md) inside each recording so the Viewer and SDK can find the sensors and time ranges you need.
Rerun [scales indexing and query capacity independently](scaling.md#writers-and-queriers) as your workload grows.

<a id="connect-to-hub"></a>
<a id="run-the-examples-on-hub"></a>
<a id="connect-to-rerun-db"></a>
<a id="run-the-examples-on-rerun-db"></a>

Follow [Onboarding](onboarding.md) to set up your deployment, [connect to Rerun DB](onboarding.md#connect-to-rerun-db), or [run the SDK example](onboarding.md#run-the-examples-on-rerun-db).

<style>
.hub-workflow {
  container-type: inline-size;
  --ink: var(--color-fg, CanvasText);
  --paper: var(--color-bg, Canvas);
  --store: var(--color-token-string, light-dark(#126b57, #83dfbf));
  --db: var(--color-token-keyword, light-dark(#4e4ba0, #bcb7ff));
  --rule: color-mix(in srgb, var(--ink) 24%, var(--paper));
  max-width: 42rem; margin: 1.5rem auto 2rem; scroll-margin-top: calc(var(--header-height, 4rem) + 1rem);
  color: var(--ink); font-family: system-ui, sans-serif;
}
.hub-workflow .map {
  --rail: clamp(.45rem, calc(3.2cqi - .17rem), 1rem);
  --gutter: clamp(.65rem, 3.8cqi, 1.5rem);
  --bridge: 1.3rem;
  --branch: clamp(.75rem, 3.65cqi, 1.5rem);
  --job-inset: calc(var(--rail) + var(--branch));
  --job-gap: .38rem;
  display: grid;
  grid-template-columns: [db] minmax(0, .05fr) [playback] minmax(0, .13fr) [api save] minmax(0, .13fr) [lookup] minmax(0, .29fr) [footer] minmax(0, .4fr) [db-right] var(--gutter)
    [boundary] var(--rail) var(--rail) [app] var(--job-inset) [job] minmax(0, .15fr) [chunks] minmax(0, .35fr)
    [center] minmax(0, .5fr) [job-right] var(--branch) [read-rail] var(--rail) [app-right] var(--rail) [return] var(--rail) [end];
  grid-template-rows: [owner] auto [robots] auto [capture] 1.7rem [workers] auto [upload] minmax(4.25rem, auto) [stores] auto
    [read] minmax(3.15rem, auto) [sdk] auto [analytics] auto [curation] auto [training] auto [transform] auto [sdk-foot] .7rem
    [output] 3.15rem [viewer] auto [tail] clamp(1rem, 3.5cqi, 1.4rem) [end];
}
.hub-workflow .deployment {
  grid-area: owner / boundary / end / end; display: grid; grid-template: subgrid / subgrid;
  border: 1px solid color-mix(in srgb, var(--store) 65%, var(--paper)); border-radius: .6rem;
  background: color-mix(in srgb, var(--store) 5%, var(--paper));
}
.hub-workflow strong { color: var(--ink); font-size: max(1.05rem, 16px); font-weight: 650; line-height: 1.25; }
.hub-workflow :is(small, .edge, .tasks, .index-detail) { font-size: max(.88rem, 14px); line-height: 1.35; }
.hub-workflow small { color: var(--color-muted, GrayText); }
.hub-workflow .owner { grid-area: owner / app / robots / app-right; padding: 1.1rem 0 .9rem; color: color-mix(in srgb, var(--store) 68%, var(--ink)); font-weight: 650; line-height: 1.3; text-align: center; text-wrap: balance; }
.hub-workflow .node, .hub-workflow .sdk { border: 1px solid var(--rule); border-radius: .35rem; background: var(--paper); }
.hub-workflow .node { grid-column: app / app-right; display: grid; justify-items: center; gap: .2rem; padding: .55rem .35rem; text-align: center; text-wrap: balance; }
.hub-workflow .robots { grid-row: robots; }
.hub-workflow .workers { grid-row: workers; }
.hub-workflow .viewer { grid-row: viewer; }
.hub-workflow .cylinder {
  position: relative; z-index: 1; display: grid; align-content: center; justify-items: center; gap: .3rem;
  border: 1px solid var(--rim); border-radius: 50% / .5rem; background: var(--fill); text-align: center; text-wrap: balance;
}
.hub-workflow .cylinder::before { content: ""; position: absolute; inset: -1px -1px auto; height: .85rem; border: 1px solid var(--rim); border-radius: 50%; }
.hub-workflow .storage { grid-area: stores / app / read / app-right; padding: 1.25rem .35rem .8rem; --rim: var(--store); --fill: var(--paper); }
.hub-workflow .files { display: grid; justify-items: start; gap: .12rem; text-align: left; }
.hub-workflow .files span, .hub-workflow .nowrap { white-space: nowrap; }
.hub-workflow .files code { padding: 0; background: none; color: inherit; font-size: 1em; }
.hub-workflow .providers, .hub-workflow .index-detail { margin-top: .2rem; padding-top: .45rem; border-top: 1px solid var(--rule); }
.hub-workflow .database-column { grid-area: stores / db / analytics / db-right; display: grid; grid-template-columns: subgrid; grid-template-rows: auto minmax(1.85rem, 1fr); }
.hub-workflow .database {
  grid-row: 1; grid-column: db / db-right; padding: clamp(1.65rem, 4.5cqi, 2rem) clamp(.8rem, 3.2cqi, 1.5rem) clamp(1.15rem, 3.5cqi, 1.6rem);
  --rim: var(--db); --fill: color-mix(in srgb, var(--db) 5%, var(--paper));
}
.hub-workflow .database strong { font-size: max(1.15rem, 17px); }
.hub-workflow .index-detail { font-weight: 600; }
.hub-workflow .edge { --wire: var(--store); position: relative; min-width: 0; font-weight: 500; }
.hub-workflow :is(.register-turn, .register, .db-port, .db-route) { --wire: var(--db); }
.hub-workflow .down, .hub-workflow .db-port { border-left: 1.5px solid var(--wire); }
.hub-workflow :is(.down, .up, .right, .read-branch, .return-top)::after { content: ""; position: absolute; width: 0; height: 0; border: 4px solid transparent; }
.hub-workflow .down::after { bottom: 0; left: -.5px; translate: -50% 0; border-bottom: 0; border-top: 6px solid var(--wire); }
.hub-workflow .up::after { top: 0; left: -.5px; translate: -50% 0; border-top: 0; border-bottom: 6px solid var(--wire); }
.hub-workflow .right::after { bottom: -.5px; right: 0; translate: 0 50%; border-right: 0; border-left: 6px solid var(--wire); }
.hub-workflow .capture { grid-area: capture / center / workers / app-right; --wire: var(--ink); }
.hub-workflow .upload { grid-area: upload / center / stores / return; align-content: center; padding-left: .4rem; }
.hub-workflow .register-turn, .hub-workflow .return-top { align-self: end; height: 50%; border: solid var(--wire); }
.hub-workflow .register-turn { grid-area: workers / api / upload / app; border-width: 1.5px 0 0 1.5px; border-top-left-radius: .3rem; }
.hub-workflow .register-label { grid-area: workers / api / upload / boundary; align-self: start; height: 50%; align-content: end; padding: 0 .25rem .3rem .4rem; }
.hub-workflow .register { grid-area: upload / api / stores / footer; }
.hub-workflow .footer-label { grid-area: upload / api / stores / boundary; align-content: end; padding: 0 .25rem calc(var(--bridge) + .3rem) .4rem; text-align: right; }
.hub-workflow .footer-bridge { grid-area: upload / footer / stores / chunks; align-self: end; height: var(--bridge); border: solid var(--wire); border-width: 1.5px 1.5px 0; border-radius: .3rem .3rem 0 0; }
.hub-workflow .sdk { grid-area: sdk / app / output / app-right; display: grid; grid-template: subgrid / subgrid; }
.hub-workflow .sdk strong { grid-area: sdk / app / analytics / app-right; padding: .75rem .3rem .4rem; text-align: center; }
.hub-workflow .tasks {
  grid-area: analytics / job / sdk-foot / job-right; display: grid; grid-template-rows: subgrid; list-style: none; margin: 0; padding: 0;
}
.hub-workflow .tasks li {
  position: relative; align-content: center; margin: var(--job-gap) 0; padding: .3rem clamp(.25rem, 1cqi, .6rem);
  border: 1px solid var(--rule); border-radius: .25rem; background: var(--paper);
}
.hub-workflow .analytics { grid-row: analytics; }
.hub-workflow .curation { grid-row: curation; }
.hub-workflow .training { grid-row: training; }
.hub-workflow .transform { grid-row: transform; }
.hub-workflow .tasks .transform::after { content: ""; position: absolute; left: 50%; top: calc(100% + 1px); height: var(--job-gap); border-left: 1.5px solid var(--store); }
.hub-workflow .read { grid-area: read / job-right / transform / read-rail; margin-top: -.5rem; border-right: 1.5px solid var(--store); }
.hub-workflow .read-label { grid-area: read / center / sdk / read-rail; align-content: center; padding-right: .4rem; text-align: right; }
.hub-workflow .read-branch { grid-column: job-right / read-rail; align-self: start; height: 50%; border-bottom: 1.5px solid var(--store); }
.hub-workflow .read-branch.transform { border-right: 1.5px solid var(--store); border-bottom-right-radius: .3rem; }
.hub-workflow .read-branch::after { bottom: -.5px; left: 0; translate: 0 50%; border-left: 0; border-right: 6px solid var(--store); }
.hub-workflow .return-top { grid-area: stores / app-right / read / return; border-width: 1.5px 1.5px 0 0; border-top-right-radius: .3rem; }
.hub-workflow .return-top::after { top: -.5px; left: 0; translate: 0 -50%; border-left: 0; border-right: 6px solid var(--wire); }
.hub-workflow .return-rail { grid-area: read / app-right / sdk-foot / return; border-right: 1.5px solid var(--store); }
.hub-workflow .result-upload {
  grid-area: sdk-foot / center / viewer / return; display: grid; align-content: end; margin-bottom: .7rem; padding-bottom: .35rem; text-align: center;
  border: solid var(--store); border-width: 0 1.5px 1.5px; border-radius: 0 0 .3rem .3rem;
}
.hub-workflow .db-port { grid-row: 2; grid-column-end: db-right; }
.hub-workflow .db-port:not(.up) { margin-top: -.5rem; }
.hub-workflow .db-route { display: grid; grid-template-rows: subgrid; grid-row-start: analytics; }
.hub-workflow .db-route:not(.lookup)::before { content: ""; grid-row: 1 / -2; grid-column: 1; border-left: 1.5px solid var(--wire); }
.hub-workflow .db-route .turn {
  position: relative; grid-row: -2 / -1; grid-column: 1; align-self: start; height: 50%;
  border: solid var(--wire); border-width: 0 0 1.5px 1.5px; border-bottom-left-radius: .3rem;
}
.hub-workflow .lookup { grid-column-start: lookup; }
.hub-workflow .save { grid-column-start: save; }
.hub-workflow .playback { grid-column-start: playback; }
.hub-workflow .db-route.lookup { grid-row-end: curation; grid-column-end: job; }
.hub-workflow .db-route.save { grid-row-end: training; grid-column-end: job; }
.hub-workflow .db-route.playback { grid-row-end: tail; grid-column-end: app; }
.hub-workflow .turn .label {
  --frame-inset: calc(2 * var(--rail) + var(--job-inset) + .2rem);
  position: absolute; right: var(--frame-inset); width: max-content; min-width: calc(100% - var(--frame-inset) - .35rem);
}
.hub-workflow .lookup .label { bottom: .22rem; }
.hub-workflow .save .label { top: calc(100% + .35rem); }
</style>

<figure class="hub-workflow" id="hub-workflow-managed">
  <div class="map" role="img" aria-label="Your robots log recordings. Ingestion workers upload files to your object store and register their URLs with Rerun DB. Rerun manages the database, which indexes chunks in place and scales with demand. In these SDK workflows, Rerun DB returns matching chunk locations to Analytics, and Curation saves tables and segment properties to Rerun DB. Using signed URLs, Analytics, Training, and Transformation can read the chunk data directly from storage. Transformation uploads derived recordings to storage. Rerun DB streams recordings to the Viewer.">
    <div class="deployment">
      <strong class="owner">Your robotics deployment</strong>
      <div class="node robots"><strong>Robots</strong><small>MCAP · RRD · LeRobot datasets</small></div>
      <span class="edge capture down"></span>
      <div class="node workers"><strong>Ingestion workers</strong><small>Convert and optimize</small></div>
      <span class="edge upload down">Upload</span>
      <div class="cylinder storage">
        <strong>Object storage</strong>
        <small class="files"><span><code>.rrd</code> recordings</span><span><code>.rbl</code> blueprints</span></small>
        <small class="providers">S3 · R2 · <span class="nowrap">Azure Blob</span> · GCS</small>
      </div>
      <div class="sdk">
        <strong>Rerun SDK</strong>
        <ul class="tasks">
          <li class="analytics">Analytics</li>
          <li class="curation">Curation</li>
          <li class="training">Training</li>
          <li class="transform">Transformation</li>
        </ul>
      </div>
      <span class="edge read"></span><span class="edge read-label">Read</span>
      <span class="edge read-branch analytics"></span><span class="edge read-branch training"></span><span class="edge read-branch transform"></span>
      <span class="edge return-top"></span><span class="edge return-rail"></span><span class="edge result-upload">Upload</span>
      <div class="node viewer"><strong>Rerun Viewer</strong></div>
    </div>
    <span class="edge register-turn"></span><span class="edge register-label">Register URLs</span><span class="edge register down"></span>
    <span class="edge footer-label"><span class="nowrap">Read-only</span> access</span><span class="edge footer-bridge down"></span>
    <div class="database-column">
      <div class="cylinder database">
        <strong>Rerun DB</strong><small>Managed by Rerun</small>
        <span class="index-detail">Persistent dataset indexes</span><small>Scales with demand</small>
      </div>
      <span class="edge db-port lookup"></span><span class="edge db-port save up"></span><span class="edge db-port playback"></span>
    </div>
    <span class="edge db-route lookup"><span class="turn right"><span class="label">Find chunks</span></span></span>
    <span class="edge db-route save"><span class="turn"><span class="label">Save tables<br>and properties</span></span></span>
    <span class="edge db-route playback"><span class="turn right"></span></span>
  </div>
</figure>

## From robot to dataset

A robot can write sensor data to a local file throughout a recording session.
A training job may later need only four seconds of camera and joint data from that file.
You register the whole recording file with Rerun DB, which indexes the chunks inside it.
Each chunk holds observations for one entity, with timestamps and component values in columns.
Sensors can record at different rates.
Rerun DB finds each sensor’s chunks for those four seconds.

Rerun DB registers recordings in [RRD format](../data-model/rrd-format.md).
You can use the Rerun Python SDK to convert your existing [MCAP logs](../convert/working-with-mcap.md#python-mcapreader), [LeRobot datasets](../convert/lerobot.md#converting-a-lerobot-dataset-to-rrd), or data in [other formats](../convert/open-any-file.md) to RRD.
With ROS 2, you can also [record directly to RRD](../data-model/ros-comparison.md#recording-data).

Before upload, you can [optimize a recording’s chunks](../convert/optimize-chunks.md) while preserving the recorded samples.
Merging small chunks from the same sensor gives Rerun DB fewer chunks to index.
Splitting image data from scalar measurements lets a client read the measurements on their own.
For video streams, the optimizer marks keyframes and aligns chunk boundaries with them so a reader can find where to start decoding a clip.
After uploading a batch of recordings, a worker uses the Rerun SDK to [register its URLs](onboarding.md#run-the-examples-on-rerun-db) in a Rerun DB dataset.

You grant Rerun DB read access to the recordings you want to register.
During registration, Rerun DB reads metadata from each RRD to index its schema, recording properties, and chunk locations.
For example, if you were to log the capture site as a recording property, you could find all segments from a particular location.

Keep each RRD available at its registered URL so clients can read the chunks that match their queries.
If you have additional privacy requirements, discuss them with Rerun during onboarding.

## From a query to a recording

Use Rerun DB with the SDK and Viewer to run complex queries and to clean up and organize large volumes of robotics data. <!-- TODO(RR-6462): update this Rerun and Rerun DB description to the new branding -->
For example, use the SDK to find recording sessions where a robot needed an intervention at a particular site.
Inspect the moments before each intervention in the Viewer.
For each recording you want to keep, [tag its segment](../manage/properties-and-segments.md) so a training job can select it when building a dataset.
An analytics job can also write evaluation scores to a [catalog table](../manage/catalog-tables.md).

The Viewer [loads chunks as you scrub](../visualize/performance.md#can-i-open-recordings-that-are-larger-than-ram), so you can jump straight to an intervention even in a recording too large to fit in memory.

A processing job might instead request the front-camera stream for the ten seconds leading up to each intervention.
Rerun DB uses the dataset index to locate matching chunks.
In this example, the SDK uses signed URLs to read the matching byte ranges directly from your bucket.
With the SDK’s [chunk processing API](../convert/chunk-processing-api.md), the job can transform the selected data and write the clips as new RRDs.
It uploads those files to your bucket and registers them in a training dataset.

## Preparing chunks for training

Suppose a model trains on four-second windows of camera frames and joint positions at 10 Hz.
A processing job can downsample 30 Hz video to one frame every 100 ms and sample joint positions on the same grid.
It can then rechunk each stream into four-second windows with matching boundaries.
A worker reading one such window can fetch the corresponding chunks for each sensor and skip the rest of the recording.

The [dataloader](../train/dataloader.md#training-sample-construction) assembles samples from those chunks as workers prepare batches for the GPU.
For compressed video, workers may also need frames back to the preceding keyframe, so consider keyframe spacing alongside chunk boundaries.
Compare the dataloader’s [requests per sample and video decode amplification](../train/dataloader.md#measure-pipeline-performance) across layouts, and measure batches per second to check whether workers can keep the GPU fed.

## Scaling ingestion and queries

If you register a year of archived recordings, Rerun can add indexing capacity to make them queryable sooner.
Later, when several training jobs query that dataset and read chunks from your bucket, Rerun can increase query capacity independently.
See [Scaling and performance](scaling.md) for sizing and indexing options.

## Regions and data residency

During onboarding, you and Rerun choose a region near your recordings.
Rerun DB replicates its index within that single region.
Your bucket can be in a different region or on a different cloud provider.
If your data spans regions, consider where most reads will occur, since cross-region reads add latency and may incur provider transfer charges.
See [Object stores](object-stores.md) for connection and access requirements.

<a id="server-comparison"></a>

<a id="compared-to-the-open-source-server"></a>

## Compared to Rerun DB Local

[Rerun DB Local](../manage/rerun-db-local.md) is intended for datasets that fit on a laptop. <!-- TODO(RR-6462): update this Rerun DB Local description to the new branding -->
Start there to design your datasets, write SDK queries, and build Viewer layouts.
Both expose the same API for creating and querying datasets.
Rerun develops their shared features in tandem.
When your team needs to query petabytes of recordings or run more jobs concurrently than one machine can serve, those workflows carry over to Rerun DB. <!-- TODO(RR-6462): update this Rerun DB description to the new branding -->

| | Rerun DB Local | Rerun DB |
| --- | --- | --- |
| Recording registration | Register `file://` URLs on the server’s filesystem. | Register object URLs such as `s3://` or `gs://` in a bucket Rerun DB can read. |
| Indexing | Reads local RRDs from disk and keeps dataset registrations in memory. | Maintains a persistent index of schemas and chunks across recordings. |
| Capacity | Registration and queries share one process on your machine. | Rerun can scale indexing and query capacity independently. |
| Access | Local development without sign-in. | Team members sign in through their organization. Jobs can use [expiring tokens](users-and-access.md#tokens-for-ci-and-agents) issued with `read` or `read-write` permission. |
| Operations and support | You run, monitor, and troubleshoot the server, with help available from the Rerun community. | Rerun operates and monitors the deployment and provides technical support. |
| Backups | You manage backups of your local files. | Rerun manages automated backups of the catalog metadata. You retain responsibility for the recordings in your bucket. |

- **Share local recordings on Rerun DB.**
  Upload the RRDs to your [connected bucket](object-stores.md), then use `dataset.register()` to [register their URLs in a Rerun DB dataset](onboarding.md#run-the-examples-on-rerun-db).
- **Take a subset back to your laptop.**
  For example, use [`rerun download`](../reference/cli.md#rerun-download) with the [segment URLs](../process/segment_url.md#basic-url) for recording sessions where a robot failed its task.
  Serve the downloaded RRDs with [Rerun DB Local](../manage/rerun-db-local.md#starting-the-server) to investigate the failures offline with the same queries and Viewer layouts.
