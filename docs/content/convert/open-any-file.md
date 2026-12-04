---
title: Importing files
order: 50
description: File types the Viewer and SDK open out of the box, how importers work, and how to write your own
---

The Rerun Viewer and SDK have built-in support for opening many kinds of files, and can be [extended](#importers) to support any other file type without needing to modify the Rerun codebase itself.

The Viewer can load files in 3 different ways:

-   via CLI arguments (e.g. `rerun myfile.jpeg`),
-   using drag-and-drop,
-   using the open dialog in the Rerun Viewer.

All these file loading methods support loading a single file, many files at once (e.g. `rerun myfiles/*`), or even folders.

> [!NOTE]
> Drag-and-drop of folders does [not yet work](https://github.com/rerun-io/rerun/issues/4528) on the web version of the Rerun Viewer.

The following data types have built-in support in the Rerun Viewer and SDK:

-   Native Rerun files: `rrd`, `rbl`
-   MCAP files: `mcap`
-   Robot descriptions: `urdf`, `mjcf` ([MuJoCo models](mjcf.md), also as `.xml`)
-   3D models: `dae`, `gltf`, `glb`, `obj`, `ply`, `stl`
-   Images: `avif`, `bmp`, `dds`, `exr`, `farbfeld`, `ff`, `gif`, `hdr`, `ico`, `jpeg`, `jpg`, `pam`, `pbm`, `pgm`, `png`, `ppm`, `tga`, `tif`, `tiff`, `webp`
-   Depth images: `rvl`
-   Video: `mp4`
-   Audio: `aac`, `flac`, `m4a`, `mp3`, `oga`, `ogg`, `wav`
-   Point clouds: `ply`
-   Parquet files: `parquet`
-   Text files: `md`, `txt`
-   [LeRobot](https://huggingface.co/docs/lerobot/index) datasets: `directory`

A `.ply` file can hold either a mesh or a point cloud, so it is listed twice: its header decides which one you get.
Point clouds may leave out `z`, in which case they load as 2D.
An `.xml` file is only loaded if it is a MuJoCo model, i.e. its root element is `<mujoco>`.

Files can also be opened from an HTTP URL (e.g. `rerun https://demo.rerun.io/version/latest/examples/dna/data.rrd`).
`rrd` and `rbl` files are streamed, while other supported formats are downloaded first and then loaded.

## Logging file contents from the SDK

To log the contents of a file from the SDK you can use the `log_file_from_path` and `log_file_from_contents` methods ([C++](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#a8f253422a7adc2a19b89d1538c05bcac), [Python](https://ref.rerun.io/docs/python/stable/rerun/#rerun.log_file_from_path), [Rust](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.log_file_from_path)) and the associated examples ([C++](https://github.com/rerun-io/rerun/blob/main/examples/cpp/log_file/main.cpp), [Python](https://github.com/rerun-io/rerun/blob/main/examples/python/log_file/log_file.py), [Rust](https://github.com/rerun-io/rerun/blob/main/examples/rust/log_file/src/main.rs)).

> [!NOTE]
> When calling these APIs from the SDK, the data will be loaded by the process running the SDK, not the Viewer!

snippet: tutorials/log-file

## Formats without a built-in importer

For other formats, read the file with your own code and log the data, or write an [importer](#importers) so the Viewer can open the file directly.

### CSV

There is no CSV importer.
Load the file with pandas (or polars), and log the table with [`rr.send_dataframe`](../log/send-data.md#send-dataframes-to-a-recording):

snippet: howto/log_csv_and_hdf5[csv]

To show the values as points, boxes, or other archetypes, log them with [`send_columns`](../log/send-data.md#send-entire-columns-at-once) instead.

### HDF5

There is no built-in HDF5 importer.
In Python, the experimental `rerun.experimental.Hdf5Reader` maps each HDF5 group to an entity and its datasets to components:

snippet: howto/log_csv_and_hdf5[hdf5]

All non-scalar datasets must have the same number of rows.
Pass `index_column=` to `stream()` to use one of the datasets as the timeline (e.g. `IndexColumn.sequence("/frame_id")` from `rerun.chunk`), and `ignore_datasets=` to skip datasets that don't fit.

Use `reader.groups()`, `reader.datasets()`, and `reader.attributes()` to inspect the file first.
You can also read the file with `h5py` and log the arrays yourself.

### Parquet

`.parquet` files have a built-in importer (see the list above).
For more control in Python, the experimental `rerun.experimental.ParquetReader` reads a file into a `LazyChunkStream` that you can reshape with [lenses](lenses.md) before sending it with `rr.send_chunks`.

## Importers

Importers load files into the Viewer and the SDK.
This section explains how Rerun picks an importer for a file, and the two ways to add your own for file types Rerun does not support.

Internally, the [`Importer`](https://docs.rs/re_importer/latest/re_importer/trait.Importer.html) trait takes care of loading files into the Viewer and/or SDK.

There are 3 broad kinds of `Importer`s: _builtin_, _external_ and _custom_.
_External_ and _custom_ are the two ways of extending the file loading system that we'll describe below.

When a user attempts to open a file in the Viewer/SDK, **all** known `Importer`s are notified of the path to be opened, unconditionally.
This gives `Importer`s maximum flexibility to decide what files they are interested in, as opposed to e.g. only being able to look at a file's extension.

Once notified, an `Importer` can return an [`ImporterError::Incompatible`](https://docs.rs/re_importer/latest/re_importer/enum.ImporterError.html#variant.Incompatible) error to indicate that it doesn't support a given file type.
If, and only if, all importers known to the Viewer/SDK return an `Incompatible` error code, then an error message is shown to the user indicating that this file type is not (_yet_) supported.

In these instances of unsupported files, we expose two ways of implementing and registering your `Importer`s, explained below.

### External importers

The easiest way to create your own `Importer` is by implementing what we call an "external importer": a stand alone executable written in any language that the Rerun SDK ships for. Any executable on your `$PATH` with a name that starts with `rerun-importer-` will be treated as an `Importer`.

This executable takes a file path as a command line argument and outputs Rerun logs on `stdout`.
It will be called by the Rerun Viewer/SDK when the user opens a file, and be passed the path to that file.
From there, it can log data as usual, using the [`stdout` logging sink](../log/sinks-and-modes.md#standard-inputoutput-stdout).

The Rerun Viewer/SDK will then automatically load the data streamed to the external importer's standard output.

<picture>
  <img src="https://static.rerun.io/data-loader-external-overview/97e978000c709b78290f50d52c229a91f7543648/full.png" alt="Diagram of an external importer: the Rerun Viewer passes a file path via argv to a rerun-loader executable and reads logged data from stdout">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/data-loader-external-overview/97e978000c709b78290f50d52c229a91f7543648/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/data-loader-external-overview/97e978000c709b78290f50d52c229a91f7543648/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/data-loader-external-overview/97e978000c709b78290f50d52c229a91f7543648/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/data-loader-external-overview/97e978000c709b78290f50d52c229a91f7543648/1200w.png">
</picture>

Like any other `Importer`, an external importer will be notified of all file openings, unconditionally.
To indicate that it does not support a given file, the importer has to exit with a [dedicated status code](https://docs.rs/rerun/latest/rerun/constant.EXTERNAL_IMPORTER_INCOMPATIBLE_EXIT_CODE.html).

When the Viewer and/or SDK executes an external importer, it will pass to it a set of recommended settings in the form of CLI parameters (in addition to the file path to be loaded, which is passed as the one and only positional argument):

* `--application-id <application_id>`

    The recommended `ApplicationId` to log the data to.

* `--opened-application-id <opened_application_id>` (optional)

    The `ApplicationId` that is currently opened in the viewer, if any.

* `--recording-id <store_id>`

    The recommended `RecordingId` to log the data to.

    Log data to this recording if you want it to appear in a new recording shared by all
    importers for the current loading session.

* `--opened-recording-id <opened_store_id>` (optional)

    The `RecordingId` that is currently opened in the viewer, if any.

* `--entity-path-prefix <entity_path_prefix>` (optional)

    Recommended prefix to prepend to all entity paths.

* `--static` (optional)

    The data is expected to be logged as static.

* `--time_sequence <timeline1>=<seq1> <timeline2>=<seq2> …` (optional)

    The data is expected to be logged at these specific sequence times.

* `--time_duration_nanos <timeline1>=<duration1> <timeline2>=<duration2> …` (optional)

    The data is expected to be logged at these specific duration times.

    The timestamps are expected to be in nanoseconds: use `rr.set_time(timeline, duration=np.timedelta64(nanos, "ns"))` (Python) / `RecordingStream::set_time_duration_nanos` (C++) / `RecordingStream::set_time(timeline, std::time::Duration::from_nanos(nanos))` (Rust) appropriately.

* `--time_timestamp_nanos <timeline1>=<timestamp1> <timeline2>=<timestamp2> …` (optional)

    The data is expected to be logged at these specific timestamp times.

    The timestamps are expected to be in nanoseconds since Unix epoch: use `rr.set_time(timeline, timestamp=np.datetime64(nanos, "ns"))` (Python) / `RecordingStream::set_time_timestamp_nanos_since_epoch` (C++) / `RecordingStream::set_timestamp_nanos_since_epoch` (Rust) appropriately.

Check out our examples for [C++](https://github.com/rerun-io/rerun/tree/main/examples/cpp/external_importer), [Python](https://github.com/rerun-io/rerun/tree/main/examples/python/external_importer) and [Rust](https://github.com/rerun-io/rerun/tree/main/examples/rust/external_importer) that cover every step in detail.

### Custom Rust importers

Another Rust-specific approach is to implement the `Importer` trait yourself and register it in the Rerun Viewer/SDK.

To do so, you'll need to import `rerun` as a library, register your `Importer` and then start the Viewer/SDK from code.

Check out our [example](https://github.com/rerun-io/rerun/tree/main/examples/rust/custom_importer) that covers all these steps in detail.
