---
title: Creating sub-datasets
order: 500
description: Reference a subset of an existing dataset without copying
---

When experimenting with new features it's often practical to work with a subset of data without modifying the original.
A sub-dataset references the same underlying RRD files so no data is copied.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/overview.md#run-the-examples-on-rerun-db)).

The dependencies in this example are contained in `rerun-sdk[all]`.

## Setup

Simplified setup to launch the local server for demonstration.
In practice you'll connect to your Rerun DB server, such as Rerun DB.

snippet: howto/sub_dataset[setup]

## Helper function

Query the source dataset's storage [manifest](catalog-object-model.md), the list of file URLs per (segment, layer) pair, and re-register them into a new dataset.

snippet: howto/sub_dataset[create_sub_dataset]

## Selecting segments

Select segments by any criteria — a hardcoded list, a slice, or a filtered query based on segment properties or metadata joins.

snippet: howto/sub_dataset[select_segments]

## Creating the sub-dataset

snippet: howto/sub_dataset[create]

## Verifying the result

snippet: howto/sub_dataset[verify]

## Cleanup

Delete the sub-dataset when it is no longer needed.
This only removes the dataset entry from the catalog. The underlying RRD storage is not affected.

snippet: howto/sub_dataset[cleanup]
