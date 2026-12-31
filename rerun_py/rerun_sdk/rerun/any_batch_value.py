from __future__ import annotations

from collections.abc import Collection, Iterable, Iterator
from itertools import chain
from typing import Any, Protocol, TypeAlias

import numpy as np
import numpy.typing as npt
import pyarrow as pa
import pyarrow.compute as pc

from rerun._baseclasses import ComponentDescriptor

from ._baseclasses import ComponentBatchLike, ComponentColumn
from .error_utils import catch_and_log_exceptions


class _SupportsDLPack(Protocol):
    """Protocol for objects supporting the DLPack data exchange protocol (e.g., GPU tensors)."""

    def __dlpack__(self, *args: Any, **kwargs: Any) -> object: ...


ComponentValueLike: TypeAlias = ComponentBatchLike | pa.Array | npt.ArrayLike | _SupportsDLPack
"""
Type alias for values accepted by [`AnyBatchValue`][rerun.any_batch_value.AnyBatchValue] and [`DynamicArchetype`][rerun.dynamic_archetype.DynamicArchetype].

This includes:
- Rerun component batch types implementing [`ComponentBatchLike`][rerun.ComponentBatchLike] (e.g. `rr.components.ColorBatch(...)`)
- PyArrow arrays (`pa.Array`)
- Any numpy-compatible data (`npt.ArrayLike`): scalars (`int`, `float`, `str`, `bool`, `bytes`),
  sequences (`list`, `tuple`), numpy arrays, and objects implementing `__array__`
- Objects supporting the DLPack protocol (`__dlpack__`)
"""


class TypeRegistry:
    """
    Remembers the Arrow type of each dynamic component.

    Rerun requires that a given component only takes on a single type.
    The first type logged wins, and later values are converted to it.
    """

    def __init__(self) -> None:
        self._types: dict[ComponentDescriptor, pa.DataType] = {}

    def conform(self, descriptor: ComponentDescriptor, array: pa.Array, *, is_column: bool = False) -> pa.Array | None:
        """
        Convert `array` to the type remembered for `descriptor`, remembering its type if there is none yet.

        Raises if the conversion would lose information.

        Parameters
        ----------
        descriptor:
            The component that `array` holds data for.
        array:
            The data, with its natural Arrow type.
        is_column:
            If True, the outer list of a list array represents rows, and is not part of the component's type.

        Returns
        -------
        The converted array, or `None` if neither `array` nor `descriptor` has a type yet.

        """
        has_row_lists = is_column and pa.types.is_list(array.type)
        component_type = array.type.value_type if has_row_lists else array.type

        known = self._types.get(descriptor)
        if known is None:
            if len(array) == 0 or _is_untyped(component_type):
                return None
            self._types[descriptor] = component_type
            return array
        if component_type == known:
            return array
        return _convert(array, pa.list_(known) if has_row_lists else known)


ANY_VALUE_TYPE_REGISTRY = TypeRegistry()


# Passing the type of common Python scalars is much faster than letting pyarrow infer it,
# because inference tries to import pandas on every call if it isn't installed.
_SCALAR_TYPES: dict[type, pa.DataType] = {
    bool: pa.bool_(),
    int: pa.int64(),
    float: pa.float64(),
    str: pa.string(),
    bytes: pa.binary(),
}

_PY_SEQUENCES = (list, tuple, set, frozenset)


def _infer_arrow_array(value: Any) -> pa.Array:  # noqa: ANN401
    """Convert `value` to its natural Arrow type, ignoring what was logged before."""
    scalar_type = _SCALAR_TYPES.get(type(value))
    if scalar_type is not None:
        return pa.array([value], type=scalar_type)

    if hasattr(value, "__dlpack__") and not isinstance(value, np.ndarray):
        try:
            value = np.from_dlpack(value)
        except (TypeError, BufferError, RuntimeError):
            value = np.asarray(value)

    if isinstance(value, (np.ndarray, np.generic)):
        return pa.array(np.atleast_1d(value))
    if isinstance(value, (str, bytes)):
        return pa.array([value])  # Subclasses. Strings are iterable, so pyarrow would split them.
    if isinstance(value, Iterator):
        value = list(value)  # We may need to go over the values more than once.
    if isinstance(value, _PY_SEQUENCES):
        element_type = _python_element_type(value)
        if element_type is not None:
            return pa.array(value, type=element_type)

    try:
        array = pa.array(value)
    except (ValueError, TypeError, OverflowError):  # Includes `ArrowInvalid` and `ArrowTypeError`
        if hasattr(value, "__array__"):
            return pa.array(np.atleast_1d(np.asarray(value)))
        if not isinstance(value, Iterable):
            return pa.array([value])
        scalars = _as_numpy_scalars(value)
        if scalars is None:
            raise
        if len({scalar.dtype for scalar in scalars}) == 1:
            return pa.array(np.stack(scalars))
        # Let pyarrow find a common type: unlike numpy, it refuses to turn numbers into text or to round large integers.
        return pa.array([scalar.item() for scalar in scalars])

    # pyarrow reads the `True` in `[0.5, True]` as `1.0`.
    if isinstance(value, _PY_SEQUENCES) and _has_bool_read_as_number(value, array.type):
        raise ValueError("Cannot mix bools and numbers")
    return array


