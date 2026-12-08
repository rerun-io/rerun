# `re`robot episodes

Three short recordings of `re`robot, the six-axis robot on the [Rerun homepage](https://rerun.com).
The Data processing tutorial (`docs/content/process/tutorial.md`) downloads them, and `docs/snippets/all/tutorials/rerobot_query.py` reads them from here.

Each episode was logged from the robot's live stream with the Rerun SDK, saved to a file, and run through `rerun rrd optimize`.
The recording IDs are `episode_1`, `episode_2` and `episode_3`, and the episodes hold 4, 6 and 9 grasps.
