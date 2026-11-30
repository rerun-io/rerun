---
title: ViewCoordinates in the 2D view
hidden: true
type: feature
---

### `ViewCoordinates` in the 2D view

The `axes` of `SpatialInformation` now also work in the 2D view, where they set whether X points left or right and whether Y points up or down.

For example, `rrb.Spatial2DView(spatial_information=rrb.SpatialInformation(axes=rr.ViewCoordinates.for_2d(x="right", y="up")))` shows +Y pointing up, like in a plot. See the [Spatial2DView reference](../reference/types/views/spatial2d_view.md).

The rulers follow the axes and lie along the edges where X and Y are lowest.