def _python_element_type(values: Collection[Any]) -> pa.DataType | None:
    """The Arrow type for the elements of plain Python data, or `None` if pyarrow has to infer it."""
    types = set(map(type, values)) - {type(None)}
    if types == {int, float}:
        return pa.float64()
    if types == {dict}:
        rows = [row for row in values if row is not None]
        names = set(chain.from_iterable(rows))
        if not all(isinstance(name, str) for name in names):
            return None
        field_types = {name: _python_element_type([row.get(name) for row in rows]) for name in sorted(names)}
        return None if None in field_types.values() else pa.struct(field_types)  # Sorted by name, like pyarrow does
    if types and types <= {list, tuple}:
        # Look at all rows at once, which is much faster than one by one.
        inner = _python_element_type(list(chain.from_iterable(row for row in values if row is not None)))
        return None if inner is None else pa.list_(inner)
    return _SCALAR_TYPES.get(types.pop()) if len(types) == 1 else None


def _as_numpy_scalars(values: Iterable[Any]) -> list[npt.NDArray[Any]] | None:
    """Convert each value to a zero-dimensional array, e.g. for a list of scalar tensors, or `None` if any isn't one."""
    scalars = []
    for value in values:
        if isinstance(value, (list, tuple)):
            return None
        scalar = np.asarray(value)
        if scalar.ndim != 0:
            return None
        scalars.append(scalar)
    return scalars


def _has_bool_read_as_number(values: Iterable[Any], data_type: pa.DataType) -> bool:
    # `data_type` is the element type that pyarrow inferred for `values`.
    if _is_number(data_type):
        return not {bool, np.bool_}.isdisjoint(map(type, values))
    if _is_list(data_type):
        return any(_has_bool_read_as_number(v, data_type.value_type) for v in values if isinstance(v, _PY_SEQUENCES))
    if pa.types.is_struct(data_type):
        rows = [v for v in values if isinstance(v, dict)]
        return any(_has_bool_read_as_number([row.get(field.name) for row in rows], field.type) for field in data_type)
    return False


def _convert(array: pa.Array, to: pa.DataType) -> pa.Array:
    """
    Convert without losing information, or raise.

    Parameters
    ----------
    array:
        The data to convert.
    to:
        The type to convert it to.

    """
    if array.type == to:
        return array
    if array.null_count == len(array):
        return pa.nulls(len(array), to)  # Empty arrays have a type too, but it says nothing about the data.
    if _is_list(array.type) and _is_list(to):
        return _convert_list(array, to)
    if pa.types.is_struct(array.type) and pa.types.is_struct(to):
        return _convert_struct(array, to)

    if not _is_convertible(array.type, to):
        raise ValueError(f"Cannot convert {array.type} to {to}. Inconsistent with previous type provided.")
    try:
        converted = array.cast(to, safe=True)
    except pa.ArrowException as e:
        raise ValueError(f"Cannot convert {array.type} to {to} without losing data: {e}") from e

    # A safe cast still turns floats that are too large for a narrower float type into infinity.
    if pa.types.is_floating(array.type) and _count_infinite(converted) != _count_infinite(array):
        raise ValueError(f"Cannot convert {array.type} to {to}: value out of range")
    return converted


