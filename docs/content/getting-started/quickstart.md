---
title: Quickstart
order: 250
description: Install Rerun, open the Viewer, then log, query, and train on recordings in a catalog
---

This page installs Rerun, opens the Viewer, and walks through logging, visualizing, querying, and training.

## Installation

`pip install rerun-sdk[catalog,dataloader]` bundles the **SDK** (log/query from code) and the **Viewer** (visualizer app). The optional dependencies support queries and training below.
For Rust, C++, see [Install Rerun](install-rerun.md) and [Set up a project](project-setup.md).

## Open the Viewer

`rerun` launches the Viewer.
Pass a file to open it directly:

```bash
rerun path/to/recording.rrd
```

Supports `.rrd`, `.mcap`, and [more](../convert/open-any-file.md).
Also available in-browser at [rerun.io/viewer](https://rerun.io/viewer).


## Scale across many recordings

To query across recordings, log (or convert) data to an `.rrd`, start Rerun DB Local (or connect to [hosted Rerun DB](../rerun-db/overview.md)), register the `.rrd` as a [segment](../manage/catalog-object-model.md), then visualize and query across recordings.
See [What is Rerun](what-is-rerun.md#the-parts-of-rerun) for how the pieces fit together.

### Log

Save data to an `.rrd`, see the [logging tutorial](../log/tutorial.md) for more details.
If you already have data in another format see [Data conversion](../convert/open-any-file.md) for various examples converting to `.rrd`.

snippet: tutorials/getting_started_log
### Start Rerun DB Local

Start Rerun DB Local on port `51234`, then connect from your code.
If you use [hosted Rerun DB](../rerun-db/overview.md), connect to it instead (see [Run the examples on Rerun DB](../rerun-db/onboarding.md#run-the-examples-on-rerun-db)).

```bash
rerun server --temporary
```

Temporary storage is removed when the server stops; registered local files are not removed.

snippet: tutorials/getting_started[setup]

### Ingest

Register an `.rrd` with a dataset so it shows up as a queryable segment.

snippet: tutorials/getting_started[ingest]

### Visualize

Point the Viewer at your server to browse every recording in the catalog.
See the [Viewer overview](../visualize/organization.md).

```bash
rerun rerun+http://127.0.0.1:51234
```

### Query

Query the catalog into a [DataFusion](https://datafusion.apache.org/) DataFrame.
See the [query tutorial](../process/tutorial.md).

snippet: tutorials/getting_started[query]

### Train

Connect a Dataloader to the server to generate training batches.
See the [training tutorial](../train/tutorial.md).

snippet: tutorials/getting_started[train]

## Work with an agent

Coding agents such as Claude Code and Codex can log, convert, and inspect your data for you.
See [Skills](../agents/skills.md), the [MCP server](../agents/mcp.md), and the Viewer's [agent panel](../agents/agent-panel.md).

## If you're stuck

-   Check the [troubleshooting guide](install-rerun.md#troubleshooting).
-   [Open an issue](https://github.com/rerun-io/rerun/issues/new/choose).
-   [Join the Discord server](https://discord.gg/Gcm8BbTaAj).
