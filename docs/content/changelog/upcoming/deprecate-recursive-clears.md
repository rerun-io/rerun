---
title: Recursive clears are deprecated
hidden: true
type: breaking
---

### Recursive clears are deprecated

A recursive [`Clear`](../reference/types/archetypes/clear.md) also clears every entity below the one it is logged to.
Recursive clears still work, but they are deprecated and will be removed in a future release.
`rr.Clear(recursive=True)` and `rr.Clear.recursive()` now emit a `DeprecationWarning` in Python, and `Clear::recursive()` in Rust and `Clear::RECURSIVE` in C++ warn at compile time.

Log a flat clear on each entity instead:

```python
# before
rr.log("tracked", rr.Clear(recursive=True))

# after
for path in ["tracked", "tracked/box", "tracked/center"]:
    rr.log(path, rr.Clear())
```

In Python, `recursive` now defaults to `False`, so `rr.Clear()` is a flat clear.
