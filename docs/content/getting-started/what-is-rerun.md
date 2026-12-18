---
title: What is Rerun
order: 150
description: The problem Rerun solves, how your data moves through it, and what the Rerun SDK and Rerun DB each do
---

Rerun is the open-source interface to robotics data and the scalable database behind it. <!-- TODO(RR-6462): confirm against the signed-off product messaging -->
Robots produce multi-rate, multimodal data: camera frames, point clouds, joint states, transforms, and text, each on its own clock, spread across many recordings and file formats.
Rerun holds all of it in one data model, from the first log call to a training batch.
These docs follow your data through that journey, in the same order as the sidebar.
To try it first, follow the [Quickstart](quickstart.md).

## How your data moves through Rerun

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<img class="diagram" src="https://static.rerun.io/b99f39d3f2935d060c9e448b72526a8a89c3b874_diagram-recording-flow.svg" alt="Log from a robot or import files to create recordings. Work with individual recordings or group them into datasets: view recordings, curate datasets, query sensor data by time range, transform recordings, or load training samples from a dataset.">
</figure>

1. **[Data model](../data-model/overview.md).**
   Everything in Rerun is an entity with components, on one or more timelines.
   The same model holds live logs, converted files, and the recordings in a catalog.
2. **[Logging](../log/tutorial.md).**
   The SDK logs data from your Python, Rust, or C++ code.
   It streams the data live to the Viewer, saves it to `.rrd` files, or both.
3. **[Data conversion](../convert/open-any-file.md).**
   Data you already have, such as MCAP, LeRobot datasets, URDF, and MJCF, is imported or converted to `.rrd`, and reshaped with lenses and the chunk processing API.
4. **[Visualization](../visualize/organization.md).**
   The Viewer shows one recording or browses a whole dataset, natively or in the browser, laid out with blueprints from the UI or from code.
5. **[Data management](../manage/catalog-object-model.md).**
   A catalog organizes recordings into datasets of segments, with properties, layers, and tables.
   Curate a dataset by [tagging segments](../manage/properties-and-segments.md) and [selecting a subset](../manage/sub_dataset.md).
6. **[Data processing](../process/tutorial.md).**
   Dataframe queries pull exactly the columns and time ranges you need from one recording or a whole dataset, aligned and resampled across sensors.
7. **[Training](../train/tutorial.md).**
   A PyTorch dataloader streams training samples straight from the catalog, and datasets export to LeRobot.

## The parts of Rerun

The Rerun SDK and Rerun DB share the same [data model](../data-model/overview.md). <!-- TODO(RR-6462): update the SDK and database descriptions here and in the diagram below (`sdk_and_db` in `scripts/docs_diagrams/diagrams_db.py`) to the new branding -->
You can open an `.rrd` file directly in the Viewer or register recordings in a database to query them together.

<figure style="width:fit-content;max-width:100%;margin:1.5rem auto">
<img class="diagram" src="https://static.rerun.io/e00c1489837c299880634820e119163f9ea7c527_diagram-sdk-and-db.svg" alt="The Rerun SDK includes the Viewer and libraries for Python, Rust, and C++. Rerun manages Rerun DB for .rrd recordings in object storage. The SDK includes Rerun DB Local for recordings on local disk.">
</figure>

* **The Rerun SDK** is the open-source interface to robotics data, for Python, Rust, and C++.
  It logs, converts, processes, and queries data, and loads it for training.
  It includes [the Viewer](../visualize/organization.md), which you run with `rerun` or in the browser at [rerun.com/viewer](https://rerun.com/viewer), and [Rerun DB Local](../manage/rerun-db-local.md) (`rerun server`), a local version of Rerun DB for local development and small setups.
* **[Rerun DB](../rerun-db/overview.md)** is the database for robotics data at scale, and our commercial offering: a persistent, multi-user catalog that indexes recordings in place in your own object storage. <!-- TODO(RR-6462): confirm against the signed-off product messaging -->
  The [Rerun DB section](../rerun-db/object-stores.md) covers running it for a team.

[Agents](../agents/agent-panel.md) work with all of these: the Viewer's agent panel, an MCP server, and skills for coding agents.
[How Rerun works](how-does-rerun-work.md) explains how the parts connect.
