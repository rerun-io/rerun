use std::fmt::{Display, Formatter};

use crate::UiExt as _;

/// A [`egui_markdown::MarkdownLabel`] in the Rerun style, with a copy button on each code block that shows on hover.
///
/// Like [`egui::Label`], it takes only the width of its text, so popups and tooltips stay narrow.
pub fn markdown_label(id: egui::Id, markdown: &str) -> egui_markdown::MarkdownLabel<'_> {
    egui_markdown::MarkdownLabel::new(id, markdown)
        .hug_content(true)
        .code_block_buttons(&copy_code_button)
        .code_block_buttons_on_hover(true)
}

/// Show a [`markdown_label`], with its tables in the markdown style.
///
/// Markdown tables have lines between all cells and an outline, unlike the other tables of the viewer.
pub fn show_markdown_label(
    ui: &mut egui::Ui,
    label: egui_markdown::MarkdownLabel<'_>,
) -> egui_markdown::MarkdownLabelOutput {
    ui.scope(|ui| {
        ui.visuals_mut().table = markdown_table_style(ui);
        label.show(ui)
    })
    .inner
}

fn markdown_table_style(ui: &egui::Ui) -> egui::TableStyle {
    let line = egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
    egui::TableStyle {
        striped: false,
        header_fill: egui::Color32::TRANSPARENT,
        outer_stroke: line,
        corner_radius: ui.tokens().small_corner_radius().into(),
        header_stroke: line,
        row_stroke: line,
        column_stroke: line,
        cell_margin: egui::Margin::symmetric(6, 3),
        ..ui.visuals().table
    }
}

fn copy_code_button(ui: &mut egui::Ui, code: &str, _language: &str) {
    if ui
        .small_icon_button(&crate::icons::COPY, "Copy code")
        .on_hover_text("Copy code")
        .clicked()
    {
        ui.copy_text(code.to_owned());
    }
}

/// Newtype over [`egui::PointerButton`] which provides a [`Display`] implementation suitable for
/// markdown.
pub struct MouseButtonMarkdown(pub egui::PointerButton);

impl Display for MouseButtonMarkdown {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            egui::PointerButton::Primary => write!(f, "`left` mouse button"),
            egui::PointerButton::Secondary => write!(f, "`right` mouse button"),
            egui::PointerButton::Middle => write!(f, "`middle` mouse button"),
            egui::PointerButton::Extra1 => write!(f, "`extra 1` mouse button"),
            egui::PointerButton::Extra2 => write!(f, "`extra 2` mouse button"),
        }
    }
}

/// Newtype over [`egui::Key`] which provides a [`Display`] implementation suitable for markdown.
pub struct KeyMarkdown(pub egui::Key);

impl Display for KeyMarkdown {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}`", self.0.name())
    }
}
