//! The `re`robot example, connecting to a separately-running viewer.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to the viewer running at the default URL.
    let _rec = rerun::RecordingStreamBuilder::new("rerun_example_rerobot")
        .connect_grpc()?;

    // … log data as in the spawn-based example …

    Ok(())
}
