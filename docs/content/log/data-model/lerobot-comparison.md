---
title: Comparison with LeRobot
order: 950
description: How LeRobot datasets, episodes, and features map onto the Rerun data model
---

[LeRobot](https://huggingface.co/docs/lerobot) is a robot-learning library from Hugging Face, with policies, training code, hardware drivers, and a dataset format for sharing robot data on the Hugging Face Hub.
Rerun is already part of the LeRobot ecosystem: LeRobot uses it to show data while recording, teleoperating, and visualizing datasets.
Rerun does not replace the policies or the training code.
It imports LeRobot datasets, and has its own dataloader that trains directly from recordings in a catalog:

- **Import:** open a dataset in the Viewer, or convert its episodes to RRD, see [Working with LeRobot datasets](../../ingest/lerobot.md).
- **Curate:** register episodes as datasets in a catalog, and [select the spans to train on](../../query-and-transform/dataframes/spans.md#select-spans-for-training).
- **Train:** stream data from a catalog into PyTorch using [Rerun's dataloader](../../train/dataloader.md), without an export step.
- **Export, if needed:** turn recordings into a LeRobot dataset, for example to share it on the Hugging Face Hub.
  This resamples every stream to one rate, see [Export recordings to LeRobot datasets](../../train/lerobot_export.md).

The key difference is how data is stored.
A LeRobot dataset holds rows at one fixed sampling rate, while Rerun keeps every stream at its own rate in column chunks and builds training samples when you load them, see [Fixed-rate rows vs column chunks](#fixed-rate-rows-vs-column-chunks).

Training is only one stage of robotics development.
Rerun covers the whole data lifecycle, from logging and recording on the robot, through curating and querying, to training.
It also integrates well into the ROS ecosystem, see [Comparison with ROS](ros-comparison.md).

<div class="d2-diagram">
  <img class="d2-dark" src="https://static.rerun.io/8019d21223097c1b18a62b195ea4289e1068fdb2_diagram-lerobot-dark.svg" alt="Robot data and LeRobot datasets become one .rrd recording per episode, registered to a catalog that serves queries and the dataloader, and can be exported back to a LeRobot dataset">
  <img class="d2-light" src="https://static.rerun.io/bca436abf84e99c41dfd25b1db85bf3c197bd501_diagram-lerobot-light.svg" alt="Robot data and LeRobot datasets become one .rrd recording per episode, registered to a catalog that serves queries and the dataloader, and can be exported back to a LeRobot dataset">
</div>

## Concept mapping

Many LeRobot concepts have a counterpart in Rerun, for example:

| LeRobot | Rerun |
| --- | --- |
| Dataset, for example on the Hugging Face Hub | [Dataset](../../catalog/catalog-object-model.md#datasets) on the [open-source catalog server](../../catalog/oss-server.md) or [Rerun Hub](../../catalog/hub.md) |
| Episode | [Recording](recordings.md), registered as a segment of a dataset |
| `frame_index`, `timestamp` | [Timelines](timelines.md) |
| Feature, such as `observation.state` | [Entity](entity-component.md) with an [archetype](archetypes.md), such as `Scalars` or `VideoStream` |
| Task and subtask (language instructions) | [`TextDocument`](../../reference/types/archetypes/text_document.md) at `/task` and `/subtask` |
| `fps` | No equivalent: each stream keeps its own rate |
| Normalization statistics in `meta/stats.json` | Kept as a [dataset asset](../../catalog/catalog-object-model.md#assets) with `LeRobotReader.metadata()`, or computed with a [query](../../query-and-transform/dataframes.md) |

For exactly how each feature is converted, see [the data model section of Working with LeRobot datasets](../../ingest/lerobot.md#data-model).

## Fixed-rate rows vs column chunks

A LeRobot dataset is shaped for training.
All streams share a fixed sampling rate, the dataset's `fps`, so each row is one frame with a value for every feature.
Data from a robot rarely arrives that way, so getting it into a LeRobot dataset means resampling every stream to one rate.
That drops the original timestamps and, for faster sensors, the samples in between, and changing the rate later means exporting the dataset again.

Rerun stores recordings as [chunks](../chunks-and-rrd/chunks.md) in the [RRD format](../chunks-and-rrd/rrd-format.md): Arrow tables with one column per component, covering one entity over a range of time.
This combines the best of both:

- **The raw recording is kept:** every stream at its own rate, with its original timestamps, and gaps where a sensor sent nothing.
- **Training reads it directly:** the [Rerun dataloader](../../train/dataloader.md) reads only the columns and time ranges a sample needs, aligns the streams for each sample at query time, and gathers action chunks and history with a [`window`](../../train/dataloader.md#action-chunks-and-history-via-window).
- **Queries see the original data:** [dataframe](../../query-and-transform/dataframes.md) and [SQL](../../catalog/get-data-out.md#querying-with-sql) queries run on every sample at its own timestamp, across all recordings in a dataset.
  For example, find the episodes where a sensor dropped out, or compare commanded and measured joint positions at full rate.

There is no export step before training when using Rerun's dataloader.
Changing the rate, the window, or the alignment is a change to how you [describe a sample](../../train/dataloader.md#describe-a-sample), and the same recordings can serve several policies.
To share data on the Hugging Face Hub or to use LeRobot's own tooling, you can still [export recordings to a LeRobot dataset](../../train/lerobot_export.md).

## Episodes and segments

In LeRobot v3.0, episodes are packed together into shared parquet and video files, and the dataset metadata records which part of each file belongs to which episode.
In Rerun, each episode is stored once as its own recording, and registered as a [segment](../../catalog/catalog-object-model.md#datasets) of a dataset.
Queries still run across the whole dataset, but you can also view, replace, or extend a single episode on its own.
To add data to an episode later, such as annotations or model predictions, register it as an extra [layer](../../catalog/layers.md) instead of rewriting the dataset.

## Related

- [Working with LeRobot datasets](../../ingest/lerobot.md)
- [Export recordings to LeRobot datasets](../../train/lerobot_export.md)
- [Train PyTorch models with Rerun](../../train/dataloader.md)
- [Time-align data](../../query-and-transform/dataframes/time_alignment.md)
- [Comparison with ROS](ros-comparison.md)
