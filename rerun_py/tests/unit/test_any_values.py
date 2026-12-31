from __future__ import annotations

import warnings
from typing import TYPE_CHECKING, Any, NamedTuple

import numpy as np
import pyarrow as pa
import pytest
import rerun as rr
from rerun.chunk import RrdReader
from rerun.error_utils import RerunWarning

if TYPE_CHECKING:
    from pathlib import Path


def test_any_value() -> None:
    values = rr.AnyValues(foo=[1.0, 2.0, 3.0], bar="hello")

    batches = list(values.as_component_batches())

    foo_batch = batches[0]
    bar_batch = batches[1]

    assert foo_batch.component_descriptor() == rr.ComponentDescriptor("foo")
    assert bar_batch.component_descriptor() == rr.ComponentDescriptor("bar")
    assert len(foo_batch.as_arrow_array()) == 3
    assert len(bar_batch.as_arrow_array()) == 1
    assert np.all(foo_batch.as_arrow_array().to_numpy() == np.array([1.0, 2.0, 3.0]))


def test_any_value_encodings() -> None:
    values = rr.AnyValues(my_points=rr.encodings.Vec2DBatch([(0, 1), (2, 3), (4, 5)]))

    batches = list(values.as_component_batches())

    foo_batch = batches[0]

    assert foo_batch.component_descriptor() == rr.ComponentDescriptor("my_points")
    assert len(foo_batch.as_arrow_array()) == 3


def test_bad_any_value() -> None:
    class Foo:
        pass

    rr.set_strict_mode(False)
    with pytest.warns(RerunWarning) as warnings:
        values = rr.AnyValues(bad_data=[Foo()])

        batches = list(values.as_component_batches())

        assert len(batches) == 0
        assert len(warnings) == 2  # 1 for bad data, 1 for empty batches
        assert "Converting data for 'bad_data':" in str(warnings[0].message)

    with pytest.warns(RerunWarning) as warnings:
        values = rr.AnyValues(good_data=1)

        batches = list(values.as_component_batches())

        assert len(batches) == 1
        assert len(warnings) == 0

        # Now using a different type fails
        values = rr.AnyValues(good_data="foo")

        batches = list(values.as_component_batches())

        assert len(batches) == 0
        assert len(warnings) == 2  # 1 for bad data, 1 for empty batches

        assert "Converting data for 'good_data':" in str(warnings[0].message)

    with pytest.warns(RerunWarning, match="Inconsistent with previous type provided."):
        rr.AnyValues(value=1)
        rr.AnyValues(value="1")


def test_positional_component_is_rejected() -> None:
    """Components must be passed by keyword, so that none can land in `drop_untyped_nones`."""
    with pytest.raises(TypeError):
        rr.AnyValues("some_name")  # type: ignore[arg-type, misc]  # ty: ignore[too-many-positional-arguments]
    with pytest.raises(TypeError):
        rr.AnyValues.columns("some_name")  # type: ignore[arg-type, misc]  # ty: ignore[too-many-positional-arguments]
    with pytest.raises(TypeError):
        rr.DynamicArchetype("my_archetype", {"value": 1})  # type: ignore[arg-type, misc]  # ty: ignore[too-many-positional-arguments]
    with pytest.raises(TypeError):
        rr.DynamicArchetype.columns("my_archetype", {"value": [1]})  # type: ignore[arg-type, misc]  # ty: ignore[too-many-positional-arguments]


def test_non_bool_drop_untyped_nones_warns() -> None:
    """`drop_untyped_nones` is the flag, so a component cannot have that name."""
    rr.set_strict_mode(False)
    message = "drop_untyped_nones must be a bool or None, got str"

    with pytest.warns(RerunWarning, match=message):
        rr.AnyValues(drop_untyped_nones="some_name")  # type: ignore[arg-type]
    with pytest.warns(RerunWarning, match=message):
        rr.AnyValues.columns(drop_untyped_nones="some_name")  # type: ignore[arg-type]
    with pytest.warns(RerunWarning, match=message):
        rr.DynamicArchetype.columns("my_archetype", drop_untyped_nones="some_name")  # type: ignore[arg-type]


