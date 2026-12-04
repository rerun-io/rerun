---
title: Entities
order: 300
description: Entity paths, their syntax, what the path hierarchy is used for, entity path filters, and reserved paths
---

An entity is a thing you log data about: a camera, a robot joint, a detected object.
It is identified by its _entity path_, and every [chunk](chunks.md) belongs to exactly one entity.
This page covers entity paths, what their hierarchy means, and how to select entities with a filter.

## Entity paths

The entity path is the first argument of the `log()` function:

```python
rr.log("camera/image", rr.Image(img))
rr.log("camera/image/detections", rr.Boxes2D(mins=mins, sizes=sizes))
```

An entity has no data of its own, and no type.
All of its data is in its [components](components-and-archetypes.md), and logging to the same path again adds rows to the same entity.

Over time, an entity is a set of components, each a series of batches placed along the [timelines](timelines.md) of the recording:

<picture>
  <img src="https://static.rerun.io/data-model/f64dfbf4a9aa09c9765508d49de6e35e8b76d159/full.png" alt="Diagram of a recording along a timeline: each entity is a group of component streams, and each dot on a stream is a component batch">
  <source media="(max-width: 480px)" srcset="https://static.rerun.io/data-model/f64dfbf4a9aa09c9765508d49de6e35e8b76d159/480w.png">
  <source media="(max-width: 768px)" srcset="https://static.rerun.io/data-model/f64dfbf4a9aa09c9765508d49de6e35e8b76d159/768w.png">
  <source media="(max-width: 1024px)" srcset="https://static.rerun.io/data-model/f64dfbf4a9aa09c9765508d49de6e35e8b76d159/1024w.png">
  <source media="(max-width: 1200px)" srcset="https://static.rerun.io/data-model/f64dfbf4a9aa09c9765508d49de6e35e8b76d159/1200w.png">
</picture>

An entity exists as soon as something is logged to its path.
Its parents do not need any data: nothing has to be logged to `camera` for the example above to be valid.

When writing paths in logging APIs, the leading `/` is usually omitted: `camera/image` and `/camera/image` are the same entity.

Characters other than letters, digits, `_`, `-`, and `.` must be escaped, see [Escaping special characters](#escaping-special-characters).

## The path hierarchy

Entity paths form a tree: `camera/image` is a child of `camera`, and `/` is the root.
For storage and for queries, a path is only an identity, and an entity is not affected by what is logged to its parents.

The hierarchy gets its meaning from the features that use it:

- **[Entity path filters](#entity-path-filters)** select whole subtrees with `/**`.
- **[Entity path transforms](transforms.md#entity-path-transforms).**
  A `Transform3D` logged to an entity without explicit `parent_frame` or `child_frame` relates that entity to its parent.
- **[Annotation context](../reference/types/archetypes/annotation_context.md).**
  The meaning of a [`ClassId`](../reference/types/components/class_id.md) or [`KeypointId`](../reference/types/components/keypoint_id.md) is looked up in the annotation context of the nearest ancestor.
- **The Viewer** shows entities as a tree, and a view often contains a path and all of its descendants.

## Entity path filters

An entity path filter selects entities with a list of expressions.
Rerun uses them for [view contents](../visualize/customize-views.md#entity-path-filter), `filter_contents()` on [datasets](../process/dataframe-queries.md), and the `content` argument of the [chunk processing API](../convert/chunk-processing-api.md).

Each expression is either an inclusion, which starts with an optional `+`, or an exclusion, which always starts with a `-`.

Expressions are also allowed to end with an optional `/**`.
The `/**` suffix matches the whole subtree, i.e. self and any child, recursively.
For example, `/world/**` matches both `/world` and `/world/car/driver`.
Other uses of `*` are not yet supported.

When combining multiple expressions, the rules are sorted by entity path, from least to most specific:

- If there are multiple matching rules, the most specific rule wins.
- If there are multiple rules of the same specificity, the last one wins.
- If no rules match, the path is excluded.

Consider the following example:

```diff
+ /world/**
- /world
- /world/car/**
+ /world/car/driver
```

- The last rule matching `/world/car/driver` is `+ /world/car/driver`, so it is included.
- The last rule matching `/world/car/hood` is `- /world/car/**`, so it is excluded.
- The last rule matching `/world` is `- /world`, so it is excluded.
- The last rule matching `/world/house` is `+ /world/**`, so it is included.

## Reserved paths

Paths that start with `__` are reserved for Rerun itself, and should not be used for your own data.
Rerun stores [recording properties](conventions.md#recording-properties) under `__properties`, and warnings under `__warnings`.

## Escaping special characters

An entity path can contain any character, but only letters, digits, underscore, dash, and dot (`_`, `-`, `.`) can be written as they are.
Every other character must be escaped with a backslash (`\`), including symbols (`\:`, `\$`, …) and whitespace (`\ `, `\n`, `\t`, …).
The `/` character separates the levels of the path, and the name between two separators cannot be empty.

For instance, `world/3D/My\ Image.jpg/detection` is a valid path, with an escaped space.

To insert an arbitrary Unicode code point, use `\u{262E}`.

> [!NOTE]
> Even though entity paths look like file paths, they are NOT the same.
> `..` does not mean "parent folder", and you are NOT intended to pass a file path as an entity path (especially not on Windows, which uses `\` as a path separator).
