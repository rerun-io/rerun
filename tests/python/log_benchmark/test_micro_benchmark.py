"""Per-call overhead micro-benchmarks for the rr.log() pipeline.

See README.md for usage.
"""

from __future__ import annotations

from typing import Any

import numpy as np
import pyarrow as pa
import pytest

import rerun as rr
import rerun_bindings as bindings
from rerun._log import _log_components

ARCHETYPE_CASES = [
    pytest.param(lambda: rr.Scalars(42.0), id="Scalars"),
    pytest.param(
        lambda: rr.Points3D([[1, 2, 3]], colors=[0xFF0000FF], radii=[0.1]),
        id="Points3D",
    ),
    pytest.param(
        lambda: rr.Transform3D(translation=[1, 2, 3], mat3x3=np.eye(3, dtype=np.float32)),
        id="Transform3D",
    ),
    pytest.param(
        lambda: rr.Boxes3D(half_sizes=[[1, 2, 3]], colors=[0xFF0000FF]),
        id="Boxes3D",
    ),
]

# Every case needs its own component name, because the type of a component is remembered for the whole process.
DYNAMIC_CASES = [
    pytest.param("float", 0.5, id="float"),
    pytest.param("str", "abc", id="str"),
    pytest.param("list_3", [0.1, 0.2, 0.3], id="list_3"),
    pytest.param("list_1000", [0.1] * 1000, id="list_1000"),
    pytest.param("nested_list", [[0.1, 0.2], [0.3]], id="nested_list"),
    pytest.param("structs", [{"a": 0.5, "b": 1}], id="structs"),
    pytest.param("numpy_1000", np.ones(1000), id="numpy_1000"),
    pytest.param("arrow", pa.array([0.5]), id="arrow"),
]

DYNAMIC_COLUMN_CASES = [
    pytest.param("column_list_1000", [0.1] * 1000, id="list_1000"),
    pytest.param("column_nested_list_1000", [[0.1, 0.2]] * 1000, id="nested_list_1000"),
    pytest.param("column_numpy_1000", np.ones(1000), id="numpy_1000"),
]


def _init() -> None:
    """Common setup: init rerun + memory recording."""
    rr.init("rerun_example_micro_benchmark", spawn=False)
    rr.memory_recording()


@pytest.mark.parametrize("make_archetype", ARCHETYPE_CASES)
def test_bench_micro_construct(benchmark: Any, make_archetype: Any) -> None:
    _init()
    benchmark(make_archetype)


@pytest.mark.parametrize("make_archetype", ARCHETYPE_CASES)
def test_bench_micro_as_component_batches(benchmark: Any, make_archetype: Any) -> None:
    _init()
    archetype = make_archetype()
    benchmark(archetype.as_component_batches)


@pytest.mark.parametrize("make_archetype", ARCHETYPE_CASES)
def test_bench_micro_log_components(benchmark: Any, make_archetype: Any) -> None:
    _init()
    batches = make_archetype().as_component_batches()
    benchmark(_log_components, "test_entity", batches)


@pytest.mark.parametrize("make_archetype", ARCHETYPE_CASES)
def test_bench_micro_log_arrow_msg(benchmark: Any, make_archetype: Any) -> None:
    _init()
    batches = make_archetype().as_component_batches()
    instanced = {b.component_descriptor(): b.as_arrow_array() for b in batches if b.as_arrow_array() is not None}
    benchmark(bindings.log_arrow_msg, "test_entity", components=instanced, static_=False, recording=None)


@pytest.mark.parametrize("make_archetype", ARCHETYPE_CASES)
def test_bench_micro_log(benchmark: Any, make_archetype: Any) -> None:
    _init()
    archetype = make_archetype()
    benchmark(rr.log, "test_entity", archetype)


def test_bench_micro_set_time(benchmark: Any) -> None:
    _init()
    benchmark(rr.set_time, "frame", sequence=42)


# `AnyValues` and `DynamicArchetype` convert their data when constructed, so these include the construction.


@pytest.mark.parametrize("name, value", DYNAMIC_CASES)
def test_bench_micro_log_any_values(benchmark: Any, name: str, value: Any) -> None:
    _init()
    benchmark(lambda: rr.log("test_entity", rr.AnyValues(**{name: value})))


@pytest.mark.parametrize("name, value", DYNAMIC_CASES)
def test_bench_micro_log_dynamic_archetype(benchmark: Any, name: str, value: Any) -> None:
    _init()
    benchmark(lambda: rr.log("test_entity", rr.DynamicArchetype("Benchmark", components={name: value})))


@pytest.mark.parametrize("name, value", DYNAMIC_COLUMN_CASES)
def test_bench_micro_send_columns_any_values(benchmark: Any, name: str, value: Any) -> None:
    _init()
    indexes = [rr.TimeColumn("frame", sequence=range(len(value)))]
    benchmark(lambda: rr.send_columns("test_entity", indexes=indexes, columns=rr.AnyValues.columns(**{name: value})))
