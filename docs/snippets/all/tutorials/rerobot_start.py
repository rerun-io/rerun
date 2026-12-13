"""Starting point of the Log tutorial: plot the joint angles of `re`robot."""

# region: imports
import json

from websockets.sync.server import ServerConnection, serve

import rerun as rr

# endregion: imports

# region: init
rr.init("rerun_example_rerobot", spawn=True)
# endregion: init

# region: server
JOINT_NAMES = ["j1", "j2", "j3", "j4", "j5", "j6"]


def handle(ws: ServerConnection) -> None:
    for message in ws:
        obs = json.loads(message)
        if obs["type"] != "obs":
            continue

        joints = [obs["joints"][name] for name in JOINT_NAMES]
        rr.log("joints", rr.Scalars(joints))


with serve(handle, "127.0.0.1", 9877) as server:
    print("Open https://rerun.com/?stream=9877 to start streaming.")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
# endregion: server
