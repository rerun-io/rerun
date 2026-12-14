"""
Evaluates locomotion policies in MuJoCo and records every episode with Rerun.

Each policy walks a Unitree G1 humanoid forward while we push it from every side.
Each episode is saved as one RRD, with its outcome stored as recording properties.
The RRDs are then loaded as a dataset to compute the success rate per policy and push direction,
and to find the episodes worth looking at in the Rerun Viewer.
"""

from __future__ import annotations

import argparse
import time
from dataclasses import dataclass
from pathlib import Path

import mujoco
import numpy as np
import onnxruntime as ort
from datafusion import col, lit
from datafusion import functions as F

import rerun as rr
import rerun.blueprint as rrb
from rerun.mjcf import MjcfTree

EXAMPLE_DIR = Path(__file__).parent
SCENE_XML = EXAMPLE_DIR / "models" / "scene.xml"
POLICY_DIR = EXAMPLE_DIR / "models" / "policies"
OUTPUT_DIR = EXAMPLE_DIR / "output"
EPISODE_DIR = OUTPUT_DIR / "episodes"
MODEL_RRD = OUTPUT_DIR / "g1_model.rrd"

APPLICATION_ID = "rerun_example_mujoco_policy_eval"
DATASET_NAME = "g1_push_recovery"

CONTROL_DT = 0.02
EPISODE_SECONDS = 8.0
COMMANDED_VELOCITY = np.array([1.0, 0.0, 0.0])  # Forward, sideways, and yaw.
PUSH_SECONDS = 0.2
PUSH_WINDOW_SECONDS = (2.0, 5.0)  # The push starts at a random moment in this window.
FALLEN_UP_Z = 0.3  # The robot has fallen once its up axis tilts more than ~70° away from vertical.


@dataclass
class Policy:
    """A policy exported by mjlab, bound to the joints of the MuJoCo model it drives."""

    name: str
    session: ort.InferenceSession
    joint_names: list[str]
    default_joint_pos: np.ndarray
    action_scale: np.ndarray

    # The policy has its own joint order, which is not MuJoCo's: these map it to MuJoCo's indices.
    qpos_ids: list[int]
    qvel_ids: list[int]
    actuator_ids: list[int]

    @staticmethod
    def load(onnx_path: Path, model: mujoco.MjModel) -> Policy:
        session = ort.InferenceSession(onnx_path, providers=["CPUExecutionProvider"])
        metadata = session.get_modelmeta().custom_metadata_map
        joint_names = [f"robot/{name}" for name in metadata["joint_names"].split(",")]
        return Policy(
            name=onnx_path.stem,
            session=session,
            joint_names=joint_names,
            default_joint_pos=np.array(metadata["default_joint_pos"].split(","), dtype=float),
            action_scale=np.array(metadata["action_scale"].split(","), dtype=float),
            qpos_ids=[model.joint(name).qposadr[0] for name in joint_names],
            qvel_ids=[model.joint(name).dofadr[0] for name in joint_names],
            actuator_ids=[model.actuator(name).id for name in joint_names],
        )

    def act(self, data: mujoco.MjData, last_action: np.ndarray) -> np.ndarray:
        """Runs the policy on the current state, and sets the joint targets it outputs.

        Parameters
        ----------
        data:
            Simulation state. The joint targets are written to its `ctrl`.
        last_action:
            Action output by the previous call, part of the observation.
        """
        # The observation layout the policy was trained with in mjlab.
        gravity = data.body("robot/pelvis").xmat.reshape(3, 3).T @ np.array([0.0, 0.0, -1.0])
        observation = np.hstack([
            data.sensor("robot/imu_lin_vel").data,
            data.sensor("robot/imu_ang_vel").data,
            gravity,
            data.qpos[self.qpos_ids] - self.default_joint_pos,
            data.qvel[self.qvel_ids],
            last_action,
            COMMANDED_VELOCITY,
        ]).astype(np.float32)

        action: np.ndarray = np.asarray(self.session.run(["actions"], {"obs": observation[None]})[0])[0]
        data.ctrl[self.actuator_ids] = self.default_joint_pos + self.action_scale * action
        return action


