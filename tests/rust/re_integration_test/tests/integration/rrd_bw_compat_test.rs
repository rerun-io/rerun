//! Integration test: load example .rrd files from the previous release into the current viewer.
//!
//! This catches backward-compatibility regressions for both recording data and blueprints.
//! The previous release version is derived from the workspace `CARGO_PKG_VERSION`.

use egui::Role;
use egui_kittest::SnapshotResults;
use egui_kittest::kittest::Queryable as _;
use futures::StreamExt as _;
use re_integration_test::HarnessExt as _;
use re_integration_test::ViewerHarnessExt as _;
use re_viewer::external::re_log_types::TimelineName;
use re_viewer::external::re_ui::notifications::NotificationLevel;
use re_viewer::viewer_test_utils::{self, HarnessOptions};
use re_viewer::{SystemCommand, SystemCommandSender as _};
use re_viewer_context::TimeControlCommand;
use std::io::Write as _;
use std::path::Path;

/// Maximum number of concurrent downloads.
const DOWNLOAD_CONCURRENCY: usize = 8;

/// Prefix used for in-flight download temp files in the cache directory.
const DOWNLOAD_TEMP_PREFIX: &str = ".rrd-download-";

/// A `major.minor` version, without the patch.
#[derive(Clone, Copy)]
struct MinorVersion {
    major: u32,
    minor: u32,
}

/// Derive previous minor version from `CARGO_PKG_VERSION`.
///
/// E.g., `"0.32.0-alpha.1+dev"` → `0.31`.
fn previous_minor_version() -> MinorVersion {
    let version = env!("CARGO_PKG_VERSION"); // e.g. "0.32.0-alpha.1+dev"
    let parts: Vec<&str> = version.split('.').collect();
    let major: u32 = parts[0].parse().expect("failed to parse major version");
    let minor: u32 = parts[1].parse().expect("failed to parse minor version");
    assert!(
        minor > 0,
        "Cannot derive previous version from minor=0 (version={version})"
    );
    MinorVersion {
        major,
        minor: minor - 1,
    }
}

/// Probe `app.rerun.io` to find the latest patch for a given `major.minor`.
///
/// Tries `major.minor.0`, `major.minor.1`, … until a HEAD request returns 404.
#[expect(clippy::disallowed_methods)] // The downloads use a client of their own.
async fn resolve_latest_patch(client: &reqwest::Client, major: u32, minor: u32) -> String {
    let mut patch = 0u32;
    loop {
        let next = patch + 1;
        let version = format!("{major}.{minor}.{next}");
        let url = format!("https://app.rerun.io/version/{version}/examples/plots.rrd");
        match client.head(&url).send().await {
            Ok(resp) if resp.status().is_success() => patch = next,
            _ => break,
        }
    }
    format!("{major}.{minor}.{patch}")
}

/// Notification messages that are expected to be triggered by at least one example.
///
/// The test fails if any of these is never triggered, so that entries are removed
/// from this list once the underlying issue is fixed.
const EXPECTED_NOTIFICATIONS: &[&str] = &[];

/// Examples whose heuristic-generated blueprints art unstable in some way.
///
/// For these, "Reset blueprint" will be called once after everything loads.
const UNSTABLE_BLUEPRINT_EXAMPLES: &[&str] = &[
    // `segmentation/rgb_scaled` vs `segmentation` have different image sizes;
    // depending on arrival order the heuristic either splits them into two views
    // or groups them into one.
    "detect_and_track_objects",
];

/// Examples which are completely nondeterministic, snapshots will be skipped.
const NONDETERMINISTIC_EXAMPLES: &[&str] = &[
    // The graphs are physics based and vary every reload
    "graphs",
];

/// Examples that contain a `MapView` whose OSM tiles can change as OSM updates.
///
/// We mask the map view's pane so the snapshot stays stable.
const MAP_VIEW_EXAMPLES: &[&str] = &[
    // Uses `rrb.MapView(name="MapView", …)`.
    "nuscenes_dataset",
];

