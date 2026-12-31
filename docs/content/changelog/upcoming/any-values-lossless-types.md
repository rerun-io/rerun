---
title: "`AnyValues` and `DynamicArchetype` no longer change your data silently"
type: breaking
---

In Python, the first value logged to a field of `AnyValues` or `DynamicArchetype` decides its type, and later values are converted to that type.
Such a conversion now only happens if nothing is lost.
Otherwise the value is dropped with a warning, or raises an exception in [strict mode](https://ref.rerun.io/docs/python/stable/rerun/#rerun.set_strict_mode).
The same goes for `rr.send_columns`.

| Logged | Before | Now |
|---|---|---|
| `[0, 0]`, then `[0.1, -0.2]` | second value stored as `[0, 0]` | second value dropped with a warning |
| `[1, "a"]` | stored as `["1", "a"]` | dropped with a warning |
| `[True, 2]` | stored as `[1, 2]` | dropped with a warning |
| `np.float32(1)`, then `1e300` | second value stored as `inf`, with a warning about its type | second value dropped with a warning |
| `np.datetime64(1, "ns")`, then a `datetime` | both stored, with a warning | second value dropped with a warning |

Integers are still converted to floats, as long as the float can hold them exactly.
If a field can hold fractions, make sure that the first value is a float:

```python
# Before: the type is integer, so later fractions don't fit
rr.log("motor", rr.AnyValues(load=0))

# After
rr.log("motor", rr.AnyValues(load=0.0))
```

If a list mixes text and numbers, convert the numbers to text before logging it.

To find affected code, turn on strict mode in your tests with `rr.set_strict_mode(True)`.
