"""The `re`robot example, connecting to a separately-running viewer."""

import rerun as rr

rr.init("rerun_example_rerobot")
rr.connect_grpc()  # connect to the viewer running at the default URL

# … log data as in the spawn-based example …