def test_none_any_value() -> None:
    rr.set_strict_mode(False)
    with pytest.warns(RerunWarning) as warnings:
        running_warning_count = 0

        # Log as None -- ignored with no warnings
        values = rr.AnyValues(none_data=None)
        assert len(warnings) == 0

        # Generate warning when we try to get empty batches
        batches = list(values.as_component_batches())
        running_warning_count += 1
        assert len(batches) == 0
        assert len(warnings) == running_warning_count

        # Log as None -- ignored with warning
        values = rr.AnyValues(none_data=None, drop_untyped_nones=False)
        running_warning_count += 1
        batches = list(values.as_component_batches())
        running_warning_count += 1

        assert len(batches) == 0
        assert len(warnings) == running_warning_count

        assert (
            "Converting data for 'none_data': ValueError(Cannot convert None to arrow array without an explicit type)"
            in str(warnings[running_warning_count - 2].message)
        )

        # Log as not None
        values = rr.AnyValues(none_data=7, drop_untyped_nones=False)
        batches = list(values.as_component_batches())

        assert len(batches) == 1
        assert len(warnings) == running_warning_count

        # Log as None is now logged successfully
        values = rr.AnyValues(none_data=None, drop_untyped_nones=False)
        batches = list(values.as_component_batches())

        assert len(batches) == 1
        assert len(warnings) == running_warning_count


def test_iterable_any_value() -> None:
    SHORT_TEXT = "short"
    LONG_TEXT = "longer_text"

    SHORT_BYTES = b"ABCD"
    LONG_BYTES = b"ABCDEFGH"

    values = rr.AnyValues(str_values=SHORT_TEXT, bytes_values=SHORT_BYTES)
    batches = list(values.as_component_batches())

    assert len(batches) == 2
    assert batches[0].as_arrow_array() == pa.array([SHORT_TEXT], type=pa.string())
    assert batches[1].as_arrow_array() == pa.array([SHORT_BYTES], type=pa.binary())

    # Issue #8781 - ensure subsequent calls do not truncate data
    values = rr.AnyValues(str_values=LONG_TEXT, bytes_values=LONG_BYTES)
    batches = list(values.as_component_batches())

    assert len(batches) == 2
    assert batches[0].as_arrow_array() == pa.array([LONG_TEXT], type=pa.string())
    assert batches[1].as_arrow_array() == pa.array([LONG_BYTES], type=pa.binary())

    # Ensure iterables of these types are handled as arrays
    values = rr.AnyValues(str_values=[SHORT_TEXT, LONG_TEXT], bytes_values=[SHORT_BYTES, LONG_BYTES])
    batches = list(values.as_component_batches())

    assert len(batches) == 2
    assert batches[0].as_arrow_array() == pa.array([SHORT_TEXT, LONG_TEXT], type=pa.string())
    assert batches[1].as_arrow_array() == pa.array([SHORT_BYTES, LONG_BYTES], type=pa.binary())


@pytest.mark.parametrize("container_type", [list, tuple, set, np.array])
def test_empty_any_values(container_type: type[Any]) -> None:
    values = rr.AnyValues(**{
        f"int_array_{container_type.__name__}": container_type([]),
        f"float_array_{container_type.__name__}": container_type([]),
        f"str_array_{container_type.__name__}": container_type([]),
    })
    new_values = rr.AnyValues(**{
        f"int_array_{container_type.__name__}": container_type([1]),
        f"float_array_{container_type.__name__}": container_type([1.0]),
        f"str_array_{container_type.__name__}": container_type(["str"]),
    })

    rr.set_strict_mode(False)
    with pytest.warns(RerunWarning) as warnings:
        batches = list(values.as_component_batches())
        assert len(batches) == 0

        assert "No valid component batches" in str(warnings[0].message)

    batches = list(new_values.as_component_batches())
    assert len(batches) == 3