def _convert_list(array: pa.Array, to: pa.DataType) -> pa.Array:
    lengths = pc.fill_null(pc.list_value_length(array), 0).to_numpy(zero_copy_only=False)
    offsets = np.concatenate([[0], np.cumsum(lengths)])
    values = _convert(array.flatten(), to.value_type)
    lists = pa.LargeListArray.from_arrays(pa.array(offsets, pa.int64()), values, mask=array.is_null())
    return lists.cast(to)


def _convert_struct(array: pa.Array, to: pa.DataType) -> pa.Array:
    # Fields are matched by name. Those missing from `array` become null.
    columns = dict(zip((field.name for field in array.type), array.flatten(), strict=True))
    converted = []
    for field in to:
        column = columns.pop(field.name, None)
        converted.append(pa.nulls(len(array), field.type) if column is None else _convert(column, field.type))

    unknown = [name for name, column in columns.items() if column.null_count < len(column)]
    if unknown:
        raise ValueError(f"Cannot convert {array.type} to {to}: unknown fields {unknown}")
    return pa.StructArray.from_arrays(converted, fields=list(to), mask=array.is_null())


def _is_convertible(from_type: pa.DataType, to_type: pa.DataType) -> bool:
    if from_type == to_type:
        return True
    if pa.types.is_integer(from_type):
        return _is_number(to_type)
    if pa.types.is_floating(from_type):
        return bool(pa.types.is_floating(to_type))
    return _is_text(from_type) and _is_text(to_type)


def _count_infinite(array: pa.Array) -> int:
    return int(np.isinf(array.to_numpy(zero_copy_only=False)).sum())


def _leaf_type(data_type: pa.DataType) -> pa.DataType:
    while _is_list(data_type):
        data_type = data_type.value_type
    return data_type


def _is_untyped(data_type: pa.DataType) -> bool:
    return bool(pa.types.is_null(_leaf_type(data_type)))


def _is_number(data_type: pa.DataType) -> bool:
    return bool(pa.types.is_integer(data_type) or pa.types.is_floating(data_type))


def _is_text(data_type: pa.DataType) -> bool:
    return bool(pa.types.is_string(data_type) or pa.types.is_large_string(data_type))


def _is_list(data_type: pa.DataType) -> bool:
    return bool(
        pa.types.is_list(data_type) or pa.types.is_large_list(data_type) or pa.types.is_fixed_size_list(data_type)
    )


