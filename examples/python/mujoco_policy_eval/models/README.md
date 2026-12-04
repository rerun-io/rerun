- `scene.xml` and `assets/`: the scene of the `Mjlab-Velocity-Flat-Unitree-G1` task of [mjlab](https://github.com/mujocolab/mjlab) (Apache-2.0), exported with `uv run export-scene Mjlab-Velocity-Flat-Unitree-G1`.
  The simulation options of the task are added as an `<option>` element, since the export leaves them out.
  The ground plane is given a finite size so the Viewer can show it, which MuJoCo only uses for rendering.
  The Unitree G1 model in it comes from [MuJoCo Menagerie](https://github.com/google-deepmind/mujoco_menagerie/tree/main/unitree_g1) (BSD-3-Clause).
- `policies/`: policies trained for 7,500 iterations on variants of that task, as the ONNX files mjlab exports.
  The variants differ in the largest commanded forward speed, and the largest sideways and forward speed of the kicks the robot gets during training.

  | Policy | Commanded speed | Kick |
  | --- | --- | --- |
  | `baseline` | 1 m/s | 0.5 m/s |
  | `stronger_kicks` | 1 m/s | 1 m/s |
  | `faster_commands` | 3 m/s | 0.5 m/s |
  | `both` | 3 m/s | 1 m/s |