def test_any_values_numpy() -> None:
    # Test with numpy arrays
    values = rr.AnyValues(
        int_array=np.array([1, 2, 3]),
        float_array=np.array([1.0, 2.0, 3.0]),
        str_array=np.array(["a", "b", "c"]),
    )

    batches = list(values.as_component_batches())

    assert len(batches) == 3
    np.testing.assert_array_equal(batches[0].as_arrow_array().to_numpy(), np.array([1, 2, 3]))
    np.testing.assert_array_equal(batches[1].as_arrow_array().to_numpy(), np.array([1.0, 2.0, 3.0]))
    np.testing.assert_array_equal(batches[2].as_arrow_array().to_numpy(False), np.array(["a", "b", "c"], dtype=object))


def test_any_values_with_field() -> None:
    rr.set_strict_mode(False)
    values = rr.AnyValues().with_component_from_data(descriptor="value", value=np.array([5], dtype=np.int64))
    assert values.as_component_batches()[0].component_descriptor() == rr.ComponentDescriptor("value")
    assert values.as_component_batches()[0].as_arrow_array().to_numpy() == np.array([5], dtype=np.int64)


def test_any_values_columns_scalar() -> None:
    cols = rr.AnyValues.columns(any_val_scalars=[1.0, 2.0, 3.0])
    column_list = list(cols)
    assert len(column_list) == 1

    arrow = column_list[0].as_arrow_array()

    # 3 rows, each containing a single scalar
    assert len(arrow) == 3
    assert pa.types.is_floating(arrow.type.value_type)
    for i, expected in enumerate([1.0, 2.0, 3.0]):
        assert arrow[i].as_py() == [expected]


def test_any_values_columns_list_of_lists() -> None:
    cols = rr.AnyValues.columns(any_val_arrays=[[1, 2, 3], [4, 5], [6]])
    column_list = list(cols)
    assert len(column_list) == 1

    arrow = column_list[0].as_arrow_array()

    # 3 rows with variable-length partitions
    assert len(arrow) == 3
    assert arrow[0].as_py() == [1, 2, 3]
    assert arrow[1].as_py() == [4, 5]
    assert arrow[2].as_py() == [6]

    # The element type should be int64, NOT list<int64>
    assert pa.types.is_integer(arrow.type.value_type)


MODE_COMBINATIONS = [
    ("row", "row"),
    ("row", "column"),
    ("column", "row"),
    ("column", "column"),
]


@pytest.mark.parametrize("first_mode, second_mode", MODE_COMBINATIONS)
def test_any_batch_value_type_registry_string(first_mode: str, second_mode: str) -> None:
    """The type registry must not break any combination of row/column calls (string data)."""

    descriptor = f"registry_str_{first_mode}_{second_mode}"
    row_values = ["hello", "world"]
    col_values = [[["a", "b"], ["c", "d"]], [["e", "f"], ["g", "h"]]]

    for i, mode in enumerate([first_mode, second_mode]):
        if mode == "row":
            batch = rr.AnyBatchValue(descriptor, row_values[i])
            assert batch.is_valid()
            assert batch.as_arrow_array().to_pylist() == [row_values[i]]  # type: ignore[union-attr]
        else:
            col = rr.AnyBatchValue.column(descriptor, col_values[i])
            assert col is not None
            assert col.as_arrow_array().to_pylist() == [list(row) for row in col_values[i]]  # type: ignore[union-attr]


def test_any_batch_value_type_registry_column_flat_then_flat() -> None:
    """Two successive flat-scalar column calls with the same descriptor."""

    descriptor = "registry_col_flat_flat"

    col1 = rr.AnyBatchValue.column(descriptor, [1.0, 2.0, 3.0])
    assert col1 is not None
    assert col1.as_arrow_array().to_pylist() == [[1.0], [2.0], [3.0]]  # type: ignore[union-attr]

    col2 = rr.AnyBatchValue.column(descriptor, [4.0, 5.0])
    assert col2 is not None
    assert col2.as_arrow_array().to_pylist() == [[4.0], [5.0]]  # type: ignore[union-attr]


