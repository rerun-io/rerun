"""The `re`robot example from the Log tutorial."""

import json

from websockets.sync.server import ServerConnection, serve

import rerun as rr

rr.init("rerun_example_rerobot", spawn=True)

JOINT_NAMES = ["j1", "j2", "j3", "j4", "j5", "j6"]

# region: series_lines
rr.log("joints", rr.SeriesLines(names=JOINT_NAMES, widths=2), static=True)
# endregion: series_lines

# region: load_urdf
rr.log_file_from_path("rerobot.urdf", static=True)
urdf_tree = rr.urdf.UrdfTree.from_file_path("rerobot.urdf")
# endregion: load_urdf


def handle(ws: ServerConnection) -> None:
    for message in ws:
        obs = json.loads(message)
        if obs["type"] != "obs":
            continue

        # region: time
        rr.set_time("robot_time", duration=obs["t"])
        # endregion: time

        joints = [obs["joints"][name] for name in JOINT_NAMES]
        rr.log("joints", rr.Scalars(joints))

        # region: gripper_scalars
        jaw_angle = obs["gripper"]["jaw_angle"]
        rr.log("gripper/grip", rr.Scalars(obs["gripper"]["grip"]))
        rr.log("gripper/jaw_angle", rr.Scalars(jaw_angle))
        # endregion: gripper_scalars

        # region: animate_urdf
        angles = {
            **obs["joints"],
            "left_finger_joint": jaw_angle,
            "right_finger_joint": -jaw_angle,
        }
        for joint in urdf_tree.joints():
            if joint.name in angles:
                transform = joint.compute_transform(angles[joint.name])
                rr.log("transforms", transform)
        # endregion: animate_urdf


with serve(handle, "127.0.0.1", 9877) as server:
    print("Open https://rerun.com/?stream=9877 to start streaming.")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
