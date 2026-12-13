//! The `re`robot example from the Log tutorial.

use std::collections::HashMap;
use std::net::TcpListener;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rec =
        rerun::RecordingStreamBuilder::new("rerun_example_rerobot").spawn()?;

    const JOINT_NAMES: [&str; 6] = ["j1", "j2", "j3", "j4", "j5", "j6"];

    // region: series_lines
    rec.log_static(
        "joints",
        &rerun::SeriesLines::new()
            .with_names(JOINT_NAMES)
            .with_widths([2.0]),
    )?;
    // endregion: series_lines

    // region: load_urdf
    let urdf_path = "rerobot.urdf";
    rec.log_file_from_path(urdf_path, None, true)?;
    let urdf_tree = rerun::external::re_importer::UrdfTree::from_file_path(
        urdf_path, None,
    )?;
    // endregion: load_urdf

    let listener = TcpListener::bind("127.0.0.1:9877")?;
    println!("Open https://rerun.com/?stream=9877 to start streaming.");
    for stream in listener.incoming() {
        let mut ws = tungstenite::accept(stream?)?;
        while let Ok(message) = ws.read() {
            let tungstenite::Message::Text(text) = message else {
                continue;
            };
            let obs: serde_json::Value = serde_json::from_str(&text)?;
            if obs["type"] != "obs" {
                continue;
            }

            // region: time
            let robot_time: f64 = serde_json::from_value(obs["t"].clone())?;
            rec.set_duration_secs("robot_time", robot_time);
            // endregion: time

            let joints: HashMap<String, f64> =
                serde_json::from_value(obs["joints"].clone())?;
            rec.log(
                "joints",
                &rerun::Scalars::new(JOINT_NAMES.map(|name| joints[name])),
            )?;

            // region: gripper_scalars
            let gripper: HashMap<String, f64> =
                serde_json::from_value(obs["gripper"].clone())?;
            let jaw_angle = gripper["jaw_angle"];
            rec.log("gripper/grip", &rerun::Scalars::single(gripper["grip"]))?;
            rec.log("gripper/jaw_angle", &rerun::Scalars::single(jaw_angle))?;
            // endregion: gripper_scalars

            // region: animate_urdf
            let mut angles = joints;
            angles.insert("left_finger_joint".to_owned(), jaw_angle);
            angles.insert("right_finger_joint".to_owned(), -jaw_angle);
            for joint in urdf_tree.joints() {
                if let Some(&angle) = angles.get(&joint.name) {
                    rec.log(
                        "transforms",
                        &urdf_tree
                            .compute_joint_transform(joint, angle, true)?,
                    )?;
                }
            }
            // endregion: animate_urdf
        }
    }

    Ok(())
}
