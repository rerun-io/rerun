"""Log some random points with color and radii."""

import numpy as np
from numpy.random import default_rng

import rerun as rr
import rerun.blueprint as rrb

rr.init("rerun_example_points2d_random", spawn=True)
rng = default_rng(12345)

positions = rng.uniform(-3, 3, size=[10, 2])
colors = rng.integers(0, 256, size=[10, 3], dtype=np.uint8)
radii = rng.uniform(0, 1, size=[10])

rr.log("random", rr.Points2D(positions, colors=colors, radii=radii))

# Set view bounds:
rr.send_blueprint(
    rrb.Spatial2DView(
        visual_bounds=rrb.VisualBounds2D(x_range=[-4, 4], y_range=[-4, 4])
    )
)
