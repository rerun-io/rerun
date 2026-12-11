#![expect(clippy::cast_possible_wrap)]

use rand::prelude::*;
use rerun::{Points3D, TimeColumn};

const NUM_TIMESTAMPS: usize = 4_000;
const NUM_POINTS_PER_TIMESTAMP: usize = 1024 * 128;
const NUM_POINTS: usize = NUM_TIMESTAMPS * NUM_POINTS_PER_TIMESTAMP;

/// Sends a very large chunk using `send_columns`, to make sure we can support encoding and
/// decoding >4GiB of data. Point coordinates are random,so that after compression it s still huge.
///
/// This is more of a test than a benchmark, but it would be a very costly test if ran in debug.
///
/// See <https://github.com/rerun-io/rerun/issues/11516> for more context.
pub fn run(rec: &rerun::RecordingStream) -> anyhow::Result<()> {
    re_tracing::profile_function!();

    let timeline = TimeColumn::new_sequence("times", (0..NUM_TIMESTAMPS as u64).map(|v| v as i64));
    let lengths = std::iter::repeat_n(NUM_POINTS_PER_TIMESTAMP, NUM_TIMESTAMPS).collect::<Vec<_>>();
    let mut rng = SmallRng::seed_from_u64(42);
    let distrib = rand::distr::Uniform::new(0.0_f32, 1.0)?;

    let points: Vec<rerun::Position3D> = (0..NUM_POINTS)
        .map(|_| {
            rerun::Position3D::new(
                rng.sample(distrib),
                rng.sample(distrib),
                rng.sample(distrib),
            )
        })
        .collect();
    let columns = Points3D::new(points).columns(lengths)?;

    rec.send_columns("points", [timeline], columns)?;

    Ok(())
}
