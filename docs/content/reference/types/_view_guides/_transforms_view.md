---
title: Transforms view guide
description: Inspect and debug the transform trees of a recording
hidden: true
---

Use a Transforms view to inspect the [transform frames](../../../data-model/transforms.md) of a recording and how they are connected.
It is useful for finding out why an entity is not shown where you expect, or not shown at all.

## Data for this view

The view shows every `Transform3D`, `Pinhole`, and `CoordinateFrame` of the recording.

## Debug transform trees

The view shows the tree structure of the transforms, including trees that are not connected to each other, and lets you inspect the latest stored values of each frame node or transform edge.

Hovering or selecting a frame or transform highlights the entities it relates to in the other views (e.g. a robot mesh), and hovering or selecting an entity elsewhere highlights its frame and transforms.

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/487536d0ce55dd3eef86f96ad7328db7de47e458_transforms-view.mp4" type="video/mp4" />
</video>

Add the Transforms view with the "+" button in the blueprint panel, or from code with `rrb.TransformsView()`.
Its properties choose which frames to show (implicit, named, unlinked, or all), whether to show static or temporal transforms, and whether the trees grow horizontally or vertically.

## Related

Agents inspect the same graph with `viewer_get_transform_graph`, which returns a JSON snapshot of it, including frame connections and optional transform values.
See the [agent panel](../../../agents/agent-panel.md) and the [Viewer's MCP server](../../../agents/mcp.md#inspecting-transforms).
