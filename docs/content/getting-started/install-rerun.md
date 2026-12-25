---
title: Install Rerun
order: 350
description: Install the Rerun SDK for Python, Rust, or C++, or the standalone Viewer, and fix common problems
---

Install the Rerun SDK for your language, or the Viewer on its own.
If you run into any issues, check [Troubleshooting](#troubleshooting).

## Python SDK

The Python SDK includes both the SDK and the Viewer, so you're ready to go with a single install:

-   `pip install rerun-sdk` via pip
-   `conda install -c conda-forge rerun-sdk` via Conda

Conda always comes with support for all features but if using pip you may need to specify optional features:
-   `pip install rerun-sdk[notebook]` for the embedded notebook tools
-   `pip install rerun-sdk[catalog]` for the query api tools
-   `pip install rerun-sdk[dataloader]` for model training tools

### Requirements

-   Python 3.10 or newer.
-   NumPy 1.26 or newer for the logging and chunk processing APIs.
    With NumPy 1, for example on ROS 2 Jazzy, run `pip install 'rerun-sdk[numpy1]'`, which also picks a pyarrow that works with NumPy 1.
    Ubuntu 22.04 and ROS 2 Humble ship NumPy 1.21, so there run `pip install 'rerun-sdk[numpy1]' 'numpy<2'` to get the newest NumPy 1 instead of NumPy 2.
    The catalog and dataloader APIs require NumPy 2 or newer, so the `catalog`, `dataloader`, and `all` extras that install them do too.
-   One of the platforms that we publish wheels for on PyPI:
    -   Linux on x86_64 or aarch64, with glibc 2.28 or newer (the wheels are `manylinux_2_28`).
        For example, Ubuntu 18.04 is too old.
    -   Windows on x86_64.
    -   macOS on Apple silicon (arm64).
        There are no wheels for Intel Macs.

If `pip` can't find a matching wheel, it reports `No matching distribution found for rerun-sdk`.
See [Troubleshooting](#pip-install-issues).

Use the same version of the SDK and the Viewer.
If you also installed the Viewer some other way, make sure the `rerun` on your `PATH` is the one that came with `rerun-sdk`.

#### Bazel and other build systems

The wheel installs the `rerun`, `rerun_cli`, and `rerun_bindings` packages directly into `site-packages`.
You don't need to add `site-packages/rerun_sdk` to `PYTHONPATH`.
If you did that to work around an older version of the wheel, remove it.

[Set up a Python project](./project-setup.md#set-up-a-python-project), then walk through the [Log](../log/tutorial.md) tutorial.

-   [Python API docs](https://ref.rerun.io/docs/python)

## Rust SDK

Add the [Rerun crate](https://crates.io/crates/rerun) using `cargo add rerun`.

You'll additionally need to install the [Viewer](#viewer).

### Reduce dependencies and compile time

The default features of the `rerun` crate include a lot more than the logging SDK, such as the gRPC server (`server`), the dataframe API (`dataframe`), file importers (`importers`), and support for video, images, audio, and the map view.
If you only need to log data, turn off the default features and enable only `sdk`:

```toml
[dependencies]
rerun = { version = "…", default-features = false, features = ["sdk"] }
```

Then add back the features you need, for example `image` for the `image` crate integration, or `glam` for math type conversions.
See the [list of features](https://docs.rs/crate/rerun/latest/features).

The native Viewer is not part of the default features.
Only enable `native_viewer` if you want to embed or extend the Viewer in your own app, since it adds many dependencies.
To show your data, `spawn()` starts the `rerun` binary that you [installed separately](#viewer).

Debug builds of Rerun run slowly.
To make them faster, compile your dependencies with optimizations, in your `Cargo.toml`:

```toml
[profile.dev.package."*"]
opt-level = 2
```

Your own code is still built without optimizations, and dependencies are only rebuilt when they change.

[Set up a Rust project](./project-setup.md#set-up-a-rust-project), then walk through the [Log](../log/tutorial.md) tutorial.

-   [Rust API docs](https://docs.rs/rerun/latest/rerun/)

## C++ SDK

You'll additionally need to install the [Viewer](#viewer).

If you're using CMake you can add the SDK to your project using `FetchContent`:

```cmake
include(FetchContent)
FetchContent_Declare(rerun_sdk URL
    https://github.com/rerun-io/rerun/releases/latest/download/rerun_cpp_sdk.zip)
FetchContent_MakeAvailable(rerun_sdk)
```

For more details see [Build & distribution](https://github.com/rerun-io/rerun/blob/latest/rerun_cpp/README.md#build--distribution).
The SDK is also available as the `librerun-sdk` conda package and the `rerun-sdk` vcpkg port.

### Bazel

There is no official Bazel support.
A community-maintained example is available at [kyle-figure/bazel-minimal-rerun](https://github.com/kyle-figure/bazel-minimal-rerun).

[Set up a C++ project](./project-setup.md#set-up-a-c-project), then walk through the [Log](../log/tutorial.md) tutorial.

-   [C++ API docs](https://ref.rerun.io/docs/cpp)

## Viewer

The [Viewer](../visualize/organization.md) can be installed independent of the library language you're using.
Make sure that your library version matches the version of the Viewer you're using.
An older Viewer may not be able to read data from a newer SDK, see [RRD format stability](../data-model/rrd-format.md#stability).

There are many ways to install the viewer. Please pick whatever works best for your setup:

-   Download `rerun-cli` for your platform from the [GitHub Release artifacts](https://github.com/rerun-io/rerun/releases/latest/).
-   Via Cargo
    -   `cargo binstall rerun-cli` - download binaries via [`cargo binstall`](https://github.com/cargo-bins/cargo-binstall)
    -   `cargo install rerun-cli --locked` - build it from source (this requires Rust 1.98+)
-   Via Snap (_community maintained_)
    -   `snap install rerun` - download the viewer from the [Store](https://snapcraft.io/rerun).
-   Together with the Rerun [Python SDK](#python-sdk):
    -   `pip3 install rerun-sdk` - download it via pip
    -   `conda install -c conda-forge rerun-sdk` - download via Conda
    -   `pixi global install rerun-sdk` - download it via [Pixi](https://pixi.sh/latest/)

In any case you should be able to run `rerun` afterwards to start the Viewer.
You'll be welcomed by an overview page that allows you to jump into some examples.

If you're facing any difficulties, don't hesitate to [open an issue](https://github.com/rerun-io/rerun/issues/new/choose) or [join the Discord server](https://discord.gg/Gcm8BbTaAj).

The Rerun Viewer has built-in support for opening many kinds of files, and can be [extended to open any other file type](../convert/open-any-file.md) without needing to modify the Rerun codebase itself.

## Troubleshooting

You can set `RUST_LOG=debug` before running to get some verbose logging output.

If you run into any issues don't hesitate to [open a ticket](https://github.com/rerun-io/rerun/issues/new/choose)
or [join our Discord](https://discord.gg/Gcm8BbTaAj).

If you logged data but can't see it in the Viewer, see [Some of my data is not shown](../visualize/performance.md#some-of-my-data-is-not-shown).

### My code broke after upgrading Rerun

Rerun does not have a stable API yet, so most releases have some breaking changes.
See the [migration guides](../reference/migration.md) for what changed and how to update your code.

Use the same version of the SDK and the Viewer.
An older Viewer may not be able to show data from a newer SDK.

<a id="the-hub-reports-an-unsupported-client-version"></a>

### Rerun DB reports an unsupported client version

Check the version of the client that made the request.
For the native Viewer or CLI, run `rerun --version`.
For a Python script, run `python -m pip show rerun-sdk` in the script’s environment.
Give the Rerun team that version and the error message so they can confirm which release works with your deployment.

### `pip install` issues

If you see the following when running `pip install rerun-sdk` or `pip install rerun-notebook`:

```sh
ERROR: Could not find a version that satisfies the requirement rerun-sdk (from versions: none)
ERROR: No matching distribution found for rerun-sdk
```

Then `pip` could not find a wheel for your Python version and platform.
Check these, in order:

1. Your Python version: `rerun-sdk` needs Python 3.10 or newer.
   Check with `python --version`.
2. Your platform: there are wheels for Linux (x86_64 and aarch64, glibc 2.28 or newer), Windows (x86_64), and macOS on Apple silicon.
   There are no wheels for Intel Macs, or for Linux distributions with an older glibc, such as Ubuntu 18.04.
   See the full [requirements](#requirements).
3. Your `pip` version: a very old `pip` can fail to find wheels that exist.
   Check the version with `pip --version`.
   If you're running a version of pip 20 or older, you should upgrade it with `pip install --upgrade pip`.

> [!NOTE]
> Depending on your system configuration this may upgrade the pip installation aliased by `pip3` instead of `pip`.

If `import rerun` fails after a successful install, make sure that you have NumPy 1.26 or newer installed, and that you run the same Python environment that you installed into.
With NumPy 1, install `rerun-sdk[numpy1]`, since pyarrow 26 and newer require NumPy 2.
Rerun's error message names both fixes: installing that extra, or upgrading to NumPy 2.

### Running on Linux

The prebuilt `rerun` binaries and the `rerun-sdk` wheels should work out of the box on most Linux desktops.
If the Viewer does not start, first make sure your graphics drivers are up to date (see [Graphics issues](#graphics-issues)).
Installing `libxkbcommon-x11-0` also helps on some systems.

Running with the Wayland window manager sometimes causes Rerun to crash ([#1250](https://github.com/rerun-io/rerun/issues/1250)).
Try unsetting the Wayland display (`unset WAYLAND_DISPLAY` or `WAYLAND_DISPLAY= `) as a workaround.

To show its icon in the GNOME dock and Alt-Tab, the Viewer creates a hidden `rerun.desktop` entry in `~/.local/share/applications` and an icon in `~/.local/share/icons/hicolor/512x512/apps/rerun.png` (or under `$XDG_DATA_HOME` if set).
It never overwrites a `rerun.desktop` it did not create itself.
On the very first launch the dock may show a generic icon for a few seconds before switching; from then on the icon shows immediately.
Set `RERUN_DESKTOP_ENTRY=0` to disable this, and delete the two files to undo it.

<!--
Discoverable for scripts/zombie_todos.py:
TODO(#1250): fix above if ticket is outdated.
-->

#### Building from source on Linux

You only need these packages if you build Rerun from source, for example with `cargo install rerun-cli` or as a dependency of your Rust project.
On Ubuntu and Debian:

```sh
sudo apt-get -y install \
    libclang-dev \
    libatk-bridge2.0 \
    libfontconfig1-dev \
    libfreetype6-dev \
    libglib2.0-dev \
    libgtk-3-dev \
    libssl-dev \
    libxcb-render0-dev \
    libxcb-shape0-dev \
    libxcb-xfixes0-dev \
    libxkbcommon-dev \
    patchelf
```

On Fedora Rawhide:

```sh
sudo dnf install \
    clang \
    clang-devel \
    clang-tools-extra \
    libxcb-devel \
    libxkbcommon-devel \
    openssl-devel \
    pkg-config
```

### Running on WSL2 (Ubuntu)

WSL's graphics drivers won't work out of the box and you'll have to update to a more recent version.
To install the latest stable version of the mesa Vulkan drivers run:
```sh
sudo add-apt-repository ppa:kisak/kisak-mesa
sudo apt-get update
sudo apt-get install -y mesa-vulkan-drivers
```

Since the Mesa driver on WSL dispatches to the Windows host graphics driver, it is important to keep the Windows drivers up-to-date as well.
For example, [line rendering issues](https://github.com/rerun-io/rerun/issues/6749) have been observed when running from WSL with an
outdated AMD driver on the Windows host.

On Ubuntu 24 [issues with Wayland](https://github.com/rerun-io/rerun/issues/6748) have been observed.
To mitigate this install `libxkbcommon-x11`
```
sudo apt install libxkbcommon-x11-0
```
And unset the wayland display either by `unset WAYLAND_DISPLAY` or `WAYLAND_DISPLAY= `.

### Startup issues

If Rerun is having trouble starting, you can try resetting its memory with:

```
rerun reset
```

### Graphics issues

<!-- This section is linked to from `crates/top/re_viewer/src/native.rs` -->

Make sure to keep your graphics drivers updated.

[Wgpu](https://github.com/gfx-rs/wgpu) (the graphics API we use) maintains a list of
[known driver issues](https://github.com/gfx-rs/wgpu/wiki/Known-Driver-Issues) and workarounds for them.

The native Viewer supports these graphics backends:

* DirectX 12: the default on Windows.
* Vulkan: the default on Linux, and a fallback on Windows, used when DirectX 12 is not available.
* Metal: the default on macOS.
* OpenGL: a fallback on Linux and Windows, used when there is no Vulkan or DirectX 12 adapter.

If you see graphics problems on Windows, switch to Vulkan with `rerun --renderer=vulkan`, or by setting the `WGPU_BACKEND=vulkan` environment variable.
The environment variable also works when the Viewer is spawned from the SDK, e.g. with `rr.spawn()`.

The web Viewer uses WebGPU in Chromium-based browsers, and falls back to WebGL if WebGPU is not available.
In Safari, other WebKit browsers (including every browser on iOS), and Firefox, it always uses WebGL.

To pick a different backend or graphics adapter:

-   Pass `--renderer` to the native Viewer, e.g. `rerun --renderer=gl`, or to a web Viewer started from the command line, e.g. `rerun --web-viewer --renderer=webgl`.
-   Set the `WGPU_BACKEND` or `WGPU_POWER_PREF` environment variable for the native Viewer.
-   Add the `renderer` URL parameter to a web Viewer, e.g. [https://rerun.com/viewer?renderer=webgl](https://rerun.com/viewer?renderer=webgl).

The [CLI reference](../reference/cli.md#rerun) lists the accepted values of `--renderer` and of the environment variables.

We recommend setting these only if you're asked to try them or know what you're doing,
since we don't support all of these settings equally well.

#### Multiple GPUs

When using Wgpu's Vulkan backend (the default on Linux) on a computer that has both integrated and dedicated GPUs, a lot of issues can arise from Vulkan either picking the "wrong" GPU at runtime, or even simply from the fact that this choice conflicts with other driver picking technologies (e.g. NVIDIA Optimus).

In both cases, forcing Vulkan to pick either the integrated or discrete GPU (try both!) using the [`VK_ICD_FILENAMES`](https://vulkan.lunarg.com/doc/view/latest/mac/LoaderDriverInterface.html#user-content-driver-discovery) environment variable might help with crashes, artifacts, and bad performance. E.g.:

-   Force the Intel integrated GPU:
    -   Linux: `export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/intel.json`.
-   Force the discrete Nvidia GPU:
    -   Linux: `export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/nvidia.json`.
    -   Windows, when running with Vulkan (`--renderer=vulkan`): `set VK_ICD_FILENAMES=\windows\system32\nv-vk64.json`.

#### Virtual machines and machines without a GPU

The native Viewer needs DirectX 12 (on Windows), Vulkan, Metal, or OpenGL.
On Windows machines without a GPU, it renders on the CPU with WARP, the software rasterizer of DirectX 12.
If the native Viewer can't start, use the web Viewer instead: `rerun --web-viewer` runs it in your browser, which uses its own graphics stack.

On Linux machines without a GPU, install a software Vulkan driver.
On Ubuntu and Debian, the `mesa-vulkan-drivers` package includes one (lavapipe).
Rendering on the CPU is slow, but it works.
Prefer software Vulkan over software OpenGL (llvmpipe): the Viewer warns about software OpenGL rasterizers because of known crashes.

### Rendering issues

#### Points or lines are invisible, or far too big

Radii are in scene units by default.
If your scene is very small (for example millimeters stored as meters) or very large, a radius in scene units can be too small to see or so large that it covers everything.
Use UI points instead, which have the same size on screen no matter how far you zoom:

```python
rr.log("points", rr.Points3D(positions, radii=rr.Radius.ui_points(2.0)))
```

Negative radii are interpreted as UI points, so `rr.Radius.ui_points(2.0)` is the same as `-2.0`.
If you don't set a radius, the Viewer uses a small size in UI points.

#### 2D elements flicker or hide each other

In 2D views, overlapping elements are drawn in the order given by their [`DrawOrder`](../reference/types/components/draw_order.md).
Higher values are drawn on top.
Entities with the same draw order are drawn in an undefined order.
Give overlapping entities different draw orders, for example via the `draw_order` argument of `Points2D`, `Boxes2D`, or `Image`.

#### An entity is not shown at all

If an entity's transform frame is not connected to the view's origin, the view can't place it.
The view then reports an error for that entity and doesn't draw it.
Use the transform debugging panel to look for disconnected frames, see [Debug transform trees](../reference/types/views/transforms_view.md#debug-transform-trees).

For more reasons why data may be missing, see [Some of my data is not shown](../visualize/performance.md#some-of-my-data-is-not-shown).

### Loading `.rrd` files fails

#### The file is from an older version of Rerun

Rerun can load `.rrd` files from version 0.23 and newer.
Files from before 0.23 are rejected with an error like `Data from Rerun version 0.22.1, which is incompatible with the local Rerun version …`.
To view such a file, use the version of Rerun that wrote it.

Files from 0.23 and newer are migrated when you load them.
To migrate them once and for all, run:

```sh
rerun rrd migrate my_recording.rrd
```

This keeps a copy of the original as `my_recording.backup.rrd`.

#### The file is from a newer version of Rerun

A file written by a newer version of Rerun may load, but the Viewer warns that it `may contain data that is not compatible with this version of Rerun`.
Update the Viewer to the version of the SDK that wrote the file.

#### The file is damaged or incomplete

If the program that wrote the file was killed, the end of the file can be incomplete.
Use `--continue-on-error` to save what can be read into a new file:

```sh
rerun rrd merge --continue-on-error my_recording.rrd -o my_recording_fixed.rrd
```

Use `rerun rrd verify` to check a file.
See [Working with RRD using the CLI](../convert/rrd-cli.md) for more ways to inspect and change `.rrd` files.

### The web Viewer only shows the welcome page

If you use `rr.serve_relay()` together with `rr.serve_web_viewer()`, and the web Viewer shows the welcome page instead of your data, check the following:

* Pass the URL of the Rerun Relay to the web Viewer:

  ```python
  server_uri = rr.serve_relay()
  rr.serve_web_viewer(connect_to=server_uri)
  ```

* `connect_to` is only used for the page URL that `serve_web_viewer` opens in the browser and returns.
  With `open_browser=False`, open the URL that `serve_web_viewer` returns.
  If you type the page URL yourself, add the gRPC server to it as the `url` parameter:
  `http://localhost:9090/?url=rerun%2Bhttp%3A%2F%2Flocalhost%3A9876%2Frelay`.
  See [Viewer URLs](../visualize/extend.md#in-the-web-viewer).
  If port 9090 or 9876 is already in use, Rerun uses a free port instead, and logs a warning with that port.
  Use that port in the URL.
* If the browser runs on another machine, pass `bind_ip="0.0.0.0"` to both `rr.serve_relay` and `rr.serve_web_viewer`, so that they accept connections from other machines.
  Use the host name of the machine that runs your program instead of `localhost`, and make sure that both the web Viewer port (9090) and the gRPC port (9876) are reachable from the browser.
* Keep your program running.
  Both servers stop when the Python process exits.

### Video stuttering

On some browsers the default video decoder may cause stuttering.
This has been for instance observed with Chrome 129 on Windows.

To mitigate these issues, you can try to specify software decoding.
This can be configured from the viewer's option menu. Alternatively, you can also override this setting on startup:
* for the web viewer pass `&video_decoder=prefer_software` as a url parameter
* for the native viewer & for starting the web viewer via command line (`--web-viewer` argument), pass `--video-decoder=prefer_software`

For more information about video decoding, see also the reference page on [video](../log/media.md#video).