/// Examples whose snapshots need a higher per-pixel threshold on macOS/Windows.
const HIGH_THRESHOLD_TESTS: &[&str] = &[
    // Small but consistent rendering diff on macOS.
    "rgbd",
    // Photogrammetry mesh rendering diverges noticeably on macOS.
    "open_photogrammetry_format",
    // The transparent gripper is slightly flakey
    "animated_urdf",
];

/// Examples whose snapshots differ from the Linux snapshot on more pixels than the default on
/// macOS, with the number of failing pixels to allow there.
const MACOS_MAX_FAILED_PIXELS: &[(&str, usize)] = &[
    // Point cloud and mesh edge pixels rasterize differently on macOS.
    ("arkit_scenes", 130),
];

/// The size of the viewer window we take the snapshots of.
const WINDOW_SIZE: egui::Vec2 = egui::vec2(1024.0, 768.0);

/// Height in points of the bottom strip we mask to hide the collapsed time-control bar.
///
/// The bar renders a timeline track whose playhead and ticks are positioned by time value.
/// On the `log_time` timeline those values are wall-clock based, so they drift between runs.
/// The collapsed bar is 32 points tall. We mask a little extra to also cover the playhead
/// marker, which pokes slightly above the track.
const TIME_BAR_MASK_HEIGHT: f32 = 40.0;

/// An entry from the examples manifest hosted at `app.rerun.io`.
#[derive(serde::Deserialize)]
struct ManifestEntry {
    name: String,
    rrd_url: String,
}

