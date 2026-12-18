from __future__ import annotations

from typing import TYPE_CHECKING, Any

import pyarrow as pa

if TYPE_CHECKING:
    from collections.abc import Sequence

    from ... import encodings
    from .component_mapping_source import ComponentMappingSource, ComponentMappingSourceArrayLike
    from .component_source_kind import ComponentSourceKindLike
    from .visualizer_component_mapping import VisualizerComponentMapping, VisualizerComponentMappingArrayLike


class VisualizerComponentMappingExt:
    """Extension for [VisualizerComponentMapping][rerun.blueprint.encodings.VisualizerComponentMapping]."""

    def __init__(
        self: Any,
        target: encodings.Utf8Like,
        source_kind: ComponentSourceKindLike | None = None,
        *,
        source_component: str | None = None,
        selector: str | None = None,
        sources: ComponentMappingSourceArrayLike | None = None,
    ) -> None:
        """
        Create a new instance of the VisualizerComponentMapping encoding.

        Give either `source_kind`, with `source_component` and `selector`, for a mapping with one source,
        or `sources`.

        Example:
        ```python
        VisualizerComponentMapping(
            target="Points2D:positions",
            source_kind=ComponentSourceKind.SourceComponent,
            source_component="position",
        )
        ```

        Parameters
        ----------
        target:
            Target component name which is being mapped to.

            This represents a "slot" on the visualizer.
        source_kind:
            What kind of source to pick.
        source_component:
            The component or column to read, depending on `source_kind`.

            For a source component it defaults to `target` if not specified.
        selector:
            Optional selector string using jq-like syntax to pick a specific field on `source_component`.

            Example: ".x" picks a field called "x" from the `source_component` if present.
        sources:
            Where the values of the target come from.

            With one source, the target reads its values.
            Several source components are combined into one value of the target, in source order.
            See [Combine components](https://rerun.com/docs/visualize/component-mappings#combine-components)
            for the rules of combining.

        Raises
        ------
        ValueError
            If neither `source_kind` nor `sources` is given, or if `sources` is given together with
            `source_kind`, `source_component`, or `selector`.

        """
        from .component_mapping_source import ComponentMappingSource

        if sources is None:
            if source_kind is None:
                raise ValueError("VisualizerComponentMapping needs a source_kind or sources")
            sources = [ComponentMappingSource(source_kind, source=source_component, selector=selector)]
        elif source_kind is not None or source_component is not None or selector is not None:
            raise ValueError(
                "VisualizerComponentMapping takes either sources or source_kind, source_component and selector, not both"
            )
        elif isinstance(sources, ComponentMappingSource):
            sources = [sources]

        self.__attrs_init__(target=target, sources=list(sources))

    @staticmethod
    def column(target: str, column: str, *, selector: str | None = None) -> VisualizerComponentMapping:
        """
        Create a mapping that reads a column of the table the view shows.

        Instance `i` of the target is the value of record `i` of the table.
        This is only available for views that show the records of a table.

        Example:
        ```python
        rr.Points2D.from_fields().visualizer(mappings=[VisualizerComponentMapping.column("Points2D:radii", "size")])
        ```

        Parameters
        ----------
        target:
            Target component name which is being mapped to.
        column:
            The physical name of the column.
        selector:
            Optional selector string using jq-like syntax to pick a specific field on the column.

        """
        from .component_mapping_source import ComponentMappingSource
        from .component_source_kind import ComponentSourceKind
        from .visualizer_component_mapping import VisualizerComponentMapping

        return VisualizerComponentMapping(
            target,
            sources=[ComponentMappingSource(ComponentSourceKind.Column, source=column, selector=selector)],
        )

    @staticmethod
    def columns(target: str, columns: Sequence[str]) -> VisualizerComponentMapping:
        """
        Create a mapping that combines several columns of the table the view shows into the target.

        Instance `i` of the target holds the value of record `i` in every column, in order.
        The target's datatype is a fixed size list with one element per column, like the positions of `Points2D`.

        Example:
        ```python
        rr.Points2D.from_fields().visualizer(
            mappings=[VisualizerComponentMapping.columns("Points2D:positions", ["x", "y"])]
        )
        ```

        Parameters
        ----------
        target:
            Target component name which is being mapped to.
        columns:
            The physical names of the columns, one per element of the target.

        """
        from .component_mapping_source import ComponentMappingSource
        from .component_source_kind import ComponentSourceKind
        from .visualizer_component_mapping import VisualizerComponentMapping

        return VisualizerComponentMapping(
            target,
            sources=[ComponentMappingSource(ComponentSourceKind.Column, source=column) for column in columns],
        )

    @staticmethod
    def native_to_pa_array_override(data: VisualizerComponentMappingArrayLike, data_type: pa.DataType) -> pa.Array:
        from ...encodings import Utf8Batch
        from .component_mapping_source import ComponentMappingSourceBatch
        from .visualizer_component_mapping import VisualizerComponentMapping

        mappings = [data] if isinstance(data, VisualizerComponentMapping) else list(data)

        offsets = [0]
        all_sources: list[ComponentMappingSource] = []
        for mapping in mappings:
            all_sources.extend(mapping.sources)
            offsets.append(len(all_sources))

        sources = pa.ListArray.from_arrays(
            offsets,
            ComponentMappingSourceBatch(all_sources).as_arrow_array(),
            type=data_type.field("sources").type,
        )
        return pa.StructArray.from_arrays(
            [
                Utf8Batch([mapping.target for mapping in mappings]).as_arrow_array(),
                sources,
            ],
            fields=list(data_type),
        )
