# ruff: noqa: ANN401
"""
Log 25 short sequences of values to files, read them back, and report what was lost.

Run through `run.py`, which points `PYTHONPATH` at one patched copy of the SDK.
"""

from __future__ import annotations

import tempfile
import warnings
from pathlib import Path
from typing import Any, NamedTuple

import numpy as np
import pyarrow as pa
import rerun as rr
from rerun.chunk import RrdReader


class Step(NamedTuple):
    """One `rr.log` call. `make` takes a field name, unique per scenario because the type memory is process-wide."""

    entity: str
    make: Any
    value: Any
    fits: bool  # Can a column with the type of the first value hold this one without losing anything?


def any_values(value: Any) -> Any:
    return lambda field: rr.AnyValues(**{field: value})


def dynamic(archetype: str, value: Any) -> Any:
    return lambda field: rr.DynamicArchetype(archetype=archetype + field, components={"v": value})


def f64(*values: float) -> pa.Array:
    return pa.array(values, pa.float64())


def i64(*values: int) -> pa.Array:
    return pa.array(values, pa.int64())


def same_field(*values: Any, fits: tuple[bool, ...] | None = None) -> list[Step]:
    """Log each value in turn to the same `AnyValues` field on one entity."""
    return [Step("e", any_values(v), v, fits[i] if fits else True) for i, v in enumerate(values)]


SECOND_DOES_NOT_FIT = (True, False)

SCENARIOS: dict[str, list[Step]] = {
    "list int->float": same_field([0, 0], [0.1, -0.2], fits=SECOND_DOES_NOT_FIT),
    "scalar int->float": same_field(0, 0.42, fits=SECOND_DOES_NOT_FIT),
    "nested int->float": same_field([[1, 2]], [[0.1, 0.2]], fits=SECOND_DOES_NOT_FIT),
    "ragged int->float": same_field([[1], [2, 3]], [[0.5], [1]], fits=SECOND_DOES_NOT_FIT),
    "numpy int->float": same_field(np.array([0, 0]), np.array([0.1, 0.2]), fits=SECOND_DOES_NOT_FIT),
    "float->int->float": same_field(0.5, 1, 0.7),
    "list float->int": same_field([0.5], [1], [0.7]),
    "bool->float": same_field(True, 0.5, fits=SECOND_DOES_NOT_FIT),
    "list bool->float": same_field([True], [0.5], fits=SECOND_DOES_NOT_FIT),
    "int->bool": same_field(1, True, fits=SECOND_DOES_NOT_FIT),
    "int->text": same_field(1, "n/a", fits=SECOND_DOES_NOT_FIT),
    "text->int": same_field("a", 3, fits=SECOND_DOES_NOT_FIT),
    "mixed list [1, 'a']": same_field([1, "a"], fits=(False,)),
    "text lengths": same_field("ab", "abcdef"),
    "u8->300": same_field(np.uint8(1), 300, fits=SECOND_DOES_NOT_FIT),
    "None->float": same_field(None, 0.5),
    "Arrow int->Arrow float": same_field(i64(0), f64(0.42), fits=SECOND_DOES_NOT_FIT),
    "Arrow float->plain int": same_field(f64(0.42), 0),
    "Arrow float->Arrow int32": same_field(f64(0.42), pa.array([1], pa.int32())),
    # Plain `AnyValues` share one type per field name BY DESIGN, so losing the second value here is intended.
    "AnyValues, 2 entities": [Step("a", any_values(20), 20, True), Step("b", any_values(0.42), 0.42, True)],
    "AnyValues Arrow, 2 entities": [
        Step("a", any_values(i64(20)), 20, True),
        Step("b", any_values(f64(0.42)), 0.42, True),
    ],
    "Dynamic, 2 archetypes": [Step("a", dynamic("T", 20), 20, True), Step("a", dynamic("F", 0.42), 0.42, True)],
    "Dynamic, 1 archetype, 2 entities": [
        Step("a", dynamic("T", 20), 20, True),
        Step("b", dynamic("T", 0.42), 0.42, True),
    ],
    "Dynamic Arrow, 2 entities": [
        Step("a", dynamic("T", i64(20)), 20, True),
        Step("b", dynamic("T", f64(0.42)), 0.42, True),
    ],
    "Dynamic list int->float": [
        Step("e", dynamic("T", [0, 0]), [0, 0], True),
        Step("e", dynamic("T", [0.1, -0.2]), [0.1, -0.2], False),
    ],
}


def as_list(value: Any) -> list[Any]:
    if isinstance(value, pa.Array):
        return list(value.to_pylist())
    if isinstance(value, np.ndarray):
        return list(value.tolist())
    if isinstance(value, np.generic):
        return [value.item()]
    return value if isinstance(value, list) else [value]


def equal(got: Any, want: Any) -> bool:
    """Compare values, treating `1` and `1.0` as equal, but not `1` and `True`."""
    if isinstance(got, list) and isinstance(want, list):
        return len(got) == len(want) and all(equal(g, w) for g, w in zip(got, want, strict=True))
    if type(got) in (int, float) and type(want) in (int, float):
        return bool(got == want)
    return type(got) is type(want) and bool(got == want)


def main() -> None:
    rr.set_strict_mode(False)
    totals = {"silently wrong": 0, "valid data dropped": 0, "false warning": 0, "mixed column": 0}

    with tempfile.TemporaryDirectory() as tmp:
        for index, (name, steps) in enumerate(SCENARIOS.items()):
            field = f"f{index}"
            path = Path(tmp) / f"{index}.rrd"
            recording = rr.RecordingStream("rerun_example_any_values_spike", recording_id=f"r{index}")
            recording.save(path)

            warned: list[bool] = []
            for i, step in enumerate(steps):
                with warnings.catch_warnings(record=True) as caught:
                    warnings.simplefilter("always")
                    recording.set_time("i", sequence=i)
                    recording.log(step.entity, step.make(field))
                warned.append(len(caught) > 0)
            recording.disconnect()

            stored: dict[int, Any] = {}
            types: dict[tuple[str, str], set[str]] = {}
            for chunk in RrdReader(path).stream():
                batch = chunk.to_record_batch()
                if chunk.is_static or "i" not in batch.schema.names:
                    continue
                for column in batch.schema.names:
                    if column.endswith((field, ":v")):
                        stored.update(zip(batch["i"].to_pylist(), batch[column].to_pylist(), strict=True))
                        types.setdefault((chunk.entity_path, column), set()).add(str(batch.schema.field(column).type))

            problems: list[str] = []
            for i, step in enumerate(steps):
                if step.value is None:
                    continue
                want, got = as_list(step.value), stored.get(i)
                if equal(got, want):
                    if warned[i]:
                        problems.append("false warning")
                        totals["false warning"] += 1
                elif not warned[i]:
                    problems.append(f"SILENTLY WRONG: {want} read back as {got}")
                    totals["silently wrong"] += 1
                elif step.fits:
                    problems.append("valid data dropped")
                    totals["valid data dropped"] += 1
                else:
                    problems.append("reported")  # Correct: it doesn't fit, and the user was told
            if any(len(seen) > 1 for seen in types.values()):
                problems.append("MIXED COLUMN")
                totals["mixed column"] += 1
            print(f"  {name:34}{'; '.join(problems) or 'ok'}")

    print("TOTAL", totals)


if __name__ == "__main__":
    main()
