<!--[metadata]
title = "Table with editable flags"
tags = ["Tables", "Server"]
include_in_manifest = false
-->

## Table grid with flags

Starts a local server with a table containing an index column and a boolean flag column.
A registered table blueprint enables the card view and configures the boolean column as an editable flag field.

The flag column remains part of the table data.
Its current boolean value controls the flag icon shown on each grid card.
Clicking the icon immediately updates the visible table state and sends an upsert back to the server containing the row's table-index value plus the new flag value.
The `rerun:is_table_index` column is required so the server knows which row to update.

Open the printed URL in the viewer.

Flagging works on regular tables, but does **not** yet work on the segment tables of datasets: segment tables have no write operations yet, so flag changes cannot be persisted back to the server.

See [Configure table layouts and segment previews](https://rerun.com/docs/visualize/browse-datasets#configure-table-layouts-and-segment-previews) for table blueprint API examples.

## Run the code

```bash
pip install -e examples/python/table_grid_with_flags
table_grid_with_flags
```

or via pixi/uv:

```bash
pixi run py-build && pixi run uv run examples/python/table_grid_with_flags/table_grid_with_flags.py
```
