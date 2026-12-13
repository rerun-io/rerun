---
title: Rerun DB Local
order: 150
description: What the local rerun server does, what it persists, and how Rerun DB differs
---

`rerun server` (or `rr.server.Server` in Python) runs Rerun DB Local, an open-source [catalog](catalog-object-model.md) server, on your machine.
It serves datasets of `.rrd` files and Lance tables to the Viewer and to the catalog SDK.
It is intended for datasets that fit on a laptop. <!-- TODO(RR-6462): update this Rerun DB Local description to the new branding -->
Rerun DB Local and Rerun DB share the same catalog API, so you can develop queries locally and run them against a larger shared dataset. <!-- TODO(RR-6462): update this Rerun DB description to the new branding -->
To work offline with a subset of recordings, pass their [segment URLs](../process/segment_url.md#basic-url) to [`rerun download`](../reference/cli.md#rerun-download).
Then serve the downloaded RRDs with Rerun DB Local.
See [how to move recordings between the two servers](../rerun-db/overview.md#server-comparison) or [run the examples on Rerun DB](../rerun-db/onboarding.md#run-the-examples-on-rerun-db).

## Starting the server

```sh
rerun server -d my_dataset=/path/to/recordings -t my_table=/path/to/table.lance
```

`-d` creates a dataset from every `.rrd` file in a directory, and `-t` loads a Lance table.
Both can be repeated.
Without them, the server starts with an empty catalog, and you can create datasets from the SDK.
See the [CLI reference](../reference/cli.md#rerun-server) for the port, host, CORS, and all other options.

In Python:

```python
import rerun as rr

server = rr.server.Server(
    port=51234,
    datasets={
        "my_dataset": "/path/to/recordings",  # a directory
        "other_dataset": ["a.rrd", "b.rrd"],  # a list of files
    },
)
client = server.client()
```

A server started from Python lives in that process.
To use it from another script or terminal, keep the process running, for example with `input("Server running, press Enter to stop it")`, and connect to its address.
A server started with `rerun server` is reached the same way:

```python
client = rr.catalog.CatalogClient("rerun+http://127.0.0.1:51234")
```

To add a dataset while the server runs, create it and write recordings:

```python
dataset = client.create_dataset("my_new_dataset")
dataset.write_segments("recording.rrd").wait()
```

To add many recordings and track which ones succeeded, see [Register a batch and retry failures](register-recordings.md#register-a-batch-and-retry-failures).

Connect a Viewer with `rerun rerun+http://localhost:51234`.
Alternatively, open the command palette in the Viewer (`cmd/ctrl + K` or via the menu) and pick "Connect to Rerun DB…", then set the scheme to `http` and enter the hostname and port in the dialog.
See [Query a dataset](../process/get-data-out.md) for querying.

## The catalog is in memory

The server keeps the catalog (datasets, entries, and their IDs) in memory.
When it stops, the datasets you created and the recordings you added are no longer in the catalog.
<!-- TODO(RR-6376): Update this section when local catalog entries survive restarts. https://linear.app/rerun/issue/RR-6376/persist-oss-server-catalog-state-across-restarts -->

- On restart, the server creates new IDs for its datasets and tables.
  Dataset names stay the same, but URLs that contain a dataset ID (such as the ones from [`segment_url`](../process/segment_url.md)) stop working.
- Segment IDs come from the recording IDs in the `.rrd` files unless you choose another `segment_id`.
  They stay the same as long as you load the same files the same way.
- After a restart, you must recreate datasets added with `client.create_dataset()` and add their recordings again.

The `.rrd` files themselves stay on disk.
Files that have a footer index are read from disk on demand, so a dataset can be larger than RAM; files without one are loaded into memory in full.
Run [`rerun rrd optimize`](../reference/cli.md#rerun-rrd-optimize) on a file to add a footer before serving it.

Files that you upload or stage through the server, and [tables](catalog-tables.md) that you create, are written to its storage directory.
They stay on disk after a restart, but you must register the files again.
To get a table back, pass its directory (the `storage_url` of its `TableEntry`) at startup with `-t NAME=PATH` (`tables=` in Python).
Set the directory with `--default-storage PATH`, or add named directories with `--storage ALIAS=PATH`.
Start the server with `--temporary` (`temporary=True` in Python) to use a directory that is deleted on shutdown.

## Directories are scanned once

`-d` (and a directory in `datasets=`) reads the directory once, at startup.
It only loads files that end in `.rrd`, and does not look in subdirectories.
The server does not watch the directory for new files (see [missing features](../development/roadmap.md#missing-features)).
To add new files, [write them to the dataset](write-data.md), or restart the server.

## Registering files on the server's file system

`dataset.register()` on Rerun DB Local accepts `file://` URIs of files on the server's own file system, such as `Path("recording.rrd").resolve().as_uri()`.
URIs for object stores, such as `s3://` or `gs://`, are not supported.
To register recordings from object storage, use [Rerun DB](../rerun-db/overview.md), or download the files first.