@dataclass
class Episode:
    """The trajectory of one rollout, with one row per control step."""

    policy: Policy
    push_force: float
    push_direction: float  # In degrees: 0 pushes the robot the way it walks, 90 to its left.
    seed: int
    push: np.ndarray  # The force of the push, in world coordinates.

    times: np.ndarray
    qpos: np.ndarray
    torso_com: np.ndarray  # Where MuJoCo applies the push.
    actions: np.ndarray
    forward_velocity: np.ndarray
    up_z: np.ndarray
    pushing: np.ndarray

    @property
    def name(self) -> str:
        return f"{self.policy.name}_push_{self.push_force:03.0f}N_{self.push_direction:03.0f}deg_seed_{self.seed}"

    @property
    def success(self) -> bool:
        return bool(self.up_z[-1] >= FALLEN_UP_Z)

    @property
    def tracking_error(self) -> float:
        return float(np.mean(np.abs(self.forward_velocity - COMMANDED_VELOCITY[0])))


def rollout(model: mujoco.MjModel, policy: Policy, push_force: float, push_direction: float, seed: int) -> Episode:
    """Walks forward until the episode ends or the robot falls, with one push at a random moment.

    Parameters
    ----------
    model:
        MuJoCo model to simulate.
    policy:
        Policy that controls the robot.
    push_force:
        Magnitude of the push, in newtons.
    push_direction:
        Direction of the push in degrees, relative to where the robot faces when the push starts.
    seed:
        Seed for the random start time of the push; the same seed gives every policy the same push.
    """
    push_start = np.random.default_rng(seed).uniform(*PUSH_WINDOW_SECONDS)
    push = np.zeros(3)

    data = mujoco.MjData(model)
    mujoco.mj_resetDataKeyframe(model, data, model.keyframe("init_state").id)
    mujoco.mj_forward(model, data)
    torso = model.body("robot/torso_link").id
    substeps = round(CONTROL_DT / model.opt.timestep)

    action = np.zeros(len(policy.joint_names), dtype=np.float32)
    times, qpos, torso_com, actions, forward_velocity, up_z = [], [], [], [], [], []
    pushing: list[bool] = []

    for step in range(round(EPISODE_SECONDS / CONTROL_DT)):
        was_pushing = bool(pushing) and pushing[-1]
        is_pushing = push_start <= step * CONTROL_DT < push_start + PUSH_SECONDS
        if is_pushing and not was_pushing:
            # The direction is relative to where the robot faces when the push starts.
            facing = data.body("robot/pelvis").xmat.reshape(3, 3)[:, 0]
            angle = np.arctan2(facing[1], facing[0]) + np.radians(push_direction)
            push = push_force * np.array([np.cos(angle), np.sin(angle), 0.0])
        action = policy.act(data, action)
        data.xfrc_applied[torso, :3] = push if is_pushing else 0.0
        mujoco.mj_step(model, data, substeps)

        times.append(data.time)
        qpos.append(data.qpos.copy())
        torso_com.append(data.xipos[torso].copy())
        actions.append(action)
        forward_velocity.append(data.sensor("robot/imu_lin_vel").data[0])
        up_z.append(data.sensor("robot/imu_upvector").data[2])
        pushing.append(is_pushing)

        if up_z[-1] < FALLEN_UP_Z:
            break

    return Episode(
        policy=policy,
        push_force=push_force,
        push_direction=push_direction,
        seed=seed,
        push=push,
        times=np.array(times),
        qpos=np.array(qpos),
        torso_com=np.array(torso_com),
        actions=np.array(actions),
        forward_velocity=np.array(forward_velocity),
        up_z=np.array(up_z),
        pushing=np.array(pushing),
    )


