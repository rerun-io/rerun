# Rerun agent skills

Skills that teach a coding agent how to use Rerun: how to model a dataset, how to ingest one, how to lay it out in the viewer, etc.
Each skill is one directory holding a `SKILL.md`, plus optional helper scripts.

Install them into your own project with:

```sh
npx skills add rerun-io/rerun
```

The Rerun Viewer's agent panel embeds this directory into the binary, so its agent gets the same skills with no install.
See <https://rerun.com/docs/agents/mcp> for the MCP server, the other way to use Rerun with an agent.

## The skills

Ingestion is ordered: decide the data model first, then the mechanism, then read the skill for your source format.

| Skill                                                           | What it covers                                                                           |
| --------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| [`rerun-data-model`](rerun-data-model/SKILL.md)                 | **Read first.** Entity vs component, property vs layer, static vs temporal               |
| [`rerun-chunk-processing`](rerun-chunk-processing/SKILL.md)     | The mechanism: `LazyChunkStream`, `Chunk`, lenses, `RrdReader`, writing optimized RRDs   |
| [`rerun-mcap`](rerun-mcap/SKILL.md)                             | `McapReader`: topics, decoders, custom protobuf                                          |
| [`rerun-parquet`](rerun-parquet/SKILL.md)                       | `ParquetReader`: column grouping, index and static columns                               |
| [`rerun-mp4`](rerun-mp4/SKILL.md)                               | `Mp4Reader`: stream vs asset mode, transcoding, PTS alignment, file inspection           |
| [`rerun-robot-model`](rerun-robot-model/SKILL.md)               | `UrdfTree`/`MjcfTree`: static model plus forward kinematics as a transform layer         |
| [`rerun-lerobot`](rerun-lerobot/SKILL.md)                       | LeRobot datasets: the built-in directory importer, per-episode splitting                 |
| [`rerun-dataset-conversion`](rerun-dataset-conversion/SKILL.md) | The workflow for a whole dataset: survey, layers, default blueprint, catalog, validation |
| [`rerun-time-aligned-layer`](rerun-time-aligned-layer/SKILL.md) | A training layer for `TimeAlignedSampling`: frame grid, keyframe interval, chunk layout  |

Standalone:

| Skill                                                     | What it covers                                                                         |
| --------------------------------------------------------- | -------------------------------------------------------------------------------------- |
| [`rerun-docs`](rerun-docs/SKILL.md)                       | Where the docs, snippets and examples live. Read before answering how Rerun works      |
| [`rerun-blueprint`](rerun-blueprint/SKILL.md)             | Designing and editing the blueprint of a recording, and verifying state and appearance |
| [`rerun-table-blueprint`](rerun-table-blueprint/SKILL.md) | Columns, row filters, cards and scatter plots of tables                                |
| [`rerun-catalog-queries`](rerun-catalog-queries/SKILL.md) | Performance patterns for querying a catalog from Python                                |
| [`rerun-update`](rerun-update/SKILL.md)                   | Checking for a newer release, updating the SDK and the Viewer, and migrating the code  |
| [`investigate-puffin`](investigate-puffin/SKILL.md)       | Finding slow scopes in a Puffin profile of the Viewer, and comparing two profiles      |

Internal, not aimed at users of the SDK:

| Skill                                               | What it covers                                                                       |
| --------------------------------------------------- | ------------------------------------------------------------------------------------ |
| [`assemble-changelog`](assemble-changelog/SKILL.md) | Turns `docs/content/changelog/upcoming/` into a release changeset and `CHANGELOG.md` |

## Writing a skill

- Only state facts you have verified.
  Leave out numbers that are specific to one recording or one machine (calibration offsets, download sizes, timings), and guesses.
- Don't assume optional tools are installed, e.g. use `grep` rather than `rg`.
- Link to the canonical page (e.g. <https://ref.rerun.io/docs/python>) instead of describing where to find it.
- If the task is deterministic, write a script (and test it) instead of a skill; a skill is for decisions that need judgement.
- For concepts, link to the docs and summarize briefly; don't restate them, and recommend rather than prescribe.
- Leave out facts that will go stale (server limits, current versions) and things any model already knows.
- Before adding a rule to a skill, put single-tool contracts in MCP tool schemas or instructions instead of duplicating them in skills.