class AnyBatchValue(ComponentBatchLike):
    """
    Helper to log arbitrary data as a component batch or column.

    This is a very simple helper that implements the `ComponentBatchLike` interface on top
    of the `pyarrow` library array conversion functions.

    See also [rerun.AnyValues][].
    """

    def __init__(
        self,
        descriptor: str | ComponentDescriptor,
        value: ComponentValueLike | None,
        *,
        drop_untyped_nones: bool = True,
        expect_column: bool = False,
    ) -> None:
        """
        Construct a new AnyBatchValue.

        The value will be attempted to be converted into an arrow array by first calling
        the `as_arrow_array()` method if it's defined. All Rerun Batch encodings implement
        this function so it's possible to pass them directly to AnyValues.

        If the object doesn't implement `as_arrow_array()`, it will be passed as an argument
        to [pyarrow.array][] .

        Note: rerun requires that a given component only take on a single type.
        The first value logged decides the type, and later values are converted to it
        if nothing is lost:

        - integers to any integer or float type that can hold the value exactly
        - floats to any float type, rounding if it is narrower
        - text to text
        - lists, if their elements can be converted
        - dicts inside lists, if their fields can be converted; missing fields become null, new ones don't fit

        Anything else, such as a fraction logged after an integer, is dropped with a warning.
        Turn on [strict mode][rerun.set_strict_mode] in your tests to get an exception instead.

        To choose the type yourself, pass an Arrow array:

        ```python
        rr.log("motor", rr.DynamicArchetype(archetype="Motor", components={"load": pa.array([0], pa.float64())}))
        ```

        Arrow arrays are logged as they are. Their type is neither checked nor remembered,
        so pass an Arrow array of the same type every time you log that component.
        An entity that ends up with two types for one component can't be queried.

        Parameters
        ----------
        descriptor:
            Either the name or the full descriptor of the component.
        value:
            The data to be logged as a component.
        drop_untyped_nones:
            If True, any components that are either None or empty will be dropped unless they have been
            previously logged with a type.
        expect_column:
            If True, the outermost dimension of the data is treated as the row/column dimension
            rather than as part of the data type. This prevents list-typed inference from being
            cached in the type registry (e.g., `[[1,2,3], [4,5,6]]` is treated as 2 rows of
            `int64` data rather than a single batch of `list<int64>`).

        """
        if isinstance(descriptor, str):
            descriptor = ComponentDescriptor(descriptor)
        elif isinstance(descriptor, ComponentDescriptor):
            descriptor = descriptor

        self.descriptor = descriptor
        self.pa_array: pa.Array | None = None

        with catch_and_log_exceptions(f"Converting data for '{descriptor}'"):
            if isinstance(value, pa.Array):
                self.pa_array = value
            elif value is not None and hasattr(value, "as_arrow_array"):
                self.pa_array = value.as_arrow_array()
            else:
                try:
                    array = _infer_arrow_array([] if value is None else value)
                except (pa.ArrowException, OverflowError) as e:
                    raise ValueError(f"Cannot convert {type(value).__name__} to an arrow array: {e}") from e
                self.pa_array = ANY_VALUE_TYPE_REGISTRY.conform(descriptor, array, is_column=expect_column)
                if self.pa_array is None and not drop_untyped_nones:
                    raise ValueError(f"Cannot convert {value} to arrow array without an explicit type")

    def is_valid(self) -> bool:
        return self.pa_array is not None

    def component_descriptor(self) -> ComponentDescriptor:
        return self.descriptor

    def as_arrow_array(self) -> pa.Array | None:
        return self.pa_array

    @classmethod
    def column(
        cls,
        descriptor: str | ComponentDescriptor,
        value: ComponentValueLike | None,
        *,
        drop_untyped_nones: bool = True,
    ) -> ComponentColumn | None:
        """
        Construct a new column-oriented AnyBatchValue.

        This makes it possible to use `rr.send_columns` to send columnar data directly into Rerun.

        The returned columns will be partitioned into unit-length sub-batches by default.
        Use `ComponentColumn.partition` to repartition the data as needed.

        The value will be attempted to be converted into an arrow array by first calling
        the `as_arrow_array()` method if it's defined. All Rerun Batch encodings implement
        this function so it's possible to pass them directly to AnyValues.

        If the object doesn't implement `as_arrow_array()`, it will be passed as an argument
        to [pyarrow.array][] .

        Note: rerun requires that a given component only take on a single type.
        The first value logged decides the type, and later values are converted to it
        if nothing is lost:

        - integers to any integer or float type that can hold the value exactly
        - floats to any float type, rounding if it is narrower
        - text to text
        - lists, if their elements can be converted
        - dicts inside lists, if their fields can be converted; missing fields become null, new ones don't fit

        Anything else, such as a fraction logged after an integer, is dropped with a warning.
        Turn on [strict mode][rerun.set_strict_mode] in your tests to get an exception instead.

        To choose the type yourself, pass an Arrow array:

        ```python
        rr.send_columns(
            "motor",
            indexes=[rr.TimeColumn("step", sequence=[0, 1])],
            columns=rr.DynamicArchetype.columns(archetype="Motor", components={"load": pa.array([0, 1], pa.float64())}),
        )
        ```

        Arrow arrays are logged as they are. Their type is neither checked nor remembered,
        so pass an Arrow array of the same type every time you log that component.
        An entity that ends up with two types for one component can't be queried.

        Parameters
        ----------
        descriptor:
            Either the name or the full descriptor of the component.
        value:
            The data to be logged as a component.
        drop_untyped_nones:
            If True, any components that are either None or empty will be dropped unless they have been
            previously logged with a type.

        Returns
        -------
        The component column, or `None` if the value could not be converted.

        """
        inst = cls(descriptor, value, drop_untyped_nones=drop_untyped_nones, expect_column=True)

        if not inst.is_valid():
            return None

        pa_array = inst.as_arrow_array()
        if pa_array is not None and pa.types.is_list(pa_array.type):
            # The outer list dimension is the row dimension. Flatten it and pass
            # the list offsets directly to ComponentColumn.
            column_offsets = pa_array.offsets.to_numpy().astype(np.int32)
            inst.pa_array = pa_array.values
            return ComponentColumn(inst.descriptor, inst, offsets=column_offsets)

        # Flat data has one value per row.
        return ComponentColumn(inst.descriptor, inst)
