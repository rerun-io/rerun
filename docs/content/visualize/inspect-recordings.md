---
title: Inspect recordings
order: 150
description: Find your way around a recording in the Viewer, change its layout, and save or script that layout as a recording blueprint
---

Open a segment, file, or live stream to explore its data in views.

## Navigate a recording layout

### Panels

<picture>
  <img src="https://static.rerun.io/viewer-layout-recording/784a94fa007084d7781f5beb56f6563488e3e8ae/full.png" alt="Viewer showing five numbered areas: Sources panel, blueprint panel, viewport, selection panel, and timeline panel">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/viewer-layout-recording/784a94fa007084d7781f5beb56f6563488e3e8ae/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/viewer-layout-recording/784a94fa007084d7781f5beb56f6563488e3e8ae/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/viewer-layout-recording/784a94fa007084d7781f5beb56f6563488e3e8ae/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/viewer-layout-recording/784a94fa007084d7781f5beb56f6563488e3e8ae/1200w.png">
</picture>

1. **Sources panel** — lists the live streams, imported files, and catalog datasets and tables that the Viewer has open.
2. **Blueprint panel** — shows the layout as a tree of containers, views, and the entities in each view.
3. **Viewport** — holds the views that draw your data.
4. **Selection panel** — shows the data and the settings of the item that you selected.
5. **Timeline panel** — plays the recording and moves through time.

### Command palette

Open the command palette with `Cmd`/`Ctrl` + `K` or `Cmd`/`Ctrl` + `P`, the search box in the top bar, or the menu.
Use it to search for Viewer commands, entities, and components in the active recording, or servers, datasets, and tables known to the Viewer.
You can also enter a URL or file path to open it.

<picture>
  <img class="d2-dark" src="https://static.rerun.io/b82ee349ee7c26eb389961105819f6a7dbef76ad_command-palette-dark.png" alt="Command palette showing a search field, an agent mode hint, and a list of Viewer commands and shortcuts">
  <img class="d2-light" src="https://static.rerun.io/4d2337767e976c83fc5f0bcb2e7d8cc68af68765_command-palette-light.png" alt="Command palette showing a search field, an agent mode hint, and a list of Viewer commands and shortcuts">
</picture>

Press `Tab` to switch to agent mode, where you can send a prompt to the [agent panel](../agents/agent-panel.md).

### Timeline panel

The timeline panel controls playback, picks the active [timeline](../data-model/timelines.md), and shows when each entity received data.

You can change the playback speed, jump to the start or the end of the timeline, step from one event to the next, or step by a fixed time, such as 0.1 s or 1 s.
You can also select a time range, then loop it, save it to a file, or share a link to it.

### Linking views

