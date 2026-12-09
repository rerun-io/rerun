---
title: Components and archetypes
order: 500
description: What components, batches, and archetypes are, how columns get their names, how instances are joined, and how to pick an archetype for your data
---

A component is a named, typed column of an [entity](entities.md), and all of an entity's data is in its components.
An archetype is a named set of components that belong together.
[`Points3D`](../reference/types/archetypes/points3d.md), for example, groups positions, colors, and radii into a point cloud.

```python
rr.log("lidar", rr.Points3D(positions, colors=colors))
```

You log an archetype, and Rerun stores one component per field you set.
Here the `lidar` entity gets two: `Points3D:positions` and `Points3D:colors`.

This page covers how components are named and typed, what a batch is, what an archetype adds, and how to pick one for your data.
The [types reference](../reference/types.md) lists every built-in [archetype](../reference/types/archetypes.md), [component type](../reference/types/components.md), and [encoding](../reference/types/encodings.md).

## Components

A component has:

- **A name**, such as `Points3D:positions`: the archetype name and the field name.
  It is the name of the column in a [chunk](chunks.md).
- **A component type**, such as [`Position3D`](../reference/types/components/position3d.md), which says what the values mean.
- **An Arrow datatype**, which says how the values are stored.
  Built-in component types use a fundamental type such as `float32`, or an [encoding](../reference/types/encodings.md) such as `Vec3D`.

The archetype name is part of the component name.
`Points3D:colors` and `Boxes3D:colors` are both of type [`Color`](../reference/types/components/color.md), but they are separate columns, so different archetypes can share an entity.

In queries, the entity path comes first: `/lidar:Points3D:positions` is the entity path, the archetype, and the field.

