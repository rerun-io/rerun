---
title: 2D view guide
description: Inspect images and 2D geometry
hidden: true
---

Use a 2D view to inspect images alongside points, bounding boxes, and lines.
It is useful for checking detections, segmentation results, and keypoints against the source image.

## Data for this view

Use images and 2D geometry such as points, boxes, line strips, and segmentation images.

## Configure the view

### Background and visible bounds

Set `background` to change the background color and `visual_bounds` to choose the visible region.
By default the view letterboxes the visual bounds, so more of the scene may be visible along one axis.
Set `fit="stretch"` on the visual bounds to fill the view with exactly the visual bounds.

See the [example](../views/spatial2d_view.md#example) below for a configuration example.

### Show history

See [Show history in 2D and 3D](../../../visualize/customize-views.md#show-history-in-2d-and-3d).

## Common tasks

### XY plots (Y against something other than time)

The X axis of a time series view is always a timeline.
To plot Y against another value, for example a trajectory or a phase plot, log the points as [`Points2D`](../archetypes/points2d.md) or [`LineStrips2D`](../archetypes/line_strips2d.md) and show them in a 2D view:

snippet: views/spatial2d_xy_plot

By default the Y axis points down, like in images.
Set `axes` in `SpatialInformation` to [`ViewCoordinates.RUB`](../components/view_coordinates.md) to point Y up, and turn on `rulers` to show the scene coordinates along the edges of the view.

If X and Y have very different ranges, set `fit="stretch"` to stretch the visual bounds over the whole view, scaling each axis on its own.
Points and line widths stay round.

```python
import rerun.blueprint as rrb

rrb.Spatial2DView(origin="xy_plot", visual_bounds=rrb.VisualBounds2D(fit="stretch"))
```

### Covariance ellipses in 2D

[`Ellipses2D`](../archetypes/ellipses2d.md) draws ellipses aligned with the X and Y axes.
It has no rotation, so for a 2×2 covariance with correlation, draw the outline as a [`LineStrips2D`](../archetypes/line_strips2d.md):

snippet: views/spatial2d_covariance

### Segmentation images

Segmentation images are single channel integer images/tensors where each pixel represents a class id.
By default, Rerun assigns colors to each class id.
Define an annotation context to set the color of each class.

* Python: [`rr.SegmentationImage`](https://ref.rerun.io/docs/python/stable/common/archetypes/#rerun.archetypes.SegmentationImage)
* Rust: Log a [`rerun::SegmentationImage`](https://docs.rs/rerun/latest/rerun/archetypes/struct.SegmentationImage.html)

<picture style="zoom: 0.5">
  <img src="https://static.rerun.io/segmentation_image/96d9cae480a13ab213c6948e5f8c335482f42b15/full.png" alt="screenshot of a segmentation image">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/segmentation_image/96d9cae480a13ab213c6948e5f8c335482f42b15/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/segmentation_image/96d9cae480a13ab213c6948e5f8c335482f42b15/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/segmentation_image/96d9cae480a13ab213c6948e5f8c335482f42b15/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/segmentation_image/96d9cae480a13ab213c6948e5f8c335482f42b15/1200w.png">
</picture>

### Overlaying annotations on images

To draw boxes, labels, points, or masks on top of an image, log them under the same parent entity as the image, and show that parent in one 2D view:

```python
rr.log("camera/image", rr.Image(rgb))
rr.log("camera/detections", rr.Boxes2D(mins=mins, sizes=sizes, labels=labels, class_ids=class_ids))
rr.log("camera/mask", rr.SegmentationImage(mask, opacity=0.5))
```

Everything under `camera` is drawn in the same 2D coordinate space as the image, in pixel coordinates.
If the image is part of a 3D scene under a [`Pinhole`](../archetypes/pinhole.md), log the 2D annotations under the pinhole entity too.

- `opacity` on [`Image`](../archetypes/image.md) and [`SegmentationImage`](../archetypes/segmentation_image.md) makes them translucent.
  A segmentation image defaults to an opacity of 0.5 when there are other images in the view.
- `draw_order` on images, boxes, points, and lines sets what is drawn on top.
  Higher values are drawn on top of lower values.

The class IDs of the boxes and of the segmentation image use the same [annotation context](../archetypes/annotation_context.md), so they get the same colors and labels.

### Pixel centers

The 2D view draws each image pixel as a 1×1 square, with the image’s top-left corner at `(0, 0)` unless you position the image elsewhere.
In that default position, the center of the top-left pixel is at `(0.5, 0.5)`.
To place a point at the center of a pixel with zero-based indices `(column, row)`, use `(column + 0.5, row + 0.5)`.

This example places a red point at the center of the top-left pixel in a 2×2 image.

snippet: views/spatial2d_pixel_centers

## Limitations

The Y axis points down, as in image coordinates.

## Related

For label placement, visibility, and limitations, see [Text labels](../../../visualize/customize-views.md#text-labels-in-2d-and-3d).
For skeleton annotations shared by 2D and 3D points, see [Keypoints and connections](../archetypes/annotation_context.md).
