---
title: "Tutorial: log your first data"
order: 50
description: Stream a live robot arm into the Viewer from Python, Rust, or C++
---

In this tutorial we'll log live data from a robot arm and watch it move in the Rerun Viewer, putting many of Rerun's core concepts and features to use.
The arm is `re`robot, the six-axis robot on the [Rerun homepage](https://rerun.com).

In a few lines of code, we'll go from a blank sheet to a plot of every joint next to a 3D model of `re`robot that moves in sync with the one in your browser.

<video width="100%" autoplay loop muted controls>
    <source src="https://static.rerun.io/c6ad6fa525cbccde8179479839d4510a9d4069fd_log_tutorial_rerobot.mp4" type="video/mp4" />
</video>

This guide aims to go wide instead of deep.
There are links to other doc pages where you can learn more about specific topics.
To make logged data queryable in a dataset via Rerun DB, see [Write data to a dataset](../manage/write-data.md).

The complete code listings for this tutorial live in the Rerun source tree
([Python](https://github.com/rerun-io/rerun/tree/latest/docs/snippets/all/tutorials/rerobot.py),
[Rust](https://github.com/rerun-io/rerun/tree/latest/docs/snippets/all/tutorials/rerobot.rs),
[C++](https://github.com/rerun-io/rerun/tree/latest/docs/snippets/all/tutorials/rerobot.cpp)).

## Prerequisites

Before starting, make sure you've [installed the SDK](../getting-started/install-rerun.md) and [set up a project](../getting-started/project-setup.md) for your language of choice.

`re`robot talks to our program over a WebSocket and sends its data as JSON, so we need a library for each.

<!-- language-tabs -->

#### Python
```sh
pip install "websockets>=17"
```

#### Rust
```sh
cargo add tungstenite serde_json
```

The Rust code in this tutorial uses `?`, so declare `main` as `fn main() -> Result<(), Box<dyn std::error::Error>>` and end it with `Ok(())`.

#### C++
Add [IXWebSocket](https://github.com/machinezone/IXWebSocket) and [nlohmann/json](https://github.com/nlohmann/json) to your `CMakeLists.txt`.
This replaces its `target_link_libraries` line.

```cmake
FetchContent_Declare(nlohmann_json URL
    https://github.com/nlohmann/json/releases/download/v3.12.0/json.tar.xz)
FetchContent_Declare(ixwebsocket
    GIT_REPOSITORY https://github.com/machinezone/IXWebSocket
    GIT_TAG v11.4.6)
set(USE_TLS OFF CACHE BOOL "" FORCE)
set(USE_ZLIB OFF CACHE BOOL "" FORCE)
FetchContent_MakeAvailable(nlohmann_json ixwebsocket)

target_link_libraries(example_project PRIVATE
    rerun_sdk nlohmann_json::nlohmann_json ixwebsocket)
```

<!-- /language-tabs -->

## Initializing the SDK

Create a new file (or project), add the imports, and initialize a recording.
Initialization names the recording with a stable [`ApplicationId`](../data-model/recordings.md#application-ids), then spawns a [Rerun Viewer](../visualize/organization.md) and connects the recording to it.

snippet: tutorials/rerobot_start[imports]

snippet: tutorials/rerobot_start[init]

A stable `ApplicationId` will make the Viewer retain its UI state across runs for this specific dataset, which makes our lives much easier as we iterate.

By default, `spawn` will start a Viewer in another process and automatically pipe the data through.
There are other ways to send data to a Viewer (covered at the end of this tutorial), but the spawn default works great as we experiment.

Run your program.
An empty Viewer opens, because we haven't logged anything yet.

<picture>
  <img src="https://static.rerun.io/log_tutorial_rerobot_empty/162ddc9c13dac22469263f9309bc5d9c7403e1e3/full.png" alt="Empty Rerun Viewer listing the rerun_example_rerobot recording, with no views or data yet">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/log_tutorial_rerobot_empty/162ddc9c13dac22469263f9309bc5d9c7403e1e3/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/log_tutorial_rerobot_empty/162ddc9c13dac22469263f9309bc5d9c7403e1e3/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/log_tutorial_rerobot_empty/162ddc9c13dac22469263f9309bc5d9c7403e1e3/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/log_tutorial_rerobot_empty/162ddc9c13dac22469263f9309bc5d9c7403e1e3/1200w.png">
</picture>

## Logging our first data

You may have noticed `re`robot on the Rerun homepage, grabbing your mouse cursor if you get too close.
It has a hidden feature.
At [`https://rerun.com/?stream=9877`](https://rerun.com/?stream=9877), it looks for a WebSocket server on port `9877` of your machine.
Once connected, it sends one observation per rendered frame, as JSON.

```json
{
  "type": "obs",
  "t": 41.433,
  "joints": {
    "j1": 0.0, "j2": -0.308, "j3": -1.0,
    "j4": 0.0, "j5": 0.15, "j6": 0.003
  },
  "gripper": { "grip": 0.5, "jaw_angle": 0.1 },
  …
}
```

Each observation carries a timestamp `t`, the angle of the six joints in radians, and the state of the gripper.

Let's spin up a WebSocket server for `re`robot to connect to, and log the joint angles.
Add this to your program:

snippet: tutorials/rerobot_start[server]

Most of this is plumbing.
It accepts the connection, parses each message, and skips everything that isn't an observation.
The part that matters is the single call to `log`.

Run your program, then open [`https://rerun.com/?stream=9877`](https://rerun.com/?stream=9877) in your browser[^1], in a window next to the Viewer.
Six lines start scrolling in the Viewer as `re`robot moves.
Move your mouse close to `re`robot and watch the joints react.

<picture>
  <img src="https://static.rerun.io/log_tutorial_rerobot_first_data/fb1363c830b170ecae3e1e871ec92052f76cc32c/full.png" alt="Rerun Viewer time series view with six unnamed lines, one per joint angle">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/log_tutorial_rerobot_first_data/fb1363c830b170ecae3e1e871ec92052f76cc32c/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/log_tutorial_rerobot_first_data/fb1363c830b170ecae3e1e871ec92052f76cc32c/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/log_tutorial_rerobot_first_data/fb1363c830b170ecae3e1e871ec92052f76cc32c/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/log_tutorial_rerobot_first_data/fb1363c830b170ecae3e1e871ec92052f76cc32c/1200w.png">
</picture>

<details>
<summary>Tips for the live stream</summary>
<p>
Keep the <code>re</code>robot window visible, with <code>re</code>robot in view, and click it once.
<code>re</code>robot rests while its window isn't focused, and it stops streaming when it is scrolled off screen or the page is hidden.
</p>
<p>
The program runs until you stop it with <code>Ctrl+C</code>.
There is no need to reload the page when you restart the program.
It reconnects on its own within a few seconds.
</p>
</details>

_This is a good time to make yourself familiar with the Viewer._
_Try interacting with the plot and exploring the different menus._
_See the [Viewer overview](../visualize/inspect-recordings.md#panels) for a tour of the user interface._

## Under the hood

That one call to `log` uses most of Rerun's data model.

`"joints"` is an [entity path](../data-model/entities.md).
It names the thing we are logging, and paths form a hierarchy, as we'll see with the gripper.

[`Scalars`](../reference/types/archetypes/scalars.md) is an [archetype](../data-model/components-and-archetypes.md), a ready-made set of [components](../data-model/components-and-archetypes.md#components) that the Viewer knows how to display.

The six angles go in together as one [batch](../data-model/components-and-archetypes.md#batches-and-instances), which is cheaper than logging them one by one.

Logging any other entity is more of the same.

## Naming the series

The legend calls the six series `joints[0]` through `joints[5]`.
Let's give them their joint names.
Add this right below the line that defines `JOINT_NAMES`:

snippet: tutorials/rerobot[series_lines]

[`SeriesLines`](../reference/types/archetypes/series_lines.md) describes how the series of an entity are drawn.
We log it to the same `joints` entity as the angles, and we log it as [static data](../data-model/timelines.md#static-data).
Static data is not tied to any point in time, so it applies to the whole recording.

Notice how we pass six names but only a single width, and yet all six lines get that width.
This is a feature of batches called [_clamping_](../data-model/components-and-archetypes.md#instance-joining).

Restart your program, and the legend now reads `j1` through `j6`.
Every run creates a new [_recording_](../data-model/recordings.md), which shows up next to the previous ones in the Viewer.

## Adding the gripper

Two more values describe the gripper.
`grip` is how open it is, from 0 for closed to 1 for open, and `jaw_angle` is the angle of its jaws in radians.
Log both inside the message loop, right below the call that logs the joint angles.

snippet: tutorials/rerobot[gripper_scalars]

Once again there is nothing new here.
It's all about populating archetypes and feeding them to the Rerun API.

Note the two entity paths, `"gripper/grip"` and `"gripper/jaw_angle"`.
Both live under `gripper`, and the streams panel at the bottom of the Viewer lists them together.

Restart your program, and two more plots appear next to the joints.
If they don't, the layout was probably edited by hand, which stops the Viewer from adding views on its own.
[Reset the recording blueprint](../visualize/inspect-recordings.md#reset-a-recording-blueprint) to get them back.

<picture>
  <img src="https://static.rerun.io/log_tutorial_rerobot_gripper/eb56e7f4648bc3f34bd5e68b4989f89a5ce9b01b/full.png" alt="Rerun Viewer with three plots: the grip, the jaw angle, and the six joint angles named j1 to j6">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/log_tutorial_rerobot_gripper/eb56e7f4648bc3f34bd5e68b4989f89a5ce9b01b/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/log_tutorial_rerobot_gripper/eb56e7f4648bc3f34bd5e68b4989f89a5ce9b01b/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/log_tutorial_rerobot_gripper/eb56e7f4648bc3f34bd5e68b4989f89a5ce9b01b/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/log_tutorial_rerobot_gripper/eb56e7f4648bc3f34bd5e68b4989f89a5ce9b01b/1200w.png">
</picture>

## Introducing time

Up until this point, we've ignored [Time and Timelines](../data-model/timelines.md), one of the core concepts of Rerun.

Even so, if you look at the [timeline panel](../visualize/inspect-recordings.md#timeline-panel) right now, you'll notice that Rerun has kept track of time on your behalf anyway by memorizing when each log call occurred, on a timeline called `log_time`.

The logging time tells us when our program received each observation, not when the data was produced.
It lags behind the true time of the data, by an amount that depends on the network and on how busy our program is.
`re`robot knows better.
Every observation carries the time it was taken at, and that is the clock we want to plot against.

Set that time inside the message loop, right above the call that logs the joint angles.

snippet: tutorials/rerobot[time]

A call to `set_time` (or `set_duration_secs` in Rust / `set_time_duration_secs` in C++) creates our new `Timeline` and makes sure that any logging calls that follow get assigned that time.
You can add as many timelines and timestamps as you want when logging data.

Restart your program.
The Viewer now shows the data on the `robot_time` timeline, and you can switch between it and `log_time` in the timeline panel.

<picture>
  <img src="https://static.rerun.io/log_tutorial_rerobot_timeline/645f6f54f121ac83a24057c63a43882d344dfcfe/full.png" alt="Rerun Viewer with the same three plots on the robot_time timeline, which is selected in the timeline panel">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/log_tutorial_rerobot_timeline/645f6f54f121ac83a24057c63a43882d344dfcfe/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/log_tutorial_rerobot_timeline/645f6f54f121ac83a24057c63a43882d344dfcfe/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/log_tutorial_rerobot_timeline/645f6f54f121ac83a24057c63a43882d344dfcfe/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/log_tutorial_rerobot_timeline/645f6f54f121ac83a24057c63a43882d344dfcfe/1200w.png">
</picture>

Rerun supports concurrent or disjoint timelines, out-of-order insertions, and even data that lives _outside_ the timeline(s), such as the static series names we logged earlier.

## Loading the robot

So far we've only looked at plots.
To see `re`robot itself, we need its shape, which is described by a [URDF](https://en.wikipedia.org/wiki/URDF) file.
Download it into the folder you run your program from.

```bash
curl -fLO https://github.com/rerun-io/rerun/raw/latest/docs/snippets/all/tutorials/rerobot.urdf
```

Then load it, right after naming the series.

snippet: tutorials/rerobot[load_urdf]

`log_file_from_path` hands the file to Rerun's [URDF importer](../convert/urdf.md), which logs the geometry of every link of the robot, along with the transforms that hold the links together.
The same call works for [any file type the Viewer can open](../convert/open-any-file.md).
We log the robot as static data too, because its shape never changes.

In Python and Rust we also parse the file into a `UrdfTree`, which knows where every joint sits and which axis it turns around.
We'll need that in the next step.

Restart your program, and `re`robot appears in a 3D view, frozen in its default pose, pointing straight up.

## Animating the joints

The only thing left is to make the model move.

Rerun has built-in support for (hierarchical) [space transformations](../data-model/transforms.md).
Every link of the robot has its own named coordinate frame, and a joint is a transform between the frames of two links.
To move a joint, we log a new [`Transform3D`](../reference/types/archetypes/transform3d.md) between those two frames, and everything attached to the child link follows.

Now log one transform per joint, below the gripper.

snippet: tutorials/rerobot[animate_urdf]

In Python and Rust, the `UrdfTree` turns each angle into the transform of its joint.
The two fingers of the gripper are joints as well.
They open symmetrically, so the right finger gets the negated jaw angle.

Because every transform names its parent and child frame, we can log them all to a single `transforms` entity.

Restart your program one last time.
`re`robot in the 3D view now moves exactly like the one in your browser.

Now pause the Viewer and drag the time cursor back.
The robot, the plots, and the time cursor all move together, because everything is on the same `robot_time` timeline.

<picture>
  <img src="https://static.rerun.io/log_tutorial_rerobot_final/7c37cde68502db0f76a2fc5488c8d1623a8499ac/full.png" alt="Rerun Viewer paused with the 3D model of the robot mid-reach next to the gripper and joint plots, and the time cursor at the same time in every plot">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/log_tutorial_rerobot_final/7c37cde68502db0f76a2fc5488c8d1623a8499ac/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/log_tutorial_rerobot_final/7c37cde68502db0f76a2fc5488c8d1623a8499ac/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/log_tutorial_rerobot_final/7c37cde68502db0f76a2fc5488c8d1623a8499ac/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/log_tutorial_rerobot_final/7c37cde68502db0f76a2fc5488c8d1623a8499ac/1200w.png">
</picture>

This is "latest-at" semantics, one more important concept in Rerun.
At any point in time, the Viewer draws each joint with the most recent transform logged up to that point.
A joint that stops receiving updates holds its last pose.

_Rerun always reasons in terms of "latest" data._
_For a given entity, it retrieves all of its most recent components at a given time._
See [Latest-at](../data-model/query-semantics.md) for details.

## Other ways of logging & visualizing data

`spawn` is great when you're experimenting on a single machine like we did in this tutorial, but what if the logging happens on, for example, a headless computer?

Rerun offers several solutions for such use cases.

### Logging data over the network

At any time, you can start a Rerun Viewer by running `rerun`.
This Viewer is in fact a server that's ready to accept data over gRPC.
It listens on `127.0.0.1:9876` by default, so only this machine can connect.
Run `rerun --bind 0.0.0.0` to also accept connections from other machines.

On the logger side, replace the `spawn` call from above with a `connect_grpc` call to send data to any gRPC address.

snippet: tutorials/rerobot_connect_grpc

Run `rerun --help` for more options.

To view data from a remote machine, a Docker container, or over SSH, see [View data from a remote or headless machine](remote-viewing.md).

### Saving & loading to/from RRD files

Sometimes, sending data over the network is not an option.
Maybe you'd like to share the data, attach it to a bug report, etc.

Each SDK exposes a `save` method (Python [`rr.save`](https://ref.rerun.io/docs/python/stable/rerun/#rerun.save), Rust [`RecordingStream::save`](https://docs.rs/rerun/latest/rerun/struct.RecordingStream.html#method.save), C++ [`RecordingStream::save`](https://ref.rerun.io/docs/cpp/stable/classrerun_1_1RecordingStream.html#a555a7940a076c93d951de5b139d14918)) that streams all logged data to disk.
View the resulting file with `rerun path/to/recording.rrd`.

To watch a recording live and save it in the same run, send it to [several sinks at once](sinks-and-modes.md#multiple-sinks-tee-pattern).

You can also save a recording (or a portion of it) as you're visualizing it, directly from the Viewer.

### RRD file backwards compatibility

RRD files saved with Rerun 0.23 or later can be opened with any newer Rerun version.
An older Viewer is not guaranteed to open files written by a newer SDK.
See [RRD format stability](../data-model/rrd-format.md#stability) for details.

### Rust-only: showing the Viewer in-process

The Rust SDK can host the Viewer directly inside your application via [`rerun::native_viewer::show`](https://docs.rs/rerun/latest/rerun/native_viewer/fn.show.html), which expects a complete recording from memory rather than a live stream.
This requires enabling the `native_viewer` feature in `Cargo.toml`.
The Viewer blocks the main thread until closed.
See the Rust API docs for details.

### Opening files

You can also open existing files (RRD, MCAP, images, video, point clouds, etc.) directly with the Viewer — see [Importing files](../convert/open-any-file.md).

## Closing

This closes our tour of logging with Rerun.
It covers a small part of what's possible, but gives you pointers to start experimenting.

As a next step, browse through our [example gallery](https://rerun.com/examples) for some more realistic example use-cases, browse the [Types](../reference/types.md) section for more simple examples of how to use the main encodings, or dig deeper into [querying your logged data](../process/tutorial.md).

[^1]: Use Chrome or Firefox, and allow the prompt that asks whether `rerun.com` may access other apps and services on this device. Safari doesn't work because it blocks a web page from connecting to a program on your own machine.