def test_any_batch_value_type_registry_column_flat_then_jagged() -> None:
    """First column call with scalars (no list type inferred), then with jagged lists."""

    descriptor = "registry_col_flat_then_jagged"

    col1 = rr.AnyBatchValue.column(descriptor, [1.0, 2.0, 3.0])
    assert col1 is not None
    assert col1.as_arrow_array().to_pylist() == [[1.0], [2.0], [3.0]]  # type: ignore[union-attr]

    col2 = rr.AnyBatchValue.column(descriptor, [[10, 20], [30]])
    assert col2 is not None
    assert col2.as_arrow_array().to_pylist() == [[10.0, 20.0], [30.0]]  # type: ignore[union-attr]


@pytest.mark.parametrize("first_mode, second_mode", MODE_COMBINATIONS)
def test_any_batch_value_type_registry_numeric(first_mode: str, second_mode: str) -> None:
    """The type registry must not break any combination of row/column calls (numeric data)."""

    descriptor = f"registry_num_{first_mode}_{second_mode}"
    row_values = [1.0, 2.0]
    col_values = [[[1.0, 2.0], [3.0, 4.0]], [[5.0, 6.0], [7.0, 8.0]]]

    for i, mode in enumerate([first_mode, second_mode]):
        if mode == "row":
            batch = rr.AnyBatchValue(descriptor, row_values[i])
            assert batch.is_valid()
            assert batch.as_arrow_array().to_pylist() == [row_values[i]]  # type: ignore[union-attr]
        else:
            col = rr.AnyBatchValue.column(descriptor, col_values[i])
            assert col is not None
            assert col.as_arrow_array().to_pylist() == [list(row) for row in col_values[i]]  # type: ignore[union-attr]


class DLPackOnly:
    """Supports the DLPack protocol and nothing else, like a minimal tensor library."""

    def __init__(self, array: np.ndarray[Any, Any]) -> None:
        self._array = array

    def __dlpack__(self, **kwargs: Any) -> object:
        return self._array.__dlpack__(**kwargs)

    def __dlpack_device__(self) -> tuple[int, int]:
        return self._array.__dlpack_device__()


class BrokenDLPack:
    """Can't be exported through DLPack, but can be converted to NumPy."""

    def __dlpack__(self, **kwargs: Any) -> object:
        raise BufferError("Cannot export")

    def __array__(self, dtype: Any = None, copy: Any = None) -> np.ndarray[Any, Any]:
        return np.array([1.0, 2.0], dtype=dtype)


class Sequence(NamedTuple):
    """Values logged in turn to one component, and what should be stored: `None` if the value is reported instead."""

    name: str
    values: list[Any]
    stored: list[list[Any] | None]


F32 = np.float32

