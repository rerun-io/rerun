# Type handling in `AnyValues` and `DynamicArchetype`: spike and plan

Status on 2026-12-30: the spike is finished, and nothing in `rerun_sdk` has changed yet.
This folder is working material for one branch.
Delete it before opening a PR.

## Start here

1. Read this file, then `patches/B_one_rule.patch`.
2. Land approach B with tests.
3. Land approach F as a separate, later PR, once its open questions are settled.

## The problem

Rerun chunks need an explicit Arrow type, and data arrives as a stream.
We can't look at all of it before choosing a type, so the first value logged decides, and later values are converted to that type.
That design is fine.
The conversion is what goes wrong:

```python
rr.log("e", rr.AnyValues(x=[0, 0]))
rr.log("e", rr.AnyValues(x=[0.1, -0.2]))  # Stored as [0, 0]
```

There is no warning, and strict mode doesn't raise, because there is no warning to promote.
PyArrow does this itself: `pa.array([0.1, -0.2], type=pa.int64())` returns `[0, 0]`.
The same data as a NumPy array is correctly rejected.
`send_columns` has the same problem.

`_parse_arrow_array` tries four parsers in turn, and each one treats mismatches differently.
That is why the behavior is hard to predict, and why we'd rather replace the chain than patch the list case.

This was found by testing made-up values, not from a user report.

## Decisions already made

