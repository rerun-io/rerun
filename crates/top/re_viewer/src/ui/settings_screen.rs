use std::str::FromStr as _;

use egui::Ui;
use re_entity_db::FetchStage;
use re_log_types::{Timestamp, TimestampFormat};
use re_memory::MemoryLimit;
use re_ui::syntax_highlighting::SyntaxHighlightedBuilder;
use re_ui::{DesignTokens, UiExt as _};
use re_viewer_context::{AppOptions, ExperimentalAppOptions, MapboxAccessToken, VideoOptions};

use crate::StartupOptions;

const MAX_WIDTH: f32 = 600.0;
const MIN_WIDTH: f32 = 300.0;
const MIN_SIDE_MARGIN: f32 = 16.0;

pub fn settings_screen_ui(
    ui: &mut egui::Ui,
    app_options: &mut AppOptions,
    startup_options: &StartupOptions,
    keep_open: &mut bool,
) {
    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        let side_margin = side_margin(ui.available_width());
        let max_rect = ui.max_rect().shrink2(side_margin * egui::Vec2::X);
        ui.scope_builder(egui::UiBuilder::new().max_rect(max_rect), |ui| {
            ui.set_min_width(MIN_WIDTH);
            settings_screen_ui_impl(ui, app_options, startup_options, keep_open);
        });
    });

    if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *keep_open = false;
    }
}

/// Margin on each side of the settings column.
///
/// Narrow screens shrink both margins evenly, so the column never touches the scrollbar
/// on only one side.
fn side_margin(available_width: f32) -> f32 {
    let centering_margin = (available_width - MAX_WIDTH) / 2.0;
    let narrow_margin = ((available_width - MIN_WIDTH) / 2.0).clamp(0.0, MIN_SIDE_MARGIN);
    centering_margin.max(narrow_margin)
}

/// The user's analytics opt-out.
///
/// On native, this is the same setting as `rerun analytics enable|disable`; on the web, it is
/// saved for this website in this browser.
fn analytics_checkbox_ui(ui: &mut egui::Ui) {
    let mut enabled = re_analytics::user_switch() == re_analytics::AnalyticsSwitch::Enabled;
    let hover_text = if cfg!(target_arch = "wasm32") {
        "Send high-level events about the Viewer features you use. \
         The data you view is never collected."
    } else {
        "Send high-level events about the Viewer features you use. \
         The data you view is never collected. \
         Turning this on takes effect after a restart."
    };
    if ui
        .checkbox(&mut enabled, "Send usage data to Rerun")
        .on_hover_text(hover_text)
        .changed()
    {
        let switch = if enabled {
            re_analytics::AnalyticsSwitch::Enabled
        } else {
            re_analytics::AnalyticsSwitch::Disabled
        };
        if let Err(err) = re_analytics::set_user_switch(switch) {
            re_log::warn!("Failed to save the analytics setting: {err}");
        }
    }
}

