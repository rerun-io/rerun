---
title: What is Rerun
order: 150
description: The problem Rerun solves, how your data moves through it, and what the Rerun SDK and Rerun DB each do
---

Rerun is the open-source interface to robotics data and the scalable database behind it. <!-- TODO(RR-6462): confirm against the signed-off product messaging -->
Robots produce multi-rate, multimodal data: camera frames, point clouds, joint states, transforms and text, each on its own clock, spread across many recordings and file formats.
Rerun holds all of it in one data model, from the first log call to a training batch.
These docs follow your data through that journey, in the same order as the sidebar.
To try it first, follow the [Quickstart](quickstart.md).

## How your data moves through Rerun

1. **[Data model](../data-model/entity-component.md).**
   Everything in Rerun is an entity with components, on one or more timelines.
   The same model holds live logs, converted files and the recordings in a catalog.
2. **[Logging](../log/tutorial.md).**
   The SDK logs data from your Python, Rust or C++ code, streamed live to the Viewer, saved to `.rrd` files, or both.
3. **[Data conversion](../convert/open-any-file.md).**
   Data you already have, such as MCAP, LeRobot datasets, URDF and MJCF, is imported or converted to `.rrd`, and reshaped with lenses and the chunk processing API.
4. **[Visualization](../visualize/organization.md).**
   The Viewer shows one recording or browses a whole dataset, natively or in the browser, laid out with blueprints from the UI or from code.
5. **[Data management](../manage/catalog-object-model.md).**
   A catalog organizes recordings into datasets of segments, with properties, layers and tables, so you can work across all of them at once.
6. **[Data processing](../process/tutorial.md).**
   Dataframe queries pull exactly the columns and time ranges you need from one recording or a whole dataset, aligned and resampled across sensors.
7. **[Training](../train/tutorial.md).**
   A PyTorch dataloader streams training samples straight from the catalog, and datasets export to LeRobot.

## The parts of Rerun

Rerun has two products, on the same data model.

* **The Rerun SDK** is the open-source interface to robotics data, for Python, Rust and C++.
  It logs, converts and processes data, queries it, and loads it for training.
  It includes [the Viewer](../visualize/organization.md), which you run with `rerun` or in the browser at [rerun.io/viewer](https://rerun.io/viewer), and [Rerun DB Local](../manage/rerun-db-local.md) (`rerun server`), a local version of Rerun DB for local development and small setups.
* **[Rerun DB](../rerun-db/overview.md)** is the database for robotics data at scale, and our commercial offering: a persistent, multi-user catalog that indexes recordings in place in your own object storage. <!-- TODO(RR-6462): confirm against the signed-off product messaging -->
  It serves the same catalog API as the local version, so code written against one runs against the other.
  The [Rerun DB section](../rerun-db/object-stores.md) covers running it for a team.

[Agents](../agents/agent-panel.md) work with all of these: the Viewer's agent panel, an MCP server and skills for coding agents.
[How Rerun works](how-does-rerun-work.md) explains how the parts connect.
