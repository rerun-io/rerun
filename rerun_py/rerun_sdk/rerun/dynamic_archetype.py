from __future__ import annotations

from typing import TYPE_CHECKING

from rerun._baseclasses import ComponentDescriptor

from ._baseclasses import ComponentColumn, ComponentColumnList, DescribedComponentBatch
from ._log import AsComponents
from .any_batch_value import AnyBatchValue, ComponentValueLike
from .error_utils import catch_and_log_exceptions

if TYPE_CHECKING:
    from collections.abc import Mapping


def _check_drop_untyped_nones(drop_untyped_nones: object) -> None:
    """Raise if `drop_untyped_nones` is not a flag, for example because a component has that name."""
    if not isinstance(drop_untyped_nones, bool) and drop_untyped_nones is not None:
        raise ValueError(f"drop_untyped_nones must be a bool or None, got {type(drop_untyped_nones).__name__}.")


class DynamicArchetype(AsComponents):
    """
    Helper to log data as a dynamically defined archetype.

    Example
    -------
    ```python
    rr.log(
        "some_type", rr.DynamicArchetype(
            archetype="my_archetype",
            components = {
                "confidence":[1.2, 3.4, 5.6],
                "description":"Bla bla bla…",
                # URIs will become clickable links
                "homepage":"https://rerun.com",
                "repository":"https://github.com/rerun-io/rerun",
            },
        ),
    )
    ```

    Component values can also be Rerun batch types, which is useful when you need
    proper type handling (e.g. RGBA color packing):

    ```python
    rr.log(
        "my_entity", rr.DynamicArchetype(
            archetype="MyColors",
            components={
                "colors": rr.components.ColorBatch([[255, 0, 0], [0, 255, 0]]),
            },
        ),
    )
    ```

    """

    def __init__(
        self,
        archetype: str,
        *,
        drop_untyped_nones: bool = True,
        components: Mapping[str, ComponentValueLike | None] | None = None,
    ) -> None:
        """
        Construct a new DynamicArchetype.

        Each of the provided components will be logged as a separate component batch with the same archetype using the provided data.
         - The key will be used as the name of the component
         - The value can be any Rerun component batch type (e.g. `rr.components.ColorBatch(...)`,
           `rr.components.ScalarBatch(...)`) or any data convertible to a pyarrow array.
           Using Rerun batch types is recommended when the component needs specific type
           handling (e.g. RGBA color packing from Nx3/Nx4 arrays).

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
        archetype:
            All values in this class will be grouped under this archetype.
        drop_untyped_nones:
            If True, any components that are either None or empty will be dropped unless they
            have been previously logged with a type.
        components:
            The components to be logged.

        """
        self._component_batches: list[DescribedComponentBatch] = []
        self._archetype: str | None = None
        self._name = self.__class__.__name__

        self._optional_archetype(archetype, drop_untyped_nones=drop_untyped_nones, components=components)

    def _optional_archetype(
        self,
        archetype: str | None,
        *,
        drop_untyped_nones: bool = True,
        components: Mapping[str, ComponentValueLike | None] | None = None,
    ) -> None:
        """
        Support more flexible initialization.

        Parameters
        ----------
        archetype:
            The archetype to group all components under, or `None` for no archetype.
        drop_untyped_nones:
            If True, components that are `None` or empty are dropped unless they
            have been previously logged with a type.
        components:
            The components to add, keyed by component name.

        """
        self._archetype = archetype

        with catch_and_log_exceptions(self._name):
            _check_drop_untyped_nones(drop_untyped_nones)

            if components is not None:
                for name, value in components.items():
                    descriptor = ComponentDescriptor(
                        component=name,
                    )
                    if self._archetype is not None:
                        descriptor = descriptor.with_builtin_archetype(
                            archetype=self._archetype,
                        )
                    batch = AnyBatchValue(descriptor, value, drop_untyped_nones=drop_untyped_nones)
                    if batch.is_valid():
                        self._component_batches.append(DescribedComponentBatch(batch, batch.descriptor))

    @classmethod
    def _default_without_archetype(
        cls,
        name: str,
        components: Mapping[str, ComponentValueLike | None],
        *,
        drop_untyped_nones: bool,
    ) -> DynamicArchetype:
        """
        Construct a `DynamicArchetype` with no archetype, whose errors are reported as `name`.

        Parameters
        ----------
        name:
            The name to report errors under.
        components:
            The components to add, keyed by component name.
        drop_untyped_nones:
            If True, components that are `None` or empty are dropped unless they
            have been previously logged with a type.

        """
        archetype = cls(archetype="placeholder")
        archetype._name = name
        archetype._optional_archetype(None, drop_untyped_nones=drop_untyped_nones, components=components)
        return archetype

    def _with_descriptor_internal(
        self, descriptor: ComponentDescriptor, value: ComponentValueLike | None, *, drop_untyped_nones: bool = True
    ) -> DynamicArchetype:
        """
        Adds a `Batch` to this `DynamicArchetype` bundle.

        Parameters
        ----------
        descriptor:
            The full descriptor of the component.
        value:
            The component data: a Rerun component batch, or anything convertible to a pyarrow array.
        drop_untyped_nones:
            If True, the value is dropped if it is `None` or empty, unless the component
            has been previously logged with a type.

        """
        batch = AnyBatchValue(descriptor, value, drop_untyped_nones=drop_untyped_nones)
        if batch.is_valid():
            self._component_batches.append(DescribedComponentBatch(batch, batch.descriptor))
        return self

    def with_component_from_data(
        self, field: str, value: ComponentValueLike | None, *, drop_untyped_nones: bool = True
    ) -> DynamicArchetype:
        """
        Adds a `Batch` to this `DynamicArchetype` bundle.

        Parameters
        ----------
        field:
            The name of the component.
        value:
            The component data: a Rerun component batch, or anything convertible to a pyarrow array.
        drop_untyped_nones:
            If True, the value is dropped if it is `None` or empty, unless the component
            has been previously logged with a type.

        """
        descriptor = ComponentDescriptor(component=field)
        if self._archetype is not None:
            descriptor = descriptor.with_builtin_archetype(self._archetype)
        return self._with_descriptor_internal(descriptor, value, drop_untyped_nones=drop_untyped_nones)

    def with_component_override(
        self, field: str, component_type: str, value: ComponentValueLike | None, *, drop_untyped_nones: bool = True
    ) -> DynamicArchetype:
        """
        Adds a `Batch` to this `DynamicArchetype` bundle with name and component type.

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
        descriptor = ComponentDescriptor(component=field, component_type=component_type)
        if self._archetype is not None:
            descriptor = descriptor.with_builtin_archetype(self._archetype)
        return self._with_descriptor_internal(descriptor, value, drop_untyped_nones=drop_untyped_nones)

    def as_component_batches(self) -> list[DescribedComponentBatch]:
        with catch_and_log_exceptions(self._name):
            if len(self._component_batches) == 0:
                raise ValueError("No valid component batches to return.")
        return self._component_batches

    @classmethod
    def columns(
        cls,
        archetype: str,
        *,
        drop_untyped_nones: bool = True,
        components: Mapping[str, ComponentValueLike | None] | None = None,
    ) -> ComponentColumnList:
        """
        Construct a new column-oriented DynamicArchetype bundle.

        This makes it possible to use `rr.send_columns` to send columnar data directly into Rerun.

        The returned columns will be partitioned into unit-length sub-batches by default.
        Use `ComponentColumnList.partition` to repartition the data as needed.

        Each of the components will be logged as a separate component column using the provided data.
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
        archetype:
            All values in this class will be grouped under this archetype.
        drop_untyped_nones:
            If True, any components that are either None or empty will be dropped unless they
            have been previously logged with a type.
        components:
            The components to be logged.

        """
        columns: list[ComponentColumn] = []
        with catch_and_log_exceptions("DynamicArchetype.columns"):
            _check_drop_untyped_nones(drop_untyped_nones)
            if components is not None:
                for name, value in components.items():
                    descriptor = ComponentDescriptor(component=name).with_builtin_archetype(archetype)
                    col = AnyBatchValue.column(descriptor, value, drop_untyped_nones=drop_untyped_nones)
                    if col is not None:
                        columns.append(col)
        return ComponentColumnList(columns)