SEQUENCES = [
    # Fractions don't fit in integers
    Sequence("list_int_then_float", [[0, 0], [0.1, -0.2]], [[0, 0], None]),
    Sequence("scalar_int_then_float", [0, 0.42], [[0], None]),
    Sequence("nested_int_then_float", [[[1, 2]], [[0.1, 0.2]]], [[[1, 2]], None]),
    Sequence("ragged_int_then_float", [[[1], [2, 3]], [[0.5], [1]]], [[[1], [2, 3]], None]),
    Sequence("numpy_int_then_float", [np.array([0, 0]), np.array([0.1, 0.2])], [[0, 0], None]),
    # Integers fit in floats, and don't change the remembered type
    Sequence("scalar_float_int_float", [0.5, 1, 0.7], [[0.5], [1.0], [0.7]]),
    Sequence("list_float_int_float", [[0.5], [1], [0.7]], [[0.5], [1.0], [0.7]]),
    Sequence("nested_float_then_int", [[[0.5]], [[1, 2]]], [[[0.5]], [[1.0, 2.0]]]),
    Sequence("reported_value_keeps_type", [1, 0.5, 2], [[1], None, [2]]),
    # Bools are not numbers
    Sequence("bool_then_float", [True, 0.5], [[True], None]),
    Sequence("list_bool_then_float", [[True], [0.5]], [[True], None]),
    Sequence("int_then_bool", [1, True], [[1], None]),
    Sequence("mixed_bool_int", [[True, 2]], [None]),
    Sequence("mixed_float_bool", [[0.5, True]], [None]),
    Sequence("nested_mixed_float_bool", [[[0.5], [True]]], [None]),
    Sequence("mixed_int_numpy_bool", [[1, np.bool_(True)]], [None]),
    # Numbers are not text
    Sequence("int_then_text", [1, "n/a"], [[1], None]),
    Sequence("text_then_int", ["a", 3], [["a"], None]),
    Sequence("mixed_int_text", [[1, "a"]], [None]),
    Sequence("text_lengths", ["ab", "abcdef"], [["ab"], ["abcdef"]]),
    # Range and precision
    Sequence("u8_then_300", [np.uint8(1), 300], [[1], None]),
    Sequence("u8_then_200", [np.uint8(1), 200], [[1], [200]]),
    Sequence("float_then_2_pow_53", [0.5, 2**53], [[0.5], [2.0**53]]),
    Sequence("float_then_2_pow_53_plus_1", [0.5, 2**53 + 1], [[0.5], None]),
    Sequence("nested_float_then_2_pow_53_plus_1", [[[0.5]], [[2**53 + 1]]], [[[0.5]], None]),
    Sequence("mixed_float_2_pow_53_plus_1", [[0.5, 2**53 + 1]], [None]),
    Sequence("int_too_large", [2**70], [None]),
    Sequence("f32_rounds", [F32(1), 0.1], [[1.0], [float(F32(0.1))]]),
    Sequence("f32_overflow", [F32(1), 1e300], [[1.0], None]),
    Sequence("nested_f32_overflow", [[np.ones(1, F32)], [[1e300]]], [[[1.0]], None]),
    Sequence("f32_infinity", [F32(1), float("inf")], [[1.0], [float("inf")]]),
    # Containers
    Sequence("set", [{1}, {2}, {0.5}], [[1], [2], None]),
    Sequence("tuple", [(1, 2), (3,), (0.5,)], [[1, 2], [3], None]),
    Sequence("nested_tuple", [((1, 2), (3,))], [[[1, 2], [3]]]),
    Sequence("range", [range(3)], [[0, 1, 2]]),
    Sequence("list_of_arrays", [[np.array([1, 2]), np.array([3])]], [[[1, 2], [3]]]),
    Sequence("list_of_scalar_arrays", [[np.array(1), np.array(2)]], [[1, 2]]),
    Sequence("mixed_scalar_arrays", [[np.array(1), np.array(0.5)]], [[1.0, 0.5]]),
    Sequence("scalar_array", [np.array(5)], [[5]]),
    Sequence("array_2d", [np.ones((2, 2))], [None]),
    Sequence("structs", [[{"a": 1}], [{"a": 2}], [{"a": 0.5}]], [[{"a": 1}], [{"a": 2}], None]),
    Sequence("structs_float_then_int", [[{"a": 1.5}], [{"a": 1}]], [[{"a": 1.5}], [{"a": 1.0}]]),
    Sequence(
        "structs_missing_field",
        [[{"a": 1, "b": 2}], [{"a": 1}, {"b": None}, {}, None]],
        [[{"a": 1, "b": 2}], [{"a": 1, "b": None}, {"a": None, "b": None}, {"a": None, "b": None}, None]],
    ),
    Sequence("structs_field_order", [[{"a": 1, "b": 2}], [{"b": 3, "a": 4}]], [[{"a": 1, "b": 2}], [{"a": 4, "b": 3}]]),
    Sequence("structs_new_field", [[{"a": 1}], [{"a": 1, "b": 2}]], [[{"a": 1}], None]),
    Sequence("structs_new_empty_field", [[{"a": 1}], [{"a": 2, "b": None}]], [[{"a": 1}], [{"a": 2}]]),
    Sequence(
        "nested_structs",
        [[{"a": {"b": [0.5]}}], [{"a": {"b": [1, None]}}, {"a": None}, {"a": {"b": None}}, {"a": {"b": []}}]],
        [
            [{"a": {"b": [0.5]}}],
            [{"a": {"b": [1.0, None]}}, {"a": None}, {"a": {"b": None}}, {"a": {"b": []}}],
        ],
    ),
    Sequence("nested_structs_int_then_float", [[{"a": [1]}], [{"a": [0.5]}]], [[{"a": [1]}], None]),
    Sequence("structs_bool_then_int", [[{"a": True}], [{"a": 1}]], [[{"a": True}], None]),
    Sequence("structs_mixed_float_bool", [[{"a": 0.5}, {"a": True}]], [None]),
    Sequence("structs_float_then_2_pow_53_plus_1", [[{"a": 0.5}], [{"a": 2**53 + 1}]], [[{"a": 0.5}], None]),
    Sequence("structs_f32_overflow", [[{"a": F32(1)}], [{"a": 1e300}]], [[{"a": 1.0}], None]),
    Sequence("nested_with_null_list", [[[0.5]], [[1, 2], None, [3]]], [[[0.5]], [[1.0, 2.0], None, [3.0]]]),
    # Missing and empty data
    Sequence("int_then_empty", [[1], [], None], [[1], [], []]),
    Sequence("int_then_empty_numpy", [[1], np.array([])], [[1], []]),
    Sequence("text_then_empty_numpy", ["a", np.array([])], [["a"], []]),
    Sequence("nested_then_empty_numpy", [[[1]], [np.array([])]], [[[1]], [[]]]),
    Sequence("nested_text_then_empty_numpy", [[["a"]], [np.array([])]], [[["a"]], [[]]]),
    Sequence("int_then_nulls", [[1], [None, 2], [None]], [[1], [None, 2], [None]]),
    # NumPy scalars and text
    Sequence("numpy_text", [np.array(["a", "bcd"]), "e", np.str_("fgh")], [["a", "bcd"], ["e"], ["fgh"]]),
    Sequence("numpy_bytes", [np.bytes_(b"a"), b"bcd"], [[b"a"], [b"bcd"]]),
    # DLPack
    Sequence("dlpack", [DLPackOnly(np.array([1.0, 2.0])), [1]], [[1.0, 2.0], [1.0]]),
    Sequence("dlpack_scalar", [DLPackOnly(np.array(3.0))], [[3.0]]),
    Sequence("dlpack_2d", [DLPackOnly(np.ones((2, 2)))], [None]),
    Sequence("int_then_dlpack_float", [1, DLPackOnly(np.array([0.5]))], [[1], None]),
    Sequence("dlpack_fallback", [BrokenDLPack()], [[1.0, 2.0]]),
]

