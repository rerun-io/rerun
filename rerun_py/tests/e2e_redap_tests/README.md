# End-to-end redap tests

End-to-end test suite for redap (Rerun Data Protocol).

## Overview

This test suite exercises the full redap stack by using the Python SDK (primarily `CatalogClient`) against a live Rerun server.

## Architectural notes

The `catalog_client` fixture is the foundation of this test suite. It yields a connected `CatalogClient` instance which all other fixtures and tests depend on.

By default, the fixture starts a Rerun DB Local instance for each test. However, it can be configured to connect to an external Rerun DB server using the `--rerun-db-url` option, allowing the test suite to run against different redap implementations (e.g., Cloud deployments).

## Running tests

Note: prefix commands with `pixi run uvpy -m` to run in the pixi/uv environment.

Run against Rerun DB Local (default):
```bash
pixi run uvpy -m pytest -c rerun_py/pyproject.toml rerun_py/tests/e2e_redap_tests
```

Run against an external Rerun DB server:
```bash
pytest -c rerun_py/pyproject.toml rerun_py/tests/e2e_redap_tests --rerun-db-url=rerun+http://localhost:51234
```

With authentication:
```bash
pytest -c rerun_py/pyproject.toml rerun_py/tests/e2e_redap_tests --rerun-db-url=rerun+https://example.com --rerun-db-token=your_token
```

Skip local-only tests (useful for Docker/containerized environments):
```bash
pytest -c rerun_py/pyproject.toml rerun_py/tests/e2e_redap_tests -m "not local_only"
```

Note: When using `--resource-prefix` with remote storage (s3://, gs://, etc.), local-only tests are automatically skipped.

Storage-location tests expect writable `upload` and `scratch` locations and a read-only `archive`; the server default is independent of these roles.
On stacks that expose several sets of roles, `storage_roles` picks the family of the default upload location.
With `--profile dpf-stack --cloud aws`, discovery asserts the exact `stack-ctl` layout: the regional AWS roles (`aws-euw1` or `aws-usw2`), both EU storage providers (`gcs-eu` and `r2-eu`), and the two shared fixture stores.
Cloud CI also passes `--storage-stack-id`, which additionally verifies the `stack-ctl/<stack-id>/<role>` prefixes.

## CI

In Rerun's internal CI, this suite runs in several OSS ↔ Rerun DB compatibility configurations:

| Job                         | Server                                     | SDK + tests             | Profile      | Status             |
| --------------------------- | ------------------------------------------ | ----------------------- | ------------ | ------------------ |
| `e2e-tests`                 | Current Rerun DB (Docker)                  | Current commit          | `dpf-docker` | Required           |
| `e2e-tests-oldest-hub`      | Oldest supported Rerun DB release (Docker) | Current commit          | `dpf-docker` | Advisory           |
| `e2e-tests-released-client` | Current Rerun DB (Docker)                  | Latest Rerun DB release | `dpf-docker` | Advisory           |
| `e2e-tests-cloud`           | Current Rerun DB (AWS stack)               | Current commit          | `dpf-stack`  | Nightly, on demand |

The oldest supported Rerun DB version and per-leg test deselections are pinned in a compat file next to the Rerun DB sources (internal, `compat/e2e-compat.json`).

Tests marked `@pytest.mark.local_only` are skipped in both CI profiles (they require writing local `.rrd` files).
Tests marked `@pytest.mark.cloud_only` only run against cloud stacks (`dpf-stack`).
Tests marked `@pytest.mark.hosted_only` are skipped against Rerun DB Local (`local` profile).

## Version compatibility gating

The `e2e-tests-oldest-hub` CI leg runs the *current* tests against an *old* Rerun DB, so tests exercising newer server behavior must declare their requirements:

- `@pytest.mark.requires_server_feature("some_feature")` — preferred.
  Skips unless the server advertises the feature in its `Version` RPC response (see the `features` module in `re_protos` for the canonical feature name constants).
  Old servers that predate feature advertising return an empty list and are skipped automatically.
- `@pytest.mark.min_rerun_db_version("0.16.0")` — for behavior changes without a feature flag.
  Only enforced when the target is Rerun DB (any profile except `local`), because Rerun DB Local is versioned on the rerun scheme, not the Rerun DB scheme.
  Pre-release suffixes are ignored when comparing, so an in-tree `0.16.0-alpha.1` Rerun DB satisfies `0.16.0`.

**Convention:** when a test of brand-new server behavior fails on the oldest Rerun DB leg, that red is the signal to add a one-line marker (or, for pure snapshot drift with no feature to gate on, an entry in `oldest_rerun_db_deselects` in the compat file mentioned above).
The leg is advisory, so an unmarked new test blocks nobody while it's being triaged.

## Related test suites

There are more e2e tests in [`re_redap_tests`](../../../crates/tests/re_redap_tests/README.md), written in Rust.