def blueprint(mjcf: MjcfTree) -> rrb.Blueprint:
    """A 3D view that follows the robot, next to plots of what the policy sees and does."""
    return rrb.Blueprint(
        rrb.Horizontal(
            rrb.Spatial3DView(
                name="G1",
                # Hide collision geoms: MJCF does not mark them, so the importer picks them by geom group.
                contents=["+ /**", f"- /{rr.escape_entity_path_part(mjcf.name)}/collision_geometries/**"],
                eye_controls=rrb.EyeControls3D(
                    position=[2.0, -2.5, 1.4],
                    look_target=[0.0, 0.0, 0.7],
                    tracking_entity=mjcf.get_visual_geometry_paths("robot/torso_link")[0],
                ),
            ),
            rrb.Vertical(
                rrb.TimeSeriesView(
                    name="Forward velocity",
                    origin="/velocity",
                    plot_legend=rrb.PlotLegend(corner=rrb.Corner2D.LeftTop),
                ),
                rrb.TimeSeriesView(name="Upright", origin="/upright", plot_legend=rrb.PlotLegend(visible=False)),
                rrb.TimeSeriesView(name="Policy actions", origin="/action", plot_legend=rrb.PlotLegend(visible=False)),
            ),
            column_shares=[3, 2],
        ),
        collapse_panels=True,
    )


def log_model(mjcf: MjcfTree) -> None:
    """Saves the robot's meshes and static frames once, to be registered as an asset shared by every episode."""
    with rr.RecordingStream(APPLICATION_ID, recording_id="g1_model") as rec:
        rec.save(MODEL_RRD)
        mjcf.log_to_recording(rec)


def log_episode(
    episode: Episode, model: mujoco.MjModel, mjcf: MjcfTree, rrd_path: Path, *, include_model: bool = False
) -> None:
    """Saves one episode as an RRD, by default without the robot model: that comes from the dataset's asset.

    Parameters
    ----------
    episode:
        Episode to save.
    model:
        MuJoCo model the episode was simulated with.
    mjcf:
        MJCF tree of the robot, used for logging its motion.
    rrd_path:
        Path of the RRD file to write.
    include_model:
        Whether to also log the robot model into the RRD.
    """
    # A recording per episode, in the same application: every RRD becomes a segment of one dataset.
    with rr.RecordingStream(APPLICATION_ID, recording_id=episode.name) as rec:
        rec.save(rrd_path)
        rec.send_blueprint(blueprint(mjcf))
        rec.send_recording_name(episode.name)
        if include_model:
            mjcf.log_to_recording(rec)

        log_outcome(rec, episode)
        log_robot_motion(rec, episode, model, mjcf)
        log_signals(rec, episode)
        log_push(rec, episode)

        if not episode.success:
            rec.set_time("sim_time", duration=float(episode.times[-1]))
            rec.log("events", rr.TextLog("The robot fell over", level=rr.TextLogLevel.ERROR))


def log_outcome(rec: rr.RecordingStream, episode: Episode) -> None:
    """Stores the outcome as recording properties, which become columns of the dataset's segment table.

    Parameters
    ----------
    rec:
        Recording to log to.
    episode:
        Episode whose outcome is stored.
    """
    rec.send_property(
        "episode",
        rr.AnyValues(
            policy=episode.policy.name,
            push_force=episode.push_force,
            push_direction=episode.push_direction,
            seed=episode.seed,
            success=episode.success,
            survived_seconds=round(float(episode.times[-1]), 2),
            tracking_error=round(episode.tracking_error, 3),
        ),
    )


def log_robot_motion(rec: rr.RecordingStream, episode: Episode, model: mujoco.MjModel, mjcf: MjcfTree) -> None:
    """Moves the bodies of the MJCF model through the whole episode, straight from MuJoCo's `qpos`.

    Parameters
    ----------
    rec:
        Recording to log to.
    episode:
        Episode whose joint positions are logged.
    model:
        MuJoCo model, used to look up each joint's `qpos` address.
    mjcf:
        MJCF tree of the robot.
    """
    times = rr.TimeColumn("sim_time", duration=episode.times)

    for joint in mjcf.joints():
        start = model.joint(joint.name).qposadr[0]
        rec.send_columns(
            "tf",
            indexes=[times],
            columns=joint.compute_transform_columns(episode.qpos[:, start : start + joint.num_values], clamp=False),
        )


