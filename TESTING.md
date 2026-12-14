# Testing

This is an overview of our testing infrastructure.

## See also
* [`rerun_py/README.md`](rerun_py/README.md) - build instructions for Python SDK
* [`ARCHITECTURE.md`](ARCHITECTURE.md)
* [`BUILD.md`](BUILD.md)
* [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)
* [`CODE_STYLE.md`](CODE_STYLE.md)
* [`CONTRIBUTING.md`](CONTRIBUTING.md)
* [`RELEASES.md`](RELEASES.md)



## Writing good tests

* Test behavior that could plausibly break.
  Don't add tests for deprecated code paths, trivial UI shortcuts, or one case out of many that all work the same way.
* A bug fix comes with a regression test that fails without the fix.
  If that is not feasible, the PR description says why.
* Keep tests readable: one behavior per test, with setup, action, and checks visibly separated.
  Reviewers read tests to understand what the code is supposed to do.
* Start each test with a one-line docstring saying which behavior it pins, unless the test name already says it all.
* Wait for a condition, not for a fixed number of frames or a fixed `sleep`.
  In `egui_kittest`, `harness.run()` runs until the UI settles; for background work, step until the condition holds, with a timeout.
  A literal step count (`harness.run_steps(4)`) needs a comment saying what it waits for.
  In `re_integration_test`, `snapshot_app` and `InspectionHarness::try_snapshot` first wait until the viewer shows no loading indicator, so prefer them over a direct `harness.snapshot`.
* Put unit tests in a `#[cfg(test)] mod tests` at the bottom of the file they test, and integration tests in the crate's `tests/` folder.
  Don't add a separate `tests.rs` module next to the code, or test modules in `lib.rs`/`mod.rs`.
* Don't copy production data or constants into a test: import them, or use values that are obviously dummies.
* A test that asserts known-wrong behavior links the issue that tracks the fix (`// TODO(RR-1234): should be …`).
* Test the viewer through its UI (e.g. clicking buttons in an `egui_kittest` harness) rather than by writing to internal state.
* Give non-obvious `assert!`s a message saying what should hold, and make failure messages print what was actually received.
* Prefer an exact comparison (`assert_eq!`) over a partial one (`contains`).
* Keep fixtures small (a handful of rows or messages), and keep tests fast: no waiting for many seconds.
* For small, pure functions, consider a doc test.

## Network tests in sandboxes

Use `127.0.0.1` and OS-assigned ports (`port=0`) for local test servers; sandboxes may reject wildcard binds.
Keep wildcard binds only when testing wildcard behavior.
Report blocked socket access rather than silently skipping tests.

## Rust unit tests

We use the standard Rust test framework.
We like to use [nextest](https://nexte.st) because it's faster, but `cargo test` should work fine.

While developing, default to using `--all-features`.
(Our CI runs checks and tests with many feature configurations.)

Typically:

```
cargo nextest run -p re_XXX --all-features
```
where `re_XXX` is the crate under development.

### Wasm tests

Run `pixi run web-test` to test all workspace packages with a `wasm-bindgen-test` dev-dependency.
Use `pixi run web-test --package re_async` to select one package.
CI runs this same runner.

The runner executes Node and browser passes, defaulting unmarked test binaries to the browser.
Each pass skips binaries marked for the other runtime.
To select Node, add this at the top of a Wasm integration-test file:

```rust
#![cfg(target_arch = "wasm32")]

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_node_experimental);
```

Runtime selection applies to an entire test binary, not individual functions or modules.
Keep Node and browser tests in separate integration-test files when a package needs both.

⚠️ The browser fallback is set by the `web-test` command. Invoking `wasm-bindgen-test-runner` directly defaults unmarked binaries to Node instead.

### Snapshot tests

We use [insta](https://insta.rs) for snapshot tests.

To create or update snapshots, you may use:

```
INSTA_FORCE_PASS=1 cargo nextest run -p re_XXX --all-features
```

Then, use this to review the created/updated snapshots:

```
cargo insta review
```

### UI snapshot tests

We use [`egui_kittest`](https://github.com/emilk/egui/tree/main/crates/egui_kittest) extensively for UI snapshot tests.

To create or update snapshots, you may use:

```
UPDATE_SNAPSHOTS=1 cargo nextest run -p re_XXX --all-features
```

Our CI automatically provides a link in PR for [kitdiff](https://github.com/rerun-io/kitdiff), our custom visual image diff tool.


## Python unit tests

We use [pytest](https://docs.pytest.org/) for Python unit tests, along with [syrupy](https://github.com/syrupy-project/syrupy) for snapshot testing.

To run tests, use:

```
pixi run py-test
```

Creating or updating snapshots is done by adding `--snapshot-update` to the pytest command.

`pixi run py-test-wheel-extra --dir <wheel directory> --extra numpy1` runs the unit tests against a built wheel with the oldest supported NumPy and the psutil that Ubuntu 24.04 ships, in a fresh venv with only the core dependencies and the `numpy1` extra.
With `--extra catalog`, it installs the `catalog` extra instead, and also runs the catalog tests.
Add `--python 3.10` to also use the oldest supported Python.

`pixi run py-test-lerobot --dir <wheel directory>` runs [LeRobot](https://github.com/huggingface/lerobot)'s Rerun integration against a built wheel, in a venv with the dependencies LeRobot locks.
It downloads PyTorch and a small dataset from the Hugging Face Hub, and runs in CI as part of the wheel tests.
Only a failure with the built wheel fails the check.
Before installing the wheel, it runs the same test with the `rerun-sdk` that LeRobot locks.
If that fails, or LeRobot cannot be cloned or installed, the problem is in LeRobot and not in the wheel, so the check is skipped and leaves a warning annotation on the build.


## Redap tests

Redap stands for "Rerun data protocol." It is the interface between clients such as the Rerun viewer or SDK, and servers such as Rerun DB Local or Rerun DB.

We have several test harnesses related to redap.

### `re_redap_tests`

This is a Rust-based compliance test suite that builds directly against the server's service handler. It is run both against Rerun DB Local in this repository, and our Rerun's proprietary implementation Rerun DB. This test suite does not run through an actual gRPC connection. It directly links to the servers' code.

This test suite is executed by Rerun DB Local tests, so you can run it locally with:

```
cargo nextest run -p re_db_local --all-features
```

### `re_integration_test`

This is a Rust-based test suite that runs both our Rust-based client and Rerun DB Local. The harness spins up a local server and the tests connect to it.

Run it with:

```
cargo nextest run -p re_integration_test --all-features
```


### `e2e_redap_tests`

This is a python-based end-to-end test suite that uses our Python SDK and connects, by default, to Rerun DB Local. It is executed by `pytest`. More in formation in the [`e2e_redap_tests` README](rerun_py/tests/e2e_redap_tests/README.md).


