//! Starting point of the Log tutorial: plot the joint angles of `re`robot.

// region: imports
use std::collections::HashMap;
use std::net::TcpListener;
// endregion: imports

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // region: init
    let rec =
        rerun::RecordingStreamBuilder::new("rerun_example_rerobot").spawn()?;
    // endregion: init

    // region: server
    const JOINT_NAMES: [&str; 6] = ["j1", "j2", "j3", "j4", "j5", "j6"];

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

            let joints: HashMap<String, f64> =
                serde_json::from_value(obs["joints"].clone())?;
            rec.log(
                "joints",
                &rerun::Scalars::new(JOINT_NAMES.map(|name| joints[name])),
            )?;
        }
    }
    // endregion: server

    Ok(())
}
