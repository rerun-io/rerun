#![expect(clippy::unwrap_used)] // acceptable in benchmarks

use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};

fn video_load(c: &mut Criterion) {
    let video_path = std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
        .ancestors()
        .nth(3)
        .unwrap()
        .join("tests/assets/video/Big_Buck_Bunny_1080_10s_av1.mp4");
    let video = std::fs::read(video_path).unwrap();
    c.bench_function("video_load", |b| {
        b.iter_batched(
            || {},
            |()| {
                re_video::VideoDataDescription::load_from_bytes(
                    &video,
                    &re_media_type::MediaType::MP4,
                    "Big_Buck_Bunny_1080_10s_av1.mp4",
                )
            },
            criterion::BatchSize::LargeInput,
        );
    });
}

criterion_group!(benches, video_load);
criterion_main!(benches);
