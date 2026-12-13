//! What the web view shows in place of its page until the user trusts its blueprint.

use re_ui::{ButtonExt as _, icons};

/// The widest the explanation gets.
const CONTENT_WIDTH: f32 = 360.0;

/// Explains that the blueprint wants to show a web page, and returns whether the user trusts
/// the blueprint.
///
/// `url` is the page the blueprint asks for, or `None` when it gives the page as HTML.
/// `sources` are where the blueprint came from, ready to show.
pub fn trust_ui(ui: &mut egui::Ui, url: Option<&str>, sources: &[String]) -> bool {
    let mut trusted = false;
    ui.vertical_centered(|ui| {
        // Puts the content in the upper middle of the view, where the page would start.
        ui.add_space((ui.available_height() / 4.0).clamp(16.0, 96.0));

        ui.label(
            egui::RichText::new("Do you trust this blueprint?")
                .heading()
                .strong(),
        );
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(
            egui::vec2(CONTENT_WIDTH.min(ui.available_width()), 0.0),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                let weak_label = |ui: &mut egui::Ui, text: &str| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).weak())
                            .halign(egui::Align::Center)
                            .wrap(),
                    );
                };
                let monospace_label = |ui: &mut egui::Ui, text: &str| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).monospace())
                            .halign(egui::Align::Center)
                            .wrap(),
                    );
                };

                if let Some(url) = url {
                    weak_label(ui, "This blueprint wants to load the following web page:");
                    ui.add_space(8.0);
                    monospace_label(ui, url);
                } else {
                    weak_label(ui, "This blueprint wants to load a web page.");
                }

                ui.add_space(8.0);
                if sources.is_empty() {
                    weak_label(ui, "Where the blueprint came from is unknown.");
                } else {
                    weak_label(ui, "The blueprint came from:");
                    ui.add_space(8.0);
                    for source in sources {
                        monospace_label(ui, source);
                    }
                }

                ui.add_space(8.0);
                weak_label(
                    ui,
                    "Web pages can run code and reach the network. \
                     Trusting lets every web view in this blueprint load its page \
                     until the Viewer restarts.",
                );
            },
        );
        ui.add_space(24.0);

        trusted = ui
            .add(
                egui::Button::new((icons::VIEW_WEB, "Trust this blueprint"))
                    .blue()
                    .size_normal(),
            )
            .clicked();
    });
    trusted
}
