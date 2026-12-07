from __future__ import annotations

import pytest
import rerun as rr
from rerun.blueprint.archetypes import VisualizerInstruction
from rerun.blueprint.encodings import (
    ComponentMappingSource,
    ComponentSourceKind,
    VisualizerComponentMapping,
    VisualizerComponentMappingBatch,
)


def test_mappings_serialize_with_a_list_of_sources() -> None:
    visualizer = rr.Points2D.from_fields().visualizer(
        mappings=[
            VisualizerComponentMapping(
                target="Points2D:positions",
                sources=[
                    ComponentMappingSource(ComponentSourceKind.SourceComponent, source="x"),
                    ComponentMappingSource(ComponentSourceKind.SourceComponent, source="y"),
                ],
            ),
            VisualizerComponentMapping(
                target="Points2D:radii",
                source_kind=ComponentSourceKind.SourceComponent,
                source_component="size",
            ),
            VisualizerComponentMapping(
                target="Points2D:colors",
                sources=[ComponentMappingSource(ComponentSourceKind.SourceComponent, source="color", selector=".rgba")],
            ),
            VisualizerComponentMapping(target="Points2D:labels", source_kind=ComponentSourceKind.Default),
        ]
    )
    instruction = VisualizerInstruction(visualizer.visualizer_type, component_map=visualizer.mappings)

    def source(kind: ComponentSourceKind, name: str | None = None, selector: str | None = None) -> dict[str, object]:
        return {"kind": kind.value, "source": name, "selector": selector}

    assert instruction.component_map is not None
    assert instruction.component_map.as_arrow_array().to_pylist() == [
        {
            "target": "Points2D:positions",
            "sources": [
                source(ComponentSourceKind.SourceComponent, "x"),
                source(ComponentSourceKind.SourceComponent, "y"),
            ],
        },
        {
            "target": "Points2D:radii",
            "sources": [source(ComponentSourceKind.SourceComponent, "size")],
        },
        {
            "target": "Points2D:colors",
            "sources": [source(ComponentSourceKind.SourceComponent, "color", ".rgba")],
        },
        {
            "target": "Points2D:labels",
            "sources": [source(ComponentSourceKind.Default)],
        },
    ]


def test_mapping_needs_either_a_source_kind_or_sources() -> None:
    with pytest.raises(ValueError):
        VisualizerComponentMapping(target="Points2D:radii")
    with pytest.raises(ValueError):
        VisualizerComponentMapping(
            target="Points2D:radii",
            source_kind=ComponentSourceKind.SourceComponent,
            sources=[ComponentMappingSource(ComponentSourceKind.SourceComponent, source="size")],
        )


def sources_of(mappings: list[VisualizerComponentMapping]) -> tuple[list[int], list[dict[str, object]]]:
    """The offsets and values of the `sources` list array of a batch of mappings."""
    array = VisualizerComponentMappingBatch(mappings).as_arrow_array()
    sources = array.field("sources")
    return sources.offsets.to_pylist(), sources.values.to_pylist()


def test_batch_of_mappings_with_different_source_counts() -> None:
    mappings = [
        VisualizerComponentMapping(
            target="Points2D:positions",
            sources=[
                ComponentMappingSource(ComponentSourceKind.SourceComponent, source="position"),
                ComponentMappingSource(ComponentSourceKind.Override),
            ],
        ),
        VisualizerComponentMapping(target="Points2D:radii", sources=[]),
        VisualizerComponentMapping(target="Points2D:colors", source_kind=ComponentSourceKind.Default),
    ]

    assert sources_of(mappings) == (
        [0, 2, 2, 3],
        [
            {"kind": ComponentSourceKind.SourceComponent.value, "source": "position", "selector": None},
            {"kind": ComponentSourceKind.Override.value, "source": None, "selector": None},
            {"kind": ComponentSourceKind.Default.value, "source": None, "selector": None},
        ],
    )
    assert VisualizerComponentMappingBatch(mappings).as_arrow_array().field("target").to_pylist() == [
        "Points2D:positions",
        "Points2D:radii",
        "Points2D:colors",
    ]


def test_column_mappings() -> None:
    mappings = [
        VisualizerComponentMapping.columns("Points2D:positions", ["x", "y"]),
        VisualizerComponentMapping.column("Points2D:colors", "color", selector=".rgba"),
    ]
    instruction = VisualizerInstruction("Points2D", component_map=mappings)

    def column(name: str, selector: str | None = None) -> dict[str, object]:
        return {"kind": ComponentSourceKind.Column.value, "source": name, "selector": selector}

    assert instruction.component_map is not None
    assert instruction.component_map.as_arrow_array().to_pylist() == [
        {"target": "Points2D:positions", "sources": [column("x"), column("y")]},
        {"target": "Points2D:colors", "sources": [column("color", ".rgba")]},
    ]
