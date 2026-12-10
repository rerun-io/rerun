use std::sync::Arc;

use arrow::array::{Array, ArrayRef, ListArray};
use arrow::buffer::OffsetBuffer;
use arrow::datatypes::Field;
use arrow::error::ArrowError;
use re_format::TimestampFormat;
use re_ui::list_item::list_item_scope;
use re_ui::syntax_highlighting::SyntaxHighlightedBuilder;
use re_ui::{UiExt as _, UiLayout};

use crate::datatype_ui::DataTypeUi;
use crate::show_index::{ArrayUi, DisplayOptions, items_highlighted, items_ui};

pub fn arrow_ui(
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
    timestamp_format: TimestampFormat,
    array: &dyn Array,
) {
    re_tracing::profile_function!();

    with_arrow_style(ui, ui_layout, |ui| match make_ui(timestamp_format, array) {
        Ok(array_formatter) => match ui_layout {
            UiLayout::SelectionPanel => {
                // Data type has a separate scope to prevent items from being aligned.
                // If they are aligned it makes it confusingly look like a table.
                list_item_scope(ui, "arrow_data_type_ui", |ui| {
                    DataTypeUi::new(array.data_type()).list_item_ui(ui);
                });
                list_item_scope(ui, "arrow_ui", |ui| {
                    if array.len() == 1 {
                        array_formatter.show_value(0, ui);
                    } else {
                        array_formatter.show(ui);
                    }
                });
            }
            UiLayout::Tooltip | UiLayout::List | UiLayout::Inline => {
                let highlighted = if array.len() == 1 {
                    array_formatter.value_highlighted(0)
                } else {
                    array_formatter.highlighted()
                };
                summary_ui(ui, ui_layout, highlighted, |ui| {
                    details_ui(ui, timestamp_format, array);
                });
            }
        },
        Err(err) => {
            ui.error_with_details_on_hover(err.to_string());
        }
    });
}

/// Show several arrays as one list, with one item per array.
///
/// For example the rows of one component logged onto the same time point.
/// The arrays are shown in place, without being concatenated, so showing them copies no data.
pub fn arrays_as_list_ui(
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
    timestamp_format: TimestampFormat,
    arrays: &[ArrayRef],
) {
    re_tracing::profile_function!();

    let items: Vec<ArrayRef> = arrays.iter().map(as_single_item).collect();
    let options = DisplayOptions {
        timestamp_format,
        ..Default::default()
    };

    with_arrow_style(ui, ui_layout, |ui| match ui_layout {
        UiLayout::SelectionPanel => {
            // No data type row, since the arrays may differ in data type.
            list_item_scope(ui, "arrow_ui", |ui| items_ui(ui, &items, &options));
        }
        UiLayout::Tooltip | UiLayout::List | UiLayout::Inline => {
            summary_ui(ui, ui_layout, items_highlighted(&items, &options), |ui| {
                details_frame_ui(ui, |ui| items_ui(ui, &items, &options));
            });
        }
    });
}

/// Turn `array` into an array of exactly one item.
///
/// An array of one instance is returned as is.
/// An array of several instances is wrapped into a list of them, without copying them.
fn as_single_item(array: &ArrayRef) -> ArrayRef {
    if array.len() == 1 {
        return array.clone();
    }
    let field = Arc::new(Field::new_list_field(array.data_type().clone(), true));
    let offsets = OffsetBuffer::from_lengths([array.len()]);
    Arc::new(ListArray::new(field, offsets, array.clone(), None))
}

fn with_arrow_style(
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    // Should always be able to copy out raw arrow values!
    let previous_selectable_labels = ui.style().interaction.selectable_labels;
    ui.style_mut().interaction.selectable_labels = true;

    let previous_wrap_mode = ui.style().wrap_mode;
    if ui_layout != UiLayout::Inline {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    }

    add_contents(ui);

    ui.style_mut().wrap_mode = previous_wrap_mode;
    ui.style_mut().interaction.selectable_labels = previous_selectable_labels;
}

/// A one-line summary, which shows `details` on hover outside of tooltips.
fn summary_ui(
    ui: &mut egui::Ui,
    ui_layout: UiLayout,
    highlighted: Result<SyntaxHighlightedBuilder, ArrowError>,
    details: impl FnOnce(&mut egui::Ui),
) {
    match highlighted {
        Ok(job) => {
            if ui_layout == UiLayout::Tooltip || ui.is_tooltip() {
                ui_layout.data_label(ui, job);
            } else {
                ui_layout.data_label_with_details(ui, &job, details);
            }
        }
        Err(err) => {
            ui.error_with_details_on_hover(err.to_string());
        }
    }
}

/// Taller details scroll, so that every row stays reachable.
const DETAILS_MAX_HEIGHT: f32 = 400.0;

/// The full tree of `array`, shown on hover when its one-line summary leaves something out.
fn details_ui(ui: &mut egui::Ui, timestamp_format: TimestampFormat, array: &dyn Array) {
    let array_formatter = match make_ui(timestamp_format, array) {
        Ok(array_formatter) => array_formatter,
        Err(err) => {
            ui.error_with_details_on_hover(err.to_string());
            return;
        }
    };

    // A single leaf value (e.g. a long string) has no tree to show, so show all of its text.
    if array.len() == 1 && !array_formatter.is_item_nested() {
        match array_formatter.value_highlighted(0) {
            Ok(job) => {
                egui::ScrollArea::vertical()
                    .max_height(DETAILS_MAX_HEIGHT)
                    .show(ui, |ui| UiLayout::SelectionPanel.data_label(ui, job));
            }
            Err(err) => {
                ui.error_with_details_on_hover(err.to_string());
            }
        }
        return;
    }

    details_frame_ui(ui, |ui| {
        if array.len() == 1 {
            array_formatter.show_value(0, ui);
        } else {
            array_formatter.show(ui);
        }
    });
}

/// A scrolling frame for the tree shown on hover.
fn details_frame_ui(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    ui.set_width(ui.spacing().tooltip_width);

    egui::ScrollArea::vertical()
        .max_height(DETAILS_MAX_HEIGHT)
        .show(ui, |ui| {
            list_item_scope(ui, "arrow_ui_details", add_contents);
        });
}

pub(crate) fn make_ui(
    timestamp_format: TimestampFormat,
    array: &dyn Array,
) -> Result<ArrayUi<'_>, ArrowError> {
    let array_ui = ArrayUi::try_new(
        array,
        &DisplayOptions {
            timestamp_format,
            max_string_chars: if array.len() > 1 { 100 } else { usize::MAX },
            ..Default::default()
        },
    )?;
    Ok(array_ui)
}
