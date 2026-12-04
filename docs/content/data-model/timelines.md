---
title: Timelines and static data
order: 400
description: What a timeline is, the three index types, the built-in timelines, how a row can sit on several timelines at once, and what static data is
---

A timeline is a named index that orders the rows of a recording, such as a frame number or a sensor timestamp.
Each timeline is stored as an index column in a [chunk](chunks.md), and every row has one position on each timeline of its chunk.
This page covers how timelines are created, the types of index they can hold, how several timelines coexist, and what happens to data that has no timeline: static data.

## Several timelines at once

A recording can have any number of timelines, and a row can sit on several of them at once.
For example, one camera image can have a frame number, a capture time, and the time it was logged.
You choose which timeline to view or query by.

In the SDK, `set_time` (Python reference: [`set_time`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.set_time)) sets the position on a timeline for the `log` calls that follow:

snippet: tutorials/timelines_example

The points above are on the timelines `frame_idx` and `sensor_time`, and on the built-in `log_time` timeline.

The logging SDK can create two timelines for you:

* `log_time`: a timestamp timeline with the time of the log call.
  Enabled by default; opt out with the `RERUN_LOG_TIME` environment variable or `set_log_time_enabled`.
* `log_tick`: a sequence timeline with the sequence number of the log call.
  Disabled by default; opt in with the `RERUN_LOG_TICK` environment variable or `set_log_tick_enabled`.

With [`send_columns`](../log/send-data.md#send-entire-columns-at-once), you pass the index columns yourself, and no timeline is added for you.

## Index types

A timeline has one of three index types, all stored as 64-bit integers:

* **Sequence:** an integer without a unit, such as a frame number or a step count.
* **Timestamp:** nanoseconds since the Unix epoch.
* **Duration:** nanoseconds.

snippet: concepts/indices

There are no floating-point timelines, and no custom units.
Timestamps and durations given as floats, in seconds, are converted to integer nanoseconds.
To index data by something that is not time, such as distance traveled or a rotation angle, scale it to an integer and use a sequence timeline:

```python
rr.set_time("distance_mm", sequence=round(distance_m * 1000))
```

## Timelines are independent

A row is only on the timelines it was logged with.
Data logged while only `frame_idx` is set does not exist on `sensor_time`, and a query on `sensor_time` does not return it.

`reset_time` clears the timelines set so far, which lets you log different data on different timelines:

snippet: concepts/different_data_per_timeline

On one timeline the points are blue, on the other they are red.

## Events

An _event_ is one row placed on a timeline: one or more component batches logged at one position.
In the Viewer, the time panel shows the events of each entity over time.

<picture>
  <img src="https://static.rerun.io/event/57255c0552d76ca2837c2e9581a4dc3534b105a5/full.png" alt="Time panel streams for a scalar entity, with a tooltip on the Scalar component row reporting 5 events and a value">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/event/57255c0552d76ca2837c2e9581a4dc3534b105a5/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/event/57255c0552d76ca2837c2e9581a4dc3534b105a5/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/event/57255c0552d76ca2837c2e9581a4dc3534b105a5/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/event/57255c0552d76ca2837c2e9581a4dc3534b105a5/1200w.png">
</picture>

## Static data

Data logged without any timeline is _static_.
Static data is valid on every timeline, at every time.

This includes timelines that do not exist yet when the data is logged.
Static data suits what does not change over a recording: a camera calibration, a [coordinate frame](transforms.md), the mesh of a robot, an [annotation context](../reference/types/archetypes/annotation_context.md).

In the SDK, you log static data by passing `static=True` to `log`:

snippet: concepts/static/log_static

With `send_columns`, leaving out the index columns has the same effect:

snippet: concepts/static/send_static

In storage, it is a [chunk without any index column](chunks.md#static-data).

When a component of an entity has both static and temporal data, the static value takes precedence at every time, see [Query semantics](query-semantics.md#static-data).

### When to use static data

**To set the scene.**
Some data is not part of what was captured, but sets the scene for it, such as a street mesh under the cars you log.

**To log large data once, and move it many times.**
Log a mesh, a point cloud, or an image once as static, and log only its pose over time:

```python
rr.log("robot/body", rr.Asset3D(path="robot.glb"), static=True)

for t, pose in enumerate(poses):
    rr.set_time("frame", sequence=t)
    rr.log("robot/body", rr.Transform3D(translation=pose.translation, quaternion=pose.quaternion))
```

To draw several copies of the mesh within one entity, use [instancing](transforms.md#instancing): log [`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md) with one pose per copy.
Sharing one logged mesh between _different_ entities is [not supported yet](../development/roadmap.md#missing-features): log it on each entity that needs it.

### Logging static data again

Temporal data accumulates: every value logged on a timeline can be queried at its time.
Static data has no time to be queried at, so a query can only return one static value for a component of an entity: the last one logged.

The following snippet logs ten images as static data to the same entity, and only the last one can be queried:

snippet: concepts/static/log_static_10x

The nine others are shadowed, not deleted: they are still in the recording, and in any `.rrd` file saved from it.
