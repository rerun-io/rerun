//! Integration test: load example .rrd files from the previous release into the current viewer.
//!
//! This catches backward-compatibility regressions for both recording data and blueprints.
//! The previous release version is derived from the workspace `CARGO_PKG_VERSION`.

use egui::Role;
use egui_kittest::kittest::Queryable as _;
use re_integration_test::HarnessExt as _;
use re_integration_test::ViewerHarnessExt as _;
use re_viewer::external::re_log_types::TimelineName;
use re_viewer::external::re_ui::notifications::NotificationLevel;
use re_viewer::viewer_test_utils::{self, HarnessOptions};
use re_viewer::{SystemCommand, SystemCommandSender as _};
use re_viewer_context::TimeControlCommand;
use std::io::Write as _;
use std::path::Path;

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

/// Expected `(example_name, message_substring)` notification pairs.
///
/// A test fails if any entry for its example is never triggered, so entries are removed
/// from this list once the underlying issue is fixed.
const EXPECTED_NOTIFICATIONS: &[(&str, &str)] = &[];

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
/// This returns only the stable examples shown on `rerun.com/viewer`.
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
        .prefix(".rrd-download-")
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

/// Load an example `.rrd` from the previous release into the current viewer.
///
/// Asserts that loading and rendering do not panic, checks notifications, and verifies the snapshot.
async fn run_bw_compat_example(example_name: &str) {
    re_tls::install_default_crypto_provider();
    let client = reqwest::Client::new();
    let MinorVersion { major, minor } = previous_minor_version();
    let version = resolve_latest_patch(&client, major, minor).await;

    let cache_dir = directories::ProjectDirs::from("io", "rerun", "rerun-integration-tests")
        .expect("could not resolve the OS user cache directory (HOME unset?)")
        .cache_dir()
        .join("rrd_bw_compat")
        .join(&version);
    std::fs::create_dir_all(&cache_dir).expect("failed to create cache directory");

    let rrd_path = cache_dir.join(format!("{example_name}.rrd"));
    if !rrd_path.exists() {
        let manifest = fetch_example_manifest(&client, &version).await;
        let entry = manifest
            .iter()
            .find(|entry| entry.name == example_name)
            .unwrap_or_else(|| {
                panic!("Example {example_name:?} not found in manifest for version {version}")
            });
        eprintln!("Downloading {example_name}.rrd ({version})…");
        download(&client, &entry.rrd_url, &rrd_path).await;
    }

    eprintln!("Loading {example_name}.rrd ({version})…");

    // Open the .rrd via the viewer's normal file-open path (same as Cmd+O).
    let file_path = rrd_path
        .canonicalize()
        .unwrap_or_else(|err| panic!("Failed to canonicalize {rrd_path:?}: {err}"))
        .display()
        .to_string();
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

    if UNSTABLE_BLUEPRINT_EXAMPLES.contains(&example_name) {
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
    if MAP_VIEW_EXAMPLES.contains(&example_name) {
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

    if !NONDETERMINISTIC_EXAMPLES.contains(&example_name) {
        // Mask any timestamp text so snapshots stay stable as the calendar
        // day rolls over.
        harness.mask_dates();

        let lenient_threshold = if HIGH_THRESHOLD_TESTS.contains(&example_name) {
            10.0
        } else {
            2.0
        };
        let macos_max_failed_pixels = MACOS_MAX_FAILED_PIXELS
            .iter()
            .find(|(name, _)| *name == example_name)
            .map_or(50, |(_, max_failed_pixels)| *max_failed_pixels);
        let lenient_max_failed_pixels =
            egui_kittest::OsThreshold::new(50).macos(macos_max_failed_pixels);
        let snapshot_options = re_ui::testing::default_snapshot_options_for_3d(WINDOW_SIZE)
            .threshold(re_ui::testing::strict_on_ci(2.0, lenient_threshold))
            .max_failed_pixels(re_ui::testing::strict_on_ci(10, lenient_max_failed_pixels));
        harness.snapshot_options(format!("rrd_bw_compat_{example_name}"), &snapshot_options);
    }

    let expected_for_example: Vec<&str> = EXPECTED_NOTIFICATIONS
        .iter()
        .filter(|(name, _)| *name == example_name)
        .map(|(_, substring)| *substring)
        .collect();
    let mut expected_triggered = vec![false; expected_for_example.len()];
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
        for (i, expected) in expected_for_example.iter().enumerate() {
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

    let untriggered: Vec<&str> = std::iter::zip(&expected_for_example, &expected_triggered)
        .filter(|(_, triggered)| !**triggered)
        .map(|(msg, _)| *msg)
        .collect();
    assert!(
        untriggered.is_empty(),
        "Expected notifications were not triggered by {example_name}.rrd (remove them from EXPECTED_NOTIFICATIONS):\n{}",
        untriggered.join("\n")
    );
}

macro_rules! bw_compat_tests {
    ($($test_fn:ident => $example:literal),* $(,)?) => {
        const EXAMPLES: &[&str] = &[$($example),*];

        $(
            #[tokio::test(flavor = "multi_thread")]
            async fn $test_fn() {
                run_bw_compat_example($example).await;
            }
        )*
    };
}

// Each example runs in its own test function so `cargo nextest` runs it in an isolated process.
// Process isolation prevents process-global viewer log notifications from leaking across viewers.
bw_compat_tests!(
    rrd_bw_compat_animated_urdf => "animated_urdf",
    rrd_bw_compat_arkit_scenes => "arkit_scenes",
    rrd_bw_compat_detect_and_track_objects => "detect_and_track_objects",
    rrd_bw_compat_dicom_mri => "dicom_mri",
    rrd_bw_compat_dna => "dna",
    rrd_bw_compat_graphs => "graphs",
    rrd_bw_compat_imu_signals => "imu_signals",
    rrd_bw_compat_nuscenes_dataset => "nuscenes_dataset",
    rrd_bw_compat_open_photogrammetry_format => "open_photogrammetry_format",
    rrd_bw_compat_plots => "plots",
    rrd_bw_compat_raw_mesh => "raw_mesh",
    rrd_bw_compat_rgbd => "rgbd",
    rrd_bw_compat_rrt_star => "rrt_star",
    rrd_bw_compat_segment_anything_model => "segment_anything_model",
    rrd_bw_compat_state_timeline => "state_timeline",
    rrd_bw_compat_structure_from_motion => "structure_from_motion",
);

/// Ensure `bw_compat_tests!` stays in sync with the previous release's `examples_manifest.json`.
#[tokio::test]
async fn rrd_bw_compat_manifest_matches_list() {
    re_tls::install_default_crypto_provider();
    let client = reqwest::Client::new();
    let MinorVersion { major, minor } = previous_minor_version();
    let version = resolve_latest_patch(&client, major, minor).await;

    let manifest = fetch_example_manifest(&client, &version).await;
    assert!(
        !manifest.is_empty(),
        "Should have at least one example in the manifest for version {version}"
    );

    let mut manifest_names: Vec<&str> = manifest.iter().map(|entry| entry.name.as_str()).collect();
    manifest_names.sort_unstable();

    let mut listed_names: Vec<&str> = EXAMPLES.to_vec();
    listed_names.sort_unstable();

    if manifest_names != listed_names {
        let to_add: Vec<&str> = manifest_names
            .iter()
            .copied()
            .filter(|name| !listed_names.contains(name))
            .collect();
        let to_remove: Vec<&str> = listed_names
            .iter()
            .copied()
            .filter(|name| !manifest_names.contains(name))
            .collect();
        assert_eq!(
            manifest_names, listed_names,
            "bw_compat_tests! does not match examples_manifest.json for version {version}.\n\
             Add to bw_compat_tests!: {to_add:?}\n\
             Remove from bw_compat_tests!: {to_remove:?}"
        );
    }
}
