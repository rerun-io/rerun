---
title: MCP server
order: 300
description: Connect an agent to the Rerun Viewer to inspect recordings, change layouts, or query a catalog
---

The Rerun MCP server lets an agent, such as Claude Code or Codex, inspect recordings in a running Viewer, change its layout, and query a catalog.
Use it to work with Rerun from your terminal or editor.
This page shows how to install it and what the agent can do with it.

## Install the MCP server

The Model Context Protocol (MCP) server comes with the Rerun CLI. If you need the CLI, install it with Python or choose [another installation method](../getting-started/install-rerun.md#viewer).

```sh
pip install rerun-sdk
```

To register the server with **Claude Code**, run the following command.

```sh
claude mcp add rerun -- rerun mcp
```

For **Codex**, use this command.

```sh
codex mcp add rerun -- rerun mcp
```

For other MCP clients, set the command to `rerun` and the argument to `mcp` (stdio). Open a recording in the Viewer, or ask the agent to start one with `rerun --headless` to work without a display.

## What the MCP server can access

The MCP server gives your agent access to two things:

- A data catalog on [Rerun DB](../rerun-db/overview.md) or on [Rerun DB Local](../manage/rerun-db-local.md).
- An open Rerun Viewer, which the agent can inspect and control.

To choose a catalog or Viewer at startup, see the [CLI options](../reference/cli.md#rerun-mcp). You can also use the [agent panel](agent-panel.md) inside the Viewer.
The agent can also open a web Viewer for you: open the link it gives you in a browser on the same machine.

<a id="reading-a-catalog"></a>

### Catalog tools

Use the catalog tools to find and query data across recordings. You can connect directly to a catalog without opening the Viewer. If you connect to a local Viewer, its catalog is the default.

Ask “Which recordings contain lidar data?” to explore datasets and segment properties, or “What was the peak speed in each run?” to query recorded values with SQL.

The agent can also list the Rerun DB servers you added in the Viewer or with `rerun servers add <url>`, and pick one to connect to.
The web Viewer cannot offer that list, since it keeps its servers in the browser rather than in Rerun's config directory.

<a id="changing-a-catalog"></a>

The agent can also create and rename datasets, upload or register `.rrd` recordings into them, and register a table blueprint for a dataset's segment table, optionally as its default.
Ask “Upload `/data/run_42.rrd` into a new dataset called `runs`”.
These tools never delete or replace data, and the agent asks you before every change, since changes are shared with everyone using the catalog.
To keep the agent read-only, start the server with `rerun mcp --catalog-read-only`, or set "Rerun DB servers" to "Read only" in the agent panel's settings.

<a id="what-the-agent-sees"></a>

### Viewer tools

Your agent can use the viewer tools to set up your viewer, or answer questions about the data you are working with.
Viewer-control JSON results encode 64-bit integers, such as timeline times and log sequence numbers, as decimal strings.
You can pass those strings back to the tools without converting them to numbers.

<a id="reading-and-writing-the-blueprint"></a>

A [blueprint](../visualize/inspect-recordings.md#recording-layout-and-blueprints) describes how the Viewer displays your data. Ask “Put the two cameras side by side, with the 3D view below them”. The agent can apply the layout to your open recording, and you can undo the edit in the Viewer.

To read an entity's component values with a view's blueprint settings, use `viewer_query_view_latest_at` with a view UUID from `viewer_get_state`.

Both the native and web Viewers include the Web view by default.
Check `viewer_list_view_types` for `Web`.
When writing blueprint HTML, don't put a view UUID in the page.
The viewer supplies it as `client.view.viewId` after `const client = await WebViewerClient.connect()`.
`client.view.latestAt(…)` uses the hosting view's settings; the client also exposes all `ViewerControls` operations.
Use `client.on("time_update", callback)` or `client.on("selection_change", callback)` instead of polling.
Use `client.once(…)` for the next event only.
Use trusted HTML for this; pages loaded from a URL are display-only.

<a id="inspecting-transforms"></a>

The agent can trace how coordinate frames connect at the current time. Try “Show me how the left camera connects to the robot base”.
It can also add a [Transforms view](../reference/types/views/transforms_view.md) so you can see the graph yourself.

<a id="component-defaults-for-a-whole-view"></a>

To set a default style across a view, ask the agent to change its [component defaults](../visualize/customize-views.md#set-a-default-for-a-view).

<a id="component-overrides"></a>

To highlight one entity, ask “Make the lidar points red in the 3D view”. The override affects only that view and takes precedence over the recorded color. See [Customize views](../visualize/customize-views.md#set-a-value-for-one-entity).

<a id="table-blueprints"></a>

An agent can filter rows, rearrange columns, or show recordings as cards with camera previews. See [Configure table layouts and segment previews](../visualize/browse-datasets.md#configure-table-layouts-and-segment-previews).

<a id="changing-settings"></a>

The agent can read and change the Viewer's app settings, such as the memory limit, the timestamp format, and the video decoder options.
Try “Raise the memory limit to 8 GiB”.
The Viewer saves the change, so it outlives the session.
The agent cannot read or change secrets, such as the Mapbox access token.
