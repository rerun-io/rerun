---
title: View types
order: 225
description: Choose a view for your data, and see what each view shows
---

A view is a panel in the Viewer that displays part of your recording.
Choose a view class to match the data you want to inspect, and combine views to compare different kinds of data.
Use [recording blueprints](inspect-recordings.md#recording-layout-and-blueprints) to control their contents and layout.

A view class determines which entities a view can display, how it displays them, and how you can interact with them.
Choose a class when you create a view in the Viewer or from code.
Each view's reference page lists the archetypes it visualizes and has a guide to its data, its configuration, and common tasks, followed by its properties and an example.

| View | What it shows |
| --- | --- |
| [2D](../reference/types/views/spatial2d_view.md) | Images, video, segmentation masks, bounding boxes, keypoints, or XY plots |
| [3D](../reference/types/views/spatial3d_view.md) | Point clouds, meshes, 3D boxes, camera poses, or depth images |
| [Time series](../reference/types/views/time_series_view.md) | Sensor readings, measurements, or other numeric signals over time |
| [State timeline](../reference/types/views/state_timeline_view.md) | Robot modes, phases, or other states changing over time |
| [Map](../reference/types/views/map_view.md) | Geographic locations, GPS tracks, or paths |
| [Bar chart](../reference/types/views/bar_chart_view.md) | Class scores, histogram bins, or frequency spectra |
| [Dataframe](../reference/types/views/dataframe_view.md) | Exact values across entities and timestamps in a table |
| [Raw data](../reference/types/views/raw_data_view.md) | Fields and values in a single item of recorded data, such as an MCAP message |
| [Text document](../reference/types/views/text_document_view.md) | Plain text or Markdown documents |
| [Text log](../reference/types/views/text_log_view.md) | Timestamped log messages |
| [Graph](../reference/types/views/graph_view.md) | Nodes and edges in a graph |
| [Tensor](../reference/types/views/tensor_view.md) | Multidimensional arrays, such as neural network feature maps or activations |
| [Audio](../reference/types/views/audio_view.md) | Audio recordings and their waveforms |

A [`Clear`](../reference/types/archetypes/clear.md) applies to every view that shows the cleared entity.
For all view classes and their properties, see the [view reference](../reference/types/views.md).
