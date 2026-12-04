---
title: Persistent local storage for the OSS catalog
hidden: true
type: feature
---

### Persistent local storage for the OSS catalog

Rerun DB Local now keeps uploaded and staged files on disk across restarts.
By default, it stores files in:

- Linux: `$XDG_DATA_HOME/rerun/default_storage` (normally `~/.local/share/rerun/default_storage`)
- macOS: `~/Library/Application Support/rerun/default_storage`
- Windows: `%APPDATA%\rerun\data\default_storage`

Use `--default-storage PATH` to override this directory.
Use `--storage ALIAS=PATH` to configure named directories and select a destination when staging files.
Use `--read-only-storage ALIAS=PATH`, or `rr.server.Server(read_only_storage={…})`, for existing directories the server reads from but never writes to.
Storage directories must be distinct and cannot contain one another, including the default directory.
For throwaway sessions, use `rerun server --temporary` or `rr.server.Server(temporary=True)`.
Temporary servers use a private temporary directory removed on shutdown and reject configured storage locations.
The catalog itself remains in memory.
See the [CLI manual](../reference/cli.md#rerun-server) for the full list of `rerun server` arguments.
