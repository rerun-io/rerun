---
title: Overview
order: 200
description: The layers of the Rerun data model, from Arrow chunks to entities, timelines, components, query semantics, and conventions such as transforms
---

This section describes how Rerun represents data, from the Arrow tables it is stored in up to conventions such as transforms.
The same model holds live logs, converted files, and the recordings in a catalog.
The model is inspired by the [entity component system](https://en.wikipedia.org/wiki/Entity_component_system) pattern: an entity is only an identity, and all data lives in the components attached to it.

The pages build on each other in order.
For basic logging concepts, start at [Entities](entities.md).
To start logging right away, follow the [logging tutorial](../log/tutorial.md) instead, which links back here where it matters.

## The layers

Physical representation:

- **[Chunks](chunks.md).**
  Data is stored in chunks, each an [Apache Arrow](https://arrow.apache.org/) record batch with Rerun metadata.
  Everything Rerun logs, stores, and queries is made of chunks.
- **[Recordings](recordings.md).**
  A recording is a set of chunks that share an application ID and a recording ID.
  It has no schema of its own: its columns are those of the chunks it holds.

Logical model:

- **[Entities](entities.md).**
  Every chunk belongs to one entity, identified by its entity path.
- **[Timelines](timelines.md).**
  Every row sits on zero, one, or several timelines.
- **[Components and archetypes](components-and-archetypes.md).**
  Every other column is a component, and archetypes group components that belong together.
- **[Query semantics](query-semantics.md).**
  Latest-at and range queries turn a set of chunks into the state of an entity at a given time.

Conventions:

- **[Built-in conventions](conventions.md).**
  The list of all conventions, and the details of `Clear`, recording properties, and video streams.
- **[Transforms and coordinate frames](transforms.md).**
  The convention that governs how entities are placed in space relative to each other.

File format:

- **[RRD format](rrd-format.md).**
  How recordings are serialized to `.rrd` files.

## Coming from another ecosystem

[Comparison with ROS](ros-comparison.md) and [Comparison with LeRobot](lerobot-comparison.md) map the concepts of those ecosystems onto the ones in this section.
