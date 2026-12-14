---
title: Tensor view guide
description: Inspect slices of multidimensional arrays
hidden: true
---

Use a tensor view to inspect multidimensional arrays as color-mapped slices.
Choose which dimensions to display and step through the others to explore feature maps, activation tensors, or other dense numeric data.

## Data for this view

Log a [`Tensor`](../archetypes/tensor.md) to inspect its multidimensional values.

## Configure the view

### Select a slice and its appearance

Use `slice_selection` to choose the displayed dimensions and the indices of the remaining dimensions.
Use `scalar_mapping` for the colormap, gamma, and magnification filter, and `visual_bounds` for sizing.
If `slider` is omitted, every dimension in `indices` gets a slider.
See the [example](../views/tensor_view.md#example) below and [Configure a recording layout from code](../../../visualize/inspect-recordings.md#configure-a-recording-layout-from-code) for the blueprint workflow.

## Related

See [Dataframe](../views/dataframe_view.md) for values in a table and [Raw data](../views/raw_data_view.md) for component inspection.