/// Fetch the example manifest for a given version from `app.rerun.io`.
///
/// This returns only the stable examples shown on `rerun.io/viewer`.
#[expect(clippy::disallowed_methods)] // The downloads use a client of their own.
async fn fetch_example_manifest(client: &reqwest::Client, version: &str) -> Vec<ManifestEntry> {
    let url = format!("https://app.rerun.io/version/{version}/examples_manifest.json");
    let resp = client
        .get(&url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .unwrap_or_else(|err| panic!("Failed to fetch example manifest at {url}: {err}"));
    resp.json()
        .await
        .unwrap_or_else(|err| panic!("Failed to parse example manifest: {err}"))
}

/// Download a URL to a local path, streaming chunks to disk.
///
/// Writes go to a sibling temp file that is `fsync`'d and then renamed into place,
/// so a partial download from an aborted run can never be observed at `path`.
#[expect(clippy::disallowed_methods)] // The downloads use a client of their own.
async fn download(client: &reqwest::Client, url: &str, path: &Path) {
    let mut resp = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .unwrap_or_else(|err| panic!("Failed to download {url}: {err}"));
    // NOTE: We currently store `gzip`-ed versions on GCS, so this will always be `None`.
    // If we ever decide to store and serve them unzipped, we'd benefit from additional
    // checks, so I think it is worth leaving in.
    let expected_len = resp.content_length();
    let parent_dir = path
        .parent()
        .unwrap_or_else(|| panic!("Cannot determine parent of {path:?}"));
    let mut tmp = tempfile::Builder::new()
        .prefix(DOWNLOAD_TEMP_PREFIX)
        .tempfile_in(parent_dir)
        .unwrap_or_else(|err| panic!("Failed to create temp file in {parent_dir:?}: {err}"));
    let mut written: u64 = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .unwrap_or_else(|err| panic!("Failed to read from {url}: {err}"))
    {
        tmp.write_all(&chunk)
            .unwrap_or_else(|err| panic!("Failed to write to temp file for {path:?}: {err}"));
        written += chunk.len() as u64;
    }
    tmp.as_file()
        .sync_all()
        .unwrap_or_else(|err| panic!("Failed to sync temp file for {path:?}: {err}"));
    if let Some(expected) = expected_len {
        assert_eq!(
            written, expected,
            "Truncated download from {url}: got {written} bytes, expected {expected}"
        );
    }
    tmp.persist(path)
        .unwrap_or_else(|err| panic!("Failed to persist download to {path:?}: {err}"));
}

/// Ensure a single example is cached at `path`, downloading it if missing.
async fn ensure_rrd_cached(
    client: &reqwest::Client,
    entry: &ManifestEntry,
    path: &Path,
    version: &str,
) {
    if path.exists() {
        return;
    }
    eprintln!("Downloading {}.rrd ({version})…", entry.name);
    download(client, &entry.rrd_url, path).await;
}

/// Load example .rrd files from the previous release into the current viewer.
///
/// Asserts:
/// - No panics during load + render
/// - At least one .rrd was downloaded and loaded
/// - A snapshot is saved for each example (for visual review)
#[tokio::test(flavor = "multi_thread")]
async fn test_old_rrds_in_current_viewer() {
    re_tls::install_default_crypto_provider();
    let client = reqwest::Client::new();
    let MinorVersion { major, minor } = previous_minor_version();
    let version = resolve_latest_patch(&client, major, minor).await;
    eprintln!("Testing backward compatibility with version {version}");

    let cache_dir = directories::ProjectDirs::from("io", "rerun", "rerun-integration-tests")
        .expect("could not resolve the OS user cache directory (HOME unset?)")
        .cache_dir()
        .join("rrd_bw_compat")
        .join(&version);
    std::fs::create_dir_all(&cache_dir).expect("failed to create cache directory");

    // Clean up stale temp files left behind by aborted runs (e.g. SIGKILL),
    // which `NamedTempFile::drop` cannot remove.
    for entry in std::fs::read_dir(&cache_dir).expect("failed to read cache directory") {
        let entry = entry.expect("failed to read cache entry");
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(DOWNLOAD_TEMP_PREFIX)
        {
            let path = entry.path();
            std::fs::remove_file(&path)
                .unwrap_or_else(|err| panic!("Failed to remove stale temp file {path:?}: {err}"));
        }
    }

    let manifest = fetch_example_manifest(&client, &version).await;
    assert!(
        !manifest.is_empty(),
        "Should have at least one example in the manifest for version {version}"
    );

    // Buffer up to `DOWNLOAD_CONCURRENCY` downloads in flight; yield each path as
    // soon as its download finishes so the next test can start immediately.
    let mut downloads = futures::stream::iter(manifest.into_iter().map(|entry| {
        let path = cache_dir.join(format!("{}.rrd", entry.name));
        let version = version.clone();
        let client = client.clone();
        async move {
            ensure_rrd_cached(&client, &entry, &path, &version).await;
            path
        }
    }))
    .buffer_unordered(DOWNLOAD_CONCURRENCY);

    let mut results = SnapshotResults::new();
    let mut expected_triggered = vec![false; EXPECTED_NOTIFICATIONS.len()];

    while let Some(rrd_path) = downloads.next().await {
        let example_name = rrd_path.file_stem().unwrap().to_str().unwrap().to_owned();
        eprintln!("Loading {example_name}.rrd…");

        // Open the .rrd via the viewer's normal file-open path (same as Cmd+O).
        let file_path = rrd_path.canonicalize().unwrap().display().to_string();
        let mut harness = viewer_test_utils::viewer_harness(&HarnessOptions {
            window_size: Some(WINDOW_SIZE),
            startup_url: Some(file_path),
            max_steps: Some(200),
            app_options_editor: Some(Box::new(|app_options| {
                // TODO(RR-5258): Removing the flag will break this test since it implies a change in behavior.
                app_options.use_viewer_catalog = false;
            })),
            ..Default::default()
        });

        harness.step_until_active_recording_fully_loaded();

        assert!(
            harness.state().active_recording_id().is_some(),
            "{example_name}.rrd did not produce a recording."
        );

        // Pause playback and seek to the end of the recording so the snapshot
        // is deterministic.
        let on_log_time = harness.run_with_app_context(|ctx| {
            ctx.send_time_commands_to_active_recording(vec![
                TimeControlCommand::Pause,
                TimeControlCommand::MoveEndAndFollow,
            ]);
            ctx.active_time_ctrl()
                .is_some_and(|time_ctrl| *time_ctrl.timeline_name() == TimelineName::log_time())
        });
        harness.run();

        if UNSTABLE_BLUEPRINT_EXAMPLES.contains(&example_name.as_str()) {
            harness.run_with_app_context(|ctx| {
                ctx.command_sender()
                    .send_system(SystemCommand::ClearActiveBlueprintAndEnableHeuristics);
            });
            harness.run();
        }

        // Close all panels so the snapshot only shows the viewport.
        harness.set_blueprint_panel_opened(false);
        harness.set_selection_panel_opened(false);
        harness.set_time_panel_opened(false);

        // Mask OSM-tile-backed map views whose content may change as OSM updates.
        if MAP_VIEW_EXAMPLES.contains(&example_name.as_str()) {
            let map_rect = harness.get_by_role_and_label(Role::Pane, "MapView").rect();
            harness.mask(map_rect);
        }

        // On `log_time` the timeline track's playhead and tick positions are wall-clock based,
        // so they drift between runs and would break the snapshot when it's regenerated on a
        // patch release. The track is painted, not text, so `mask_dates` can't reach it. Mask
        // the whole collapsed time bar at the bottom instead.
        if on_log_time {
            let screen = harness.ctx.content_rect();
            let time_bar = egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.bottom() - TIME_BAR_MASK_HEIGHT),
                screen.max,
            );
            harness.mask(time_bar);
        }

        if !NONDETERMINISTIC_EXAMPLES.contains(&example_name.as_str()) {
            // Mask any timestamp text so snapshots stay stable as the calendar
            // day rolls over.
            harness.mask_dates();

            let lenient_threshold = if HIGH_THRESHOLD_TESTS.contains(&example_name.as_str()) {
                10.0
            } else {
                2.0
            };
            let macos_max_failed_pixels = MACOS_MAX_FAILED_PIXELS
                .iter()
                .find(|(name, _)| *name == example_name.as_str())
                .map_or(50, |(_, max_failed_pixels)| *max_failed_pixels);
            let lenient_max_failed_pixels =
                egui_kittest::OsThreshold::new(50).macos(macos_max_failed_pixels);
            let snapshot_options = re_ui::testing::default_snapshot_options_for_3d(WINDOW_SIZE)
                .threshold(re_ui::testing::strict_on_ci(2.0, lenient_threshold))
                .max_failed_pixels(re_ui::testing::strict_on_ci(10, lenient_max_failed_pixels));
            harness.snapshot_options(format!("rrd_bw_compat_{example_name}"), &snapshot_options);
        }

        // Assert no unexpected warnings or errors were shown to the user, and
        // record which expected notifications were triggered.
        let mut bad_notifications = vec![];
        for n in harness
            .state()
            .notifications()
            .notifications()
            .iter()
            .filter(|n| {
                matches!(
                    n.level(),
                    NotificationLevel::Warning | NotificationLevel::Error
                )
            })
        {
            let mut matched = false;
            for (i, expected) in EXPECTED_NOTIFICATIONS.iter().enumerate() {
                if n.text().contains(expected) {
                    expected_triggered[i] = true;
                    matched = true;
                    break;
                }
            }
            if !matched {
                bad_notifications.push(format!("[{:?}] {}", n.level(), n.text()));
            }
        }
        assert!(
            bad_notifications.is_empty(),
            "{example_name}.rrd produced unexpected notifications:\n{}",
            bad_notifications.join("\n")
        );

        results.extend_harness(&mut harness);
    }

    let untriggered: Vec<&str> = std::iter::zip(EXPECTED_NOTIFICATIONS, &expected_triggered)
        .filter(|(_, triggered)| !**triggered)
        .map(|(msg, _)| *msg)
        .collect();
    assert!(
        untriggered.is_empty(),
        "Expected notifications were not triggered by any example (remove them from EXPECTED_NOTIFICATIONS):\n{}",
        untriggered.join("\n")
    );
}
