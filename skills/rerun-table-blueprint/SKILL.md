---
name: rerun-table-blueprint
description: Change how a table looks in the Rerun viewer by writing a table blueprint. The segments of a dataset show as a table too. Read this whenever asked to hide, reorder or rename columns, filter rows, show rows as cards with previews, or chart a table's columns, such as a scatter plot. Also read it when the user wants to find, compare or spot records of a table or segments of a dataset, such as outliers, since a scatter plot shows them. For the layout of a single recording, read rerun-blueprint instead. Read both to design a preview.
user_invocable: true
allowed-tools: Read, Grep, Bash, WebFetch
---

# Rerun table blueprint

**To change how a table looks, change its table blueprint.** Don't click through the viewer's menus to do it.
Previews and view layouts use the same views as a recording, so read the `rerun-blueprint` skill too when you design a preview.
Import the Python API as `import rerun.blueprint as rrb`.

Once per session, before you start, check the Rerun version with the `rerun-update` skill.

## Build first, then offer variations

When the request and the data make it clear what to build, build it without asking.
Ask first when they don't, such as when a dataset has several scenes and none stands out as the one to preview.
Write the most useful table blueprint for the data, verify it, say in one or two lines what you built, and offer two or three concrete variations.

What to build first:
- To find or compare records, such as good and bad ones, or for a chart: a scatter plot in a [view layout](#view-layouts).
  A row filter hides the records to compare with, so only filter when the user asks for it.
- To see what's in it, such as "visualize this dataset": [cards with previews](#cards-and-previews) if the recordings have something to look at, such as a camera or a 3D scene, else a scatter plot.
  A few points or only scalars are not enough for cards.
- Without useful number columns or previews: hide empty and internal columns, and give the rest readable names.

Look at the entities in `viewer_get_dataset_schema` to choose between cards and a scatter plot.

Writing over the table blueprint on screen is safe, so do it without asking.
The viewer only changes its own copy: the blueprints registered on the server stay as they are.
Tables have no blueprint dropdown.
When you report what you built, say that undo brings the old layout back, one step per write.

## Columns and filters

Every table has a table blueprint.
It sets which columns show, their order and names, the row filters, and whether rows show as a table, as cards, or in a view.
When asked to make a table look nice, hide columns or filter rows, write this blueprint.

This hides two columns and shows three others first.
Listed columns come first, the rest keep their default order and visibility:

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

`Column` takes the column's name as the table has it, such as `property:episode:uuid`, not its header.
Registering makes it the default for everyone who opens the table, and the server must be able to read the URI.
For a local file, [stage it first](https://rerun.com/docs/manage/write-data#stage-a-file-before-registering-it).

Row filters are SQL expressions, one per string, all of which must be true for a row:
`rrb.TableBlueprint(filters=["\"task\" ILIKE '%pick%'", '"duration" > 10'])`.
Double quotes for column names, single quotes for strings, and `any_match("column", x -> …)` for list columns.

With the viewer MCP, change the table on screen directly:
`viewer_get_table_schema` names the columns, `viewer_get_blueprint` with `{"table": {}}` reads the table blueprint, and `viewer_set_blueprint` with `{"table": {}, "mode": "partial"}` updates only supplied fields.
Omitting `mode` or choosing `"full"` replaces the table blueprint.
Both modes replace arrays, such as `column_order` or `component_map`, as a whole.
Add a view and the reference to it in the same call, since a write with a broken reference is rejected.
`viewer_set_blueprint` returns an error for a column name the table lacks, or a filter that fails.
A column's entry sits at `/table/layouts/table/columns/<column name>`, with each `:` and space in the name escaped as `\:` and `\ `, which JSON writes as `\\:` and `\\ `.

## Cards and previews

A column with recording links can show previews, in the card layout or the table layout.
Prefer cards.

A preview is a normal view of the segment's recording.
For anything beyond the example below, read the `rerun-blueprint` skill: it says which view shows which archetype, and how to set the origin, the contents, the coordinate frame and the component defaults.

For a request such as "table with previews" on a dataset with cameras, write cards with one 2D preview of the main camera, then offer to change it.
Take the entity from `viewer_get_dataset_schema`.
If it lists `asset_ids`, `viewer_get_dataset_assets_schema` names the entities in each asset, such as robot meshes for a 3D preview.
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
For the whole Python API, including cards and segment previews, see
[Configure table layouts and segment previews](https://rerun.com/docs/visualize/browse-datasets#configure-table-layouts-and-segment-previews).

## View layouts

A view layout draws every record of a table in one view.
Use it when asked for a chart of a table's columns, such as a scatter plot.
Also use it when the user wants to find or compare records, such as "which episodes are too long?", see [Choose the columns](#choose-the-columns).

The view shows one entity, `/rows`, with one instance per record.
`/rows` only has a `row_index` component, with the index of each record.
All data on `/rows` is static, so view classes that show data over time, such as `TimeSeries`, show nothing.
A visualizer instruction on `/rows` reads the columns through its `component_map`, with sources of `"kind": 5` (Column) and the column name from `viewer_get_table_schema` as `source`.
Several sources combine into one value, such as two scalar columns into a 2D position.
A cell with exactly one value gives that value, any other cell gives null.

This scatter plot draws one point per record, at the `my_x` and `my_y` columns, with a color for each value of `my_category`.
Keep all of these settings in a scatter plot:

- `SpatialInformation.axes` of `[3, 1, 6]` is RUB, so Y points up like in a plot.
- `Rulers` shows the coordinates along the edges. `name_x` and `name_y` are only for a unit of one or two characters, such as `s`, `mm` or `#` for a count. Leave a name out if the unit is unknown or longer, and never write the column name there. Put the column names in the `display_name` of the view instead.
- `VisualBounds2D.fit` of `Stretch` scales X and Y independently. The default keeps the same scale for both, which draws columns with different ranges as a line. Leave out `range`, so that the view fits all points.
- `radii` of `-4.0` in the view defaults gives each point a radius of 4 UI points at any zoom. Negative radii are in UI points, positive ones in the units of the axes.
- The `color_for()` selector on `Points2D:colors` gives equal values the same color. Leave this mapping out if no column has categories.
- `Points2D:labels` holds the category of each point, for [finding out what each color means](#find-out-what-each-color-means). Keep `show_labels` at `false`, since labels cover the points.

The view layout lives at `/table/layouts/view`.
If the table already has one, reuse the UUIDs of its view and its visualizer instruction, from `viewer_get_blueprint`.
A write that leaves the old view unused is rejected.
When you change the columns of X or Y, also set `"range": null` in `VisualBounds2D`, which fits the view to the new points.
Otherwise, replace `<view-id>` and `<instruction-id>` with new lowercase UUIDs:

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
    "Rulers": {"visible": true, "name_x": "s", "name_y": "mm"}
  },
  "/view/<view-id>/VisualBounds2D": {
    "VisualBounds2D": {"fit": "Stretch"}
  },
  "/view/<view-id>/defaults": {
    "Points2D": {"radii": [-4.0], "show_labels": false}
  },
  "/view/<view-id>/ViewContents/overrides/rows/visualizers": {
    "ActiveVisualizers": {"instruction_ids": ["<instruction-id>"]}
  },
  "/view/<view-id>/ViewContents/overrides/rows/visualizers/<instruction-id>": {
    "VisualizerInstruction": {"visualizer_type": "Points2D", "component_map": [
      {"target": "Points2D:positions", "sources": [{"kind": 5, "source": "my_x"}, {"kind": 5, "source": "my_y"}]},
      {"target": "Points2D:colors", "sources": [{"kind": 5, "source": "my_category", "selector": "color_for()"}]},
      {"target": "Points2D:labels", "sources": [{"kind": 5, "source": "my_category"}]}
    ]}
  }
}
```

Write it with `"mode": "partial"` to keep the user's table and card layouts.
In Python, see `rrb.table.ViewLayout`.

### Choose the columns

When the user names the columns, plot those.
"A over B" and "A against B" mean A on Y and B on X.
When the user instead says what they want to find, pick the columns yourself and write the plot without asking:

- **X and Y**: the two number columns whose relation answers the question. For a ratio without a column of its own, such as the energy per distance, put one part on X and the other on Y: records with the same ratio lie on one line through the origin.
- **Only columns about the content**: never use how the data is stored, such as `rerun_size_bytes`, `rerun_num_chunks` or `rerun_last_updated_at`, for any axis or color, unless the user asks about storage. It tells users nothing about what happened in a recording. Don't fall back to it when you lack a second column.
- **Only one useful number column**: put it on Y and the row index on X, with `{"kind": 1, "source": "row_index"}` as the first source of `Points2D:positions`, and leave out `name_x`. Outliers stand out above or below the rest.
- **Color**: one more column that helps to answer the question, such as the robot, the task or the success. Use a column with few different values: text, a boolean or a small integer. Never use `color_for()` on an ID or a measured number, since nearly every point gets its own color. Add it also when the user only named X and Y, if such a column exists, and say so.

`viewer_get_table_schema` only gives names and types, so read some rows first if a name does not tell you what a column holds.

If no column measures what the user asks about, such as how much a robot moved, plot the closest column about the content, and tell the user that it is only a stand-in.
`viewer_get_dataset_schema` names the entities that hold the real data. A measure computed from them can be plotted once it is a property of each segment, so offer that.

### Find out what each color means

A view has no color legend, so read the colors from the labels and tell the user which color is which value:

1. Take a screenshot of the plot. It also shows the number of rows, below the plot.
2. With fewer than 1000 rows, set `show_labels` to `true` in the view defaults with a partial write, and take a second screenshot. Each label has the color of its point.
3. Set `show_labels` back to `false`.

Otherwise only say which column the color shows, and don't guess which color is which value.