- **`AnyValues` sharing one type per field name, across entities, is by design.**
  It is not a bug.
  `DynamicArchetype` exists for when same-named fields need separating (split out in #11045).
- **The two classes share `AnyBatchValue` on purpose**, so any change here affects both.
- **Strict mode is the answer for people who want errors.**
  Don't raise by default: a logging mistake shouldn't stop a robot.
- **No new dependency.**
  PyArrow's `cast(safe=True)` already rejects lost fractions, overflow, and ints too large for a float.
- **No new adapter for Arrow data.**
  `AnyValues(cost=pa.array([cost], pa.float64()))` already sets the type explicitly, and the docs should say so.
  The name is a little odd for typed data, so prefer `DynamicArchetype` in those examples.
- **Explicit Arrow data should be validated too**, since people make mistakes even when being explicit.
  Today it skips every check.

## What we tried

Each approach is a patch in `patches/` that applies to `main` at `36243c8ebf`.
They were scored on 25 sequences of values (`score.py`), logged to a file and read back, plus the 34 existing tests in `test_any_values.py`, `test_archetype_builder.py`, and `test_chunk_from_property.py`.

| Approach | Lines | Silently wrong | Valid data dropped | False warnings | Mixed columns | Existing tests |
|---|---|---|---|---|---|---|
| Today | | 5 | 2 | 2 | 3 | 34/34 |
| A. Lists of numbers go through NumPy | +10 −0 | 4 | 2 | 2 | 3 | 34/34 |
| **B. One conversion rule, same keys** | +76 −174 | 0 | 2 | 0 | 3 | 34/34 |
| C. B, and Arrow input is checked by name | +76 −174 | 0 | 4 | 0 | 0 | 34/34 |
| D. Types tracked per entity for both classes | +119 −176 | 0 | 0 | 0 | 0 | 28/34 |
| E. Per entity for `DynamicArchetype` only | +119 −176 | 0 | 2 | 0 | 0 | 34/34 |
| **F. E, and Arrow in `AnyValues` is checked per entity** | +121 −178 | 0 | 1 | 0 | 0 | 34/34 |

- **Silently wrong:** the stored value differs from the logged one, with no warning.
- **Valid data dropped:** the value would have been fine in its own entity's column.
- **Mixed columns:** one column ends up with two Arrow types, which makes a catalog query panic.

Why not the others:

- **A** still loses fractions in nested and ragged lists, and makes `[True]` followed by `[0.5]` silently wrong, which today is reported.
- **C** breaks working code: Arrow arrays with different types on different entities are fine today.
- **D** goes against the `AnyValues` design, and moves its warnings from construction to `rr.log`, which is why six tests fail.
- **E** has C's problem for Arrow in `AnyValues`. F fixes that.

F's one remaining "dropped" is plain `AnyValues` sharing a name across entities, which is intended.

### Speed

Microseconds per `rr.log` call on an Apple laptop.
Differences of a few microseconds are noise.

| | Float, no pandas | Float, with pandas | List of 1,000 floats | NumPy, 1,000 | Arrow |
|---|---|---|---|---|---|
| Today | 79 | 19 | 23 | 18 | 11 |
| B | 15 | 13 | 42 | 20 | 11 |
| F | 17 | 15 | 43 | 19 | 14 |

The last three columns are without pandas; with pandas they are about the same.
Long Python lists take about twice as long, because they go through NumPy to find their type.
Single numbers get faster because we pass PyArrow the type instead of asking it to infer one.

## PR 1: approach B

One rule replaces the parser chain: find the value's natural Arrow type, then convert to the remembered type only if nothing is lost.
Only `any_batch_value.py` changes.

Allowed conversions are int to int, int to float, float to float, and text to text, including inside lists.
Everything else is reported.

1. Apply `patches/B_one_rule.patch` and review it as prototype code, not finished code.
2. Turn the scenarios in `score.py` into parametrized tests in `test_any_values.py`, for both classes.
   Cover `rr.log`, `send_columns`, and strict mode.
   The scenarios only use `rr.log`.
3. Add tests for inputs the scenarios miss: sets, tuples, empty lists, 2D arrays, NumPy strings, objects with `__dlpack__`, and ints above 2^53 going into a float column.
4. Update the docstrings of `AnyValues`, `AnyBatchValue`, and `DynamicArchetype`:
   - replace the "what is happening internally" snippets, which will no longer be true
   - list the allowed conversions
   - show an Arrow array as the way to set a type up front
   - mention strict mode for tests

Behavior changes to call out in the PR:

- `[1, "a"]` is now reported. Today it is stored as text.
- Bools no longer turn into numbers, or the reverse.
- An int logged after a float no longer causes a false "type changed" warning.
- float64 into a float32 column still rounds without a warning, because PyArrow's safe cast allows it.

## PR 2: approach F

The type is also checked when the data is logged, which is when the entity path and recording are known.
This adds Arrow validation, and lets `DynamicArchetype` use different types on different entities.
It touches `_log.py` and `_send_columns.py`, so it needs more review than B.

Settle these first:

- **Memory:** when do we forget the types of a finished recording? The prototype keeps them forever.
- **Path spelling:** the prototype treats `a/b` and `/a/b` as different entities, so an int logged to one and a float to the other still give a mixed column. Normalize the path before using it as a key.
- **`Chunk.from_property`** and `_properties.py` call `as_arrow_array()` directly, so they skip the new check.
- **Threads:** the check now happens on every log call. We haven't tested logging from several threads.
- **Other SDKs:** Rust and C++ would still accept mixed types. Should this check live in Rust instead?
- **Empty rows:** when every value is dropped, `re_chunk` also warns about "Dropping chunk without components". Today's code and B do this too.

## Separate issue: the query panic

Querying a column that contains two Arrow types panics in Rust instead of returning an error:

```
Arrays with inconsistent types passed to MutableArrayData
  left: List(Field { data_type: Int64, nullable: true })
 right: List(Field { data_type: Float64, nullable: true })
```

`mixed_types_panic.py` reproduces it on 0.47.0.
It needs its own fix even after F, because existing files can already contain mixed columns.

## Running it

No Rerun build is needed.
From the repo root:

```sh
# Correctness, all approaches (a few seconds)
uv run --isolated --no-project --with 'rerun-sdk==0.47.0' --with pytest python rerun_py/any_values_spike/run.py

# Speed, today against B and F
uv run --isolated --no-project --with 'rerun-sdk==0.47.0' --with pytest python rerun_py/any_values_spike/run.py --bench B F

# The query panic
uv run --isolated --no-project --with 'rerun-sdk[catalog]==0.47.0' python rerun_py/any_values_spike/mixed_types_panic.py
```

`--isolated` matters: without it, `uv` uses the repo's `.venv`, which imports this source tree and fails if it hasn't been built.

The patches run against the released 0.47.0.
Its versions of the three patched files match `main` at `36243c8ebf`, apart from documentation URLs.
The full Python test suite and type checks have not been run on any approach.
Use `pixi run py-test` and `pixi run py-lint-rerun` for that.
