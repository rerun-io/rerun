---
name: rerun-blueprint
description: Change how the Rerun viewer looks by writing a blueprint, for a recording or for a table. Read this whenever asked to change the look of the viewer, such as laying out a recording or dataset, designing a default blueprint, deciding which views show which entities, or making a segment or catalog table look nice by hiding columns, changing column order or filtering rows, or charting a table's columns, such as a scatter plot. Covers archetype-to-view mapping, layout reasoning, the rrb construction API, the contents grammar, table blueprints, and the screenshot loop.
user_invocable: true
allowed-tools: Read, Grep, Bash, WebFetch
---

# Rerun blueprint

**To change how the viewer looks, change the blueprint.** This holds for a
recording's layout, views and their properties, and for a table's columns, row
filters and cards. Don't click through the viewer's menus to do it. With the
viewer MCP, read and write the blueprint with `viewer_get_blueprint` and
`viewer_set_blueprint` rather than the low-level click tools.

Once per session, before you start, check the Rerun version with the `rerun-update` skill.

A blueprint decides how a recording is shown, and the recording decides what exists.
Read the data, design a first layout, then **verify state before assessing screenshots** until it reads at a glance.
The constructors are discoverable (`dir(rrb)`,
`help(rrb.Spatial3DView)`); this skill covers what you can't guess. Import as
`import rerun.blueprint as rrb`.

## Build first, then offer variations

When asked to create or design a blueprint, don't ask what kind of blueprint the user wants.
Pick the most useful blueprint for the data, write it, and verify it.
Then say in one or two lines what you built, and offer two or three concrete variations to choose from.
A first try on screen is easier to react to than a question about a blueprint the user cannot see.

