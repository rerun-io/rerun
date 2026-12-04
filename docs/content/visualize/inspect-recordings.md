---
title: Inspect recordings
order: 150
description: Navigate a recording in the Viewer, and control its layout with recording blueprints from the UI or from code
---

Open a segment, file, or live stream to explore its data in views.
See [How the Viewer is organized](organization.md) for the relationship between datasets, recordings, and blueprints.

## Navigate a recording layout

### Panels

**1** — Sources panel; **2** — Blueprint panel; **3** — Viewport; **4** — Selection panel; **5** — Timeline panel

<picture>
  <img src="https://static.rerun.io/viewer-layout-recording/4f5429a2b818d1145a8712a83033beb57433632f/full.png" alt="Viewer showing five numbered areas: Sources panel, blueprint panel, viewport, selection panel, and timeline panel">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/viewer-layout-recording/4f5429a2b818d1145a8712a83033beb57433632f/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/viewer-layout-recording/4f5429a2b818d1145a8712a83033beb57433632f/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/viewer-layout-recording/4f5429a2b818d1145a8712a83033beb57433632f/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/viewer-layout-recording/4f5429a2b818d1145a8712a83033beb57433632f/1200w.png">
</picture>

### Command palette

Open the command palette with `Cmd`/`Ctrl` + `K` or `Cmd`/`Ctrl` + `P`, the search box in the top bar, or the menu.
Use it to search for Viewer commands, entities and components in the active recording, or servers, datasets, and tables known to the Viewer.
You can also enter a URL or file path to open it.

<picture>
  <img class="d2-dark" src="https://static.rerun.io/b82ee349ee7c26eb389961105819f6a7dbef76ad_command-palette-dark.png" alt="Command palette showing a search field, an agent mode hint, and a list of Viewer commands and shortcuts">
  <img class="d2-light" src="https://static.rerun.io/4d2337767e976c83fc5f0bcb2e7d8cc68af68765_command-palette-light.png" alt="Command palette showing a search field, an agent mode hint, and a list of Viewer commands and shortcuts">
</picture>

Press `Tab` to switch to agent mode, where you can send a prompt to the [agent panel](../agents/agent-panel.md).
If you haven't set up an agent yet, the palette offers a button to do so.

### Timeline panel

The timeline panel controls playback, picks the active timeline, and shows when each entity received data.

#### Timeline controls

The timeline controls sit at the top of the timeline panel and allow you to control the playback and what [timeline](../data-model/timelines.md) is active.

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/timeline-controls/bacd4d3d0ff2dd812bf0502d5e03689d82711b64/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/timeline-controls/bacd4d3d0ff2dd812bf0502d5e03689d82711b64/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/timeline-controls/bacd4d3d0ff2dd812bf0502d5e03689d82711b64/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/timeline-controls/bacd4d3d0ff2dd812bf0502d5e03689d82711b64/1200w.png">
  <img src="https://static.rerun.io/timeline-controls/bacd4d3d0ff2dd812bf0502d5e03689d82711b64/full.png" alt="timeline controls">
</picture>


They play, pause, step, and loop time like a video player.
When looping you can choose to loop through the whole recording, or just a sub-section of timeline that you select.
The rate of playback can also be sped up or slowed down by adjusting the rate multiplier.

#### Streams

The streams panel can be hidden with the layout config buttons at the top right corner of the viewer.

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/streams/376becde1280bcbc993add31cf37df0539622651/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/streams/376becde1280bcbc993add31cf37df0539622651/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/streams/376becde1280bcbc993add31cf37df0539622651/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/streams/376becde1280bcbc993add31cf37df0539622651/1200w.png">
  <img src="https://static.rerun.io/streams/376becde1280bcbc993add31cf37df0539622651/full.png" alt="streams panel">
</picture>


On the right side you see circles for each logged [event](../data-model/timelines.md) on the currently selected timeline over time.
You can use the mouse to scrub the vertical time selector line to jump to arbitrary moments in time.
The streams panel allows panning with right click and zooming with `ctrl/cmd + scroll`.


The tree on the left shows you all entities that were logged for this timeline.
When you expand an entity you will see both the components that are associated with it, as well as any child entities.
Selecting entities or events in the streams panel shows additional information in the selection panel about them respectively.

