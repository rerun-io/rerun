//! What the web view shows in place of its page while Chromium (CEF) isn't installed.

use egui_webview::CefInstallStatus;
use re_ui::{ButtonExt as _, UiExt as _, icons};

/// The widest the explanation and the progress bar get, so the text wraps into a short block.
const CONTENT_WIDTH: f32 = 360.0;

/// The space above the heading, which puts the content in the upper part of the view, where the
/// page would start.
const TOP_SPACE: f32 = 32.0;

/// The small gap between parts of one message, such as the heading and its explanation.
const SMALL_GAP: f32 = 4.0;

/// The one large gap, between the explanation and what the user can do.
const ACTION_GAP: f32 = 24.0;

/// If Chromium isn't installed, explains why there is no page, offers to download it, and
/// returns `true`.
///
/// Returns `false` without showing anything once Chromium is installed.
pub fn cef_install_ui(ui: &mut egui::Ui) -> bool {
    let status = egui_webview::cef_status();
    if status.is_installed() {
        return false;
    }
    if status_ui(ui, &status, egui_webview::cef_download_size()) {
        egui_webview::cef_install(ui.ctx());
    }
    true
}

/// Shows `status`, and returns whether the user asked to download Chromium.
///
/// `download_size` is in bytes.
fn status_ui(ui: &mut egui::Ui, status: &CefInstallStatus, download_size: u64) -> bool {
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.add_space(TOP_SPACE);

        ui.label(
            egui::RichText::new("Web pages need Chromium")
                .heading()
                .strong(),
        );
        ui.add_space(SMALL_GAP);
        ui.allocate_ui_with_layout(
            egui::vec2(CONTENT_WIDTH.min(ui.available_width()), 0.0),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "Rerun shows web pages with Chromium. \
                             It is downloaded once, and kept in Rerun's cache folder.",
                        )
                        .weak(),
                    )
                    .halign(egui::Align::Center)
                    .wrap(),
                );
            },
        );
        ui.add_space(ACTION_GAP);

        match status {
            CefInstallStatus::Installing { downloaded, total } => {
                installing_ui(ui, *downloaded, *total);
            }
            CefInstallStatus::InstallFailed(err) => {
                ui.error_label(format!("Couldn't download Chromium: {err}"));
                ui.add_space(SMALL_GAP);
                clicked = download_button(ui, "Try again");
            }
            // TODO(rerun-io/egui_crates#263): match `NotInstalled` and `Installed` instead.
            _ => {
                #[expect(clippy::cast_precision_loss, reason = "a size to show")]
                let size = re_format::format_bytes(download_size as f64);
                clicked = download_button(ui, &format!("Download Chromium ({size})"));
            }
        }
    });
    clicked
}

fn download_button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(
        egui::Button::new((icons::DOWNLOAD, text))
            .blue()
            .size_normal(),
    )
    .clicked()
}

/// Shows how much of the download has arrived. `total` is unknown until the server says.
fn installing_ui(ui: &mut egui::Ui, downloaded: u64, total: Option<u64>) {
    #[expect(clippy::cast_precision_loss, reason = "sizes for a progress text")]
    let (downloaded, total) = (downloaded as f64, total.map(|total| total as f64));
    let downloaded_text = re_format::format_bytes(downloaded);

    let width = CONTENT_WIDTH.min(ui.available_width());
    if let Some(total) = total.filter(|total| 0.0 < *total) {
        let total_text = re_format::format_bytes(total);
        ui.progress_bar((downloaded / total) as f32, width);
        ui.add_space(SMALL_GAP);
        ui.label(format!(
            "Downloading Chromium… {downloaded_text} of {total_text}"
        ));
    } else {
        ui.loading_indicator("Downloading Chromium");
        ui.label(format!("Downloading Chromium… {downloaded_text}"));
    }
}

#[cfg(test)]
mod tests {
    use egui_webview::{CefInstallError, CefInstallStatus};

    use super::status_ui;

    #[test]
    fn status_ui_snapshots() {
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(re_ui::apply_style_and_install_loaders)
            .with_size(egui::vec2(500.0, 300.0))
            .build_ui_state(
                |ui, status: &mut CefInstallStatus| {
                    // The size differs per platform, and the snapshots must not.
                    status_ui(ui, status, 123 * 1024 * 1024);
                },
                CefInstallStatus::NotInstalled,
            );

        for (name, status) in [
            ("not_installed", CefInstallStatus::NotInstalled),
            (
                "installing",
                CefInstallStatus::Installing {
                    downloaded: 40 * 1024 * 1024,
                    total: Some(100 * 1024 * 1024),
                },
            ),
            (
                "install_failed",
                CefInstallStatus::InstallFailed(CefInstallError::Stopped),
            ),
        ] {
            *harness.state_mut() = status;
            harness.run();
            harness.snapshot(format!("cef_install_ui_{name}"));
        }
    }
}