def log_signals(rec: rr.RecordingStream, episode: Episode) -> None:
    """Plots the velocity, uprightness, and policy actions over the episode.

    Parameters
    ----------
    rec:
        Recording to log to.
    episode:
        Episode whose signals are plotted.
    """
    times = rr.TimeColumn("sim_time", duration=episode.times)
    num_steps = len(episode.times)
    joint_names = [name.removeprefix("robot/") for name in episode.policy.joint_names]

    rec.log("velocity/commanded", rr.SeriesLines(colors=[120, 120, 120], names="commanded"), static=True)
    rec.log("velocity/measured", rr.SeriesLines(names="measured"), static=True)
    rec.log("action", rr.SeriesLines(names=joint_names), static=True)

    rec.send_columns(
        "velocity/commanded",
        indexes=[times],
        columns=rr.Scalars.columns(scalars=np.full(num_steps, COMMANDED_VELOCITY[0])),
    )
    rec.send_columns("velocity/measured", indexes=[times], columns=rr.Scalars.columns(scalars=episode.forward_velocity))
    rec.send_columns("upright", indexes=[times], columns=rr.Scalars.columns(scalars=episode.up_z))
    rec.send_columns(
        "action",
        indexes=[times],
        columns=rr.Scalars.columns(scalars=episode.actions.ravel()).partition([len(joint_names)] * num_steps),
    )


def log_push(rec: rr.RecordingStream, episode: Episode) -> None:
    """Draws the push as an arrow at the torso's center of mass, for as long as it lasts.

    Parameters
    ----------
    rec:
        Recording to log to.
    episode:
        Episode whose push is drawn.
    """
    if episode.push_force == 0.0 or not episode.pushing.any():
        return
    num_pushing = int(episode.pushing.sum())

    rec.log("push", rr.CoordinateFrame("world"), static=True)
    rec.send_columns(
        "push",
        indexes=[rr.TimeColumn("sim_time", duration=episode.times[episode.pushing])],
        columns=rr.Arrows3D.columns(
            vectors=[episode.push / 300.0] * num_pushing,  # A 300 N push is drawn 1 m long.
            origins=episode.torso_com[episode.pushing],
            colors=[[255, 80, 60]] * num_pushing,
        ),
    )
    rec.set_time("sim_time", duration=float(episode.times[episode.pushing][-1]) + CONTROL_DT)
    rec.log("push", rr.Clear())


def run_episodes(push_forces: list[float], num_directions: int, num_seeds: int, preview_rrd: Path | None) -> None:
    """Rolls out every policy for every push and saves each episode as an RRD.

    Parameters
    ----------
    push_forces:
        Push magnitudes to evaluate, in newtons.
    num_directions:
        Number of evenly spaced push directions per magnitude.
    num_seeds:
        Number of seeds per policy, force and direction.
    preview_rrd:
        If not `None`, path of an RRD that also receives the first episode together with the robot model.
    """
    EPISODE_DIR.mkdir(parents=True, exist_ok=True)
    for stale_rrd in EPISODE_DIR.glob("*.rrd"):
        stale_rrd.unlink()

    model = mujoco.MjModel.from_xml_path(str(SCENE_XML))

    mjcf = MjcfTree.from_file_path(SCENE_XML)
    log_model(mjcf)

    for onnx_path in sorted(POLICY_DIR.glob("*.onnx")):
        policy = Policy.load(onnx_path, model)
        for push_force in push_forces:
            for push_direction in np.arange(num_directions) * 360.0 / num_directions:
                # For a given seed, every policy gets the same push.
                for seed in range(num_seeds):
                    episode = rollout(model, policy, push_force, float(push_direction), seed)
                    log_episode(episode, model, mjcf, EPISODE_DIR / f"{episode.name}.rrd")
                    if preview_rrd is not None:
                        log_episode(episode, model, mjcf, preview_rrd, include_model=True)
                        preview_rrd = None
                    print(f"{episode.name}: {'ok' if episode.success else 'fell'}")


