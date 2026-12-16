#!/usr/bin/env python3
"""Read recording data from a custom web view with `latestAt`, using the published nuScenes recording."""

from __future__ import annotations

from pathlib import Path

import rerun as rr
import rerun.blueprint as rrb

RECORDING_URL = "https://app.rerun.io/version/latest/examples/nuscenes_dataset.rrd"
APPLICATION_ID = "rerun_example_nuscenes"

CAMERAS = ["CAM_FRONT_LEFT", "CAM_FRONT", "CAM_FRONT_RIGHT", "CAM_BACK_LEFT", "CAM_BACK", "CAM_BACK_RIGHT"]


def blueprint() -> rrb.Blueprint:
    """Adapted from `examples/python/nuscenes_dataset/nuscenes_dataset/__main__.py` to add a web view on the right."""

    def read_asset(extension: str) -> str:
        return Path(__file__).with_name(f"custom_web_view.{extension}").read_text(encoding="utf-8")

    html = f"""<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><style>{read_asset("css")}</style></head>
<body class="empty">
  {read_asset("html")}
  <script type="module">{read_asset("js")}</script>
</body>
</html>"""

    camera_views = [
        rrb.Spatial2DView(
            name=camera,
            origin=f"world/ego_vehicle/{camera}",
            contents=["$origin/**", "world/anns"],
            overrides={"world/anns": rr.Boxes3D.from_fields(fill_mode="majorwireframe")},
        )
        for camera in CAMERAS
    ]
    return rrb.Blueprint(
        rrb.Horizontal(
            rrb.Vertical(
                rrb.Horizontal(
                    rrb.Spatial3DView(
                        name="3D",
                        origin="world",
                        defaults=[rr.Pinhole.from_fields(image_plane_distance=5.0)],
                        overrides={"world/anns": rr.Boxes3D(fill_mode="solid")},
                    ),
                    rrb.MapView(
                        origin="world",
                        name="Map",
                        zoom=rrb.archetypes.MapZoom(18.0),
                        background=rrb.archetypes.MapBackground(rrb.components.MapProvider.OpenStreetMap),
                    ),
                    column_shares=[2, 1],
                ),
                rrb.Horizontal(*camera_views),
                row_shares=[4, 1],
            ),
            rrb.WebView(name="Drive stats", content=rrb.WebViewContent(html=html)),
            column_shares=[5, 2],
        ),
        rrb.BlueprintPanel(state="collapsed"),
        rrb.SelectionPanel(state="collapsed"),
        rrb.TimePanel(timeline="timestamp", state="collapsed"),
    )


def main() -> None:
    viewer = rr.Viewer.spawn()
    print("Opening the nuScenes recording…", flush=True)
    viewer.open(RECORDING_URL)
    print("Applying the Drive stats blueprint…")
    blueprint().connect_grpc(APPLICATION_ID, url=viewer.url)


if __name__ == "__main__":
    main()