What to build first:
- For a dataset, write the blueprint of its segment table: cards with a preview of the main camera, plus the property columns that tell segments apart, such as the task. See [Tables](#tables).
- For a recording, lay out its views with steps 1–4 below.
- For a plain table, hide empty and internal columns, and give the rest readable names.

Writing over the blueprint on screen is safe, so do it without asking, even when the recording already has a full layout.
The viewer only changes its own copy: the blueprints registered for a dataset stay as they are on the server, and the user can pick one of them again in the blueprint dropdown.
Each write is also a step in the blueprint's undo history.
When you report what you built, say that undo or the blueprint dropdown brings the old layout back.
Ask before writing only when an edit could apply to several existing views (see below).

## Editing a recording's blueprint through MCP

If a request could apply to multiple views and the intended view is unclear, ask the user which view they mean before editing, with elicitation if you have it.

Without a target, `viewer_get_blueprint` and `viewer_set_blueprint` use what is on screen: the table if one is shown, else the active recording.
Use `{"recording": {}}` to target the active recording even when a table is shown.
`viewer_set_blueprint` accepts `mode: "full"` (default) or `mode: "partial"`.
Use partial mode for focused edits: send only changed fields, leaving the layout and all omitted fields untouched.
Full mode clears omitted fields and entities; use it for a complete layout, reading the existing blueprint first to preserve settings you intend to keep.
Both modes replace arrays and struct-valued fields as a whole, so preserve other entries when changing lists such as `component_map` or `instruction_ids`.
Set a field to `null` to clear it; an empty object is a no-op in partial mode.
Reuse view and container UUIDs when editing them.
For a deliberate layout, set `root_container` to the root container UUID and set both `auto_layout` and `auto_views` to `false` in `/viewport` → `ViewportBlueprint`.
Automatic layout can rearrange the supplied tree, and automatic views can add unwanted panes.
In full mode, an explicit root defaults omitted automatic options to `false`, but values copied from the previous blueprint are preserved.
Partial mode preserves omitted automatic options, even when changing the root.
A write that would break a reference is rejected, and nothing is written.
That covers a missing or unreferenced view, container, or visualizer instruction, and a loop of containers.
So add a new view and the reference to it in the same call.
Delete a view in the same call that takes it out of `contents`, with `{"Clear": {"is_recursive": false}}` on the view and on every entity below it in `viewer_get_blueprint`, such as `/view/<uuid>/ViewContents`.

After each write, check the views and their `reports` in `viewer_get_state`, plus logs appended to tool results.
If the structure differs, inspect `viewer_get_blueprint` before retrying.
Then check a screenshot for framing and readability before reporting completion.

### Component defaults and overrides

For view-wide styling, prefer [component defaults](https://rerun.io/docs/agents/mcp#component-defaults-for-a-whole-view).
For example, send `{"/view/<view UUID>/defaults": {"Boxes3D": {"show_labels": false}}}` as the `json` string of a partial update to hide Boxes3D labels.
Defaults apply across the view but do not supersede logged values or per-entity overrides.

For selected entities or to supersede logged values, follow the [MCP component override example](https://rerun.io/docs/agents/mcp#component-overrides).
Verify the effective value in the entity's Visualizers section and the visual result, not just stored rows.

### Read recording data in a web view

With MCP, check `viewer_list_view_types` for `Web` first.

Use `rrb.WebViewContent(html=…)` for a page that needs recording data.
Inside the page, connect to its hosting view instead of hard-coding a blueprint UUID:

```js
const client = await WebViewerClient.connect();
const { components } = await client.view.latestAt("/points", ["Points3D:positions"]);
```

The client exposes all `ViewerControls` operations, including `client.getState()` and `client.setTime(…)`.
`client.view` is a shortcut for the hosting view.
Use `client.on("time_update", callback)` or `client.on("selection_change", callback)` instead of polling.
Use `client.once(…)` for the next event only.
Call the function returned by `on` or `once` to unsubscribe.
Only supply HTML you trust to control the viewer and read its data.
A non-empty `url` takes precedence over `html` and is display-only.

## Tables

A dataset's segment table and catalog tables have a table blueprint of their
own, separate from a recording's. It sets which columns show, their order and
names, the row filters, and whether rows show as a table, as cards, or in a view. When asked
to make a table look nice, hide columns or filter rows, write this blueprint.

This hides two columns and shows three others first. Listed columns come first,
the rest keep their default order and visibility:

```python
blueprint = rrb.TableBlueprint(
    table_layout=rrb.table.TableLayout(
        columns=[
            rrb.table.Column("recording link"),
            rrb.table.Column("property:episode:current_task", name="Task"),
            rrb.table.Column("property:episode:success"),
            rrb.table.Column("property:episode:ext1_cam_serial", visible=False),
            rrb.table.Column("property:episode:ext2_cam_serial", visible=False),
        ],
    ),
)
blueprint.save("my_app", path)
dataset.register_table_blueprint(path.as_uri(), name="segments")
```

`Column` takes the column's name as the table has it, such as
`property:episode:uuid`, not its header. Registering makes it the default for
everyone who opens the table, and the server must be able to read the URI.
For a local file, [stage it first](https://rerun.io/docs/manage/write-data#stage-a-file-before-registering-it).

Row filters are SQL expressions, one per string, all of which must be true for a
row: `rrb.TableBlueprint(filters=["\"task\" ILIKE '%pick%'", '"duration" > 10'])`.
Double quotes for column names, single quotes for strings, and
`any_match("column", x -> …)` for list columns.

With the viewer MCP, change the table on screen directly:
`viewer_get_table_schema` names the columns, `viewer_get_blueprint` with
`{"table": {}}` reads the table blueprint, and `viewer_set_blueprint` with
`{"table": {}, "mode": "partial"}` updates only supplied fields.
Omitting `mode` or choosing `"full"` replaces the table blueprint.
`viewer_set_blueprint` returns an error for a column name the table lacks, or a filter
that fails. A column's entry sits at `/table/layouts/table/columns/<column name>`,
with each `:` and space in the name escaped as `\:` and `\ `, which JSON writes
as `\\:` and `\\ `.

Cards and previews need a dataset's segment table.
A plain table, such as a catalog table entry, has no card layout.
To tell which one is open, read the `location` from `viewer_get_state`: `/dataset/<id>` is a dataset.
For `/entry/<id>`, find that id in the `url` of the `servers` entries and read its `kind`: `ENTRY_KIND_DATASET` or `ENTRY_KIND_TABLE`.
When a plain table is open, say so in one line.

For a vague request such as "table with previews", don't ask first.
Write cards with one 2D preview of the first camera entity, then offer to change it.
Take the entity from `viewer_get_dataset_schema`.
Call `viewer_set_blueprint` with `{"table": {}, "mode": "full"}` and this `json`, which shows a 2D preview of `/camera/ext1` on each card.
Replace `<view-id>` with a new UUID, the same one in all three places:

```json
{
  "/table": {"TableBlueprint": {"layout": "Cards"}},
  "/table/layouts/cards": {
    "CardLayout": {"link": "recording link", "field_order": ["recording link"]}
  },
  "/table/layouts/cards/fields/recording\\ link": {
    "TableColumnPreview": {"views": "/view/<view-id>"}
  },
  "/view/<view-id>": {
    "ViewBlueprint": {"class_identifier": "2D", "space_origin": "/camera/ext1"}
  },
  "/view/<view-id>/ViewContents": {
    "ViewContents": {"query": "+ /camera/ext1/**"}
  }
}
```

`"full"` replaces the whole table blueprint, which suits a table nobody has configured yet.
Use `"partial"` when the user has already changed the table: it changes only the fields you send, and keeps their column order and filters.
Every name in `field_order` must be a column from `viewer_get_table_schema`.
Check the write with `viewer_get_blueprint`, not a full-window screenshot.
The [MCP docs](https://rerun.io/docs/agents/mcp#table-blueprints) have more examples.
For the whole Python API, including cards and segment previews, see
[Configure table layouts and segment previews](https://rerun.io/docs/visualize/browse-datasets#configure-table-layouts-and-segment-previews).

### View layouts

A view layout draws every record of a table in one view.
Use it when asked for a chart of a table's columns, such as a scatter plot.
It works for plain tables and for a dataset's segment table, where each record is a segment.

The view shows one entity, `/rows`, with one instance per record.
`/rows` only has a `row_index` component, with the index of each record.
All data on `/rows` is static, so view classes that show data over time, such as `TimeSeries`, show nothing.
A visualizer instruction on `/rows` reads the columns through its `component_map`, with sources of `"kind": 5` (Column) and the column name from `viewer_get_table_schema` as `source`.
Several sources combine into one value, such as two scalar columns into a 2D position.
A cell with exactly one value gives that value, any other cell gives null.

This draws one point per record, at the `my_x` and `my_y` columns.
`SpatialInformation.axes` of `[3, 1, 6]` is RUB, so Y points up like in a plot, and `Rulers` shows the coordinates along the edges.
The view layout lives at `/table/layouts/view`.
Replace `<view-id>` and `<instruction-id>` with new UUIDs:

```json
{
  "/table": {"TableBlueprint": {"layout": "View"}},
  "/table/layouts/view": {"ViewLayout": {
    "view": "/view/<view-id>"
  }},
  "/view/<view-id>": {
    "ViewBlueprint": {"class_identifier": "2D", "display_name": "my_y over my_x", "space_origin": "/rows"}
  },
  "/view/<view-id>/ViewContents": {
    "ViewContents": {"query": "+ /rows"}
  },
  "/view/<view-id>/SpatialInformation": {
    "SpatialInformation": {"axes": [3, 1, 6]}
  },
  "/view/<view-id>/Rulers": {
    "Rulers": {"visible": true, "name_x": "my_x", "name_y": "my_y"}
  },
  "/view/<view-id>/ViewContents/overrides/rows/visualizers": {
    "ActiveVisualizers": {"instruction_ids": ["<instruction-id>"]}
  },
  "/view/<view-id>/ViewContents/overrides/rows/visualizers/<instruction-id>": {
    "VisualizerInstruction": {"visualizer_type": "Points2D", "component_map": [
      {"target": "Points2D:positions", "sources": [{"kind": 5, "source": "my_x"}, {"kind": 5, "source": "my_y"}]}
    ]}
  }
}
```

Write it with `"mode": "partial"` to keep the user's table and card layouts.
In Python, see `rrb.table.ViewLayout`.

## 1. Read the data

With viewer MCP, start with `viewer_get_recording_schema` for compact entity → archetype lists (the default).
Check `omitted_entities`; narrow with `entity_path` or raise `max_entities` to cover the remaining entities.
Request detailed schema only for entities that need it, by setting `with_components: true` and `entity_path`.

Enumerate every `(entity_path, archetype)` pair first — the archetype picks the
view, the entity path scopes it. For a dataset (see `rerun-catalog-queries`):

```python
for c in dataset.schema().component_columns():
    print(c.entity_path, c.archetype, c.component_name)
```

For a local recording, stream it with `RrdReader` and read `entity_path` and
the archetype off each chunk (see `rerun-chunk-processing`).

The dataset schema alone doesn't list every entity a view can show. Assets are
static data such as URDF robot meshes, which the viewer applies to every segment,
but they don't appear in the segment entities. When `viewer_get_dataset_schema`
lists `asset_ids` next to `entities`, call `viewer_get_dataset_assets_schema` to
get the entities in each asset, and read it before choosing between a 2D and a
3D view or preview. For example, `asset_ids: ["urdf-model-left", "urdf-model-right"]`
means the robot models can go in a `Spatial3DView`.

## 2. Map archetype to view

| Archetype family                                                                      | View                                                |
| ------------------------------------------------------------------------------------- | --------------------------------------------------- |
| `Points2D`, `Image`, `EncodedImage`, `Boxes2D`, `LineStrips2D`, `Pinhole` projections | `Spatial2DView`                                     |
| `Points3D`, `Mesh3D`, `Boxes3D`, `LineStrips3D`, `Transform3D`, `Asset3D`             | `Spatial3DView`                                     |
| `Scalars`, `SeriesLines`, `SeriesPoints`                                              | `TimeSeriesView`                                    |
| `TextLog` / `TextDocument` / `BarChart`                                               | `TextLogView` / `TextDocumentView` / `BarChartView` |
| `Tensor`, `DepthImage` (heatmap)                                                      | `TensorView`                                        |
| `GeoPoints`, `GeoLineStrings`                                                         | `MapView`                                           |
| `GraphNodes`, `GraphEdges`                                                            | `GraphView`                                         |
| raw component values of a single entity at the time cursor                            | `RawDataView`                                       |
| tabular / multi-entity / time-range inspection                                        | `DataframeView`                                     |

Asset entities, such as `Asset3D` and URDF meshes, go in a `Spatial3DView`.

`RawDataView` displays all components (including nested fields) of one entity at the time cursor by default, optionally filtered via `RawDataRows`.
It cannot combine multiple entities — use `DataframeView` for a table across multiple entities or across a time range.
Because `contents` defaults to `"$origin/**"`, scope a `RawDataView` to one entity (e.g. `contents="$origin"` in Python, or `"+ /entity"` in MCP) so it does not match descendants and warn.

## 3. Group entities into views

This step is just deciding which entities share a view. Sizing and placement are
mechanics you tune by eye in the screenshot loop, not rules to settle up front.

- **Group by shared path prefix.** Entities under a common prefix usually belong
  in one view. Don't give every entity its own pane: dozens of raw message
  entities go in one `DataframeView`, or get left out, rather than a pane each.
- **One spatial frame per spatial view.** A whole `Transform3D` tree goes in one
  `Spatial3DView` at the common ancestor; a `Pinhole` camera gets its own
  `Spatial2DView` rooted at the camera so images inherit the projection.
- **Collapse scalars.** Many `Scalars` under a prefix → one `TimeSeriesView` over
  the prefix, not one each. Split only when value ranges clash.
- **`column_shares`/`row_shares` are relative weights** on a container's
  children, equal by default. Tune them from the screenshots.

## 4. Construct it

Containers (`Grid`, `Horizontal`, `Vertical`, `Tabs`) hold views. Default a flat
set to `Grid`; use the others for a deliberate split, `Tabs` for alternatives
competing for one slot (left/right/depth cameras). **Always set an explicit
`origin` and `name`** — `origin` defaults to `/`, which dumps the whole tree into
one view (the usual cause of an unreadable blob).

```python
blueprint = rrb.Blueprint(
    rrb.Horizontal(
        rrb.Spatial3DView(origin="/world", name="Scene"),
        rrb.Vertical(
            rrb.Spatial2DView(origin="/world/camera", name="Camera"),
            rrb.TimeSeriesView(origin="/sensors", name="Sensors"),
        ),
        column_shares=[3, 2],
    ),
    rrb.TextLogView(origin="/logs", name="Logs"),
    collapse_panels=True,
)
```

`contents` defaults to `"$origin/**"`. Scope a view with include/exclude rules,
e.g. `contents=["+ $origin/**", "- $origin/internal/**"]`. A bare line is an
include; `/**` is the only wildcard (matches a subtree). Most-specific rule wins,
ties go to the last, unmatched paths are excluded.

**Coordinate frames.** A spatial view only renders entities it can place relative
to its target frame. `Transform3D`/`Pinhole` logged on entities compose down the
tree, so `origin` is enough. But **named frames** (`CoordinateFrame(frame=...)`,
common in ROS/MCAP) live in a separate frame graph — point the view at a frame
the data occupies via `spatial_information=rrb.SpatialInformation(target_frame="<frame>")`.
The tell is an empty 3D view with "No transform path from `<frame>`…" errors:
`origin="/"` targets the root `tf#/`, which connects to nothing if the tf tree
was never materialized. Read the `CoordinateFrame:frame` values, target the one
the main 3D content sits in, and exclude entities in unconnected frames.

## 5. Iterate from screenshots

With the viewer MCP, iterate on the viewer the user is looking at: `viewer_set_blueprint`, then `viewer_save_screenshot`.
The rest of this section is for building a blueprint in Python.

Spawn the viewer and load the recording once, then re-send blueprints into the
same viewer; each send + screenshot is one cheap iteration. Render, look, revise.

The blueprint binds to the data by store identity, **both application id and
recording id**. A loaded `.rrd` keeps its own identity, so build the stream from
the rrd's values (set both; `recording_id` otherwise defaults to a random one).
Mismatch either and the viewer keeps blueprint and data as separate recordings
and never applies the blueprint.

```python
import time
import rerun as rr
import rerun.blueprint as rrb
from rerun.chunk import RrdReader

store = RrdReader("segment.rrd").recordings()[0]  # the rrd's application id + recording id

with rr.Viewer.spawn(headless=True, port=9879) as viewer:
    rec = rr.RecordingStream(store.application_id, recording_id=store.recording_id)
    rec.connect_grpc(url=viewer.url)
    rec.log_file_from_path("segment.rrd")

    def shot(blueprint, path):
        rec.send_blueprint(blueprint, make_active=True, make_default=True)
        time.sleep(2)  # let the import finish and a frame render; bump if a view is blank
        viewer.save_screenshot(path)  # view_id=view.id for a single view

    shot(blueprint_v1, "bp_v1.png")
    # Read bp_v1.png, revise, send the next one into the same viewer.
    shot(blueprint_v2, "bp_v2.png")
```

To bake a finished blueprint in instead, pass `default_blueprint=` to `rr.init` /
`spawn` / `connect_grpc` / `save`, or `blueprint=` to `notebook_show`.

## Gotchas

- A `DataframeView` shows "Unknown timeline" without a query:
  `query=rrb.archetypes.DataframeQuery(timeline="<timeline>", apply_latest_at=True)`.
- A view back blank? The importer may not have finished (bump the settle) or the
  cursor sits before the data.
  Call `viewer_set_time_cursor` with `play_state: "PLAY_STATE_FOLLOWING"` to follow the latest data.

## See also

- `rerun-data-model` — entities, archetypes, timelines.
- `rerun-catalog-queries` — enumerate entities in a dataset.
