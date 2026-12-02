---
title: Rerun Hub is now Rerun DB # NOLINT
type: breaking
---

### Rerun Hub is now Rerun DB, and the open-source server is Rerun DB Local <!-- NOLINT -->

Rerun Hub, our managed offering, is now called [Rerun DB](../catalog/rerun-db.md). <!-- NOLINT -->
The open-source Rerun DB server that you start with `rerun server` or `rr.server.Server` is now called [Rerun DB Local](../catalog/rerun-db-local.md). <!-- NOLINT -->
In the Viewer, "Connect to a server…" is now "Connect to Rerun DB…".

The Rust crate `re_server` is renamed to `re_db_local`.
Before:

```toml
re_server = "0.44"
```

After:

```toml
re_db_local = "0.45"
```
