---
title: Customize your visualization
order: 175
description: Visualizers, overrides, entity path filters, visible time ranges, annotation context, and labels in views
---

This page explains how the Viewer turns logged data into a visualization, and how to change that per view, from the UI or from code.
It also covers entity path filters, visible time ranges, annotation context, and text labels.

## How a view draws your data

<!-- schematics source: https://excalidraw.com/#json=AZT206K0Tsph5vuZpJHFA,Tc13rWiMnD2ISMWHH7t2QA -->

<picture>
  <img src="https://static.rerun.io/customize-view-diagram/65d8c5a579c74606d147dfa693a09da9fa734411/full.png" alt="Diagram of a view blueprint: entities and component mappings (fed by overrides and defaults) go into visualizers that render the view">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/customize-view-diagram/65d8c5a579c74606d147dfa693a09da9fa734411/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/customize-view-diagram/65d8c5a579c74606d147dfa693a09da9fa734411/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/customize-view-diagram/65d8c5a579c74606d147dfa693a09da9fa734411/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/customize-view-diagram/65d8c5a579c74606d147dfa693a09da9fa734411/1200w.png">
</picture>

In the Rerun Viewer, visualizations happen within _views_, which are defined by their [_blueprint_](inspect-recordings.md#recording-layout-and-blueprints).

The first step for a view to display its content is to determine which entities are involved.
This is determined by the [entity path filter](#entity-path-filter), which is part of the view blueprint.
The query is run against the chunk store to generate the list of view entities.

Views rely on visualizers to display each of their entities.
For example, [3D views](../reference/types/views/spatial3d_view.md) use the `Points3D` visualizer to display 3D point clouds,
and [time series views](../reference/types/views/time_series_view.md) use the `SeriesLines` visualizer to display time series line plots.
Which visualizers are available is highly dependent on the specific kind of view.
For example, the `SeriesLines` visualizer only exists for time series views — not, e.g., for 3D views.

For a given view, each entity's components determine which visualizers are available.
For most visualizers, this is decided by Arrow datatype.
The visualizer is available when the entity has a component with the datatype of the visualizer's required input, whatever that component is named.
By default, visualizers are selected for entities logged with a corresponding [archetype](../reference/types/archetypes.md).
For example, in a 3D view, an entity logged with the [`Points3D`](../reference/types/archetypes/points3d.md) archetype results in the `Points3D` visualizer being selected by default.
This happens because the components of an [archetype](../reference/types/archetypes.md) are tagged with the archetype's name.
With a few exceptions, archetypes are directly associated with a single visualizer, but it's also possible to add multiple visualizers of the same type to a given entity via blueprints or the UI.

Then, each selected visualizer determines the values for its inputs. For example, the `Points3D` visualizer reads, among others, `Points3D:positions` ([`Position3D`](../reference/types/components/position3d.md)), `Points3D:radii` ([`Radius`](../reference/types/components/radius.md)), and `Points3D:colors` ([`Color`](../reference/types/components/color.md)).

<!-- It's a feature that we don't need to specify any details for the visualizers here. -->

## Choose visualizers

Sometimes it makes sense to explicitly set the visualizers, to change the way entities are visualized.

Here is how to force a `SeriesPoints` visualizer for `/trig/sin`, in addition to the default `SeriesLines` visualizer:

snippet: tutorials/visualizer-overrides

The view now displays a series of points in addition to connecting the values with lines.
Here is how the visualizers are displayed in the user interface:

<picture>
  <img src="https://static.rerun.io/series_points_visualizer/affbe3fee18bb09057d29f27cf3993ab5a14f061/full.png" alt="SeriesPoints visualizer in the selection panel with scalars, colors, markers set to Circle, names, visible_series and marker_sizes">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/series_points_visualizer/affbe3fee18bb09057d29f27cf3993ab5a14f061/480w.png">
</picture>

The next section describes how to precisely control what data each visualizer operates on, to fully customize the contents of a view.

<span id="component-mappings"></span>
<span id="selectors-for-nested-data"></span>

For component mappings and nested selectors, see [Remap your data](component-mappings.md).

## Where a visualizer input gets its value

A visualizer normally reads components from the recording.
If a value is missing, it can use a view default; you can also override a value for an entity or [remap an input](component-mappings.md) to another component.
Required inputs, such as point positions, must be available for the visualizer to draw data.

## Set a value for one entity

An override sets a custom value for one entity in one view.
A common way of customizing a visualization is by setting custom values, for example for visualizers that expect a [`Color`](../reference/types/components/color.md) component.
In the UI this can be done via the visualizer UI, by clicking and modifying the color component, or by selecting "Add custom" from the Source dropdown.

When such a customization is defined, it automatically changes the component's source for this visualizer to point to this new custom value.

The Source dropdown menu allows quick toggling between the different input representations.
By clicking on "Add custom" you can set a custom value:

<picture>
  <img src="https://static.rerun.io/viscomp-add-custom/ac6e0df27139c7be2f446c17981bed74509c0b31/full.png" alt="Source dropdown for the Boxes2D colors component, listing Boxes2D:colors, View default and the highlighted Add custom option">
</picture>

You then can use the color picker to determine a color:

<picture>
  <img src="https://static.rerun.io/viscomp-color-picker/9d7d054c9374a63d9c68e1c89ee840518d614717/full.png" alt="Color picker open on the colors component of a Boxes2D visualizer, set to bright green (R 71, G 255, B 0)">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/viscomp-color-picker/9d7d054c9374a63d9c68e1c89ee840518d614717/480w.png">
</picture>

Note that any direct edit on any component of the visualizer will always set the source to "Custom".


The following snippet shows how the same customization can be achieved with the blueprint API:

snippet: concepts/viscomp-component-override


## Set a default for a view

You can also force a visualizer to use a specific source kind.
Setting the source to `Default` makes the visualizer ignore any store data and use the view's default instead:

snippet: howto/component_mapping[custom_value]

### View defaults

The viewer picks default component values based on a wide variety of different heuristics, ranging from simple local properties like
an entity's name all the way to things like the size of a view's bounding box or how many plots are within it.

Sometimes, it makes sense to set a _custom_ default value that is applied across all
visualizers of a view, to avoid redundant blueprint definitions.

This can be done through the UI by selecting the view in question and specifying a new default there:

<picture>
  <img src="https://static.rerun.io/components_default_view/285a714b9ae87afa18fd1492a10d3bb62a9c5800/full.png" alt="Component defaults section of a selected view, with a Pinhole image_plane_distance default set to 5.00">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/components_default_view/285a714b9ae87afa18fd1492a10d3bb62a9c5800/480w.png">
</picture>

A custom default value set this way will show up on the respective visualizers:

<picture>
  <img src="https://static.rerun.io/components_default_plane_distance/d279824ff5fe94fee7787550d22df313f46eac2c/full.png" alt="Source dropdown for image_plane_distance with View default selected and Add custom as the other option">
</picture>

This is how it is achieved with the blueprint API:

snippet: concepts/viscomp-component-default

Here, the `/boxes/2` entity is no longer logged with a color value, but a default box color is added to the blueprint. Here is how the user interface represents its visualizer:

<picture>
  <img src="https://static.rerun.io/viscomp-component-default-1/47dc9337eb6aae6b7c82e44409cd83e06689cd38/full.png" alt="Boxes2D visualizer in the selection panel with a blue colors value whose Source is set to View default">
</picture>

And as before, this also shows up in the View's component defaults.

<picture>
  <img src="https://static.rerun.io/viscomp-component-default-2/c6943e2139dc7271075999a71b09596f07aa0776/full.png" alt="Component defaults section of a view listing a blue colors default for Boxes2D">
</picture>


## Override path rules

Keys in `overrides={…}` must be full entity paths from the root.
They do not support `$origin` or wildcards such as `/**`.

## Entity path filter

Use an entity path filter to focus a view on part of your recording, such as one camera or a robot's trajectory, while leaving out unrelated or debug data.
The filter selects entities by their paths without changing the recording, so different views can show different subsets of the same data.

A filter is a list of include and exclude rules.
Each rule can match one entity or an entire subtree, so you do not need to list every entity separately.

### View origin

A view's `origin` is an entity path that filter rules can refer to as [`$origin`](#origin-substitution).

In 2D and 3D views, the origin also gives the default [target frame](../reference/types/views/spatial3d_view.md#spatial_information): the frame that the view shows all data in.
Data gets to that frame through [transforms](../data-model/transforms.md), which come from the entity hierarchy or from named transform frames.

You can now set the target frame directly, so the transforms in a view no longer depend on its origin.
For this reason, the `origin` will be deprecated in an upcoming version.

### Filter syntax

Use `+` to include a path, `-` to exclude it, and `/**` to match a path and all its descendants.
See [entity path filter syntax](../data-model/entity-path.md#entity-path-filters) for how matching rules are combined.

### In the Viewer

Select a view to edit its entity path filter in the right-hand selection panel.
The filter editor shows one rule per line.

<picture>
  <img src="https://static.rerun.io/helix_query/e39ed9fa364724d201f19a0ae54f34d4df761c5b/full.png" alt="Rerun Viewer with a 3D helix view selected and the entity path filter in the selection panel including helix/** and excluding scaffolding">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/helix_query/e39ed9fa364724d201f19a0ae54f34d4df761c5b/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/helix_query/e39ed9fa364724d201f19a0ae54f34d4df761c5b/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/helix_query/e39ed9fa364724d201f19a0ae54f34d4df761c5b/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/helix_query/e39ed9fa364724d201f19a0ae54f34d4df761c5b/1200w.png">
</picture>

### In the SDK

Set the view's `contents` parameter to a list or iterable of filter rules, with each rule written as a separate string.
The filter shown above would be written as:

```python
rrb.Spatial3DView(contents=["+ helix/**", "- helix/structure/scaffolding"])
```

### `origin` substitution

Filter rules can use `$origin` to refer to the view's `origin`.

For example, the filter above could be rewritten as:

```python
rrb.Spatial3DView(origin="helix", contents=["+ $origin/**", "- $origin/structure/scaffolding"])
```

### Recording properties are excluded by default

Every view's entity path filter implicitly excludes `__properties/**`, where [recording properties](../manage/properties-and-segments.md) are stored.
So `+ /**` does not show them.
To include them in a view, add the rule `+ __properties/**` to the view's contents explicitly.

### Hide or exclude an entity

Use the eye icon in the blueprint panel to hide or show an entity interactively.
To hide an entity (and its children) by default in a view, use the [`EntityBehavior`](https://ref.rerun.io/docs/python/stable/common/blueprint_archetypes/#rerun.blueprint.archetypes.EntityBehavior) blueprint archetype as an override.
The entity is still part of the view, so the user can show it again by clicking the eye icon in the blueprint panel.
You can also make entities non-interactive, so that they cannot be hovered or selected in the view.

snippet: archetypes/entity_behavior

`EntityBehavior` currently only has an effect when you set it in the blueprint, as above.
Logging it together with your data does nothing.

To remove an entity from a view completely, exclude it in the view's [entity path filter](#entity-path-filter) instead, for example with `contents=["+ /**", "- /debug/**"]`.

## Visible time ranges

By default, a 2D or 3D view shows the latest value of each entity at the time cursor.
`TimeSeriesView` and `StateTimelineView` show the whole timeline by default.
To show history instead (trails, trajectories, accumulated point clouds, or a scrolling plot window), set a _visible time range_ on the view or on single entities.

Visible time ranges work on these views:

- [`Spatial2DView`](../reference/types/views/spatial2d_view.md)
- [`Spatial3DView`](../reference/types/views/spatial3d_view.md)
- [`TimeSeriesView`](../reference/types/views/time_series_view.md)
- [`StateTimelineView`](../reference/types/views/state_timeline_view.md)


### How `VisibleTimeRange` works

`VisibleTimeRange` takes three parameters:

- `timeline`: the timeline that the range applies to.
  It must match the timeline that your data is logged on, for example the name you pass to `rr.set_time`.
  If you only use the built-in timestamps, use `"log_time"` (or `"log_tick"`, if you enabled it with `rr.set_log_tick_enabled(True)` or `RERUN_LOG_TICK=1`).
- `start`: the start of the range.
- `end`: the end of the range.

Set `start` and `end` with a `TimeRangeBoundary`:

- `TimeRangeBoundary.cursor_relative()`: relative to the time cursor.
  Use this for sliding windows.
- `TimeRangeBoundary.absolute()`: a fixed time.
- `TimeRangeBoundary.infinite()`: unbounded.
  For example, `start=rrb.TimeRangeBoundary.infinite()` and `end=rrb.TimeRangeBoundary.cursor_relative()` show all data up to the cursor.

`cursor_relative()` and `absolute()` take one keyword argument that matches the kind of timeline:

- `seconds` or `nanos`: for timelines set with `rr.set_time(…, duration=…)` or `rr.set_time(…, timestamp=…)`.
- `seq`: for timelines set with `rr.set_time(…, sequence=…)`.

You can pass one `VisibleTimeRange` or a list of them, one per timeline.
The range for the active timeline is used.

### Set the time range per entity

To give one entity a different range than the rest of the view, add a `VisibleTimeRanges` override for its entity path:

snippet: howto/visualization/blueprint_view_options[per_entity_time_range]

See [Override path rules](#override-path-rules) for the required entity paths.

You can also set time ranges in the Viewer: select a view or an entity, and edit "Visible time range" in the selection panel.

### Missing or persistent data

See [Why does my data disappear?](performance.md#some-of-my-data-is-not-shown) and [Latest-at semantics](../data-model/latest-at.md) for data that is missing or stays visible.

### Query range and axis window

A visible time range controls which data a view queries, while a plot's axis window controls what part of the time axis is visible.
See [Query range and axis window](../reference/types/views/time_series_view.md#query-range-and-axis-window).

### Show history in 2D and 3D

#### 2D history

By default, a 2D view shows the latest value of each entity at the time cursor.
Set `time_ranges` on `Spatial2DView` to show trails or accumulate data over time.
The 3D history example below also applies to 2D views: replace `Spatial3DView` with `Spatial2DView`.


#### 3D trails

Pass a `VisibleTimeRange` to the `time_ranges` parameter of the view:

snippet: archetypes/line_strips3d_time_window

Everything logged in the 5 seconds before the time cursor is now drawn at once.
This is how you draw trails: log one short line segment or one point per time step, and let the time range accumulate them.

### Link the time axis of several plots

To pan and zoom the time axis of several plots together, set `link` on the `TimeAxis` of each view:

```python
rrb.Vertical(
    rrb.TimeSeriesView(origin="/imu", axis_x=rrb.TimeAxis(link="LinkToGlobal")),
    rrb.TimeSeriesView(origin="/motors", axis_x=rrb.TimeAxis(link="LinkToGlobal")),
)
```

All views with `link="LinkToGlobal"` share one time axis range.
This works for `TimeSeriesView` and the `time_view` of `StateTimelineView`.
The default is `"Independent"`.

## Annotation context

Any visualization that assigns an identifier ("Class ID") to an instance or entity can benefit from using Annotations.
By using an Annotation Context, you can associate labels and colors with a given class and then re-use
that class across entities.

<!-- Example link should point to `latest` but at the time of writing the samples just got renamed -->
This is particularly useful for visualizing the output of classification algorithms
(as demonstrated by the [Detect and Track Objects](https://github.com/rerun-io/rerun/tree/main/examples/python/detect_and_track_objects) example),
but can be used more generally for any kind of reoccurring categorization within a Rerun recording.

<picture>
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/classids/7f881338f1970161f52a00f1ddd01d4dcccf8a46/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/classids/7f881338f1970161f52a00f1ddd01d4dcccf8a46/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/classids/7f881338f1970161f52a00f1ddd01d4dcccf8a46/1024w.png">
  <img src="https://static.rerun.io/classids/7f881338f1970161f52a00f1ddd01d4dcccf8a46/full.png" alt="viewer screenshot showing various tracked objects and their class ids">
</picture>


### Keypoints & keypoint connections

Rerun allows you to define keypoints *within* a class.
Each keypoint can define its own properties (colors, labels, etc.) that overwrite its parent class.

A typical example usage of keypoints is annotating the joints of a skeleton within a pose detection.
In that case, the entire detected pose/skeleton is assigned a Class ID and each joint within gets a Keypoint ID.

You can also define connections between keypoints as part of your annotation class description.
The Viewer will draw the connecting lines for all connected keypoints whenever that class is used.
Just as with labels and colors this allows you to use the same connection information on any instance of that class in your scene.

Keypoints are currently only applicable to 2D and 3D points.

<picture>
  <img src="https://static.rerun.io/keypoints/07b268032ab7cd26812de6b83e018b8ab55ed2f2/full.png" alt="keypoint shown on a 3D skeleton">
</picture>


### Logging an annotation context

Annotation Context is typically logged as [static](../data-model/timelines.md#static-data) data, but can change over time if needed.

The Annotation Context is defined as a list of Class Descriptions that define how classes are styled
(as well as optional keypoint style and connection).

Annotation contexts are logged with:

* C++: 🌊[`rerun::AnnotationContext`](https://ref.rerun.io/docs/cpp/stable/structrerun_1_1archetypes_1_1AnnotationContext.html)
* Python: 🐍[`rr.AnnotationContext`](https://ref.rerun.io/docs/python/stable/common/archetypes/#rerun.archetypes.AnnotationContext)
* Rust: 🦀[`rerun::AnnotationContext`](https://docs.rs/rerun/latest/rerun/archetypes/struct.AnnotationContext.html#)

snippet: tutorials/annotation_context


### Affected entities

Each entity that uses a Class ID component (and optionally Keypoint ID components) will look for
the nearest ancestor in the [entity path hierarchy](../data-model/entity-path.md#path-hierarchy-functions) that has an Annotation Context defined.

For fields that support annotation context, the Viewer automatically uses recorded values when available, otherwise annotation context when Class IDs or Keypoint IDs are present.
You can also select annotation context explicitly with a [visualizer component mapping](component-mappings.md).
Once annotation context is selected as the source for a field, recorded values for that field are ignored.
The Viewer resolves values from Class IDs and Keypoint IDs, then uses the view default or visualizer fallback when the annotation context does not define a value.


See the [2D view](../reference/types/views/spatial2d_view.md#segmentation-images) for segmentation colors and [image overlays](../reference/types/views/spatial2d_view.md#overlaying-annotations-on-images).

## Text labels in 2D and 3D

This section covers label placement, visibility, and limitations in 2D and 3D views.

### Add labels

Many 2D and 3D archetypes have a `labels` field:
[`Points2D`](../reference/types/archetypes/points2d.md),
[`Points3D`](../reference/types/archetypes/points3d.md),
[`Boxes2D`](../reference/types/archetypes/boxes2d.md),
[`Boxes3D`](../reference/types/archetypes/boxes3d.md),
[`Arrows2D`](../reference/types/archetypes/arrows2d.md),
[`Arrows3D`](../reference/types/archetypes/arrows3d.md),
[`LineStrips2D`](../reference/types/archetypes/line_strips2d.md),
[`LineStrips3D`](../reference/types/archetypes/line_strips3d.md),
[`Ellipses2D`](../reference/types/archetypes/ellipses2d.md),
[`Ellipsoids3D`](../reference/types/archetypes/ellipsoids3d.md),
[`Capsules3D`](../reference/types/archetypes/capsules3d.md),
and [`Cylinders3D`](../reference/types/archetypes/cylinders3d.md).

```python
rr.log(
    "detections",
    rr.Boxes2D(
        mins=[[10, 10], [80, 40]],
        sizes=[[50, 30], [40, 40]],
        labels=["car", "person"],
    ),
)
```

- With one label per instance, each instance gets its own label.
- With a single label, it is placed once, at the center of the entity.

Labels can also come from an [annotation context](#annotation-context), through class IDs.

### Why are my labels not shown?

By default, labels are only shown when the entity has a single label, or when it has few instances.
This keeps large point clouds readable.
To always show them, set `show_labels=True`:

```python
rr.log("points", rr.Points3D(positions, labels=names, show_labels=True))
```

You can also toggle `show_labels` in the Viewer: select the entity and change it in the visualizer section of the selection panel.

### A standalone text label

There is no archetype for text alone.
To place a label at a position in 2D or 3D, log a single point with a label, and make the point small:

```python
rr.log("world/label", rr.Points3D([[1.0, 2.0, 0.5]], labels="Start", radii=0.001))
```

### Limitations

Labels are drawn at a fixed screen size.
You cannot change the font size or the font, and labels do not scale with the zoom level.
See [missing features](../development/roadmap.md#missing-features).
