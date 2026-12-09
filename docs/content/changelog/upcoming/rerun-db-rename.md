---
title: Rerun DB token and crate feature names
type: breaking
---

### Rerun DB token and crate feature names

Set your Rerun DB token in `RERUN_DB_TOKEN`.
The old name `REDAP_TOKEN` still works when `RERUN_DB_TOKEN` is unset.

The `oss_server` Cargo feature of the `rerun` and `rerun-cli` crates is now called `db_local`.
