"""Generate the recording and blueprint for the view queries demo."""

from math import cos, pi, sin
from pathlib import Path

import rerun as rr
import rerun.blueprint as rrb

rr.init("rerun_example_view_color_swatches")
amber = rr.Points3D.from_fields(colors=[255, 191, 0])
views = [
    rrb.Spatial3DView(name="View A", origin="/lidar", defaults=[amber]),
    rrb.Spatial3DView(
        name="View B",
        origin="/lidar",
        defaults=[amber],
        overrides={"/lidar/points": [rr.Points3D.from_fields(colors=[0, 0, 255]).visualizer()]},
    ),
]
path = Path(__file__).parent / "public" / "view_queries.rrd"
path.parent.mkdir(exist_ok=True)
rr.save(path, default_blueprint=rrb.Blueprint(rrb.Horizontal(*views)))
for frame in range(120):
    rr.set_time("frame", sequence=frame)
    phase = frame * 2 * pi / 120
    positions = [(cos(i / 8 + phase), sin(i / 8 + phase), i / 32) for i in range(128)]
    rr.log("/lidar/points", rr.Points3D(positions, radii=0.06))
