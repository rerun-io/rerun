use egui::{ViewportId, vec2};
use re_ui::{UiExt as _, icons};

/// Window button icons must match the panel toggle icons beside them in the top bar.
#[test]
fn window_buttons() {
    let mut harness =
        re_ui::testing::new_harness(re_ui::testing::TestOptions::Gui, vec2(260.0, 52.0)).build_ui(
            |ui| {
                let top_bar_size = vec2(ui.available_width(), ui.tokens().top_bar_height());
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(top_bar_size, layout, |ui| {
                    ui.native_window_buttons_ui();
                    ui.separator();
                    for icon in [
                        &icons::RIGHT_PANEL_TOGGLE,
                        &icons::BOTTOM_PANEL_TOGGLE,
                        &icons::LEFT_PANEL_TOGGLE,
                    ] {
                        ui.medium_icon_toggle_button(icon, "Panel toggle", &mut true);
                    }
                });
            },
        );
    harness.run();
    harness.snapshot("window_buttons");

    // Maximized windows show the restore button instead of the maximize button.
    harness
        .input_mut()
        .viewports
        .entry(ViewportId::ROOT)
        .or_default()
        .maximized = Some(true);
    harness.run();
    harness.snapshot("window_buttons_maximized");
}
