---
title: Query and Transform
order: 7
description: Dataframe queries, image and video queries, and reshaping data with lenses
index: true
---

The Rerun SDK connects to a [catalog](catalog.md) server, which allows you to store, retrieve, and query over large amounts of data, and integrates with the SDK so you can browse and inspect the data visually.

The Rerun SDK includes Rerun DB Local, a simplified catalog server that is API compatible with [Rerun DB](catalog/rerun-db.md), our commercial managed offering for production deployments. <!-- TODO(RR-6462): update this Rerun DB description to the new branding -->
The examples in this section use Rerun DB Local so that you can run them locally, and they also run against Rerun DB (see [Run the examples on Rerun DB](catalog/rerun-db.md#run-the-examples-on-rerun-db)).
See [Rerun DB Local](catalog/rerun-db-local.md) for how it stores data and serves datasets larger than RAM.

New to querying?
Start with the [Query and Transform tutorial](query-and-transform/tutorial.md), or see [Query data out of Rerun](catalog/get-data-out.md) for launching and connecting to the server.
