"""Combine two scalar components into 2D positions with a component mapping."""

import rerun as rr
import rerun.blueprint as rrb
from rerun.blueprint.encodings import (
    ComponentMappingSource,
    ComponentSourceKind,
    VisualizerComponentMapping,
)

rr.init("rerun_example_combined_component_mapping", spawn=True)

# region: combined_mapping
rr.log(
    "points",
    rr.DynamicArchetype(
        archetype="coordinates", components={"x": [0.0, 1.0], "y": [1.0, 0.0]}
    ),
)

rr.send_blueprint(
    rrb.Blueprint(
        rrb.Spatial2DView(
            origin="/",
            overrides={
                "points": rr.Points2D.from_fields().visualizer(
                    mappings=[
                        VisualizerComponentMapping(
                            "Points2D:positions",
                            sources=[
                                ComponentMappingSource(
                                    ComponentSourceKind.SourceComponent,
                                    source="coordinates:x",
                                ),
                                ComponentMappingSource(
                                    ComponentSourceKind.SourceComponent,
                                    source="coordinates:y",
                                ),
                            ],
                        )
                    ]
                )
            },
        )
    )
)
# endregion: combined_mapping