COLUMN_SEQUENCES = [
    Sequence("flat_int_then_float", [[1, 2], [0.5]], [[[1], [2]], None]),
    Sequence("flat_float_then_int", [[0.5], [1, 2]], [[[0.5]], [[1.0], [2.0]]]),
    Sequence("rows_int_then_float", [[[1, 2], [3]], [[0.5]]], [[[1, 2], [3]], None]),
    Sequence("rows_float_then_int", [[[0.5]], [[1, 2], [3]]], [[[0.5]], [[1.0, 2.0], [3.0]]]),
    Sequence("numpy_int_then_float", [np.array([1]), np.array([0.5])], [[[1]], None]),
    Sequence("missing_values", [[1.0, None], [2, None]], [[[1.0], [None]], [[2.0], [None]]]),
    Sequence("empty_rows_first", [[[], []], [[1], [2]]], [None, [[1], [2]]]),
    Sequence("int_then_empty_rows", [[1], [[], [2]]], [[[1]], [[], [2]]]),
    Sequence("int_then_empty_numpy_rows", [[1], [np.array([]), np.array([])]], [[[1]], [[], []]]),
    Sequence("mixed_bool_int", [[True, 2]], [None]),
    Sequence("mixed_int_text", [[1, "a"]], [None]),
    Sequence("text", [["a", "b"], np.array(["cde"])], [[["a"], ["b"]], [["cde"]]]),
    Sequence("array_2d", [np.ones((2, 2))], [None]),
    Sequence("tuples", [((1, 2), (3, 4))], [[[1, 2], [3, 4]]]),
    Sequence("dlpack", [DLPackOnly(np.array([1.0, 2.0]))], [[[1.0], [2.0]]]),
    Sequence(
        "structs",
        [[{"a": 1.5, "b": 2}], [{"a": 1}, {"b": 3}], [{"a": "x"}]],
        [[[{"a": 1.5, "b": 2}]], [[{"a": 1.0, "b": None}], [{"a": None, "b": 3}]], None],
    ),
    Sequence("rows_with_missing_row", [[[0.5]], [[1, 2], None, [3]]], [[[0.5]], [[1.0, 2.0], [], [3.0]]]),
]


