---
title: "`Entry.updated_at` is now a method that refreshes from the catalog"
type: breaking
---

### `Entry.updated_at` is now a method that refreshes from the catalog

`Entry.updated_at` used to be a property that returned a cached timestamp, which could be stale after the entry changed.
It is now a method that fetches the latest entry details from the catalog.

```python
# Before
updated = dataset.updated_at

# After
updated = dataset.updated_at()
```
