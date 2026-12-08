---
title: Query semantics
order: 600
description: How latest-at and range queries resolve the state of an entity, how static data combines with temporal data, and why partial updates work
---

A recording is a set of [chunks](chunks.md), and a query is what turns it into the state of an entity at a given time.
This page covers the two kinds of query, how they treat static data, and what follows for logging.

The Viewer runs these queries to draw each view, and the [dataframe API](../process/dataframe-queries.md) builds on the same semantics when you query from code.

## Latest-at queries

A latest-at query takes a [timeline](timelines.md) and a time, and returns, for each [component](components-and-archetypes.md) of an entity, the last value logged at or before that time.

<img class="diagram" src="https://static.rerun.io/46a8f60ebe2281b3c2992f69f21cc737c751ef19_diagram-latest-at.svg" alt="A latest-at query at time 46 returns, for each component stream, the last batch logged at or before 46">

- **Each component is resolved on its own.**
  The result can combine a position logged at one time with a color logged much earlier.
- **A value holds until the next one.**
  There is no interpolation and no expiry: a component keeps its last value until a new one is logged, or until it is [cleared](conventions.md#clear).
- **Nothing is returned before the first value.**
- **Ties go to the row logged last.**
  When several rows hold the same component at the same time, the one with the highest [row ID](chunks.md#rows-and-row-ids) is used.

This is how the Viewer draws the current state of an object that was updated piece by piece.

## Range queries

A range query takes a timeline and a time range, and returns every value of a component logged within that range.

<img class="diagram" src="https://static.rerun.io/ca37d9f95743ab2898a60b0a43ac4cfb0da741b0_diagram-range-query.svg" alt="A range query from 43 to 45 returns every batch of each component stream logged in that range">

Range queries drive every visualization that shows data from more than one time at once: time series plots, or the point clouds of the last ten frames shown together.
The range is configurable per view and per entity, see [Visible time ranges](../visualize/customize-views.md#visible-time-ranges).

## Static data

Static data is valid on every timeline, at every time.

- **Static data takes precedence over temporal data.**
  When a component of an entity has static data, queries return the static value at every time, whatever temporal data was logged for that component.
  The temporal data stays in the recording, but no query returns it.
  Static data is therefore not a default that temporal data can override.
- **The last static value wins.**
  When a component is logged as static several times, queries return the one logged last, see [Logging static data again](timelines.md#logging-static-data-again).

Static and temporal data only interact per component: an entity can have a static mesh and a transform that changes over time.

Transforms between named frames are the one exception to this rule, see [Named transform frames](transforms.md#named-transform-frames).

## Partial updates

Because each component is resolved on its own, every log call is a partial update: the components you do not log keep their latest value.
See [Send partial updates over time](../log/updates-and-clears.md#send-partial-updates-over-time) for the logging APIs and examples.
