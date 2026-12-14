---
title: "`python -m rerun_cli` returns the CLI's exit code"
type: misc
---

`python -m rerun_cli` exited 0 even when the CLI failed, so a script could not tell a failed `rrd verify` or `rrd merge` from a successful one.
It now exits with the CLI's own exit code, like the `rerun` binary and `python -m rerun` already do.