fn settings_screen_ui_impl(
    ui: &mut egui::Ui,
    app_options: &mut AppOptions,
    startup_options: &StartupOptions,
    keep_open: &mut bool,
) {
    //
    // Title
    //

    ui.add_space(40.0);

    ui.horizontal(|ui| {
        ui.add(egui::Label::new(
            egui::RichText::new("Settings")
                .strong()
                .text_style(DesignTokens::heading_2()),
        ));

        ui.allocate_ui_with_layout(
            egui::Vec2::X * ui.available_width(),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui
                    .small_icon_button(&re_ui::icons::CLOSE, "Close")
                    .clicked()
                {
                    *keep_open = false;
                }
            },
        )
    });

    //
    // General
    //

    separator_with_some_space(ui);

    ui.strong("General");

    ui.horizontal(|ui| {
        // Center the theme label
        ui.set_height(27.0);
        ui.label("Theme");
        theme_preference_buttons(ui);
    });

    let AppOptions {
        experimental,
        use_viewer_catalog,
        warn_e2e_latency: _, // not yet exposed
        show_metrics,
        show_notification_toasts,
        check_for_updates_on_startup,
        custom_window_decorations,
        gamepad_navigation,
        enable_welcome_screen,
        switch_to_streamed_recordings,
        show_picking_debug_overlay: _, // not yet exposed
        inspect_blueprint_timeline: _, // not yet exposed
        blueprint_gc: _,               // not yet exposed
        visualizer_limits_enabled,
        timestamp_format,
        video,
        mapbox_access_token,
        memory_limit,
        max_fetch_stage,

        #[cfg(not(target_arch = "wasm32"))]
            cache_directory: _, // not yet exposed
    } = app_options;

    ui.add_space(8.0);

    egui::Grid::new("prefetcher").num_columns(2).show(ui, |ui| {
        let label = ui.label("Memory budget");
        memory_budget_section_ui(ui, memory_limit, label.id);
        ui.help_button(|ui| {
            ui.label("When this limit is reached we start purging data from RAM");
        });
        ui.end_row();

        let label = ui.label("Prefetch");
        prefetch_stage_combo_box_ui(ui, max_fetch_stage, label.id);
        ui.help_button(|ui| {
            ui.label(
                "Controls how aggressively we prefetch chunks ahead of what is strictly needed.\n\n\
                • Required: only chunks required to render the current time cursor.\n\
                • Similar: also prefetch chunks on the same component paths as required chunks up to a given real-time duration.\n\
                • Everything: also prefetch every chunk in the recording.",
            );
        });
        ui.end_row();
    });

    ui.add_space(8.0);

    // The startup option hides the welcome screen regardless of this setting.
    if !startup_options.hide_welcome_screen {
        ui.checkbox(enable_welcome_screen, "Enable welcome screen")
            .on_hover_text("Show the Rerun examples when no data is loaded.");
    }

    ui.checkbox(
        switch_to_streamed_recordings,
        "Switch to newly streamed recordings",
    )
    .on_hover_text(
        "Show a recording as soon as it starts streaming in from an SDK. \
        When disabled, it is only added to the recordings panel while \
        another recording is being shown.",
    );

    ui.checkbox(
        visualizer_limits_enabled,
        "Limit number of primitives in a view",
    )
    .on_hover_text(
        "Caps the number of elements individual visualizers process \
        (e.g. instance caps for 3D shapes, line limits for time series). \
        Disabling this may cause the viewer to become unresponsive \
        with very large data sets.",
    );

    ui.collapsing_header("Timestamp format", false, |ui| {
        time_format_section_ui(ui, timestamp_format);
    });

    separator_with_some_space(ui);
    ui.strong("Title bar");

    if re_ui::supports_custom_decorations(ui.os()) {
        ui.checkbox(custom_window_decorations, "Use custom window decorations")
            .on_hover_text(
                "Hide the native title bar and draw Rerun's top bar as the window frame.\n\n\
            Opt out of this if you experience any issues with the window's behavior.",
            );
    }

    ui.checkbox(show_metrics, "Show top bar diagnostics")
        .on_hover_text(
            "Show the debug-build warning, milliseconds/frame, RAM usage, FPS, and connection \
             diagnostics in the top bar",
        );

    ui.checkbox(show_notification_toasts, "Show notification toasts")
        .on_hover_text("Show toasts for log messages and other notifications");

    ui.checkbox(check_for_updates_on_startup, "Check for updates on startup");

    if cfg!(feature = "analytics") && startup_options.analytics_mode.allows_analytics() {
        analytics_checkbox_ui(ui);
    }

    // TODO(RR-4792): the web backend does not read gamepads yet.
    #[cfg(not(target_arch = "wasm32"))]
    {
        separator_with_some_space(ui);
        ui.strong("Input");
        gamepad_section_ui(ui, gamepad_navigation);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = gamepad_navigation;

    separator_with_some_space(ui);
    ui.strong("Map view");
    map_view_section_ui(ui, mapbox_access_token);

    separator_with_some_space(ui);
    ui.strong("Video");
    video_section_ui(ui, video);

    separator_with_some_space(ui);
    ui.strong("Viewer catalog");
    ui.checkbox(use_viewer_catalog, "Load files via Viewer catalog")
        .on_hover_text(
            "Load .rrd files through the Viewer catalog instead of importing them as a live \
             recording. Takes effect for files opened after enabling.",
        );

    #[cfg(target_arch = "wasm32")]
    if *use_viewer_catalog {
        separator_with_some_space(ui);
        ui.strong("Origin private filesystem");
        origin_private_filesystem_section_ui(ui);
    }

    {
        let ExperimentalAppOptions {
            point_cloud_transparency,
        } = experimental;
        separator_with_some_space(ui);
        ui.strong("Experimental");
        ui.checkbox(point_cloud_transparency, "Point cloud transparency")
            .on_hover_text(
                "Alpha-blend semi-transparent point clouds, sorting them back-to-front.\n\n\
                 Sorting happens on the CPU every frame, so this is very slow for large point clouds.",
            );
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn gamepad_section_ui(ui: &mut Ui, gamepad_navigation: &mut bool) {
    egui::Grid::new("gamepad_navigation")
        .num_columns(2)
        .show(ui, |ui| {
            let response = ui
                .checkbox(gamepad_navigation, "Enable gamepad navigation")
                .on_hover_text("Move the camera of the selected 3D view with a gamepad.");
            if response.changed() && !*gamepad_navigation {
                re_gamepad::clear_event_waker();
            }

            ui.help_button(gamepad_mapping_ui);
            ui.end_row();
        });
}

#[cfg(not(target_arch = "wasm32"))]
fn gamepad_mapping_ui(ui: &mut Ui) {
    ui.label("Works with a dual-stick gamepad connected to your computer.");
    ui.add_space(4.0);
    egui::Grid::new("gamepad_mapping")
        .num_columns(2)
        .show(ui, |ui| {
            for (input, action) in re_gamepad::StandardGamepadMapping::help_strings() {
                ui.strong(input);
                ui.label(action);
                ui.end_row();
            }
        });
}

#[cfg(target_arch = "wasm32")]
fn origin_private_filesystem_section_ui(ui: &mut Ui) {
    if ui
        .button("Request persistence")
        .on_hover_text(
            "Ask the browser to protect Viewer catalog files from automatic storage eviction. \
             The browser may deny this request. Some browsers, including Firefox, also increase \
             the origin's storage quota when persistence is granted.",
        )
        .clicked()
    {
        let request = re_web::browser::window().and_then(|window| {
            window
                .navigator()
                .storage()
                .persist()
                .map_err(re_web::Error::from)
        });
        re_async::spawn_local(async move {
            let result = match request {
                Ok(request) => request
                    .await
                    .map_err(re_web::Error::from)
                    .and_then(|value| {
                        value.as_bool().ok_or_else(|| {
                            re_web::Error::new(
                                "persistent storage request returned a non-boolean value",
                            )
                        })
                    }),
                Err(err) => Err(err),
            };

            match result {
                Ok(true) => re_log::info!("Persistent browser storage granted"),
                Ok(false) => re_log::warn!("Persistent browser storage denied"),
                Err(err) => {
                    re_log::error!("Failed to request persistent browser storage: {err}");
                }
            }
        });
    }
}

fn memory_budget_section_ui(ui: &mut Ui, memory_limit: &mut MemoryLimit, label_id: egui::Id) {
    const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;
    const UPPER_LIMIT_BYTES: u64 = 1_000 * BYTES_PER_GIB;

    let mut bytes = memory_limit.as_bytes();

    let speed = (0.02 * bytes as f32).clamp(0.01 * BYTES_PER_GIB as f32, BYTES_PER_GIB as f32);

    ui.add(
        egui::DragValue::new(&mut bytes)
            .custom_formatter(|bytes, _| {
                if bytes < UPPER_LIMIT_BYTES as f64 {
                    re_format::format_bytes(bytes)
                } else {
                    "unlimited".to_owned()
                }
            })
            .custom_parser(|s| {
                let s = s.trim();
                if s.chars().all(|c| c.is_numeric()) {
                    // Assume GB
                    Some(BYTES_PER_GIB as f64 * f64::from_str(s).ok()?)
                } else {
                    Some(re_format::parse_bytes(s)? as f64)
                }
            })
            .update_while_editing(false)
            .range(0..=UPPER_LIMIT_BYTES)
            .speed(speed),
    )
    .labelled_by(label_id);

    if bytes < UPPER_LIMIT_BYTES {
        *memory_limit = MemoryLimit::from_bytes(bytes);
    } else {
        *memory_limit = MemoryLimit::UNLIMITED;
    }
}

fn prefetch_stage_combo_box_ui(ui: &mut Ui, max_fetch_stage: &mut FetchStage, label_id: egui::Id) {
    fn label(stage: FetchStage) -> &'static str {
        match stage {
            FetchStage::Required | FetchStage::Indicated => "Required",
            FetchStage::Similar(_) => "Similar",
            FetchStage::Everything => "Everything",
        }
    }

    let combo_box = egui::ComboBox::from_id_salt("max_fetch_stage")
        .selected_text(label(*max_fetch_stage))
        .show_ui(ui, |ui| {
            for stage in [
                FetchStage::Indicated,
                FetchStage::default(),
                FetchStage::Everything,
            ] {
                ui.selectable_value(max_fetch_stage, stage, label(stage));
            }
        });
    combo_box.response.labelled_by(label_id);

    /// Maps t in [0, 1] to a log scale value in [min, max],
    /// where t=1.0 maps to `f64::INFINITY`.
    fn log_slider_to_value(t: f64, min: f64, max_finite: f64) -> f64 {
        if t >= 1.0 {
            return f64::INFINITY;
        }
        // Remap t in [0, 1) to log scale over [min, max_finite]
        let log_min = min.log10();
        let log_max = max_finite.log10();
        10f64.powf(log_min + t * (log_max - log_min))
    }

    fn value_to_log_slider(value: f64, min: f64, max_finite: f64) -> f64 {
        if value.is_infinite() {
            return 1.0;
        }
        let log_min = min.log10();
        let log_max = max_finite.log10();
        (value.log10() - log_min) / (log_max - log_min)
    }

    match max_fetch_stage {
        FetchStage::Similar(range) => {
            const MIN: f64 = 1.0;
            const MAX_FINITE: f64 = 600.0;

            let seconds = range.map(|d| d.as_secs_f64()).unwrap_or(f64::INFINITY);

            let mut value = value_to_log_slider(seconds, MIN, MAX_FINITE);
            ui.add(egui::Slider::new(&mut value, 0.0..=1.0).show_value(false))
                .accessible_name("Prefetch duration");

            *range =
                std::time::Duration::try_from_secs_f64(log_slider_to_value(value, MIN, MAX_FINITE))
                    .ok();

            let label = if let Some(range) = range {
                format!("{}s", range.as_secs())
            } else {
                "∞".to_owned()
            };

            ui.label(label);
        }
        FetchStage::Required | FetchStage::Indicated | FetchStage::Everything => {}
    }
}

fn time_format_section_ui(ui: &mut Ui, timestamp_format: &mut TimestampFormat) {
    fn timestamp_example_ui(
        ui: &mut egui::Ui,
        timestamp: Timestamp,
        timestamp_format: TimestampFormat,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
            egui::Frame::new()
                .fill(ui.visuals().text_edit_bg_color())
                .corner_radius(2.0)
                .inner_margin(egui::Margin::symmetric(4, 2))
                .show(ui, |ui| {
                    ui.label(
                        SyntaxHighlightedBuilder::primitive(&timestamp.format(timestamp_format))
                            .into_widget_text(ui.style()),
                    );
                });
        });
    }

    let timestamp = re_log_types::Timestamp::from(
        jiff::Timestamp::from_str("2023-02-14 21:47:18Z").expect("the timestamp is valid"),
    );

    ui.re_radio_value(timestamp_format, TimestampFormat::utc(), "UTC");
    timestamp_example_ui(ui, timestamp, TimestampFormat::utc());
    ui.re_radio_value(
        timestamp_format,
        TimestampFormat::local_timezone(),
        "Local (show time zone)",
    );
    timestamp_example_ui(ui, timestamp, TimestampFormat::local_timezone());
    ui.re_radio_value(
        timestamp_format,
        TimestampFormat::local_timezone_implicit(),
        "Local (hide time zone)",
    );
    timestamp_example_ui(ui, timestamp, TimestampFormat::local_timezone_implicit());
    ui.horizontal(|ui| {
        ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
        ui.label("Note: timestamps without time zone are ambiguous when copied elsewhere.");
    });

    ui.re_radio_value(
        timestamp_format,
        TimestampFormat::unix_epoch(),
        "Seconds since Unix epoch",
    );
    timestamp_example_ui(ui, timestamp, TimestampFormat::unix_epoch());
}

