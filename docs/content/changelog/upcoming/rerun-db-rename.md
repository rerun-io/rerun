---
title: Rerun DB env var and crate feature names
type: breaking
---

### Rerun DB env var and crate feature names

Set your Rerun DB token in `RERUN_DB_TOKEN`.
The old name `REDAP_TOKEN` still works when `RERUN_DB_TOKEN` is unset, but logs a deprecation warning.

The `oss_server` Cargo feature of the `rerun` and `rerun-cli` crates is now called `db_local`.

The client env vars `RERUN_REDAP_CONNECTION_POOL_SIZE` and `RERUN_REDAP_LOCAL_CERT_PATH` are now called `RERUN_DB_CONNECTION_POOL_SIZE` and `RERUN_DB_LOCAL_CERT_PATH`, with no fallback to the old names.
