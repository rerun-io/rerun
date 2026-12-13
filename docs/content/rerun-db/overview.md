---
title: Overview
order: 0
description: How Rerun DB indexes recordings in your object storage for visualization, queries, and training at scale
---

Rerun DB is a managed database for robotics and physical AI data. <!-- TODO(RR-6462): update this Rerun DB description and the architecture diagram below (`db_architecture` in `scripts/docs_diagrams/diagrams_db.py`) to the new branding -->
From your first recording to petabytes of data, the files stay in your object storage.
Rerun DB indexes the [chunks](../data-model/chunks.md) inside each recording so the Viewer and SDK can find the sensors and time ranges you need.
Rerun [scales indexing and query capacity independently](scaling.md#writers-and-queriers) as your workload grows.

<a id="connect-to-hub"></a>
<a id="run-the-examples-on-hub"></a>
<a id="connect-to-rerun-db"></a>
<a id="run-the-examples-on-rerun-db"></a>

Follow [Onboarding](onboarding.md) to set up your deployment, [connect to Rerun DB](onboarding.md#connect-to-rerun-db), or [run the SDK example](onboarding.md#run-the-examples-on-rerun-db).

<figure id="hub-workflow-managed" style="width:fit-content;max-width:100%;margin:1.5rem auto">
<img class="diagram" src="https://static.rerun.io/69de9072535fd4cc9280f80c55f276cc451fec4d_diagram-db-architecture.svg" alt="Your robots log recordings. Ingestion workers upload files to your object store and register their URLs with Rerun DB. Rerun manages the database, which indexes chunks in place and scales with demand. In these SDK workflows, Rerun DB returns matching chunk locations to Analytics, and Curation saves tables and segment properties to Rerun DB. Using signed URLs, Analytics, Training, and Transformation can read the chunk data directly from storage. Transformation uploads derived recordings to storage. Rerun DB streams recordings to the Viewer.">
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
