---
title: Working with RRD using the CLI
order: 600
description: Inspect, migrate, filter, split, compact, and merge .rrd files with the rerun rrd command
---

The `rerun rrd` command inspects and changes `.rrd` files without writing any code.
The [Chunk Processing API](chunk-processing-api.md) does the same kind of work from Python, with more control over what happens to each chunk.

See the [CLI reference](../reference/cli.md#rerun-rrd) for all options, and [RRD format](../data-model/rrd-format.md) for what is in a file.

Most commands write to standard output unless you pass `-o`, so you can chain them with pipes.

## Inspect a file

```sh
rerun rrd print my_recording.rrd    # what entities and components are in the file
rerun rrd stats my_recording.rrd    # sizes and chunk statistics
rerun rrd verify my_recording.rrd   # check that this version of Rerun can load the file
```

## Migrate an old file

Rerun can load files from version 0.23 and newer, and migrates them when it loads them.
To migrate a file on disk to the current version:

```sh
rerun rrd migrate my_recording.rrd
```

This writes the migrated file in place, and keeps the original as `my_recording.backup.rrd`.
Files from before 0.23 can't be migrated.

## Remove data

Drop entities or whole timelines:

```sh
rerun rrd filter --drop-entity /camera/image --drop-timeline log_tick my_recording.rrd -o smaller.rrd
```

`--drop-entity` matches the exact entity path only, not its children.
Pass it once per entity.

## Split a file

Split a recording into parts along a timeline, either at given times or into a number of equal parts:

```sh
rerun rrd split --timeline frame --time 1000 --time 2000 --output-dir ./parts my_recording.rrd
rerun rrd split --timeline frame --num-parts 4 --output-dir ./parts my_recording.rrd
```

Each part is a separate recording.

## Compact a file

Many small chunks make a file slow to load and query.
`rerun rrd optimize` merges them into fewer, larger chunks:

```sh
rerun rrd optimize my_recording.rrd -o my_recording_optimized.rrd
```

The output also has a footer, which the Viewer needs to load large files on demand.
See [Optimize chunk count](optimize-chunks.md) and [Open recordings larger than RAM](../visualize/performance.md#can-i-open-recordings-that-are-larger-than-ram).

## Merge files

`rerun rrd merge` writes the contents of several files into one file:

```sh
rerun rrd merge part1.rrd part2.rrd -o merged.rrd
```

Each [recording](../data-model/recordings.md) stays a separate recording in the output.
Data from files that share the same application ID and recording ID ends up in the same recording.

To combine files with different IDs into a single recording, give them a common application ID and recording ID with `rerun rrd route`:

```sh
rerun rrd route --application-id my_app --recording-id my_recording part1.rrd part2.rrd -o combined.rrd
```

`rerun rrd route` does not decode the data, so it is fast, but it doesn't migrate or check the data either.

You can also open several files together without merging them: `rerun part1.rrd part2.rrd`.
Files with the same application ID and recording ID are shown as one recording.
