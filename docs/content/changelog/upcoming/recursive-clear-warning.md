---
title: Warning for recordings with recursive clears
type: misc
---

Anything that loads a recording holding a recursive `Clear` logs a warning, once per process: the Viewer, dataframe queries, and `rerun rrd` commands such as `split` and `compare`.
Segments that got a `flat_clears` layer still hold their recursive clears, so a process that queries them still logs the warning.
See [`rerun rrd migrate` rewrites recursive clears](changeset-0-47.md#rerun-rrd-migrate-rewrites-recursive-clears) for how to convert recordings.
