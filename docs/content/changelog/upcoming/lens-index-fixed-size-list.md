---
title: Index into fixed-size lists in lens selectors
type: misc
---

[Lens selectors](../convert/lenses.md#selectors) now accept `[N]` on fixed-size lists, for example `.position[0]`. An index past the fixed length emits an error.
