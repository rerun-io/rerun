---
title: Migrate from recursive clears
type: breaking
---

### Migrate from recursive clears

Recursive clears were deprecated in 0.45, and this release adds the tool that converts existing recordings.
This release changes two things:

- `rerun rrd migrate` rewrites recursive clears by default.
- Anything that loads a recording holding a recursive `Clear` logs a warning, once per process: the Viewer, dataframe queries, and `rerun rrd` commands such as `split` and `compare`.

Two things will change in future releases:

- The SDKs stop offering recursive clears: `rr.Clear(recursive=True)`, `rr.Clear.recursive()`, `Clear::recursive()` and `Clear::RECURSIVE` are removed, and logging a recursive `Clear` is an error.
- After that, the Viewer and dataframe queries treat a recursive `Clear` as a flat one.
  From then on, a recording that still holds recursive clears shows the data of the descendants again.

To prepare, change the code that logs recursive clears, and convert the recordings you want to keep.

#### Code that logs a recursive clear

Log a flat [`Clear`](../reference/types/archetypes/clear.md) on every entity that you logged data to.
No API does this in one call, because the SDK does not know which entities exist below a path.

```python
# before
rr.log("tracked", rr.Clear(recursive=True))

# after
for path in ["tracked", "tracked/box", "tracked/center"]:
    rr.log(path, rr.Clear())
```

In Rust the flat clear is `rerun::Clear::flat()`, and in C++ it is `rerun::Clear::FLAT`.

Not every way to log a recursive clear warns.
Python `rr.Clear.from_fields(is_recursive=True)` and `rr.Clear.columns(is_recursive=…)`, Rust `Clear::new(true)`, C++ `Clear(true)`, and `with_is_recursive(true)` in Rust and C++ log one without a warning, so search your code for these too.

If the set of entities changes over time, keep track of the paths you logged to, and clear the ones that are gone.
The [face tracking example](https://github.com/rerun-io/rerun/tree/main/examples/python/face_tracking) does this for the faces it detects.

#### Recordings in `.rrd` files

`rerun rrd migrate` now rewrites recursive clears as flat ones:

```sh
rerun rrd migrate recording.rrd
```

This keeps the old file as `recording.backup.rrd`.
Each recursive `Clear` becomes a flat `Clear` on its entity, plus a flat `Clear` at the same time on every descendant that has data in that file.
Files that an earlier version already migrated are rewritten too.
If `recording.backup.rrd` already exists, the file is rewritten in place and no new backup is made, so copy it first if you want to keep its recursive clears.
Pass `--keep-recursive-clears` to leave them as they are.

The command takes any number of files, and reads each one as a stream.
Its memory use grows with the number of entities and clears, not with the size of the data.

The Viewer shows the same data before and after, with two exceptions:

- A recursive `Clear` followed by a later flat `Clear` on the same entity used to [stop applying to the descendants](https://github.com/rerun-io/rerun/issues/7631).
  After the rewrite it keeps applying, and `rerun rrd migrate` prints a warning for each file where this happens.
- A recursive `Clear` on `/` no longer clears the recording properties.

See the [CLI reference](../reference/cli.md#rerun-rrd-migrate).

#### Recordings registered to a dataset

You don't need the original `.rrd` files for these.
Instead, add a [layer](../manage/layers.md) to each segment that holds the flat clears that `rerun rrd migrate` would add.
The recursive clears stay where they are, and nothing else is uploaded again.
Because they stay, a process that queries these segments still logs the warning.

snippet: migration/recursive_clears_layer[flat_clears_layer]

The script only downloads the chunks that hold a `Clear`.
Each added `Clear` keeps the row ID and index values of the recursive `Clear` it comes from, so data logged at the same time as the recursive `Clear` is cleared or kept exactly as before.
It looks at the entities of every layer of the segment, so it also clears descendants whose data is in another layer than the recursive `Clear`.
Running it again replaces the `flat_clears` layer.
If you add a layer with new entities later, run the script again.

The same two exceptions as for `rerun rrd migrate` apply.

If you have the `.rrd` files, you can instead convert them as above and register them again in place of the old ones:

```python
dataset.register(uri, on_duplicate=rr.catalog.OnDuplicateSegmentLayer.REPLACE)
```

Pass `layer_name` as well if the recording was not registered to the default layer.
This uploads the whole recording again, and the rewrite only looks at one file.
If a segment has several layers, a recursive `Clear` in one layer is not expanded to the descendants whose data is in another layer.
Once the converted file is registered, those descendants show their data again, unless you log a flat `Clear` on each of them.

Dataset queries do not apply recursive clears reliably today.
A recursive `Clear` on an ancestor only applies when that ancestor is part of the queried contents, and `fill_latest_at=True` can carry a value past it.
Converted recordings, and segments with the `flat_clears` layer, do not have these problems.