Hovering and selection are shared by all views.
When you hover or select an entity, or one instance of it, it is highlighted in every view that shows the same entity path.
Different entity paths are not linked, even if they describe the same object.
To link them, log the data to the same entity path, or build your own linking with [callbacks](extend.md#react-to-events-in-the-viewer).

All views also share the time cursor.
To pan and zoom the time axis of several plots together, see [linked time axes](../reference/types/views/time_series_view.md#link-the-time-axis-of-several-plots).

### Change the layout

- **Move a view.** Drag the title of a view to dock it in another part of the viewport, or onto another view to form tabs.
- **Add a view or a container.** Click **+** at the top of the blueprint panel, or choose **Add view or container…** in the **View** menu.
  See [Entity path filter](customize-views.md#entity-path-filter) for how a view decides its contents.
- **Show, hide, or remove.** In the blueprint panel, use the eye icon to show or hide an item, and the remove button to remove it from the layout.
- **Change how an entity is drawn.** Select the entity in a view, then change its visualizers and other per-view settings in the selection panel.
  See [Customize your visualization](customize-views.md).

## Recording layout and blueprints

A recording supplies the data; a **recording blueprint** describes how the Viewer displays it.
It controls the layout, view settings, and panel states, independently of the recorded data.
If you can change how something looks in the Viewer, that change is part of the recording blueprint.
A [table blueprint](browse-datasets.md#configure-table-layouts-and-segment-previews) configures dataset and catalog tables separately.

### Which recording blueprint applies?

The Viewer shows a single recording blueprint at a time, which is also the one that you edit when making changes to layouts, properties, etc..
When a recording has no current recording blueprint yet, the Viewer takes the first of these that exists:

1. The recording blueprint that the native Viewer saved for this application ID in an earlier session.
2. A copy of the **default** recording blueprint, supplied from code, a file, or the dataset.
3. The **heuristic** layout, which the Viewer generates from the data.

The Viewer keeps the default, so you can go back to it after you edit the current recording blueprint.

<img class="diagram" src="https://static.rerun.io/8306c07905002be699ebe9bcd8650e92176a55a8_diagram-blueprint-sources.svg" alt="Where the current recording blueprint comes from: heuristics generated from the recording, your edits, and a default blueprint from code or an .rrd or .rbl file. Resetting goes back to the default, or to the heuristics when there is none">

For live streams and directly imported recordings, the Viewer associates recording blueprints with the [application ID](../data-model/recordings.md#application-ids).
Recordings with the same application ID can share a layout.
The native Viewer saves the current recording blueprint of each application ID, with or without edits, so a new default does not replace it.
The web Viewer does not save it.

A catalog dataset can have several registered recording blueprints, including a default that is used when you open a segment.
See [Select a recording blueprint for a dataset](#select-a-recording-blueprint-for-a-dataset), and [catalog blueprints](../manage/catalog-object-model.md#blueprints) for how to register them.

<span id="why-the-viewer-created-these-views"></span>

### Heuristic layout

When generating views automatically, the Viewer:

-   Creates views for each view class that can show your data, for example one 3D view and one time series view.
    Dataframe, raw data, transforms, and web views are never created automatically.
-   Spatial views are created per _subspace_: a [`Pinhole`](../reference/types/archetypes/pinhole.md) starts a new 2D space, so each camera gets its own 2D view.
-   2D views are split by image size, so images of different sizes are not stacked in the same view.
-   At most 8 views of the same class are created automatically.

To control automatic views from code, see [Keep or stop the heuristic layout](#keep-or-stop-the-heuristic-layout).

### Save and open `.rbl` files

Choose **Save blueprint…** in the **File** menu to save the current recording blueprint.
Open an `.rbl` file with **Open file…**, or drag it into the Viewer.
For loading from code, including C++, see [Loading blueprints from any language](#loading-blueprints-from-any-language).

### Share a default recording layout

To give everyone opening a dataset the same starting layout, save your recording blueprint as an `.rbl` file where Rerun DB can read it.
For [Rerun DB Local](../manage/rerun-db-local.md), use a local file URL.
For a [Rerun DB dataset](../rerun-db/onboarding.md#run-the-examples-on-rerun-db), upload it to your bucket and register its URL on the dataset.

snippet: howto/get_data_out[register_recording_blueprint]

By default, the Viewer uses this layout when someone opens a segment, including segments you register later.
Pass `set_default=False` to offer an additional layout in the Viewer’s dropdown while keeping the current default.
To change the dataset’s segment table or its preview cards, use a [table blueprint](browse-datasets.md#configure-table-layouts-and-segment-previews).

<span id="dataset-blueprints"></span>

### Select a recording blueprint for a dataset

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/2509ace97f6fa0088710ca781a097f7c9c290e5a_blueprint_dropdown.mp4" type="video/mp4" />
</video>

For a recording opened from a catalog dataset, there's a dropdown in the top bar to switch between the recording blueprints registered for that dataset.
The default recording blueprint is marked with a star.

The dropdown also has **Heuristic** to switch to the automatic heuristic recording blueprint.
A recording blueprint with local changes shows an asterisk on its icon, on the dropdown button, and in the list.

In the list, the "…" button of the current recording blueprint has **Export .rbl…**, which saves it to a file, and **Revert changes**, which reverts local changes to the recording blueprint.
**Revert changes** is disabled while a dataset recording blueprint has no changes.
For **Heuristic** it is always enabled, and generates a new heuristic recording blueprint from your data.

<span id="reset-behavior"></span>

### Reset a recording blueprint

- **Reset current blueprint** discards local edits and restores the state the current recording blueprint started from.
  A catalog recording blueprint is not downloaded again.
- **Reset to default blueprint** returns to the supplied default, or to the heuristic layout if no default is set.
- **Reset to heuristic blueprint** generates a new layout from the data.

All three commands are in the **View** menu and the command palette.
**Reset current blueprint** is also a button at the top of the blueprint panel.
The reset button is disabled if you haven't changed a recording blueprint that was sent from code or loaded from a file.

<span id="3-programmatically"></span>

### How a recording blueprint is stored

Under the hood, recording blueprints are represented by Rerun chunks.
They are structured using the same [Entity Component System](../data-model/overview.md) as your recordings, but with blueprint-specific archetypes and a separate blueprint timeline.

## Configure a recording layout from code

Use the blueprint API to define a [recording blueprint](#recording-layout-and-blueprints) in code, then send it with your data or save it to a file.
Most of this section uses Python.
For Rust, see [Rust Blueprint API](#rust-blueprint-api) below.
C++ has no Blueprint API yet, but can [load blueprint files](#loading-blueprints-from-any-language).

For a complete example, see [`blueprint_stocks`](https://github.com/rerun-io/rerun/tree/main/examples/python/blueprint_stocks), which shows the same stock data in six layouts.

### From the Viewer to the API

Each thing that you can change in the Viewer has a counterpart in the [Python blueprint API](https://ref.rerun.io/docs/python/stable/blueprint/), imported as `rrb`.

| Topic | What it covers | In the Viewer | In Python |
| --- | --- | --- | --- |
| Panel state | Expanded or collapsed panels | Layout buttons | [`rrb.BlueprintPanel`, `rrb.SelectionPanel`, `rrb.TimePanel`](https://ref.rerun.io/docs/python/stable/blueprint/#rerun.blueprint.BlueprintPanel) |
| Arrangement | Containers, tabs, and view placement | [Viewport and blueprint panel](#panels) | [`rrb.Horizontal`, `rrb.Vertical`, `rrb.Grid`, `rrb.Tabs`](https://ref.rerun.io/docs/python/stable/blueprint/#rerun.blueprint.Horizontal) |
| Views | View classes and their settings | Blueprint panel | A [view class](view-types.md), such as `rrb.Spatial3DView` |
| View contents | Origin and entity path filter | Select a view | [`origin` and `contents`](customize-views.md#entity-path-filter) |
| View properties | Background, bounds, eye, axes, and visible time ranges | Selection panel | View properties, such as [`eye_controls`](../reference/types/views/spatial3d_view.md#control-the-3d-camera) or [`axis_y`](../reference/types/views/time_series_view.md#axis-range-and-legend) |
| Per-entity display | Visualizers, defaults, overrides, and component mappings | Select an entity in a view | [`overrides` and `defaults`](customize-views.md) |
| Timeline panel | Timeline and playback settings | Timeline panel | [`rrb.TimePanel`](extend.md#configure-playback-in-the-blueprint) |

### Send a recording blueprint

Use [`rr.send_blueprint()`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.send_blueprint) to send a recording blueprint to the Viewer.
It takes a `rrb.Blueprint`, or a container or view directly.

The call has two flags, and both are `True` by default:

- `make_active` makes it the current recording blueprint immediately.
  It replaces the one that the Viewer shows, and discards the edits made there.
- `make_default` makes it the default.
  The Viewer uses the default when the application ID has no current recording blueprint yet, or when you reset to it.
  See [Which recording blueprint applies?](#which-recording-blueprint-applies).

The `default_blueprint` parameter of `rr.spawn`, `rr.connect_grpc`, `rr.save`, and `rr.serve_relay` only sets the default.

For example, a program can send a different layout when it detects a problem:

snippet: howto/visualization/blueprint_view_options[send_on_error]

### Keep or stop the heuristic layout

A recording blueprint with at least one container or view has `auto_views=False` by default.
With no containers or views, it defaults to `True`; set `rrb.Blueprint(auto_views=False, auto_layout=False)` for an empty layout.

### Save and load blueprint files

[`Blueprint.save`](https://ref.rerun.io/docs/python/stable/blueprint/#rerun.blueprint.Blueprint.save) writes a recording blueprint to an `.rbl` file.
Its first argument is the application ID of the recordings that the recording blueprint is for.

snippet: howto/visualization/save_blueprint

#### Loading blueprints from any language

Existing recording blueprint files (e.g. created with the Python SDK or saved from the Viewer) can be programmatically loaded into Rerun.
This is particularly useful when using the C++ SDK:

snippet: howto/visualization/load_blueprint

API reference for `log_file_from_path`: [🐍 Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.log_file_from_path), [🦀 Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.log_file_from_path), [🌊 C++](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#a20798d7ea74cce5c8174e5cacd0a2c47).

### Rust blueprint API

Rust has a builder API in the [`rerun::blueprint`](https://docs.rs/rerun/latest/rerun/blueprint/index.html) module.
It supports containers (`Horizontal`, `Vertical`, `Grid`, `Tabs`), most view classes, view origin and contents, component defaults and overrides, and the state of the panels.
Most view-specific properties (for example eye controls or visible time ranges) are only available in Python for now.

This example is adapted from [`examples/rust/blueprint`](https://github.com/rerun-io/rerun/tree/latest/examples/rust/blueprint):

snippet: howto/blueprint_grid

`with_blueprint` makes the recording blueprint active immediately.
`with_default_blueprint` only sets it as the default.
To send a recording blueprint to a stream that already exists, use `blueprint.send(&rec, BlueprintActivation { make_active: true, make_default: true })`.

## Why is my blueprint ignored?

Check these common causes:

-   **Different application ID.** `rr.send_blueprint` uses the application ID of the recording stream it is sent on, so send it on the same stream as your data.
-   **`make_active=False`.** `rr.send_blueprint(…, make_active=False, make_default=True)` only sets the default recording blueprint; see [Send a recording blueprint](#send-a-recording-blueprint).
-   **The Viewer already has a recording blueprint.** A default recording blueprint does not replace it; see [Which recording blueprint applies?](#which-recording-blueprint-applies).
    Use **Reset to default blueprint** from the **View** menu or the command palette, or send the recording blueprint with `make_active=True` (the default for `rr.send_blueprint`).
-   **Wrong override paths.** The keys of `overrides={…}` must be full entity paths, starting at the root.
    `$origin` and wildcards like `/**` are not supported there.
-   **Wrong `origin` or `contents`.** If a view is empty, check that the [entity path filter](customize-views.md#entity-path-filter) matches the entity paths you log to.
    Select the view in the Viewer to see its query.

Did the Viewer create views you did not ask for? See [Heuristic layout](#heuristic-layout).