def report(*, serve: bool) -> None:
    """Loads the episodes as a dataset, summarizes the evaluation from their properties, and serves the dataset."""
    with rr.server.Server(host="127.0.0.1", datasets={DATASET_NAME: EPISODE_DIR}) as server:
        dataset = server.client().get_dataset(DATASET_NAME)
        # On hosted Rerun DB, connect to it instead:
        # dataset = rr.catalog.CatalogClient("rerun://api.<stack>.cloud.rerun.io").get_dataset(DATASET_NAME)

        # The meshes are most of the data and identical in every episode: the Viewer loads this asset with each episode.
        dataset.register_asset(MODEL_RRD.absolute().as_uri())

        episodes = dataset.segment_table().select(
            col("rerun_segment_id").alias("episode"),
            col("property:episode:policy")[0].alias("policy"),
            col("property:episode:push_force")[0].alias("push_force"),
            col("property:episode:push_direction")[0].alias("push_direction"),
            col("property:episode:seed")[0].alias("seed"),
            col("property:episode:success")[0].alias("success"),
            col("property:episode:survived_seconds")[0].alias("survived_seconds"),
            col("property:episode:tracking_error")[0].alias("tracking_error"),
        )
        success = col("success").cast(float)

        print("\nSuccess rate per policy, overall and per push direction:")
        print("(0° pushes the robot the way it walks, 90° to its left)")
        directions = sorted(episodes.select("push_direction").distinct().to_pydict()["push_direction"])
        summary = episodes.aggregate(
            [col("policy")],
            [
                F.round(F.avg(success), lit(2)).alias("overall"),
                *[
                    F.round(F.avg(success, filter=col("push_direction") == lit(direction)), lit(2)).alias(
                        f"{direction:.0f}°"
                    )
                    for direction in directions
                ],
            ],
        ).sort(col("policy"))
        print(summary)

        print("\nFalls, each next to the best recovery from the same push:")
        same_push = ["push_force", "push_direction", "seed"]
        recovered = episodes.filter(col("success")).select(
            col("episode").alias("recovered_episode"),
            col("tracking_error").alias("recovered_tracking_error"),
            *[col(name).alias(f"recovered_{name}") for name in same_push],
        )
        falls = (
            episodes
            .filter(~col("success"))
            .join(recovered, how="left", left_on=same_push, right_on=[f"recovered_{name}" for name in same_push])
            .aggregate(
                [col("policy"), col("push_direction"), col("seed"), col("survived_seconds"), col("episode")],
                # A fall can match several recoveries: keep the one that held the commanded velocity best.
                [
                    F.first_value(col("recovered_episode"), order_by=col("recovered_tracking_error").sort()).alias(
                        "recovered_episode"
                    )
                ],
            )
            .sort(col("policy"), col("push_direction"), col("seed"))
        )
        print(falls.drop("episode"))

        print("\nOpen a fall together with a recovery from the same push:")
        for fall in falls.filter(col("recovered_episode").is_not_null()).limit(3).to_pylist():
            print(f"rerun {dataset.segment_url(fall['episode'])} {dataset.segment_url(fall['recovered_episode'])}")

        if not serve:
            return

        print(f"\nBrowse every episode with `rerun {server.url()}`. Press Ctrl-C to stop the server.")
        try:
            while True:
                time.sleep(1.0)
        except KeyboardInterrupt:
            pass


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--push-forces",
        type=float,
        nargs="+",
        default=[200.0],
        help="Push strengths to evaluate, in newtons.",
    )
    parser.add_argument("--directions", type=int, default=8, help="Number of push directions, spread evenly.")
    parser.add_argument("--seeds", type=int, default=2, help="Number of episodes per push strength and direction.")
    parser.add_argument("--report-only", action="store_true", help="Skip the rollouts and query the saved episodes.")
    parser.add_argument("--no-serve", action="store_true", help="Exit after the report instead of serving the dataset.")
    parser.add_argument("--save", type=Path, help="Also save the first episode to this RRD, with the robot model.")
    args = parser.parse_args()

    if not args.report_only:
        run_episodes(args.push_forces, args.directions, args.seeds, args.save)
    report(serve=not args.no_serve)


if __name__ == "__main__":
    main()