def by_name(sequences: list[Sequence]) -> pytest.MarkDecorator:
    return pytest.mark.parametrize("sequence", sequences, ids=lambda sequence: sequence.name)


@pytest.fixture(params=["AnyValues", "DynamicArchetype"])
def api(request: pytest.FixtureRequest) -> str:
    return str(request.param)


def unique_name(request: pytest.FixtureRequest) -> str:
    """The remembered types are process-wide, so every test needs its own component name."""
    return "".join(c if c.isalnum() else "_" for c in request.node.name)


def make_row(api: str, name: str, value: Any) -> rr.AnyValues | rr.DynamicArchetype:
    if api == "AnyValues":
        return rr.AnyValues(**{name: value})
    return rr.DynamicArchetype(archetype=name, components={"value": value})


def make_columns(api: str, name: str, value: Any) -> rr.ComponentColumnList:
    if api == "AnyValues":
        return rr.AnyValues.columns(**{name: value})
    return rr.DynamicArchetype.columns(archetype=name, components={"value": value})


def read_back(path: Path, name: str) -> dict[int, Any]:
    """Read the stored rows of the component `name`, keyed by their time, checking that they all have one type."""
    rows: dict[int, Any] = {}
    types = set()
    for chunk in RrdReader(path).stream():
        batch = chunk.to_record_batch()
        for column in batch.schema.names:
            if column == name or column == f"{name}:value":
                rows.update(zip(batch["step"].to_pylist(), batch[column].to_pylist(), strict=True))
                types.add(batch.schema.field(column).type)
    assert len(types) <= 1
    return rows


def assert_same(actual: Any, expected: Any) -> None:
    """Compare values and their types, since `1 == 1.0 == True` in Python."""
    assert repr(actual) == repr(expected)


@by_name(SEQUENCES)
def test_log_converts_or_reports(sequence: Sequence, api: str, request: pytest.FixtureRequest, tmp_path: Path) -> None:
    """Every value is either stored without loss, or reported."""
    rr.set_strict_mode(False)
    name = unique_name(request)
    path = tmp_path / "test.rrd"

    with rr.RecordingStream("rerun_example_test_any_values") as rec:
        rec.save(path)
        for step, (value, stored) in enumerate(zip(sequence.values, sequence.stored, strict=True)):
            rec.set_time("step", sequence=step)
            with warnings.catch_warnings(record=True) as caught:
                warnings.simplefilter("always", RerunWarning)
                rec.log("entity", make_row(api, name, value))
            messages = [str(w.message) for w in caught if issubclass(w.category, RerunWarning)]
            assert any("Converting data for" in m for m in messages) == (stored is None), messages

    expected = {step: stored for step, stored in enumerate(sequence.stored) if stored is not None}
    assert_same(read_back(path, name), expected)


@by_name(COLUMN_SEQUENCES)
def test_send_columns_converts_or_reports(
    sequence: Sequence, api: str, request: pytest.FixtureRequest, tmp_path: Path
) -> None:
    """Every column is either stored without loss, or reported."""
    rr.set_strict_mode(False)
    name = unique_name(request)
    path = tmp_path / "test.rrd"
    expected: dict[int, Any] = {}

    with rr.RecordingStream("rerun_example_test_any_values") as rec:
        rec.save(path)
        for i, (value, stored) in enumerate(zip(sequence.values, sequence.stored, strict=True)):
            with warnings.catch_warnings(record=True) as caught:
                warnings.simplefilter("always", RerunWarning)
                columns = list(make_columns(api, name, value))
            assert (len(columns) == 0) == (stored is None)
            if stored is None:
                # Data that is empty because it has no type yet is dropped quietly.
                assert (len(caught) == 1) == (sequence.name != "empty_rows_first")
                continue
            assert len(caught) == 0

            steps = [100 * i + row for row in range(len(stored))]
            rec.send_columns("entity", indexes=[rr.TimeColumn("step", sequence=steps)], columns=columns)
            expected.update(zip(steps, stored, strict=True))

    assert_same(read_back(path, name), expected)


