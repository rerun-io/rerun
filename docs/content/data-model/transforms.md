---
title: Transforms and coordinate frames
order: 900
description: Model spatial relationships with transforms, poses, and coordinate frames
---

<!-- Figma file for diagrams in this article: https://www.figma.com/board/PTwJKgi9kQOqG7ZgzdhrDL/Transforms-doc-page-graphs?t=fWkOGxxn6mZkkCON-1 -->

Transforms are the convention by which Rerun places entities in space relative to each other.
They are ordinary [components](components-and-archetypes.md), logged with a few [archetypes](../reference/types/archetypes.md#transforms), and the Viewer resolves them to draw every entity of a view in a common space.
This page covers how transforms relate coordinate frames, the two ways to name those frames, and the other archetypes that take part.

## Transform frames

Every entity is in a _transform frame_, and a [`Transform3D`](../reference/types/archetypes/transform3d.md) says how a child frame relates to its parent frame through translation, rotation, and scaling.
There are two ways to say which frames a transform relates:

- **[Entity path transforms](#entity-path-transforms)** use the [path hierarchy](entities.md#the-path-hierarchy): each entity has a frame of its own, and a transform relates it to the frame of its parent path.
- **[Named transform frames](#named-transform-frames)** are explicit: you name the frames, as in ROS' [tf2](https://wiki.ros.org/tf2), and say which frame each entity is in.

Both are the same mechanism, see [How the two kinds relate](#how-the-two-kinds-relate).

Transforms follow the usual [query semantics](query-semantics.md): at any time, the latest transform logged at or before that time is used, without interpolation.

### Entity path transforms

The simplest way to use transforms is through the entity path hierarchy, where each transform describes the relationship between an entity and its parent path.
By default, all entities are connected via identity transforms.

snippet: concepts/transform3d_hierarchy_simple

In this hierarchy:
- The `sun` entity exists at the origin of its own coordinate system
- The `sun/planet` transform places the planet 6 units from the sun, along the x-axis
- The `sun/planet/moon` transform places the moon 3 units along x away from the planet

This creates a transform hierarchy where transforms propagate down the entity tree. The moon's final position in the sun's coordinate system is 9 units away (6 + 3),
because the transforms are applied sequentially.

### Named transform frames

While entity path hierarchies work well for many cases, sometimes you need more flexibility in organizing your transforms.
In particular, for anyone familiar with ROS, we recommend using named transform frames as it allows you to model
your data much closer to how it would be defined when using ROS' [tf2](https://wiki.ros.org/tf2) library.

By explicitly specifying transform frames, you can decouple spatial relationships from the entity hierarchy.

Instead of relying on entity path relationships, each entity is first associated with a named transform frame using
the [`CoordinateFrame`](../reference/types/archetypes/coordinate_frame.md) archetype.

The geometric relationship between two transform frames is then determined by logging [`Transform3D`](../reference/types/archetypes/transform3d.md)
with `child_frame` and `parent_frame` parameters set to their respective names.

snippet: concepts/transform3d_hierarchy_named_frames

Note that unlike in ROS, you can log your transform relationship on _any_ entity.

> [!NOTE]
> A current limitation to this is that once a `Transform3D` (or `Pinhole`) relating two frames has been logged to an entity, this particular relation may no longer be logged on any other entity.
> An exception to this rule is [static data](chunks.md#static-data): if you log a frame to frame relationship on an entity as static, you can later on use a different entity for temporal information.
> This is useful to specify "default" transforms without yet knowing what timeline and paths are going to be used for temporal transforms.

Static transforms between named frames add up.
Logging a static component again normally [replaces the previous value](query-semantics.md#static-data), but each static `Transform3D` or `Pinhole` with named frames adds its frame relationship, like a static transform broadcaster in ROS.


Named transform frames have several advantages over entity path based hierarchies:
* topology may change over time
* association of entities with coordinate frames is explicit and may change over time (it can also be [overridden via blueprint](../visualize/customize-views.md))
* several entities may be associated with the same frame
* frees up entity paths for semantic rather than geometric organization

### One parent per frame

A transform frame has exactly one parent at any point in time. This is the same convention that ROS' [tf2](https://wiki.ros.org/tf2) uses.

A transform relationship is identified by its `child_frame`.
Logging another `Transform3D` with the same `child_frame` but a different `parent_frame` therefore does not add a second relationship, it replaces the existing one:

```python
rr.log("tf", rr.Transform3D(parent_frame="first_parent", child_frame="child"))
rr.log("tf", rr.Transform3D(parent_frame="second_parent", child_frame="child"))
```

Both calls are part of the recording. `child` has `first_parent` as its parent up to the second call, and `second_parent` from there on.
Since transforms are resolved for a single point in time, `first_parent` and `child` end up unrelated as soon as the time cursor is past the second call.

This structure can make expressing a transform with two natural parents a bit unintuitive. Typically, it is best to invert one of the two relationships instead and use `relation=ChildFromParent`:

snippet: concepts/transform_frames[two_parents]

`first_parent` now stays connected and all three frames can be transformed into each other.

### How the two kinds relate

Entity path transforms use the same transform frame system as named frames.
For each entity path, an associated transform frame with the prefix `tf#` is automatically created:
for example, an entity `/world/robot` gets frame `tf#/world/robot`.

Path based hierarchies are then established by defaults the Viewer uses (also referred to as fallbacks):
Given an entity `/world/robot`:
* if no `CoordinateFrame::frame` is specified, it automatically defaults to `tf#/world/robot`
* if no `Transform3D::child_frame` is specified, it automatically defaults to `tf#/world/robot`
* if no `Transform3D::parent_frame` is specified, it automatically defaults to the parent's implicit frame, `tf#/world`

The only special properties these implicit frames have over their named counterparts is that they
have implicit identity relationships.

#### Example

Given these entities:

snippet: concepts/transform_frames[implicit]

Rerun will interpret this _as-if_ it was logged with the named transform frames like so:

snippet: concepts/transform_frames[implicit_as_if]

<img class="diagram" src="https://static.rerun.io/c9881b889bcef224d3fa377b315f086cd1f67a08_diagram-transform-frames-implicit.svg" alt="Entities /robot, /robot/arm and /robot/arm/gripper, each linked to its implicit tf# frame, with the frames chained from child to parent">

#### Mixing named and implicit transform frames

We generally do not recommend mixing named and implicit transform frames since it can get confusing,
but it is supported.

Example:

snippet: concepts/transform_frames[mixed]

<img class="diagram" src="https://static.rerun.io/033c8d51bf59eb384b09e7603a92b8a0a055905b_diagram-transform-frames-mixed.svg" alt="Entity /robot linked to its implicit frame tf#/robot, and entities /arm and /gripper both linked to the named frame arm_frame, a child of tf#/robot">

## Other transform types

### Pinhole projections

In Rerun, pinhole cameras are not merely another archetype that can be visualized,
they are also treated as spatial relationships that define projections from 3D spaces to 2D subspaces.
This unified approach allows the Viewer to handle both traditional 3D-to-3D transforms and 3D-to-2D projections.

The [`Pinhole`](../reference/types/archetypes/pinhole.md) archetype defines this projection relationship through its intrinsic matrix (`image_from_camera`) and resolution.
Both implicit & named coordinate frames are supported, exactly as on [`Transform3D`](../reference/types/archetypes/transform3d.md).

With the right setup, pinholes enable these visualizations:
* the pinhole glyph itself in 3D views
* 2D in 3D: all 2D content that is part of the pinhole's transform subtree
* 3D in 2D: if the pinhole is at the origin of the view, 3D objects can be projected through pinhole camera into the view.
    * Both the [nuscenes](https://github.com/rerun-io/rerun/tree/main/examples/python/nuscenes_dataset) and [arkit](https://github.com/rerun-io/rerun/tree/main/examples/python/arkit_scenes) examples make use of this

A transform frame relationship can have both a `Pinhole` and a regular `Transform3D` (in this context often regarded as the camera extrinsics).
Both are used: the `Transform3D` places the camera in the parent space, and the `Pinhole` projects from the camera's 3D space onto the 2D image.
So when going from the parent 3D space to the image, the regular transform is applied first, then the projection.

#### Example: 3D scene with 2D projections

Here's how to set up a 3D scene with pinhole cameras that create 2D projections:

In this example, the 3D objects (box and points) are automatically projected into the 2D camera view,
demonstrating how Rerun's transform system handles the spatial relationship between 3D world coordinates
and 2D image coordinates through pinhole projections.

snippet: archetypes/pinhole_projections

<picture data-inline-viewer="snippets/archetypes/pinhole_projections">
  <img src="https://static.rerun.io/pinhole-projections/2d4ceba3d54473baaf77a688ceca434c2af5d1ff/full.png" alt="3D view of colored spheres, a translucent red box, and a checkerboard pinhole camera, beside the 2D camera view of their projection">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/pinhole-projections/2d4ceba3d54473baaf77a688ceca434c2af5d1ff/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/pinhole-projections/2d4ceba3d54473baaf77a688ceca434c2af5d1ff/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/pinhole-projections/2d4ceba3d54473baaf77a688ceca434c2af5d1ff/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/pinhole-projections/2d4ceba3d54473baaf77a688ceca434c2af5d1ff/1200w.png">
</picture>


### View coordinates

[`ViewCoordinates`](../reference/types/archetypes/view_coordinates.md) describes an orientation convention by specifying the directions in which the positive X, Y, and Z axes point.
It controls camera and view orientation.

For a 3D view, [`SpatialInformation.axes`](../reference/types/views/spatial3d_view.md) controls the eye orientation, navigation, and default grid plane.
A logged `ViewCoordinates` archetype provides the default value for 3D views whose origin is at or below that entity.
The view uses the value at its origin or the closest ancestor, so logging `rr.log("/", rr.ViewCoordinates.RIGHT_HAND_Z_UP, static=True)` applies to all 3D views unless a view overrides it in its blueprint.
If no archetype value is found, the view uses `camera_xyz` from the closest ancestor pinhole, followed by `RFU` as the final fallback.
This orientation does not change logged transforms.

For a [`Pinhole`](../reference/types/archetypes/pinhole.md), `camera_xyz` controls the camera orientation and projection direction.
The default is `RDF`: +X is right, +Y is down, and +Z is forward.
Changing `camera_xyz` reorients the camera frustum, projected depth data, and the projection of 3D content into the camera view.
See the [`Pinhole` reference](../reference/types/archetypes/pinhole.md) for an example with a non-default camera orientation.

For a 2D view, [`SpatialInformation.axes`](../reference/types/views/spatial2d_view.md) sets whether X points left or right and whether Y points up or down on screen.
By default, the view uses a `ViewCoordinates` logged on the entity of its target frame.
For example, `rr.log("plot", rr.ViewCoordinates.RUB, static=True)` makes +Y point up in a 2D view with origin `plot`.
The view doesn't search parent entities.
If there is no `ViewCoordinates`, or X doesn't point left or right or Y doesn't point up or down, X points right and Y points down, like image coordinates.

### Pose transforms

[`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md) defines geometric poses relative to an entity's transform frame.
Unlike with [`Transform3D`](../reference/types/archetypes/transform3d.md), poses do not propagate through the transform hierarchy
and can store an arbitrary amount of transforms on the same entity.

For an entity that has both [`Transform3D`](../reference/types/archetypes/transform3d.md)
(without `child_frame`/`parent_frame`) and `InstancePoses3D`,
the [`Transform3D`](../reference/types/archetypes/transform3d.md) is applied first
(affecting the entity and all its children), then [`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md)
is applied only to that specific entity.
(This is consistent with how entity hierarchy based transforms translate to transform frames.)

#### Instancing

Rerun's [`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md) archetype is not only used
to model poses relative to an Entity's frame, but also for repeating (known as "instancing") visualizations on the same entity:
most visualizations will show once for each transform on [`InstancePoses3D`](../reference/types/archetypes/instance_poses3d.md)
in the respective place.

snippet: archetypes/mesh3d_instancing

<picture data-inline-viewer="snippets/archetypes/mesh3d_instancing">
  <img src="https://static.rerun.io/mesh3d_leaf_transforms3d/f13ff243f0f2c9bc2c21b74b7d991fb9437f8e65/full.png" alt="3D view of a rainbow-colored pyramid mesh instanced four times inside a single translucent magenta box">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/mesh3d_leaf_transforms3d/f13ff243f0f2c9bc2c21b74b7d991fb9437f8e65/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/mesh3d_leaf_transforms3d/f13ff243f0f2c9bc2c21b74b7d991fb9437f8e65/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/mesh3d_leaf_transforms3d/f13ff243f0f2c9bc2c21b74b7d991fb9437f8e65/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/mesh3d_leaf_transforms3d/f13ff243f0f2c9bc2c21b74b7d991fb9437f8e65/1200w.png">
</picture>

In this example, the mesh at `"shape"` is instantiated four times with different translations and rotations.
The box at `"shape/box"` is not affected by its parent's instance poses and appears only once.

## Rotation conventions and precision

- **Quaternions are `xyzw`**, with the scalar last: `rr.Quaternion(xyzw=[x, y, z, w])`.
  Libraries such as Eigen or ROS messages may store them in a different order, so check before passing them on.
- **There are no Euler angles.**
  Convert them yourself, e.g. with `scipy.spatial.transform.Rotation.from_euler("xyz", angles).as_quat()` (which also returns `xyzw`).
  You can also use `rr.RotationAxisAngle(axis=…, degrees=…)` or a 3×3 matrix (`mat3x3`).
- **Order of operations:** the components of `Transform3D` are applied in the reverse order they are listed: `mat3x3` first, then `scale`, then the rotation, then `translation`.
- **Transforms are 32-bit floats.**
  All transform values (translation, rotation, scale, and matrices) are stored as `Float32`, so 64-bit values are converted when logged.
  Very large coordinates, such as GPS or UTM positions, lose precision and can make the scene jitter.
  Subtract a local origin before logging so the values stay small.
  64-bit transforms are [not supported yet](../development/roadmap.md#missing-features).

## Who resolves transforms

Transforms are resolved by the Viewer, not by queries.
A [query](query-semantics.md) returns the `Transform3D` and `Pinhole` components as they were logged, and no SDK API returns the final pose of an entity in the world, which is the composition of all transforms up the tree.

To get composed poses:

- Query the logged `Transform3D` and `Pinhole` columns with the [dataframe API](../process/get-data-out.md), and compose the transforms yourself.
- Ask a running Viewer with `rerun.Viewer.get_transform_graph()`.
  It returns the frames and the latest _direct_ parent-child edges at the Viewer's current time, not composed world poses.

## Showing and debugging transforms

- To draw the axes of a transform in a 3D view, see [Show transform axes](../reference/types/views/spatial3d_view.md#show-transform-axes).
- To inspect the transform trees of a recording, use the [Transforms view](../reference/types/views/transforms_view.md), or ask an agent from the [agent panel](../agents/agent-panel.md) or through the [Viewer's MCP server](../agents/mcp.md#inspecting-transforms).
