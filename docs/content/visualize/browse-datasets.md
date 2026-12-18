---
title: Browse datasets and tables
order: 100
description: Browse the recordings in a dataset, explore and annotate tables, and configure table layouts and segment previews
keywords: episode, episodes, recordings, teleoperation, policy evaluation, table blueprint, cards, segment previews
---

Browse collections of recordings, compare segments, and explore tables of metrics and notes in the Viewer.
See [How the Viewer is organized](organization.md) for the two blueprint kinds.

## Browse recordings in a dataset

Robotics workflows often produce many recordings: teleoperation episodes, for example, or runs from evaluating a policy.
A dataset gives you an overview of these recordings so you can find, compare, and inspect the episodes you need.
Each recording in a dataset appears as a **segment**.

### Open a collection

For local `.rrd` files, open several files or a folder in the Viewer using the file dialog, drag and drop, or the command line.
The built-in Viewer catalog groups files with the same [application ID](../data-model/recordings.md#application-ids) into a dataset.
Select it under **Viewer catalog** in the Sources panel.
See [Importing files](../convert/open-any-file.md) for the available options and formats.

For recordings on a Rerun DB server, connect the Viewer to the server and select a dataset in Sources.
See how to connect to [Rerun DB](../rerun-db/overview.md#connect-to-rerun-db) or [Rerun DB Local](../manage/rerun-db-local.md#starting-the-server).
The dataset contains recordings [registered as segments](../manage/catalog-object-model.md#datasets).

### Find and compare segments

Open the dataset's **Segments** tab to browse its recordings.
Each row represents a segment, and recording-level properties appear as columns.
Choose which columns to show in the Columns menu, sort by a column, or use the filter bar to narrow the rows.
Switch between table and cards to compare segments in the layout that suits your data, then open a segment to inspect its recording.

See [Properties and segment tables](../manage/properties-and-segments.md) for how properties become columns, and [Configure table layouts and segment previews](#configure-table-layouts-and-segment-previews) for configuring cards and previews.

### Explore the schema

The **Schema** tab shows what data is available across the dataset without opening each recording.
Its schema combines the entities and components found across the dataset's segments and their layers.
Use it to find, for example, the camera, joint, or sensor data you can inspect or query.

Search or browse the entity tree, then select an entity to see its components.
You can also show the archetype and data type for each component as additional columns.
The schema describes the data available across the dataset; an individual segment may contain only some of it.
See [Dataset schema](../manage/catalog-object-model.md#schema) for how the schema is built.

<picture>
  <img src="https://static.rerun.io/dataset_schema_tab/1cb5c84fc9b413a3e1c99ab227757c8b376f73e7/full.png" alt="Dataset schema explorer showing an entity tree and the components of the selected entity">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/dataset_schema_tab/1cb5c84fc9b413a3e1c99ab227757c8b376f73e7/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/dataset_schema_tab/1cb5c84fc9b413a3e1c99ab227757c8b376f73e7/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/dataset_schema_tab/1cb5c84fc9b413a3e1c99ab227757c8b376f73e7/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/dataset_schema_tab/1cb5c84fc9b413a3e1c99ab227757c8b376f73e7/1200w.png">
</picture>

### Share static data with assets

An asset is static data registered on a dataset, such as a robot model, room mesh, or camera calibration.
Register it once instead of copying it into every recording: when you open a segment, the Viewer loads the assets that apply to it alongside the recording.
The Viewer caches downloaded asset data for the connection, so other segments can reuse it without downloading it again.
This is especially useful for preview cards, which can show multiple segments with the same robot model or other shared data at once.

Open the dataset's **Assets** tab to see its assets and the segments they apply to.
Choose **Register asset** and provide the URI of an `.rrd` file that the server can read, or choose a local file to upload if the server supports uploads.
The `.rrd` must contain static data.
For local recordings, you can also open an asset from the command line with `rerun recording.rrd --asset robot.rrd`.

When you register an asset, choose whether it applies to **all segments except these** or **only these segments**.
For example, use the first option for a robot model shared by almost every episode, and the second for a calibration used by specific runs.
You can change the selection later from an asset's menu using **Edit coverage**.

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/3bcfd29c8e1ba3e1711c2662d059d2ac247a75be_asset_coverage_ui.mp4" type="video/mp4" />
</video>

The Python SDK supports the same choices when you [write an asset](../manage/write-data.md#write-assets-and-blueprints).
See [Assets](../manage/catalog-object-model.md#assets) for coverage, storage, and limits.

### Collect recordings while streaming

A live stream appears under **Live**, grouped by application ID, and can be inspected as a recording.
Streaming alone does not create a dataset page for comparing recordings.

To inspect data live and keep it for later analysis, stream to the Viewer and save to an `.rrd` file at the same time with multiple sinks.
You can then open the saved files in the Viewer catalog or register them in a catalog dataset for querying and comparison.
See [Multiple sinks](../log/sinks-and-modes.md#multiple-sinks-tee-pattern) for an example.

## Browse and annotate tables

Tables let you bring arbitrary tabular data into the Viewer, such as evaluation metrics, review status, and notes alongside links to recordings.
You can browse rows, filter and sort columns, and open linked recordings for a closer look.

### Bring a table into the Viewer

Use `Viewer.send_table` to send a table (dataframes encoded as Arrow record batches) from code directly to a running Viewer.
It appears in Sources alongside recordings and is useful for exploring data in that session, for example to debug a data processing pipeline or to present structured data in a readable format.

Connect to a running Viewer:

snippet: howto/send_table[connect]

Send a table:

snippet: howto/send_table[simple_table]

To send a Pandas dataframe (`pip install pandas`), convert it to a record batch first:

snippet: howto/send_table[pandas]

The snippets above come from [`send_table.py`](https://github.com/rerun-io/rerun/blob/main/docs/snippets/all/howto/send_table.py).
In a Jupyter notebook, call `send_table` on a `rerun.notebook.Viewer` instead, see [Sending tables](../integrations/embed-notebooks.md#sending-tables).

`send_table` has two limitations:

- Multiple record batches (or a DataFusion DataFrame) can be passed, but they are merged into a single record batch before sending
- Tables can't be saved to or loaded from files (unlike `.rrd` files for recordings)

To store query results or review data for later use, create a [catalog table](../manage/catalog-tables.md).
Connect the Viewer to its Rerun DB server and select the table in Sources.
To log a table as part of a recording instead, use [`rr.send_dataframe`](../log/send-data.md#send-dataframes-to-a-recording).

### Link rows to recordings

A table can include a recording URI for each row, for example a segment URL obtained with `dataset.segment_url(segment_id)`.
The Viewer can display the URI as a link that opens the recording.
A card layout can use the same URI as its link, and a table blueprint can turn the column into an embedded recording preview.
The dataset's own segment table provides a `recording link` column for this purpose.
See [Configure table layouts and segment previews](#defining-a-preview-column) for a complete example.

### Flag segments and add notes

To mark segments as keep or discard, correct or incorrect, or add notes, use editable columns in a catalog table with a row key and write access.
Boolean columns can be shown as flags, and editable text columns can hold notes.
A row can link to a segment, so you can inspect the recording while reviewing it.

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/1b17d2e15800b7ad7f5c29fb287f01da17c3a4bf_table_column_types_v2.mp4" type="video/mp4" />
</video>

Configure columns as editable in the table schema or a table blueprint, then edit the cells in the Viewer.
Create the table and add its rows from the SDK; the Viewer does not add rows or columns.
Editing is not supported on a dataset's segment table.
See [Editing columns](#editing-columns) for the setup and example.

## Configure table layouts and segment previews

Use table blueprints to order, rename, or hide columns, embed segment previews, and display rows as cards in catalog tables and dataset segment tables.

> [!NOTE]
> The examples on this page use Rerun DB Local and also run on [Rerun DB](../rerun-db/overview.md) ([how to switch](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).
>
> The `rerun.blueprint.table` API is experimental and may change in future releases.

Table blueprints are separate from [blueprints for individual recordings](inspect-recordings.md#configure-a-recording-layout-from-code), though both are saved as `.rbl` files, and segment previews use the same view classes, such as `Spatial3DView`.

The [runnable Python example](https://github.com/rerun-io/rerun/blob/latest/docs/snippets/all/howto/visualization/configure_table_blueprints.py) downloads 20 recordings from the public [DROID sample dataset](https://huggingface.co/datasets/rerun/droid_sample/tree/main), starts Rerun DB Local, and opens the Viewer.

### Prerequisites

You'll need the Rerun Python SDK and a running Rerun DB server with an existing table or dataset.
For an introduction to catalog tables, see [Table entries](../manage/catalog-object-model.md#table-entries).
For creating and populating tables from query results, follow [Storing query results in a catalog table](../manage/store-query-results.md).

The example used here creates `my_table` with a `recording_uri` for each segment and `uuid` and `current_task` columns copied from DROID's episode properties.
It also adds an `id` row key and a boolean `reviewed` column, used for [editable flags](#editing-columns).
(These are example-specific columns, not required table fields.)

### Configuring a catalog table

#### Defining a preview column

Let's start by defining a preview for the `recording_uri` column that we'll use on cards.
This only creates a column configuration — we'll add it to the card layout below, then save and register the blueprint.

snippet: howto/visualization/configure_table_blueprints[preview]

`Column` takes the source column's physical name; `name` overrides its display label.
`column_type` overrides the component the column's values are shown as.
It takes any component class, e.g. `rr.components.Url`, `rr.components.Thumbnail`, or `rr.components.Color`.
For the UI of one archetype field, pass its component descriptor, e.g. `rr.TextDocument.descriptor_text()`.

Instead of a component, `column_type` also takes a `PreviewCell`, which is what we use here.
`PreviewCell` renders the referenced recording using one or more views.
You configure these views just as you would in a [recording blueprint](inspect-recordings.md#configure-a-recording-layout-from-code), including their contents and view properties.
Pass the views directly to `PreviewCell`, without the container layout tree (`Horizontal`, `Vertical`, `Tabs`, etc.) used to arrange a recording's viewport.
Multiple views are shown side by side.
Previews only come from a table blueprint, since the Viewer has no option to turn a column into a preview.

#### Configuring card and table layouts

A card displays one table row as a tile with a title, selected fields, and optional segment previews.
Cards provide a visual alternative to rows and columns and are often much better suited to show a series of segment previews.

Let's show previews on cards, and put the recording link and episode metadata first in the table:

snippet: howto/visualization/configure_table_blueprints[layouts]

**Card layout:**
- `title`: the column used as the card's heading.
- `link`: the URI column to open when the card is activated.
- `fields`: the columns to display, in order, including any previews; unlisted fields are hidden.

<picture>
  <img src="https://static.rerun.io/table_blueprint_cards/5ffafcb0ff8ba6b8d0886bc9f17e47745469a9c2/full.png" alt="Card layout with the episode UUID as title, a 3D segment preview, and the current task on each card">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/table_blueprint_cards/5ffafcb0ff8ba6b8d0886bc9f17e47745469a9c2/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/table_blueprint_cards/5ffafcb0ff8ba6b8d0886bc9f17e47745469a9c2/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/table_blueprint_cards/5ffafcb0ff8ba6b8d0886bc9f17e47745469a9c2/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/table_blueprint_cards/5ffafcb0ff8ba6b8d0886bc9f17e47745469a9c2/1200w.png">
</picture>

**Table layout:** `TableLayout.columns` puts listed columns first and makes them visible unless `visible=False`; unlisted columns retain their default order and visibility.

<picture>
  <img src="https://static.rerun.io/table_blueprint_table/6798facede971c3186cd094344763b1e8b792b07/full.png" alt="Table layout showing the Recording, Uuid, and Current task columns first">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/table_blueprint_table/6798facede971c3186cd094344763b1e8b792b07/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/table_blueprint_table/6798facede971c3186cd094344763b1e8b792b07/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/table_blueprint_table/6798facede971c3186cd094344763b1e8b792b07/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/table_blueprint_table/6798facede971c3186cd094344763b1e8b792b07/1200w.png">
</picture>

Column settings are independent between layouts: here, the Viewer automatically displays `recording_uri` as a link in the table, while `PreviewCell` turns it into a preview on cards.

Setting `card_layout` enables cards and makes them the initial layout.
`PreviewsConfig` sets the timeline, play state, playback speed, and start point of the previews.
These settings are shared by all preview columns, whether they're in a table or on cards.
Without a `timeline`, the Viewer picks one automatically.
Pass `play_state="playing"` to start all previews playing, and `playback_speed` to change their speed, e.g. `playback_speed=0.5` for half speed.
`start_point` defaults to `0.5`, the middle of the recording.
The play and speed buttons in the table toolbar change the same settings, and a single preview can still be played or paused on its own.

#### Saving and registering the blueprint

Save the blueprint to an `.rbl` file, then register it on the table (`catalog_url` is your server's URL):

snippet: howto/visualization/configure_table_blueprints[register_table]

`register_blueprint` sets the default unless you pass `set_default=False`.
A blueprint can be registered under a `name`, which is unique among the blueprints of the table.
Registering under a name another blueprint already has raises `AlreadyExistsError`.

> [!NOTE]
> Registration does not upload the file: the server must be able to read the URI.
> This local example requires the server to access the same file path.
> For remote servers, see [Using remote storage](#using-remote-storage).

#### Editing columns

To make a column editable, configure it with `editable=True` and add it to the layout's `columns` or `fields` list.
A cell can be edited when its component type has an editor in the Viewer.
A column is also editable without a blueprint when its field in the table schema is created with `editable=True`, e.g. `rr.components.Flag.table_field("reviewed", editable=True)`.
See [Give columns semantic meaning](../manage/catalog-tables.md#give-columns-semantic-meaning).

To edit the boolean `reviewed` column as flag buttons, use `column_type=rr.components.Flag`.
Card layouts show the first flag field in the card header:

snippet: howto/visualization/configure_table_blueprints[flags]

<picture>
  <img src="https://static.rerun.io/table_blueprint_cards_flags/949839676a76dcdced8dc0b8130e3dc4abbdb9fd/full.png" alt="Card layout with a clickable flag in each card header">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/table_blueprint_cards_flags/949839676a76dcdced8dc0b8130e3dc4abbdb9fd/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/table_blueprint_cards_flags/949839676a76dcdced8dc0b8130e3dc4abbdb9fd/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/table_blueprint_cards_flags/949839676a76dcdced8dc0b8130e3dc4abbdb9fd/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/table_blueprint_cards_flags/949839676a76dcdced8dc0b8130e3dc4abbdb9fd/1200w.png">
</picture>

To edit a string `notes` column as text, use `column_type=rr.components.Text`:

snippet: howto/visualization/configure_table_blueprints[text]

Editing requires write access to a catalog table with a row-key column marked with `rr.SORBET_IS_TABLE_INDEX` metadata.
The Viewer uses this key to persist edits. See [Update a table](../manage/catalog-tables.md#update-a-table) for details.
Editing is currently not supported on dataset segment tables.

#### Filtering rows

`filters` hides the rows that don't match every filter, in every layout:

snippet: howto/visualization/configure_table_blueprints[filters]

`rrb.table.col` builds filters for one column.
It only builds the filters that can be edited in the Viewer's filter bar:
- numbers: `eq()`, `ne()`, `lt()`, `le()`, `gt()`, `ge()`, or the operators `==`, `!=`, `<`, `<=`, `>`, `>=`
- booleans: `is_true()`, `is_false()`, `is_null()`, `is_not_true()`, `is_not_false()`, `is_not_null()`
- strings: `str.contains()`, `str.does_not_contain()`, `str.starts_with()`, `str.ends_with()`, matched as plain text ignoring case
- timestamps: `before()`, `after()`, `between()`, the relative ranges such as `today()` and `last_week()`, and the negated ranges such as `not_between()` and `not_today()`

The negated filters such as `ne()` and `str.does_not_contain()` also select the rows where the value is null.
For a list column, use the same filters on `.list`, e.g. `col("tags").list.str.contains("pick")`, to select the rows where any value of the list matches.
The negated filters then select the rows where no value matches.

`col` doesn't know the type of the column, so make sure the filter matches the given column.
The Viewer shows a filter for another type, such as `str.contains()` on a number column, as SQL text.
If the SQL doesn't work on the column, the Viewer shows the error on that filter and doesn't apply it.

Instead of using `rrb.table.col`, you can also provide a string with a raw SQL expression in [DataFusion's SQL dialect](https://datafusion.apache.org/user-guide/sql/index.html), with double-quoted column names.
It filters the table like any other filter, and the Viewer shows it as SQL text.

### Configuring a dataset's segment table

Dataset segment tables use the same blueprint API.
The Viewer provides a `"recording link"` column for previews and card links; metadata columns use [property names](../manage/properties-and-segments.md), such as DROID's `"property:episode:uuid"`.
Register the saved blueprint with `register_table_blueprint`:

snippet: howto/visualization/configure_table_blueprints[register_segments]

`register_blueprint` registers a blueprint for opening individual recordings, not the segment table.

### Showing rows in a view

A view layout shows all rows of a table in one view, such as points in a 2D view at the values of two columns.
It works on catalog tables and on dataset segment tables.
The view shows one entity, `/rows`, with one instance per row.
All data on `/rows` is static, so views that show data over time, such as `TimeSeriesView`, show nothing.
A visualizer on `/rows` reads the columns of the table through component mappings with a column source, defined by the column's physical name.
A mapping with several columns combines them into one value, such as two number columns into the positions of `Points2D`, with `VisualizerComponentMapping.columns("Points2D:positions", ["x", "y"])`.
`/rows` also has a `row_index` component with the index of each row.

This draws each segment of the dataset as a point, with its row index on X and its trajectory length on Y:

snippet: howto/visualization/configure_table_blueprints[view_layout]

A cell with exactly one value gives that value, and any other cell gives null.
To color the points by a column with categories, map it to their colors with `VisualizerComponentMapping.column("Points2D:colors", "my_column", selector="color_for()")`, which gives equal values the same color.
Setting `view_layout` makes the view layout available, and `default_layout="view"` makes it the initial layout.
Mappings read every column of the query result, also hidden ones.

Hovering a point shows the record's `title` and `fields` as a card.
Click points to select records, and open them from the selection bar.

### Using remote storage

Upload the `.rbl` file to storage the server has permission to read, then register its URI:

snippet: howto/visualization/configure_table_blueprints[register_remote]

For dataset segment tables, use `get_dataset(…).register_table_blueprint(uri, name=…)` instead.

### What the blueprint stores

A table blueprint is stored as blueprint entities, which is what an `.rbl` file holds and what the [Viewer MCP server](../agents/mcp.md) reads and writes as JSON.
Each Python class maps to these entity paths and archetypes:

| Python | Entity path | Archetypes |
|--------|-------------|------------|
| `TableBlueprint` | `/table` | `TableBlueprint`, `PreviewsConfig` |
| `TableLayout` | `/table/layouts/table` | `TableLayout`, with the columns in `column_order` |
| `Column` in a `TableLayout` | `/table/layouts/table/columns/{column}` | `TableColumn`, and `TableColumnPreview` for a `PreviewCell` |
| `CardLayout` | `/table/layouts/cards` | `CardLayout`, with the fields in `field_order` |
| `Column` in a `CardLayout` | `/table/layouts/cards/fields/{column}` | `TableColumn`, and `TableColumnPreview` for a `PreviewCell` |
| `ViewLayout` | `/table/layouts/view` | `ViewLayout`, with the path of its view in `view` and the fields in `field_order` |
| `Column` in a `ViewLayout` | `/table/layouts/view/fields/{column}` | `TableColumn`, and `TableColumnPreview` for a `PreviewCell` |
| A view in a `PreviewCell` or a `ViewLayout` | `/view/{view_id}` | `ViewBlueprint` and its view properties, as in a recording blueprint |

In an entity path, `:` and spaces in a column name are escaped as `\:` and `\ `.
`TableColumnPreview.views` lists the `/view/{view_id}` paths of its views.
A column with a `TableColumnPreview` shows as a preview.
`TableColumn.column_type` holds the component identifier and component type set by `column_type`, e.g. `rerun.components.Flag`.

### Agents

An agent changes the table on screen through the [Viewer MCP server](../agents/mcp.md#table-blueprints), which reads and writes the same blueprint as JSON.
It writes the table blueprint rather than clicking through the **Columns** menu.
The [`rerun-table-blueprint` skill](https://github.com/rerun-io/rerun/blob/main/skills/rerun-table-blueprint/SKILL.md) covers both the Python API and the MCP tools.

### Further examples

The runnable snippet above covers the basic workflow.
For more complete examples, including setup and usage instructions, see:

- [Table blueprints](https://github.com/rerun-io/rerun/blob/latest/examples/python/table_blueprints/README.md): multiple preview views (3D, 2D, and plots), editable flags, and registration on local or remote catalogs.
- [Table grid with flags](https://github.com/rerun-io/rerun/blob/latest/examples/python/table_grid_with_flags/README.md): a standalone editable table demonstrating row keys and persisted flag updates, without segment previews.

For more about catalog entries and their blueprints, see the [Catalog object model](../manage/catalog-object-model.md).
For the available configuration options, see the [Python table blueprint API reference](https://ref.rerun.io/docs/python/stable/blueprint_table/).

