---
title: Sinks and operating modes
order: 300
description: Where logged data goes — sinks, and the spawn, connect, serve, save, and stdout operating modes
---

This page covers where logged data goes.
It starts with sinks, the destinations that receive your data, and then covers the operating modes (`spawn`, `connect_grpc`, `serve_grpc`, `save`, `stdout`) that set up sinks for you.

## Sinks

Sinks control where your Rerun data goes. They are the output destinations for your logged data.

Data can go to a live Viewer, a file on disk, memory, or several destinations at once.

### Available sink types

Rerun provides these built-in sink types:

#### GrpcSink

Streams data to a Rerun Viewer over gRPC. This is the most common sink for live visualization.

snippet: concepts/grpc_sink

#### FileSink

Writes data to `.rrd` files on disk.

snippet: concepts/file_sink

A `FileSink`, like `rr.save()`, overwrites the file if it already exists.
Rerun does not append to an existing `.rrd` file, and does not rotate files for you:

* To continue a recording later, write a new file for each session or time span, with the same application ID and recording ID.
  Open the files together, or [merge them](../convert/rrd-cli.md#merge-files).
  See [Multiple processes and recordings](shared-recordings.md).
* To rotate files, stop logging to one file and start a new one with `rr.save()` or `rr.set_sinks()` on the same recording.

### Multiple sinks (Tee pattern)

Pass several sinks to `set_sinks` to send data to all of them at once.
For example, a `GrpcSink` and a `FileSink` let you view data live and save it to disk in the same run:

snippet: howto/set_sinks

The Viewer does not watch for updates on a file that is still being written, so this is how to watch data live while saving it.
You can also stream to several Viewers or save to several files.

Calling `rr.spawn()`, `rr.connect_grpc()`, or `rr.save()` replaces all existing sinks.
To start a Viewer without touching your sinks, call `rr.spawn(connect=False)`: it only starts the Viewer process, and your `GrpcSink` can then connect to it.

```python
rr.init("rerun_example_spawn_and_save")
rr.spawn(connect=False)  # Start a Viewer, but leave the sinks alone.
rr.set_sinks(rr.GrpcSink(), rr.FileSink("data.rrd"))
```

### Connection lifecycle

These rules apply to the gRPC sink (`connect_grpc`, `spawn`, and `GrpcSink`):

- **Connecting:** the SDK connects in the background and retries forever, with a backoff of up to one second between attempts.
  You can start logging before the Viewer is running: data is queued until the connection is up.
  If the queue fills up before a connection is made, log calls block.
- **Flushing:** `flush` waits for queued data to be sent.
  If the SDK has not connected yet, `flush` gives up after about 5 seconds.
  In Python, use `rec.flush(timeout_sec=…)` on a `RecordingStream` (for example the one returned by `rr.get_global_data_recording()`) to limit how long it waits; it raises an error on timeout.
- **Shutdown:** at shutdown, the SDK waits at most about 5 seconds for a final connection attempt.
  If it still cannot connect, the queued data is dropped and an error is logged.
- **Disconnects:** if an established connection fails (for example because the Viewer was closed), the SDK does _not_ reconnect.
  Data logged after that is lost for this sink.
  If you need the data, also log to a `FileSink`.
- **Status:** only the Rust SDK exposes the connection state, through the experimental `GrpcSink::status`.

If the Viewer cannot start because its port is taken, run `rerun --port auto` (or `rerun --new`) to start a new Viewer on a free port, and connect to the port it prints.

## Operating modes

There are many different ways of sending data to the Rerun Viewer depending on what you're trying to achieve and whether the Viewer is running in the same process as your code, in another process, or even as a separate web application.

In the [official examples](https://rerun.io/examples), these different modes of operation are exposed via a standardized set of flags that we'll cover below.
We will also demonstrate how you can achieve the same behavior in your own code.

Before reading this section, you might want to familiarize yourself with the [Rerun application model](../getting-started/how-does-rerun-work.md).

The Rerun SDK provides multiple modes of operation: `spawn`, `connect_grpc`, `serve_grpc`, `save`, and `stdout`.

All of them are optional: when none of these modes are active, the client will simply buffer the logged data in memory, waiting for one of these modes to be enabled so that it can flush it.

> [!WARNING]
> These modes will override each other and destroy any existing sinks; if you want to run multiple sinks concurrently, you'll need to use `set_sinks()`.
>
> To start a Viewer without replacing your sinks, call `spawn` with `connect=False` (Python: `rr.spawn(connect=False)`), then use `set_sinks()` to stream and save at the same time.

### `spawn`

This is the default behavior you get when running all of our Python/Rust/C++ examples, and is generally the most convenient when you're experimenting.

<!-- language-tabs -->

#### Python
Call [`rr.spawn`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.spawn) once at the start of your program to start a Rerun Viewer in an external process and stream all the data to it via gRPC. If an external Viewer was already running, `spawn` will connect to that one instead of spawning a new one.

#### Rust
[`RecordingStream::spawn`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.spawn) spawns a new Rerun Viewer process using an executable available in your PATH, then streams all the data to it via gRPC. If an external Viewer was already running, `spawn` will connect to that one instead of spawning a new one.

#### C++
`RecordingStream::spawn` spawns a new Rerun Viewer process using an executable available in your PATH, then streams all the data to it via gRPC. If an external Viewer was already running, `spawn` will connect to that one instead of spawning a new one.

<!-- /language-tabs -->


### `connect_grpc`

Connects to a remote Rerun Viewer and streams all the data via gRPC.

You will need to start a stand-alone Viewer first by typing `rerun` in your terminal.

<!-- language-tabs -->

#### Python
[`rr.connect_grpc`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.connect_grpc)

#### Rust
[`RecordingStream::connect_grpc`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.connect_grpc)

#### C++
`RecordingStream::connect_grpc`

<!-- /language-tabs -->


### `serve_grpc`
Calling `serve_grpc` will start a Rerun gRPC server in your process, and stream logged data to it.
This gRPC server can then be connected to from the Rerun Viewer, e.g. by running `rerun --connect`.
The gRPC server acts as a proxy, buffering and forwarding log data to the Rerun Viewer.

You can also connect to the gRPC server from a Rerun Web Viewer.
To host a Rerun Web Viewer, you can use the `serve_web_viewer` function.

snippet: howto/serve_web_viewer

<!-- language-tabs -->

#### Python
* [`rr.serve_grpc`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.serve_grpc)
* [`rr.serve_web_viewer`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.serve_web_viewer)

#### Rust
* [`RecordingStream::serve_grpc`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.serve_grpc)
* [`rerun::serve_web_viewer`](https://docs.rs/rerun/latest/rerun/fn.serve_web_viewer.html)

#### C++
* [`RecordingStream::serve_grpc`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html).
* `serve_web_viewer` is not available ([#4638](https://github.com/rerun-io/rerun/issues/4638)).

<!-- /language-tabs -->

<!--
Discoverable for scripts/zombie_todos.py:
TODO(#4638): fix above if ticket is outdated.
-->


### `save`

Streams all logging data into an `.rrd` file on disk, which can then be loaded into a stand-alone viewer.

To view the saved file, use `rerun path/to/file.rrd`.

> [!NOTE]
> RRD files saved with Rerun 0.23 or later can be opened with any newer Rerun version, but not necessarily with an older one.
> See [RRD format stability](../data-model/rrd-format.md#stability).

<!-- language-tabs -->

#### Python
Use [`rr.save`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.save).

#### Rust
Use [`RecordingStream::save`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.save).

#### C++
Use `RecordingStream::save`.

<!-- /language-tabs -->


### Standard Input/Output (`stdout`)

Streams all logging data to standard output, which can then be loaded by the Rerun Viewer by streaming it from standard input.
For example, with a script that calls `rr.stdout()`:

```sh
python my_script.py | rerun -
```

<!-- language-tabs -->

#### Python

Use [`rr.stdout`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.stdout).

Check out our [dedicated example](https://github.com/rerun-io/rerun/tree/latest/examples/python/stdio/stdio.py).

#### Rust

Use [`RecordingStream::stdout`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.stdout).

Check out our [dedicated example](https://github.com/rerun-io/rerun/tree/latest/examples/rust/stdio/src/main.rs).

#### C++

Use [`RecordingStream::to_stdout`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html).

Check out our [dedicated example](https://github.com/rerun-io/rerun/tree/latest/examples/cpp/stdio/main.cpp).

<!-- /language-tabs -->

### `set_sinks`

You can use this to log to multiple sinks concurrently, such as saving to disk while streaming to the viewer.

snippet: howto/set_sinks

<!-- language-tabs -->

#### Python

Use [`rr.set_sinks`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.set_sinks)

#### Rust

Use [`RecordingStream::set_sinks`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.set_sinks)

#### C++

Use [`RecordingStream::set_sinks`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#a92c9d3ecd3007d87b9c801fa33b140dc)

<!-- /language-tabs -->


### Adding the standard flags to your programs

We provide helpers for both Python & Rust to add and handle all of these flags in your programs.

- For Python, check out [`rr.script_add_args`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.script_add_args), [`rr.script_setup`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.script_setup), and [`rr.script_teardown`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.script_teardown).
- For Rust, check out our [`clap` integration](https://docs.rs/rerun/latest/rerun/clap/index.html).

Have a look at the [official examples](https://rerun.io/examples) to see these helpers in action.

## See also

- [Recordings](../data-model/recordings.md): Understand how recordings relate to sinks
- [Blueprints](../visualize/inspect-recordings.md#recording-layout-and-blueprints): Learn how to configure the viewer's layout
- API References:
  - [🐍 Python sinks API](https://ref.rerun.io/docs/python/stable/rerun/)
  - [🦀 Rust RecordingStream](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html)
  - [🌊 C++ RecordingStream](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html)
