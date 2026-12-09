//! Shared styling and helpers for [`egui_table`] tables.

use egui::emath::GuiRounding as _;
use egui::{Color32, Frame, Stroke, Style};
use egui_table::{CellInfo, Column, HeaderCellInfo, HeaderRow, Table, TableDelegate};

use crate::{TableStyle, UiExt as _, design_tokens_of};

/// Offset in points from the cell edge to the separator stroke.
pub const CELL_SEPARATOR_STROKE_OFFSET: f32 = 0.5;

/// This applies some fixes so that the column resize bar is correctly displayed.
///
/// Remember to revert the styling within the cells!
pub fn apply_table_style_fixes(style: &mut Style) {
    let theme = if style.visuals.dark_mode {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };

    let design_tokens = design_tokens_of(theme);

    style.visuals.widgets.hovered.bg_stroke =
        Stroke::new(1.0, design_tokens.table_interaction_hovered_bg_stroke);
    style.visuals.widgets.active.bg_stroke =
        Stroke::new(1.0, design_tokens.table_interaction_active_bg_stroke);
    // regular vertical lines are drawn in cell_ui to allow cells to be connected
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(0.0, Color32::TRANSPARENT);
}

/// Draw a styled table header cell.
pub fn header_ui<R>(
    ui: &mut egui::Ui,
    table_style: TableStyle,
    connected_to_next_cell: bool,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let rect = ui
        .max_rect()
        .round_to_pixels(ui.pixels_per_point())
        .round_ui();

    ui.painter()
        .rect_filled(rect, 0.0, ui.visuals().table.header_fill);

    let response = Frame::new()
        .inner_margin(ui.tokens().header_cell_margin(table_style))
        .show(ui, content);

    if !connected_to_next_cell {
        ui.painter().vline(
            rect.max.x - CELL_SEPARATOR_STROKE_OFFSET,
            rect.y_range(),
            Stroke::new(1.0, ui.tokens().table_header_stroke_color),
        );
    }

    ui.painter().hline(
        rect.x_range(),
        rect.max.y - CELL_SEPARATOR_STROKE_OFFSET, // Inset so the following row does not overdraw it
        Stroke::new(1.0, ui.tokens().table_header_stroke_color),
    );

    response
}

/// Draw a styled table body cell.
pub fn cell_ui<R>(
    ui: &mut egui::Ui,
    table_style: TableStyle,
    connected_to_next_cell: bool,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let response = Frame::new()
        .inner_margin(ui.tokens().table_cell_margin(table_style))
        .show(ui, content);

    let rect = ui
        .max_rect()
        .round_to_pixels(ui.pixels_per_point())
        .round_ui();

    if !connected_to_next_cell {
        ui.painter().vline(
            rect.max.x - CELL_SEPARATOR_STROKE_OFFSET,
            rect.y_range(),
            Stroke::new(1.0, ui.tokens().table_interaction_noninteractive_bg_stroke),
        );
    }

    ui.painter().hline(
        rect.x_range(),
        rect.max.y - CELL_SEPARATOR_STROKE_OFFSET, // Inset so the following row does not overdraw it
        Stroke::new(1.0, ui.tokens().table_interaction_noninteractive_bg_stroke),
    );

    response
}

/// Show a table with resizable columns and a fixed height for each row.
///
/// The table takes its full content height so that it can scroll with its parent.
/// Columns are sized to fit their contents when the table is first shown.
/// The cell callback receives the zero-based row and column indices.
pub fn embedded_table_ui(
    ui: &mut egui::Ui,
    id_salt: impl egui::AsIdSalt,
    style: TableStyle,
    columns: &[&str],
    num_rows: u64,
    cell_ui: impl FnMut(&mut egui::Ui, u64, usize),
) -> egui::Response {
    let tokens = ui.tokens();
    let header_height = tokens.table_header_height();
    let row_height = tokens.table_row_height(style);
    let cell_widgets = ui.style().visuals.widgets.clone();

    // Bound the child UI to the table's content height. This lets the parent scroll vertically
    // while egui_table still uses the parent's clip rect to render only visible rows.
    let mut rect = ui.available_rect_before_wrap();
    rect.set_height(header_height + row_height * num_rows as f32);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        apply_table_style_fixes(ui.style_mut());
        Table::new()
            .id_salt(id_salt)
            .columns(vec![Column::default(); columns.len()])
            .headers(vec![HeaderRow::new(header_height)])
            .num_rows(num_rows)
            .show(
                ui,
                &mut EmbeddedTable {
                    style,
                    columns,
                    row_height,
                    cell_widgets,
                    cell_ui,
                },
            );
    })
    .response
}

struct EmbeddedTable<'a, F> {
    style: TableStyle,
    columns: &'a [&'a str],
    row_height: f32,
    cell_widgets: egui::style::Widgets,
    cell_ui: F,
}

impl<F: FnMut(&mut egui::Ui, u64, usize)> TableDelegate for EmbeddedTable<'_, F> {
    fn default_row_height(&self) -> f32 {
        self.row_height
    }

    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &HeaderCellInfo) {
        if let Some(&title) = self.columns.get(cell.col_range.start) {
            let is_last = cell.col_range.end == self.columns.len();
            header_ui(ui, self.style, is_last, |ui| {
                ui.style_mut().visuals.widgets = self.cell_widgets.clone();
                ui.strong(title)
            });
        }
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, _row_nr: u64) {
        ui.style_mut().visuals.widgets = self.cell_widgets.clone();
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &CellInfo) {
        let tokens = ui.tokens();
        if !ui.is_sizing_pass() {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        }
        ui.spacing_mut().interact_size.y = tokens.table_content_height(self.style);
        ui.spacing_mut().item_spacing.y = 0.0;
        let is_last = cell.col_nr + 1 == self.columns.len();
        cell_ui(ui, self.style, is_last, |ui| {
            (self.cell_ui)(ui, cell.row_nr, cell.col_nr);
        });
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::{Harness, kittest::Queryable as _};

    use super::*;

    #[test]
    fn embedded_table_scrolls_with_parent() {
        let mut harness = Harness::builder()
            .with_context_setup(crate::apply_style_and_install_loaders)
            .with_size(egui::vec2(220.0, 140.0))
            .with_max_steps(12)
            .build_ui(|ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    embedded_table_ui(
                        ui,
                        "table",
                        TableStyle::Dense,
                        &["Coordinates"],
                        30,
                        |ui, row, _| {
                            ui.label(format!("Row {row}"));
                        },
                    );
                    ui.label("After table");
                });
            });
        harness.run();

        let first_row = harness.get_by_label("Row 0").rect();
        assert!(harness.query_by_label("Row 29").is_none());

        harness.hover_at(first_row.center());
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2_000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        });
        harness.run();

        assert!(harness.query_by_label("Row 0").is_none());
        let last_row = harness.get_by_label("Row 29").rect();
        let after_table = harness.get_by_label("After table").rect();
        assert!(
            last_row.bottom() <= after_table.top() && after_table.bottom() <= 140.0,
            "The last row and following label should both be visible: {last_row:?}, {after_table:?}",
        );
    }
}