#### Discontinuity skipping
Rerun automatically detects discontinuities in the selected timeline and will skip over them while playing.
This is particularly useful whenever you have large gaps in the timestamps of your data recordings.
Detected discontinuities are visualized with a zigzag cut in the timeline.

Discontinuity skipping cannot be adjusted or turned off yet ([#1150](https://github.com/rerun-io/rerun/issues/1150)).
<!-- TODO(#1150): update this when skipping becomes configurable. -->


### Viewport

The viewport is a flexible area where you can arrange your views:
You can grab the title of any view to dock it to different parts of the viewport or to form tabs.

### Blueprint panel

The blueprint panel shows the recording layout as a tree of containers, views, and the entities in each view.
Use the eye icon to show or hide an item, or the remove button to remove it from the layout.
Select an entity in a view to change its visualizers and other per-view settings in the selection panel.

See [Customize your visualization](customize-views.md) for visualizers and overrides, and [Recording layout and blueprints](#recording-layout-and-blueprints) for saving and resetting layouts.

<span id="dataset-blueprints"></span>

For recordings from a catalog dataset, see [Select a recording blueprint](#select-a-recording-blueprint-for-a-dataset).

### Adding entities to views

To add or re-add an entity to a view:
1. Select the target view in the blueprint panel
2. Click the button in the [Selection Panel](#selection-panel) to open the entity picker
3. Select entities to add (only compatible entities for that view class are shown)

See [Entity path filter](customize-views.md#entity-path-filter) for information on how view content is determined.

### Selection panel

Select an item in a view, the blueprint panel, or the timeline panel to inspect its data and settings.
For an entity in a view, you can also change its visualizers and per-view settings here.
Use the back and forward arrows to revisit selections, or hold `cmd/ctrl` while clicking to select multiple items.

#### Linking views
Hovering and selection are shared by all views.
When you hover or select an entity, or one instance of it (for example one point of a point cloud), it is highlighted in every view that shows the same entity path and instance.

This only links the _same_ entity path.
Different entities are not linked, even if they describe the same object, for example `/camera/image` and `/world/points`.
To link them, give the related data the same entity path, or build your own linking with [callbacks](extend.md#react-to-events-in-the-viewer).

Time is also shared: all views show the same time cursor.
Right-click in a time series view to move the time cursor to that time.
To pan and zoom the time axis of several plots together, see [linked time axes](../reference/types/views/time_series_view.md#link-the-time-axis-of-several-plots).

## Recording layout and blueprints

A recording supplies the data; a **recording blueprint** describes how the Viewer displays it.
It controls the layout, view settings, and panel states, independently of the recorded data.
If you can change how something looks in the Viewer, that change is part of the recording blueprint.
A [table blueprint](browse-datasets.md#configure-table-layouts-and-segment-previews) configures dataset and catalog tables separately.

### What a recording blueprint holds

| Topic | What it covers | In the Viewer | From code |
| --- | --- | --- | --- |
| Panel state | Expanded or collapsed panels | Layout buttons | [Panel state](#controlling-panel-state) |
| Arrangement | Containers, tabs, and view placement | [Viewport and blueprint panel](#viewport) | [Containers](#combining-multiple-views) |
| Views | View classes and their settings | Blueprint panel | [Create a view](#creating-a-simple-view) |
| View contents | Origin and entity path filter | Select a view | [View contents](#specifying-view-contents) |
| View properties | Background, bounds, eye, axes, and visible time ranges | Selection panel | [View properties](#advanced-customization) |
| Per-entity display | Visualizers, defaults, overrides, and component mappings | Select an entity in a view | [Customize a visualization](customize-views.md) |
| Timeline panel | Timeline and playback settings | Timeline panel | [Blueprint API](https://ref.rerun.io/docs/python/stable/common/blueprint_apis/) |

### Which recording blueprint applies?

For live streams and directly imported recordings, the Viewer associates recording blueprints with the [application ID](../data-model/recordings.md#application-ids).
Recordings with the same application ID can share a layout.
A catalog dataset can have several registered recording blueprints, including a default used when a segment is opened.
The Viewer catalog can register embedded recording blueprints when it opens an `.rrd`.
See [catalog blueprints](../manage/catalog-object-model.md#blueprints).

### Heuristic, default, and current recording blueprints

The **heuristic** recording blueprint is generated from the data when no other layout is available.
A supplied recording blueprint can also generate views automatically when `auto_views` is enabled.
The **default** is supplied from code, a file, or the dataset; when none is set, the heuristic layout is used.
The **current** recording blueprint is the layout currently shown and edited in the Viewer.

<div class="d2-diagram">
  <img class="d2-dark" src="https://static.rerun.io/fe1fcf086752f5d7cdd64b195fb3a6cb99c50737_current_default_heuristic.png" width="550px" alt="Current, default, and heuristic blueprints">
  <img class="d2-light" src="https://static.rerun.io/current_default_heuristic_invert/f1f07f49b7e90cfeeb6a0c8bbe47004a9d7593ff/full.png" width="550px" alt="Diagram of how heuristics, user edits and a default blueprint from code or .rrd/.rbl files feed the current blueprint shown in the viewport">
</div>


<span id="why-the-viewer-created-these-views"></span>

When generating views automatically, the Viewer:

-   Creates views for each view class that can show your data, for example one 3D view and one time series view.
-   Spatial views are created per _subspace_: a [`Pinhole`](../reference/types/archetypes/pinhole.md) starts a new 2D space, so each camera gets its own 2D view.
-   2D views are split by image size, so images of different sizes are not stacked in the same view.
-   At most 8 views of the same class are created automatically.


To control automatic views from code, see [Keep or stop automatic views](#keep-or-stop-automatic-views).

### Save and open `.rbl` files

Choose **Save blueprint…** in the File menu to save the current recording blueprint.
Open an `.rbl` with **Open file…** or drag it into the Viewer.
Recording blueprint files can be shared and version controlled.
For loading from code, including C++, see [Loading blueprints from any language](#loading-blueprints-from-any-language).

### Select a recording blueprint for a dataset

<img width="507" src="https://static.rerun.io/blueprint_dropdown/9cd8260a49672534c1fb7d15883eae87ede1ee34/full.png" alt="Blueprint dropdown listing the heuristic blueprint and the dataset's blueprints">

For a recording opened from a catalog dataset, there's a dropdown in the top bar to switch between the recording blueprints registered for that dataset.
The default recording blueprint is marked with a star.

The dropdown also has **Heuristic** to switch to the automatic heuristic recording blueprint.
A recording blueprint without a name property is listed as `<unnamed>`.

In the list, the "…" button of the current recording blueprint has **Export .rbl…**, which saves it to a file, and **Revert changes**, which reverts local changes to the recording blueprint.

See [Blueprints](../manage/catalog-object-model.md#blueprints) for how to register blueprints on a dataset.


<span id="reset-behavior"></span>

### Reset a recording blueprint

- **Reset current blueprint** discards local edits and restores the state the current recording blueprint started from. A catalog recording blueprint is not downloaded again.
- **Reset to default blueprint** returns to the supplied default, or the heuristic layout if no default is set.
- **Reset to heuristic blueprint** generates a new layout from the data.

The reset button is in the blueprint panel; the other two commands are in the **View** menu and command palette.

### What the Viewer keeps between sessions

The native Viewer remembers recording blueprint edits for an application ID across restarts.
A newly supplied default does not automatically replace those edits; use **Reset to default blueprint** or send the recording blueprint with `make_active=True`.

See [Why is my blueprint ignored?](#why-is-my-blueprint-ignored).

<span id="3-programmatically"></span>

### How a recording blueprint is stored

Under the hood, recording blueprints are data. They are structured using the same [Entity Component System](../data-model/entity-component.md) as your recordings, but with blueprint-specific archetypes and a separate blueprint timeline. This architecture provides several advantages:

-   **Anything you modify in the Viewer can be saved and shared** as a blueprint file
-   **Recording blueprints can be produced programmatically** using just the Rerun SDK without depending on the Viewer; see [Configure a recording layout from code](#configure-a-recording-layout-from-code)
-   **Blueprint data uses the same component types as logged data**, so [blueprint overrides](customize-views.md#set-a-value-for-one-entity) can set any component a visualizer reads
-   **Debugging tools for Rerun data** can inspect blueprint state just like recording data

#### Viewer operation

The Viewer is designed to be deterministic. Every frame, the Viewer:
1. Takes the current recording blueprint and the active recording
2. Queries container and view archetypes from the blueprint at the current blueprint timeline revision
3. Uses those view specifications to query the data needed from the recording
4. Renders the results
5. Queues any user interactions as new blueprint events on the blueprint timeline

This means the Viewer output is a deterministic function of the blueprint and the recording, with minimal persisted state between frames.

## Configure a recording layout from code

Use the blueprint API to define a recording’s views, containers, and settings from code.
Send it with your recording or save it for later use.

You can define a [recording blueprint](#recording-layout-and-blueprints) in Python or Rust.

This section configures the viewport for individual recordings.
To configure catalog table columns or embedded segment previews instead, see [Configure table layouts and segment previews](browse-datasets.md#configure-table-layouts-and-segment-previews).

Most of this section uses Python.
For Rust, see [Rust Blueprint API](#rust-blueprint-api) below.
C++ has no Blueprint API yet, but can [load blueprint files](#loading-blueprints-from-any-language).
If your recording blueprint has no effect, see [Why is my blueprint ignored?](#why-is-my-blueprint-ignored).

### Getting started example

This walkthrough demonstrates the Blueprint API using stock market data. We'll start simple and progressively build more complex layouts.
It logs synthetic prices; the [`blueprint_stocks` example](https://github.com/rerun-io/rerun/tree/latest/examples/python/blueprint_stocks) fetches real ones from Yahoo Finance.

Install the [Python SDK](../getting-started/install-rerun.md#python-sdk) and NumPy in a Python environment.

#### Basic script

Create `stocks.py`, which logs five days of prices for five stocks:

snippet: howto/visualization/blueprint_stocks[script]

Run the script:

```bash
python stocks.py
```

Without a recording blueprint, the heuristic layout may not be ideal:

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_no_blueprint/b7341f41683825f4186d661af509f8da03dc4ed1/full.png" alt="Heuristic layout without a blueprint: one crowded stocks plot and five text views with company info in a grid">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_no_blueprint/b7341f41683825f4186d661af509f8da03dc4ed1/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_no_blueprint/b7341f41683825f4186d661af509f8da03dc4ed1/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_no_blueprint/b7341f41683825f4186d661af509f8da03dc4ed1/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_no_blueprint/b7341f41683825f4186d661af509f8da03dc4ed1/1200w.png">
</picture>

### Creating a simple view

Add a recording blueprint to the end of the script:

snippet: howto/visualization/blueprint_stocks[one_stock]

The `origin` parameter scopes the view to a specific subtree. Now you'll see just the AAPL data:

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_one_stock/bda8f536306f9d9eb1b2aafe8bd8aceb746c2e0c/full.png" alt="Time series view showing only AAPL stock prices for five days, with red peak markers, next to the blueprint and selection panels">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock/bda8f536306f9d9eb1b2aafe8bd8aceb746c2e0c/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock/bda8f536306f9d9eb1b2aafe8bd8aceb746c2e0c/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock/bda8f536306f9d9eb1b2aafe8bd8aceb746c2e0c/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock/bda8f536306f9d9eb1b2aafe8bd8aceb746c2e0c/1200w.png">
</picture>

### Send a recording blueprint

Use `rr.send_blueprint()` to send a recording blueprint to the Viewer.
The active recording blueprint is shown immediately; a default is used when no other recording blueprint is active or when you reset to it.
Use `make_active` and `make_default` to control those roles.
The `default_blueprint` parameter can also supply a default when spawning or connecting.

For example, a program can send a different layout when it detects an issue:

snippet: howto/visualization/blueprint_view_options[send_on_error]

### Controlling panel state

You can control which panels are visible:

snippet: howto/visualization/blueprint_stocks[hide_panels]

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_one_stock_hide_panels/41d3f42d2e33bcaec33b27e98752eddb17352c0f/full.png" alt="AAPL time series view filling the Viewer with the selection and time panels collapsed">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_hide_panels/41d3f42d2e33bcaec33b27e98752eddb17352c0f/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_hide_panels/41d3f42d2e33bcaec33b27e98752eddb17352c0f/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_hide_panels/41d3f42d2e33bcaec33b27e98752eddb17352c0f/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_hide_panels/41d3f42d2e33bcaec33b27e98752eddb17352c0f/1200w.png">
</picture>

### Combining multiple views

Use containers to combine multiple views. The `Vertical` container stacks views, and `row_shares` controls relative sizing:

snippet: howto/visualization/blueprint_stocks[one_stock_with_info]

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_one_stock_and_info/9fbf481aaf9da399718d8afb9f64b9364bb34268/full.png" alt="Vertical layout with a small Info text view for Apple Inc. stacked above a larger AAPL price chart">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_and_info/9fbf481aaf9da399718d8afb9f64b9364bb34268/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_and_info/9fbf481aaf9da399718d8afb9f64b9364bb34268/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_and_info/9fbf481aaf9da399718d8afb9f64b9364bb34268/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_and_info/9fbf481aaf9da399718d8afb9f64b9364bb34268/1200w.png">
</picture>

#### Containers and tabs

There are four container kinds: `rrb.Horizontal`, `rrb.Vertical`, `rrb.Grid`, and `rrb.Tabs`.
Use `active_tab` to choose which tab is shown first, by index or by name:

snippet: howto/visualization/blueprint_view_options[tabs]

There is no scrollable container yet: all views in a container share the available space.
See [missing features](../development/roadmap.md#missing-features).


### Specifying view contents

The `contents` parameter provides fine-grained control over what appears in a view. You can include data from multiple sources:

snippet: howto/visualization/blueprint_stocks[compare_two]

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_comare_two/0ac7d7d02bebb433828aec16a085716951740dff/full.png" alt="Time series view titled META vs MSFT comparing the two stock price lines, blue for META and orange for MSFT">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_comare_two/0ac7d7d02bebb433828aec16a085716951740dff/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_comare_two/0ac7d7d02bebb433828aec16a085716951740dff/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_comare_two/0ac7d7d02bebb433828aec16a085716951740dff/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_comare_two/0ac7d7d02bebb433828aec16a085716951740dff/1200w.png">
</picture>

### Filtering with expressions

Content expressions can include or exclude subtrees using wildcards. They can reference `$origin` and use `/**` to match entire subtrees:

snippet: howto/visualization/blueprint_stocks[no_peaks]

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_one_stock_no_peaks/d53c5294e3ee118c5037d1b3480176ef49cb2071/full.png" alt="AAPL time series view with the peak markers filtered out, leaving only the daily price lines">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_no_peaks/d53c5294e3ee118c5037d1b3480176ef49cb2071/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_no_peaks/d53c5294e3ee118c5037d1b3480176ef49cb2071/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_no_peaks/d53c5294e3ee118c5037d1b3480176ef49cb2071/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_one_stock_no_peaks/d53c5294e3ee118c5037d1b3480176ef49cb2071/1200w.png">
</picture>

See [Entity path filter](customize-views.md#entity-path-filter) for complete expression syntax.

### Programmatic layout generation

Since blueprints are Python code, you can generate them dynamically. This example creates a grid with one row per stock symbol:

snippet: howto/visualization/blueprint_stocks[grid]

<picture>
  <img src="https://static.rerun.io/blueprint_tutorial_grid/b9c41481818f9028d75df6076c62653989a02c66/full.png" alt="Grid of views with one row per stock symbol (AAPL, AMZN, GOOGL, META, MSFT): an info panel followed by a chart for each of five days">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/blueprint_tutorial_grid/b9c41481818f9028d75df6076c62653989a02c66/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/blueprint_tutorial_grid/b9c41481818f9028d75df6076c62653989a02c66/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/blueprint_tutorial_grid/b9c41481818f9028d75df6076c62653989a02c66/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/blueprint_tutorial_grid/b9c41481818f9028d75df6076c62653989a02c66/1200w.png">
</picture>

### Keep or stop automatic views

With no recording blueprint, or with `auto_views` enabled, the Viewer creates views using heuristics.
A recording blueprint with at least one container or view has `auto_views=False` by default.
With no containers or views, it defaults to `True`; set `rrb.Blueprint(auto_views=False, auto_layout=False)` for an empty layout.
See [Why the Viewer created these views](#why-the-viewer-created-these-views).

### Advanced customization

Each view has its own recording blueprint properties.
For example:

snippet: howto/visualization/blueprint_view_options[spatial3d_properties]

snippet: howto/visualization/blueprint_view_options[time_series_properties]

See the [view guides](view-types.md), including [3D camera settings](../reference/types/views/spatial3d_view.md#control-the-3d-camera) and [time series axes and ranges](../reference/types/views/time_series_view.md#axis-range-and-legend).
For component defaults and overrides shared by views, see [Customize views](customize-views.md).

### Saving blueprints from code

You can save programmatically-created blueprints to `.rbl` files:

snippet: howto/visualization/save_blueprint

#### Loading blueprints from any language

Existing recording blueprint files (e.g. created with the Python SDK or saved from the viewer) can be programmatically loaded into Rerun.
This is particularly useful when using the C++ SDK, since the Blueprint API is not available for C++:

snippet: howto/visualization/load_blueprint

This works using the `log_file_from_path` API, which allows you to log any file that contains data that Rerun understands — in this case, recording blueprint data.

API reference:

-   [🐍 Python `log_file_from_path`](https://ref.rerun.io/docs/python/stable/common/logging_functions/#rerun.log_file_from_path)
-   [🦀 Rust `log_file_from_path`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.log_file_from_path)
-   [🌊 C++ `log_file_from_path`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#a20798d7ea74cce5c8174e5cacd0a2c47)


See the [Blueprint API Reference](https://ref.rerun.io/docs/python/stable/common/blueprint_apis/) for complete details.

### Rust blueprint API

Rust has a builder API in the [`rerun::blueprint`](https://docs.rs/rerun/latest/rerun/blueprint/index.html) module.
It supports containers (`Horizontal`, `Vertical`, `Grid`, `Tabs`), all view classes, view origin and contents, component defaults and overrides, and the state of the panels.
Most view-specific properties (for example eye controls or visible time ranges) are only available in Python for now.

This example is adapted from [`examples/rust/blueprint`](https://github.com/rerun-io/rerun/tree/latest/examples/rust/blueprint):

snippet: howto/blueprint_grid

`with_blueprint` makes the recording blueprint active immediately.
`with_default_blueprint` only sets it as the default, which the user gets when they reset the recording blueprint.
To send a recording blueprint to a stream that already exists, use `blueprint.send(&rec, BlueprintActivation { make_active: true, make_default: true })`.

---

### YouTube overview

For a video introduction, watch the [blueprints overview on YouTube](https://www.youtube.com/watch?v=kxbkbFVAsBo).

<iframe width="560" height="315" src="https://www.youtube.com/embed/kxbkbFVAsBo?si=k2JPz3RbhR1--pcw" title="Blueprints video" frameborder="0" allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture; web-share" referrerpolicy="strict-origin-when-cross-origin" allowfullscreen></iframe>
The code below is a simplified version of the video's example: it sends each recording blueprint in turn, so running it shows only the last one.

snippet: howto/visualization/blueprint_overview

## Why is my blueprint ignored?

Check these common causes:

-   **Different application ID.** For directly streamed or imported recordings, a recording blueprint applies to recordings with the same [application ID](../data-model/recordings.md#application-ids).
    `rr.send_blueprint` uses the application ID of the recording stream it is sent on, so send it on the same stream as your data.
-   **`make_active=False`.** `rr.send_blueprint(…, make_active=False, make_default=True)` only sets the default recording blueprint.
    It becomes active only if no other recording blueprint is active, or when the user resets the recording blueprint.
    The same is true for the `default_blueprint` parameter of `rr.spawn`, `rr.connect_grpc`, `rr.save`, and `rr.serve_grpc`.
-   **The Viewer keeps your edits.** The native Viewer remembers the recording blueprint of each application ID, including changes you made in the UI, across restarts.
    A default recording blueprint does not replace it.
    Use "Reset to default blueprint" from the View menu or command palette, or send the recording blueprint with `make_active=True` (the default for `rr.send_blueprint`).
-   **Wrong override paths.** The keys of `overrides={…}` must be full entity paths, starting at the root.
    `$origin` and wildcards like `/**` are not supported there.
-   **Wrong `origin` or `contents`.** If a view is empty, check that the [entity path filter](customize-views.md#entity-path-filter) matches the entity paths you log to.
    Select the view in the Viewer to see its query.


Did the Viewer create views you did not ask for? See [Why the Viewer created these views](#why-the-viewer-created-these-views).

