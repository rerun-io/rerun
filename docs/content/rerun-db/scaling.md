---
title: Scaling and performance
order: 800
description: How to size Rerun DB for registration and queries, and choose how much of a dataset to index
---

A petabyte of existing recordings that a few people browse occasionally creates a different workload from a petabyte that grows daily and feeds many training workers.
Inside Rerun DB, writers build dataset indexes and queriers use them to locate [chunks](../data-model/chunks.md).
Indexing capacity and query capacity can grow independently.
The recordings stay in [your object store](overview.md#from-robot-to-dataset).

<figure id="writers-and-queriers" style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem">Writers and queriers scale independently</figcaption>
<img class="diagram" src="https://static.rerun.io/16056ef3fdaa7010ea4b8283e965a04e9d3048ab_diagram-scaling-components.svg" alt="Dataset queries go to Rerun DB queriers, which load persistent dataset indexes to locate matching chunks. Writers publish those indexes after reading RRD footers and recording properties from your object store.">
</figure>

## A small deployment

Suppose your team uses the Viewer to compare software versions in `lab_runs` and investigate failures in `field_runs`.
A training job reads a third [dataset](../manage/catalog-object-model.md#datasets), `training_clips`, with the [dataloader](../train/dataloader.md).

In this example, one writer indexes incoming recordings for all three datasets.
One querier uses those indexes to find chunks for both the Viewer and the training job.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem">Three datasets share one writer and one querier</figcaption>
<img class="diagram" src="https://static.rerun.io/20f6d1056ec6d5844f7e180a33d0dcec69ca7ca8_diagram-scaling-small.svg" alt="Ingestion workers register URLs. Writer 1 indexes lab_runs, training_clips, and field_runs. The Rerun SDK and Viewer ask Querier 1 to find matching chunks using the same three dataset indexes. Both processes run inside Rerun DB.">
</figure>

## Scaling reads

Several training jobs now read `training_clips` at once.
Two queriers can share these requests because both load the same dataset indexes.
Either can locate the chunks a training worker needs.
The worker reads those chunks directly from your object store.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem">Two queriers serve the same three datasets</figcaption>
<img class="diagram" src="https://static.rerun.io/8d8a8eb579f68db0a45215a9756f6f9181f5ae3e_diagram-scaling-reads.svg" alt="The SDK and Viewer query Rerun DB. Either querier can locate matching chunks in lab_runs, training_clips, or field_runs.">
</figure>

## Scaling writes

Next, your team needs to register a year of archived recordings in `training_clips`.
In the example below, one writer indexes the backfill while another continues indexing new recordings in `lab_runs` and `field_runs`.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem">Backfill and ongoing ingestion run in parallel</figcaption>
<img class="diagram" src="https://static.rerun.io/74085475b564487e1fc1cefebb6a07e4082aaa58_diagram-scaling-ingest.svg" alt="Writer 1 indexes new recordings in lab_runs and field_runs. Writer 2 indexes archived recordings in training_clips. Querier 1 serves the first two datasets. Queriers 2 and 3 share queries for training_clips.">
</figure>

Partitioning lets multiple writers index a single dataset in parallel.
For the larger backfill shown below, the `training_clips` index has two *partitions*, each covering a different set of recordings.
Your ingestion workers keep registering recordings with the same dataset.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem">Two writers index <code>training_clips</code> in parallel</figcaption>
<picture><source media="(max-width: 480px)" srcset="https://static.rerun.io/65b4816b72459c65f5cae99743ca8b6b47c2d609_diagram-scaling-partitions-compact.svg"><img class="diagram" src="https://static.rerun.io/55add7156d549eb89f96f5d9f78c2b3c4468d225_diagram-scaling-partitions.svg" alt="Ingestion workers register recording URLs with Rerun DB. Writer 1 indexes lab_runs and field_runs. Writer 2 indexes partition 1 of training_clips, and Writer 3 indexes partition 2."></picture>
</figure>

## Reading a partitioned dataset

Training jobs still query `training_clips` as one dataset.
Queriers locate matching chunks across its partitions.
The diagram shows two queriers sharing requests for each training partition, while one querier serves both `lab_runs` and `field_runs`.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<figcaption style="margin:0 0 .65rem">Two queriers per <code>training_clips</code> partition serve concurrent reads</figcaption>
<picture><source media="(max-width: 480px)" srcset="https://static.rerun.io/51cc8ebbaf33f15f942f0eb196fff33d2b02934b_diagram-scaling-concurrent-compact.svg"><img class="diagram" src="https://static.rerun.io/5069e7f73691522c762e6ad6d18c25a7ff0681d8_diagram-scaling-concurrent.svg" alt="The SDK and Viewer ask Rerun DB to find matching chunks. Querier 1 serves both lab_runs and field_runs. For training_clips, queriers 2 and 3 serve partition 1 and queriers 4 and 5 serve partition 2."></picture>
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
