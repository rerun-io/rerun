# Migrating code to a newer Rerun

Most mistakes in a Rerun update are not compile errors.
The code runs, but it logs the wrong thing, or nothing.

## Read before you edit

- Read the "Breaking changes" of every release in between, oldest first, and the migration guides they link to.
- Read the docstring of every Rerun function and type the project calls, in the new version: `help(rr.set_time)`, the installed package source, the C++ headers, or `docs.rs/rerun/<version>`.
  Check names, defaults, and units there, not from memory.

## Find every place

Grep the whole repository, not only the files that import Rerun:

- Pins: requirements files, `pyproject.toml`, `setup.py`, conda and pixi environments, `Cargo.toml`, CMake `FetchContent` URLs and their hashes, vcpkg, Conan, Nix, Dockerfiles, CI workflows, and every lock file.
- Other Viewers: a `rerun-cli` install, the `@rerun-io/web-viewer` npm packages, `rerun-notebook`, `gradio_rerun`, Docker images, and `app.rerun.io/version/…` links.
  They must match the SDK.
- Docs: install commands, CLI flags, and example commands. Notebooks are JSON, so grep them too.
- Names that past releases removed, e.g. `set_time_seconds`, `set_time_sequence`, `set_time_nanos`, `rr.Scalar(`, `connect_tcp`, `rr.connect(`, `rr.serve(`, `from_parent`, `--serve `, and `ws://`.
- Code that runs in another environment: a script with its own setup, a notebook that installs the published release of the project, or a prebuilt Docker image.
  It gets a different Rerun version, and must keep working with that version.

## Respect the allowed range

- If the project allows a range, such as `>=0.27`, the code must also work on the lowest allowed version.
  Test it there, or raise the floor.
  For example, `rr.Clear()` without arguments raises `TypeError` before 0.45, so keep `rr.Clear(recursive=False)` while older versions are allowed. <!-- NOLINT -->
- When the floor rises, remove the version checks and `hasattr` shims it makes dead.
- Check what the new release requires: `requires_python` and `Requires-Dist` on PyPI, `rust-version` in the crate's `Cargo.toml`.
  Do not drop a Python, Rust, numpy, or platform version that the project supports without telling the user.

## Keep the meaning

Time is the most common silent bug:

- `rr.set_time(…, timestamp=…)` is absolute: seconds since the Unix epoch, a `datetime`, or `np.datetime64`.
  Use it for `time.time()` and capture times.
- `duration=` is elapsed time.
  Use it for `time.monotonic()`, `time.perf_counter()`, episode-relative times, and time since start.
- `sequence=` is an integer counter, such as a frame index.
- Old calls such as `set_time_seconds` and `set_time_nanos` did not say which kind they were.
  Decide per call site, from where the value comes from.
- A relative value logged as a timestamp shows dates in 1970.
  An epoch value logged as a duration shows a duration of decades.
- A timeline cannot change type, so every caller that logs to it must agree.
- In C++, only `std::chrono::system_clock` counts from the Unix epoch.
  Log `steady_clock` values as a duration since a start point, with `set_time_duration`.
  Before 0.47, `set_time_timestamp` and `TimeColumn::from_time_points` silently accept other clocks; from 0.47, they are a compile error.

Other changes that keep running but change what is logged:

- Replace a recursive clear with a flat `rr.Clear()` on each entity it was meant to clear.
  A flat clear on the parent alone leaves the children, so you might need to keep a set of entities to clear.
- `rr.connect_grpc` takes a URL such as `rerun+http://127.0.0.1:9876/relay` (`/proxy` before 0.47).
  Convert a bare `host:port` that comes from the project's CLI flags.
- The removed `rr.serve(…)` is now `rr.serve_relay()` (`rr.serve_grpc()` before 0.47) plus `rr.serve_web_viewer(connect_to=…)`.

## Resolve the whole environment

- Update lock files with the project's own tool and lock format, for Rerun only: `uv lock --upgrade-package rerun-sdk`, `pixi update rerun-sdk`, or `cargo update -p rerun`.
- Other dependencies can pin Rerun themselves, or pin numpy, pyarrow, or psutil to versions the new Rerun does not accept.
  A resolver can also pick a set that installs but fails on `import rerun`.
  Import it in the resolved environment and print `rerun.__version__`.
- If the project must stay on numpy 1, look for an extra in the new `rerun-sdk` that allows it, such as `rerun-sdk[numpy1]`.
- PyPI, crates.io, conda-forge, the C++ SDK on GitHub releases, npm, vcpkg, and nixpkgs each publish a release separately, and some lag by days.
  Check that the version exists in the channel the project uses before you pin it.
- Do not pin a moving URL, such as a `prerelease` or `latest` download.

## Verify by running

- Run the project's Rerun code, not only the import.
  Use synthetic data if the real data is large.
  Log to a file with `rr.save("out.rrd")`, then run `rerun rrd verify out.rrd`.
- Run with `RERUN_STRICT=1` and `python -W error::DeprecationWarning`.
  Without strict mode, a Rerun call with wrong arguments only warns, and its data is not logged.
- Test on the lowest and the newest Python version that the project supports.
- Open the result in a Viewer of the same version, or ask the user to, and check that the timelines show dates or durations as intended.
- For C++, compile every file that includes Rerun against the new headers.
  For Rust, check that the build has no new deprecation warnings.

## When the project is not yours

- Look for an open PR or issue that already updates Rerun.
- Read the contributing guide and the PR template.
  Some projects want an issue first, a CLA, a DCO sign-off, or a commit trailer.
- Keep the diff small and in the project's style.
  Put fixes for older bugs in their own commits, and say why.
- In the PR, say which channels lag, what you ran, and what you could not run.
  Keep the description up to date when the PR changes.
