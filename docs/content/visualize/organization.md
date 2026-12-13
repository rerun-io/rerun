---
title: How the Viewer is organized
order: 50
---

The Viewer lets you browse and visualize data from your application, files, and catalogs.
Use it to compare recordings in a dataset, inspect a recording in views, and configure how the data is displayed.
To embed it in a notebook or web page, see [Embed Rerun in notebooks](../integrations/embed-notebooks.md) and [Embed Rerun in Web pages](../integrations/embed-web.md).
The diagram shows how data reaches the Viewer and the two ways you can explore it.

<img class="diagram" src="https://static.rerun.io/c705ac4595836d2fb69c388b7afba04b126c8173_diagram-viewer-overview.svg" alt="How data reaches a recording: a Rerun DB server holds tables and datasets, the Viewer catalog holds a dataset named after the application ID, and a live stream or import opens directly as a recording, which contains views that draw entities with visualizers. Green marks browsing datasets and tables, light blue marks inspecting one recording.">

## Two ways to explore data

- **Browse datasets and tables:** Compare many segments or table rows at once, using a table or card layout. A table blueprint controls columns, filters, layouts, and embedded previews. See [Browse datasets and tables](browse-datasets.md) and [Configure table layouts and segment previews](browse-datasets.md#configure-table-layouts-and-segment-previews).
- **Inspect recordings:** Open a segment or linked row, or inspect a stream or imported file directly. A recording blueprint controls the views, containers, settings, and panels used to display one recording. See [Inspect recordings](inspect-recordings.md) and [Recording layout and blueprints](inspect-recordings.md#recording-layout-and-blueprints).

A table preview can use the same view classes as a recording, but the table and recording layouts are configured separately.

## From logged data to the Viewer

The Sources panel brings together [live streams](../log/sinks-and-modes.md), [opened files](../convert/open-any-file.md), catalog datasets, and [tables sent from code](browse-datasets.md#bring-a-table-into-the-viewer).
As the diagram shows, a live stream or an imported file opens as a recording.
A catalog holds datasets and tables; you can open a dataset segment or a linked table row as a recording, along with the dataset's assets.
The built-in Viewer catalog groups local `.rrd` files by [application ID](../data-model/recordings.md#application-ids), so you can browse their segments together without starting a separate server.
See [Browse recordings in a dataset](browse-datasets.md#browse-recordings-in-a-dataset) to open and compare a collection, or [Browse and annotate tables](browse-datasets.md#browse-and-annotate-tables) for arbitrary tabular data.

A [recording](../data-model/recordings.md) contains data organized into [entities and components](../data-model/overview.md), with changes indexed by [timelines](../data-model/timelines.md).
Views display entities, visualizers read their components, and the timeline panel controls which point on a timeline you inspect.
Learn more about [views and visualizers](customize-views.md).