Nothing requires an entity to have a specific set of components.
You can log any components to any entity, including your own, see [Choosing an archetype for your data](#choosing-an-archetype-for-your-data).

## Batches and instances

The value of a component in one row is always a list of values, called a _batch_.
An individual value within a batch is called an _instance_.

For convenience, archetypes accept a single value where a batch is expected, and log it as a batch of length 1.
These two calls are equivalent:

```python
rr.log("data", rr.Points3D(positions=[0.0, 0.0, 0.0]))
rr.log("data", rr.Points3D(positions=[[0.0, 0.0, 0.0]]))
```

Batches are what make point clouds, sets of bounding boxes, keypoints of a skeleton, or the joint values of a robot arm a single row of a single entity.
This is also why most archetypes have plural names, like `Points3D`.

A batch is immutable.
Instances cannot be appended to it or changed in place: to update it, log the whole batch again.

Batches map directly to Arrow, and are implemented with it: a component column is a [`ListArray`](https://arrow.apache.org/docs/format/Columnar.html#variable-size-list-layout), in which each row is a list, and that list is the batch.
The component columns of a [chunk](chunks.md#how-a-chunk-maps-to-arrow) therefore always have a list datatype, even when every row holds a single value.

## What the archetype name does

Besides being part of every column name, the archetype name selects the default [visualizer](../visualize/customize-views.md), as long as the entity has the archetype's required fields.
An entity logged with `rr.Points3D` is drawn by the `Points3D` visualizer in a 3D view without any setup.
Data under another name is still available to that visualizer if its Arrow datatype matches, but in most views you add the visualizer yourself in the UI or the [blueprint](../visualize/customize-views.md#choose-visualizers).
The exception is a time series view, which plots floating-point values logged under your own names.
See [Plot any scalar](../reference/types/views/time_series_view.md#plot-any-scalar).
The streams panel and the selection panel group an entity's components by archetype.

The archetype name is also how the [conventions](conventions.md) built on the data model find their data.
[Transforms](transforms.md) are read from the components of `Transform3D`, `Pinhole`, `CoordinateFrame`, and `InstancePoses3D`, and a [`Clear`](conventions.md#clear) from the component of `Clear`, each looked up by its full name.
The same values logged under another archetype name are ordinary columns: nothing treats them as a transform or as a clear.

## Required, recommended, and optional fields

Each archetype page sorts its fields into three groups.
**Required** fields are the core of the archetype, such as the `positions` of a `Points3D`.
The Viewer picks a default for any **recommended** or **optional** field you do not log.

Nothing checks these groups when you log.

## Instance joining

Many archetypes join their components by instance: the nth instance of one component goes with the nth instance of the others.
For `Points3D`, the nth color and the nth radius apply to the nth position.

Such archetypes have a required component that sets the number of instances.
For `Points3D` it is `positions`: its batch length is the number of points.
For the other components:

- if a batch is longer, the extra instances are ignored;
- if a batch is shorter, its last instance is repeated.

The second rule is called _clamping_.
It is what lets you log one radius for a whole point cloud:

```python
rr.log("data", rr.Points3D(positions=[[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [2.0, 2.0, 2.0]], radii=0.5))
```

Instance joining is done by each visualizer, and not every archetype uses it for every field.
[`Mesh3D`](../reference/types/archetypes/mesh3d.md) joins `vertex_colors` and `vertex_texcoords` with `vertex_positions`, but its `triangle_indices` are triplets of indices into the positions, not one value per vertex.

## Not every archetype is something you see

Most archetypes are data that a visualizer draws.
Some play a supporting role instead:

| Role | Examples |
|---|---|
| Placement | [`Transform3D`](../reference/types/archetypes/transform3d.md), [`CoordinateFrame`](../reference/types/archetypes/coordinate_frame.md), [`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md), [`ViewCoordinates`](../reference/types/archetypes/view_coordinates.md). [`Pinhole`](../reference/types/archetypes/pinhole.md) places data too, and is also drawn as a camera frustum. See [Transforms and coordinate frames](transforms.md). |
| Styling | [`SeriesLines`](../reference/types/archetypes/series_lines.md) and [`SeriesPoints`](../reference/types/archetypes/series_points.md) style the [`Scalars`](../reference/types/archetypes/scalars.md) on the same entity. [`StateConfiguration`](../reference/types/archetypes/state_configuration.md) styles the [`StateChange`](../reference/types/archetypes/state_change.md) on the same entity. |
| Interpretation | [`AnnotationContext`](../reference/types/archetypes/annotation_context.md) holds the labels and colors for class IDs and keypoint IDs. |
| Bookkeeping | [`Clear`](conventions.md#clear), [`RecordingInfo`](conventions.md#recording-properties), and the [MCAP](../convert/decoders-explained.md) archetypes. |

Most archetypes only affect the entity they are logged to.
A few also reach the entities below it in the [path hierarchy](entities.md#the-path-hierarchy), so that you log them once for a whole subtree:

- [`Transform3D`](../reference/types/archetypes/transform3d.md) and [`Pinhole`](../reference/types/archetypes/pinhole.md) apply to an entity and its children.
  See [Entity path transforms](transforms.md#entity-path-transforms).
- [`AnnotationContext`](../reference/types/archetypes/annotation_context.md) applies to an entity and its children, unless a child has its own.

## Choosing an archetype for your data

The archetype your data is stored under decides how the Viewer shows it by default and what its columns are called.

### A built-in archetype fits

The Viewer handles a built-in archetype without any setup.

When several fit, use the one that says the most about your data.
A pressure reading fits both [`Scalars`](../reference/types/archetypes/scalars.md) and [`Measurements`](../reference/types/archetypes/measurements.md), but only `Measurements` has fields for its variance and unit.

### No built-in archetype fits

Log the data under your own names.
A built-in archetype that means something else would label the columns with its own name and types.

`DynamicArchetype` groups values under an archetype name you choose, and `AnyValues` logs them without one:

| You log | Column |
|---|---|
| `rr.Points3D(positions)` | `Points3D:positions` |
| `rr.DynamicArchetype(archetype="GripperState", components={"position": 0.03})` | `GripperState:position` |
| `rr.AnyValues(confidence=0.9)` | `confidence` |

See [Send custom data](../log/custom-data.md#send-custom-data) for both helpers.

You can query these columns like any other.
A time series view plots floating-point values without a mapping.
To draw anything else in a view, point a visualizer at it with a [component mapping](../visualize/component-mappings.md).
To convert them into a built-in archetype, see [Lenses](../convert/lenses.md).

### Only part of it fits

Log that part with the built-in archetype and the rest next to it on the same entity, for example a confidence per point next to a `Points2D`:

snippet: tutorials/extra_values

## Components logged at different times

The components of an archetype do not have to be logged together.
You can log only the colors of a `Points3D` with `rr.Points3D.from_fields(colors=…)`, and leave its positions as they are.

What an entity looks like at a given time is then assembled from the latest value of each component, and instance joining applies to those values, whenever each was logged.
[Query semantics](query-semantics.md) describes how.
