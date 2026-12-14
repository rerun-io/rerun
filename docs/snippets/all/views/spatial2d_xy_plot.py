"""Plot Y against X (not against time) as a line strip in a 2D view."""

import numpy as np

import rerun as rr
import rerun.blueprint as rrb

rr.init("rerun_example_spatial2d_xy_plot", spawn=True)

x = np.linspace(-3.0, 3.0, 200)
y = np.sin(x) * x
rr.log("xy_plot", rr.LineStrips2D([np.column_stack([x, y])]))

# Point Y up and show rulers, like the axes of a plot.
rr.send_blueprint(
    rrb.Spatial2DView(
        origin="xy_plot",
        spatial_information=rrb.SpatialInformation.from_fields(
            axes=rr.components.ViewCoordinates.RUB
        ),
        rulers=rrb.Rulers(visible=True, name_x="x", name_y="y"),
    )
)
