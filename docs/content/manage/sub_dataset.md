---
title: Creating sub-datasets
order: 500
description: Reference a subset of an existing dataset without copying
---

When experimenting with new features it's often practical to work with a subset of data without modifying the original.
A sub-dataset references the same underlying RRD files so no data is copied.

The dependencies in this example are contained in `rerun-sdk[all]`.

## Setup

The example opens the source dataset in Rerun DB Local.
To use your own deployment, [connect to Rerun DB](../rerun-db/onboarding.md#run-the-examples-on-rerun-db) and open the source dataset by name.

snippet: howto/sub_dataset[setup]

## Helper function

The source dataset's [manifest](catalog-object-model.md#segment-table-and-manifest) has one row for each layer of each segment, with the URL of the layer's file.
Read the URLs and layer names of the selected segments from it, and register them to a new dataset.
The helper registers each file under its recording ID, so it does not carry over a segment that was [registered under another segment ID](layers.md#how-can-i-register-a-recording-under-another-segment-id).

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
