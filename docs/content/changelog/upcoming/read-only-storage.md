---
title: Read-only storage for Rerun DB Local
type: feature
---

### Read-only storage for Rerun DB Local

Use `--read-only-storage ALIAS=PATH`, or `rr.server.Server(read_only_storage={…})`, for existing directories the server reads from but never writes to.
Storage directories must be distinct and cannot contain one another, including the default directory.
See the [CLI manual](../reference/cli.md#rerun-server) for the full list of `rerun server` arguments.
