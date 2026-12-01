---
title: Component mappings have a list of sources
type: breaking
---

### Component mappings have a list of sources

A [component mapping](../viewer/view-concepts/component-mappings.md) now has a `target` and a list of `sources`.
In Python, the `source_kind`, `source_component` and `selector` attributes moved to `sources[0]` as `kind`, `source` and `selector`.
The constructor is unchanged.
In Rust, use the `VisualizerComponentMapping` constructors instead of the struct fields.