fn map_view_section_ui(ui: &mut Ui, mapbox_access_token: &mut MapboxAccessToken) {
    ui.horizontal(|ui| {
        // TODO(ab): needed for alignment, we should use egui flex instead
        ui.set_height(19.0);

        let label = ui.label("Mapbox access token").on_hover_ui(|ui| {
            ui.markdown_ui(
                "This token is used to enable Mapbox-based map view backgrounds.\n\n\
                Note that the token will be saved in clear text in the configuration file. \
                The token can also be set using the `RERUN_MAPBOX_ACCESS_TOKEN` environment \
                variable.",
            );
        });

        ui.add(egui::TextEdit::singleline(mapbox_access_token.as_mut_string()).password(true))
            .labelled_by(label.id);
    });
}

fn video_section_ui(ui: &mut Ui, options: &mut VideoOptions) {
    cfg_select! {
        target_arch = "wasm32" => {
            // This affects only the web target, so we don't need to show it on native.
            use re_video::DecodeHardwareAcceleration;

            let hardware_acceleration = &mut options.hw_acceleration;
            ui.horizontal(|ui| {
                let label = ui.label("Decoder");
                let combo_box = egui::ComboBox::from_id_salt("video_decoder_hw_acceleration")
                    .selected_text(hardware_acceleration.to_string())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            hardware_acceleration,
                            DecodeHardwareAcceleration::Auto,
                            DecodeHardwareAcceleration::Auto.to_string(),
                        );
                        ui.selectable_value(
                            hardware_acceleration,
                            DecodeHardwareAcceleration::PreferSoftware,
                            DecodeHardwareAcceleration::PreferSoftware.to_string(),
                        );
                        ui.selectable_value(
                            hardware_acceleration,
                            DecodeHardwareAcceleration::PreferHardware,
                            DecodeHardwareAcceleration::PreferHardware.to_string(),
                        );
                    });
                combo_box.response.labelled_by(label.id);
                // Note that the setting is part of the video's cache key, so, if it changes, the cache
                // entries outdate automatically.
            });
        }
        _ => {
            ui.checkbox(
                &mut options.override_ffmpeg_path,
                "Override the FFmpeg binary path",
            )
            .on_hover_ui(|ui| {
                ui.markdown_ui(
                    "By default, the viewer tries to automatically find a suitable FFmpeg binary in \
                    the system's `PATH`. Enabling this option allows you to specify a custom path to \
                    the FFmpeg binary.",
                );
            });

            ui.add_enabled_ui(options.override_ffmpeg_path, |ui| {
                ui.horizontal(|ui| {
                    // TODO(ab): needed for alignment, we should use egui flex instead
                    ui.set_height(19.0);

                    let label = ui.label("Path");

                    ui.add(
                        re_ui::text_edit::ReTextEdit::singleline(&mut options.ffmpeg_path)
                            .size(re_ui::Size::Tiny),
                    )
                    .labelled_by(label.id);
                });
            });

            ffmpeg_path_status_ui(ui, options);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn ffmpeg_path_status_ui(ui: &mut Ui, options: &VideoOptions) {
    use std::task::Poll;

    use re_video::{FFmpegVersion, FFmpegVersionParseError};

    let path = options
        .override_ffmpeg_path
        .then(|| std::path::Path::new(&options.ffmpeg_path));

    match FFmpegVersion::for_executable_poll(path) {
        Poll::Pending => {
            ui.loading_indicator("Checking FFmpeg version");
        }

        Poll::Ready(Ok(version)) => {
            if version.is_compatible() {
                ui.success_label(format!("FFmpeg found (version {version})"));
            } else {
                ui.error_label(format!("Incompatible FFmpeg version: {version}"));
            }
        }
        Poll::Ready(Err(FFmpegVersionParseError::ParseVersion { raw_version })) => {
            // We make this one a warning instead of an error because version parsing is flaky, and
            // it might end up still working.
            ui.warning_label(format!(
                "FFmpeg binary found but unable to parse version: {raw_version}"
            ));
        }

        Poll::Ready(Err(FFmpegVersionParseError::FFmpegNotFound(_path))) => {
            ui.error_label("The specified FFmpeg binary path does not exist or is not a file.");
        }

        Poll::Ready(Err(err)) => {
            ui.error_label(err.to_string());
        }
    }
}

fn separator_with_some_space(ui: &mut egui::Ui) {
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(10.0);
}

/// A toggle group for picking between the dark, light and system themes.
///
/// Same as [`egui::global_theme_preference_buttons`], but in our own style and with our own
/// icons: egui labels its buttons with emoji that no font we bundle can draw.
fn theme_preference_buttons(ui: &mut egui::Ui) {
    let mut preference = ui.options(|opt| opt.theme_preference);

    ui.selectable_toggle(|ui| {
        theme_preference_button(
            ui,
            &mut preference,
            egui::ThemePreference::System,
            &re_ui::icons::SUN_MOON,
            "System",
        )
        .on_hover_text("Follow the theme the operating system asks for");
        theme_preference_button(
            ui,
            &mut preference,
            egui::ThemePreference::Dark,
            &re_ui::icons::MOON,
            "Dark",
        )
        .on_hover_text("Always use the dark theme");
        theme_preference_button(
            ui,
            &mut preference,
            egui::ThemePreference::Light,
            &re_ui::icons::SUN,
            "Light",
        )
        .on_hover_text("Always use the light theme");
    });

    ui.ctx().set_theme(preference);
}

/// One button of [`theme_preference_buttons`].
///
/// This is [`egui::Ui::selectable_value`] plus `image_tint_follows_text_color`, which the
/// icon needs to dim along with its label when the button is not the selected one.
fn theme_preference_button(
    ui: &mut egui::Ui,
    preference: &mut egui::ThemePreference,
    value: egui::ThemePreference,
    icon: &re_ui::Icon,
    label: &str,
) -> egui::Response {
    let mut response = ui.add(
        egui::Button::selectable(*preference == value, (icon, label))
            .image_tint_follows_text_color(true),
    );
    if response.clicked() && *preference != value {
        *preference = value;
        response.mark_changed();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::side_margin;

    #[test]
    fn side_margin_on_narrow_and_wide_screens() {
        assert_eq!(side_margin(1024.0), 212.0); // centered
        assert_eq!(side_margin(400.0), 16.0); // minimum margin
        assert_eq!(side_margin(320.0), 10.0); // shrinks evenly
        assert_eq!(side_margin(200.0), 0.0); // scrolls horizontally instead
    }
}