@by_name(SEQUENCES)
def test_strict_mode_raises_for_rows(sequence: Sequence, api: str, request: pytest.FixtureRequest) -> None:
    rr.set_strict_mode(True)
    name = unique_name(request)
    for value, stored in zip(sequence.values, sequence.stored, strict=True):
        if stored is None:
            with pytest.raises((ValueError, TypeError)):
                make_row(api, name, value)
        else:
            make_row(api, name, value)


@by_name([s for s in COLUMN_SEQUENCES if s.name != "empty_rows_first"])
def test_strict_mode_raises_for_columns(sequence: Sequence, api: str, request: pytest.FixtureRequest) -> None:
    rr.set_strict_mode(True)
    name = unique_name(request)
    for value, stored in zip(sequence.values, sequence.stored, strict=True):
        if stored is None:
            with pytest.raises((ValueError, TypeError)):
                make_columns(api, name, value)
        else:
            make_columns(api, name, value)


@pytest.mark.parametrize(
    "untyped",
    [None, [], (), set(), [None], [[]], np.array([])],
    ids=["none", "list", "tuple", "set", "list_of_none", "nested_list", "numpy"],
)
def test_untyped_value_does_not_decide_type(untyped: Any, api: str, request: pytest.FixtureRequest) -> None:
    rr.set_strict_mode(True)
    name = unique_name(request)
    first = rr.AnyBatchValue(name, untyped)
    assert not first.is_valid()
    with pytest.raises(ValueError, match="without an explicit type"):
        rr.AnyBatchValue(name, untyped, drop_untyped_nones=False)

    (batch,) = make_row(api, name, ["text"]).as_component_batches()
    assert_same(batch.as_arrow_array().to_pylist(), ["text"])


def test_same_name_in_different_archetypes_has_separate_types() -> None:
    rr.set_strict_mode(True)
    for archetype, value in [("separate_types_a", 20), ("separate_types_b", 0.42)]:
        (batch,) = rr.DynamicArchetype(archetype=archetype, components={"v": value}).as_component_batches()
        assert_same(batch.as_arrow_array().to_pylist(), [value])


@pytest.mark.parametrize(
    "value",
    [
        [1, 2.5, None],
        [[1], None, [2, 3]],
        [[], ["a"]],
        [[[1.5]], [[], [2]]],
        [{"b": 1, "a": "x"}],
        [{"b": 1}, None, {"a": [0.5]}],
        [{"outer": {"z": True, "y": [b"x"]}}],
        [{"a": None, "b": 1}],
        [{}],
        [(1, 2), [3]],
    ],
    ids=str,
)
def test_same_type_as_pyarrow(value: Any, request: pytest.FixtureRequest) -> None:
    """We work out the type of Python data ourselves because it is faster, but it must match what pyarrow infers."""
    rr.set_strict_mode(True)
    batch = rr.AnyBatchValue(unique_name(request), value)
    assert batch.as_arrow_array() == pa.array(value)
    assert batch.as_arrow_array().type == pa.array(value).type  # type: ignore[union-attr]


def test_generator() -> None:
    rr.set_strict_mode(True)
    (batch,) = rr.AnyValues(generator=(i for i in range(3))).as_component_batches()  # type: ignore[arg-type]
    assert_same(batch.as_arrow_array().to_pylist(), [0, 1, 2])


def test_arrow_data_is_logged_as_is() -> None:
    """Arrow arrays keep their type, and different entities may use different ones."""
    rr.set_strict_mode(True)
    for array in (pa.array([20], pa.int32()), pa.array([0.42], pa.float32())):
        (batch,) = rr.AnyValues(arrow_as_is=array).as_component_batches()
        assert batch.as_arrow_array() == array
