---
title: Convert recursive clears in existing recordings
type: feature
---

### Convert recursive clears in existing recordings

Recursive clears are [deprecated](../reference/types/archetypes/clear.md), and `rerun rrd migrate` now rewrites each one as a flat `Clear` on its entity and on every descendant that has data, even in files it migrated before (pass `--keep-recursive-clears` to opt out).
The Viewer shows the same data afterwards, except that a later flat `Clear` on the same entity no longer [brings the descendants' data back](https://github.com/rerun-io/rerun/issues/7631), matching dataframe queries, and a recursive `Clear` on `/` no longer clears the recording properties.

See the [CLI reference](../reference/cli.md#rerun-rrd-migrate).
