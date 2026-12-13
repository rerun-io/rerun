---
name: rerun-update
description: "Check whether the user runs the latest Rerun release, offer to update, update the SDK (Python, Rust, C++) and the Viewer, and migrate the code. Do the check once per session, before the first Rerun task, and whenever the user asks to update or upgrade Rerun."
user_invocable: true
allowed-tools: Read, Grep, Edit, Bash, WebFetch
---

# Update Rerun

Most Rerun releases bring new features, better performance, and bug fixes.
Do the check once per session, keep it short, and then get on with the user's task.

In the Rerun Viewer's agent panel, only compare `viewer_version` from `viewer_get_state` with the latest release.
Never ask the user to run commands for the check, and skip it if you cannot fetch the latest release yourself.

## 1. Compare versions

The version in use, from the user's project environment (not whatever is on `PATH`):

- Python: `python -c "import rerun; print(rerun.__version__)"` (via `uv run`, `pixi run`, or the active venv)
- Rust: the `rerun` or `re_sdk` package in `Cargo.lock`: `grep -A1 -E '^name = "(rerun|re_sdk)"$' Cargo.lock`
- C++: `RERUN_SDK_HEADER_VERSION` in `rerun/c/sdk_info.h` of the fetched SDK (with `FetchContent`, under `<build>/_deps/rerun_sdk-src/src/`), or the `librerun-sdk` conda package or `rerun-sdk` vcpkg port
- Viewer: `rerun --version` in the same environment (e.g. `uv run rerun --version`), or `viewer_version` from the `viewer_get_state` MCP tool

The latest release, from the same source as the Viewer's update notice:

```sh
curl -s https://api.github.com/repos/rerun-io/rerun/releases/latest | grep '"tag_name"'
```

If the request fails, skip the check.
Compare as semver, where `0.45.0-rc.1` is older than `0.45.0`.
Say nothing if the version in use is the latest or newer, or a `+dev` build.

## 2. Ask

Ask the user, in one line: "There is a newer version of Rerun available. Should I update Rerun from 0.X.Y to 0.X.Z?"
Do not update without their approval.
If they say no, do not bring it up again.
If no one can answer (an unattended or non-interactive run), mention the update in your final summary and do not wait for an answer.

## 3. Update

Update the SDK and the Viewer together: they must have the same minor version.

- Python: `uv add 'rerun-sdk>=X.Y.Z'`, `pixi upgrade rerun-sdk`, `pip install --upgrade rerun-sdk`, or `conda update -c conda-forge rerun-sdk`.
  Keep the extras the project uses, e.g. `rerun-sdk[catalog]`.
  This also updates the Viewer.
- Rust: `cargo add rerun@X.Y.Z`.
  If `rerun` is inherited with `workspace = true`, edit the version in `[workspace.dependencies]` instead: `cargo add` in the member drops the inherited features.
  Bump any other `re_*` crates to the same version.
- C++: pin the version in the `FetchContent` URL, `https://github.com/rerun-io/rerun/releases/download/X.Y.Z/rerun_cpp_sdk.zip`.
  A `latest` URL stays cached in the build directory.
  If the URL is a `CACHE` variable such as `RERUN_CPP_URL`, pass `-DRERUN_CPP_URL=…` or delete `CMakeCache.txt`: editing its default has no effect on an existing build.
  For conda or vcpkg, update the `librerun-sdk` package or the `rerun-sdk` port.
- Viewer: update it the way it was installed (see `which rerun`): `cargo binstall rerun-cli@X.Y.Z`, `cargo install rerun-cli@X.Y.Z --locked`, the binaries from the [latest release](https://github.com/rerun-io/rerun/releases/latest), or the Python SDK.

Some releases are not on crates.io, and the changelog says so.
For `cargo add` and `cargo binstall`, use the newest release that is.

Then check that `rerun --version` matches the SDK.

Most releases have breaking changes.
Read the "Breaking changes" section of every release in between in `https://raw.githubusercontent.com/rerun-io/rerun/<latest>/CHANGELOG.md`, and the migration guides it links to.
Then fix the user's code, following `references/migrating.md`.
