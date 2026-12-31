from __future__ import annotations

from ._baseclasses import ComponentColumn, ComponentColumnList, DescribedComponentBatch
from ._log import AsComponents
from .any_batch_value import AnyBatchValue, ComponentValueLike
from .dynamic_archetype import DynamicArchetype, _check_drop_untyped_nones
from .error_utils import catch_and_log_exceptions


class AnyValues(AsComponents):
    """
    Helper to log arbitrary values as a bundle of components.

    Example
    -------
    ```python
    rr.log(
        "any_values", rr.AnyValues(
            confidence=[1.2, 3.4, 5.6],
            description="Bla bla bla…",
            # URIs will become clickable links
            homepage="https://rerun.com",
            repository="https://github.com/rerun-io/rerun",
        ),
    )
    ```

    """

    def __init__(self, *, drop_untyped_nones: bool = True, **kwargs: ComponentValueLike | None) -> None:
        """
        Construct a new AnyValues bundle.

        Each kwarg will be logged as a separate component batch using the provided data.
         - The key will be used as the name of the component
         - The value must be able to be converted to an array of arrow types. In
           general, if you can pass it to [pyarrow.array][] you can log it as a
           extension component.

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

        `None` values provide a particular challenge as they have no type
        information until after the component has been logged with a particular
        type. By default, these values are dropped. This should generally be
        fine as logging `None` to clear the value before it has been logged is
        meaningless unless you are logging out-of-order data. In such cases,
        consider introducing your own typed component via
        [rerun.ComponentBatchLike][].

        You can change this behavior by setting `drop_untyped_nones` to `False`,
        but be aware that this will result in potential warnings (or exceptions
        in strict mode).

        Parameters
        ----------
        drop_untyped_nones:
            If True, any components that are either None or empty will be dropped unless they
            have been previously logged with a type.
        kwargs:
            The components to be logged.

        """
        self._builder = DynamicArchetype._default_without_archetype(
            self.__class__.__name__, kwargs, drop_untyped_nones=drop_untyped_nones
        )

    def with_component_from_data(
        self, descriptor: str, value: ComponentValueLike | None, *, drop_untyped_nones: bool = True
    ) -> AnyValues:
        """
        Adds an `AnyValueBatch` to this `AnyValues` bundle.

        Parameters
        ----------
        descriptor:
            The name of the component.
        value:
            The component data: a Rerun component batch, or anything convertible to a pyarrow array.
        drop_untyped_nones:
            If True, the value is dropped if it is `None` or empty, unless the component
            has been previously logged with a type.

        """
        self._builder.with_component_from_data(descriptor, value, drop_untyped_nones=drop_untyped_nones)
        return self

    def with_component_override(
        self, field: str, component_type: str, value: ComponentValueLike | None, *, drop_untyped_nones: bool = True
    ) -> AnyValues:
        """
        Adds an `AnyValueBatch` to this `AnyValues` bundle with name and component type.

        Parameters
        ----------
        field:
            The name of the component.
        component_type:
            The type of the component, e.g. `rerun.components.Color`.
        value:
            The component data: a Rerun component batch, or anything convertible to a pyarrow array.
        drop_untyped_nones:
            If True, the value is dropped if it is `None` or empty, unless the component
            has been previously logged with a type.

        """
        self._builder.with_component_override(field, component_type, value, drop_untyped_nones=drop_untyped_nones)
        return self

    def as_component_batches(self) -> list[DescribedComponentBatch]:
        return self._builder.as_component_batches()

    @classmethod
    def columns(cls, *, drop_untyped_nones: bool = True, **kwargs: ComponentValueLike | None) -> ComponentColumnList:
        """
        Construct a new column-oriented AnyValues bundle.

        This makes it possible to use `rr.send_columns` to send columnar data directly into Rerun.

        The returned columns will be partitioned into unit-length sub-batches by default.
        Use `ComponentColumnList.partition` to repartition the data as needed.

        Each kwarg will be logged as a separate component column using the provided data.
         - The key will be used as the name of the component
         - The value must be able to be converted to an array of arrow types. In
           general, if you can pass it to [pyarrow.array][] you can log it as a
           extension component.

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

        `None` values provide a particular challenge as they have no type
        information until after the component has been logged with a particular
        type. By default, these values are dropped. This should generally be
        fine as logging `None` to clear the value before it has been logged is
        meaningless unless you are logging out-of-order data. In such cases,
        consider introducing your own typed component via
        [rerun.ComponentBatchLike][].

        You can change this behavior by setting `drop_untyped_nones` to `False`,
        but be aware that this will result in potential warnings (or exceptions
        in strict mode).

        Parameters
        ----------
        drop_untyped_nones:
            If True, any components that are either None or empty will be dropped unless they
            have been previously logged with a type.
        kwargs:
            The components to be logged.

        """
        columns: list[ComponentColumn] = []
        with catch_and_log_exceptions("AnyValues.columns"):
            _check_drop_untyped_nones(drop_untyped_nones)
            for name, value in kwargs.items():
                col = AnyBatchValue.column(name, value, drop_untyped_nones=drop_untyped_nones)
                if col is not None:
                    columns.append(col)
        return ComponentColumnList(columns)

    @property
    def component_batches(self) -> list[DescribedComponentBatch]:
        return self._builder.as_component_batches()
