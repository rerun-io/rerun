//! Proof of concept: shows the log as a searchable transcript of wrapped messages.
//!
//! Unlike the table, this lays out every message on every frame,
//! so it suits transcripts of up to a few thousand messages.

use egui::NumExt as _;
use egui::text::{LayoutJob, TextFormat};
use re_data_ui::item_ui;
use re_log_types::TimeInt;
use re_ui::UiExt as _;
use re_viewer_context::{TimeControlCommand, ViewerContext, auto_color_egui};

use crate::visualizer_system::{Entry, TextLogEntries};

/// Per-view transcript state. Not saved in the blueprint.
#[derive(Clone, PartialEq, Eq, Default, re_byte_size::SizeBytes)]
pub struct TranscriptState {
    pub enabled: bool,

    search: String,

    /// Time of the messages we last scrolled to, or that the user picked by clicking one.
    /// Scrolling only when this changes leaves the user free to scroll within a turn.
    scrolled_to: Option<TimeInt>,
}

/// Toggle and search field. Returns whether the transcript should be shown.
pub fn toolbar_ui(ui: &mut egui::Ui, state: &mut TranscriptState, output: &TextLogEntries) {
    ui.horizontal(|ui| {
        if ui
            .selectable_label(state.enabled, "Transcript")
            .on_hover_text("Show whole messages instead of one line per message")
            .clicked()
        {
            state.enabled = !state.enabled;
            state.scrolled_to = None;
        }
        if state.enabled {
            ui.add(
                egui::TextEdit::singleline(&mut state.search)
                    .hint_text("Search messages…")
                    .desired_width(180.0),
            );
            if !state.search.is_empty() {
                let matches = visible_entries(output, &state.search).count();
                ui.weak(format!("{matches} of {}", output.entries.len()));
            }
        }
    });
}

fn visible_entries<'a>(
    output: &'a TextLogEntries,
    search: &str,
) -> impl Iterator<Item = (usize, &'a Entry)> {
    let needle = search.to_ascii_lowercase();
    output
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| Some((output.first_entry + i, entry.as_ref()?)))
        .filter(move |(_, entry)| {
            needle.is_empty() || entry.body.to_ascii_lowercase().contains(&needle)
        })
}

pub fn transcript_ui(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    state: &mut TranscriptState,
    output: &TextLogEntries,
) {
    let timeline = *ctx.time_ctrl.timeline_name();
    let cursor = ctx.time_ctrl.time_int();
    let time_of = |entry: &Entry| entry.timepoint.get(&timeline).map(TimeInt::from);

    // The messages being "spoken" at the cursor: all that share the last time at or before it.
    let current = cursor.and_then(|cursor| {
        let index = &output.navigation.index;
        let last = index.row_for_time(cursor, true).checked_sub(1)?;
        output.entry(last).and_then(&time_of)
    });
    let follow = state.scrolled_to != current;
    let mut scrolled = false;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (row, entry) in visible_entries(output, &state.search) {
                let time = time_of(entry);
                let is_current = time.is_some() && time == current;
                let response = message_ui(ctx, ui, row, entry, time, is_current, &state.search);

                if is_current && follow && !scrolled {
                    response.scroll_to_me(Some(egui::Align::TOP));
                    scrolled = true;
                }
                if response.clicked()
                    && let Some(time) = time
                {
                    // The clicked message is already on screen, so don't scroll it away.
                    state.scrolled_to = Some(time);
                    ctx.send_time_commands([
                        TimeControlCommand::SetTime(time.into()),
                        TimeControlCommand::Pause,
                    ]);
                }
            }
        });

    if scrolled {
        state.scrolled_to = current;
    }
}

fn message_ui(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    row: usize,
    entry: &Entry,
    time: Option<TimeInt>,
    is_current: bool,
    search: &str,
) -> egui::Response {
    let speaker = entry
        .entity_path
        .last()
        .map_or_else(|| "log".to_owned(), |part| part.ui_string());
    let color = entry
        .color
        .map_or_else(|| speaker_color(&speaker), Into::into);

    let id = ui.make_persistent_id(("transcript_message", row));
    let fill = if is_current {
        ui.visuals().selection.bg_fill.gamma_multiply(0.35)
    } else {
        egui::Color32::TRANSPARENT
    };
    // Sensing on the scope keeps the click area below the time button, which has its own click.
    let builder = egui::UiBuilder::new()
        .scope_id(id)
        .sense(egui::Sense::click());
    let response = ui
        .scope_builder(builder, |ui| {
            egui::Frame::new()
                .fill(fill)
                .corner_radius(4)
                .inner_margin(egui::Margin {
                    left: 12,
                    right: 8,
                    top: 6,
                    bottom: 6,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().at_least(40.0));
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(speaker).strong().color(color));
                        if let Some(time) = time {
                            item_ui::time_button(ctx, ui, ctx.time_ctrl.timeline_name(), time);
                        }
                    });
                    ui.add(
                        egui::Label::new(highlighted(ui, &entry.body, search)).selectable(false),
                    );
                });
        })
        .response;

    let rect = response.rect;
    ui.painter().rect_filled(
        rect.with_max_x(rect.min.x + 3.0),
        egui::CornerRadius::same(2),
        color,
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, entry.body.as_str()));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The same speaker always gets the same color.
fn speaker_color(speaker: &str) -> egui::Color32 {
    auto_color_egui(speaker.bytes().fold(0_u16, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    }))
}

/// Wrapped text with every case-insensitive (ASCII) match marked.
fn highlighted(ui: &egui::Ui, body: &str, search: &str) -> LayoutJob {
    let plain = TextFormat {
        font_id: egui::TextStyle::Body.resolve(ui.style()),
        color: ui.visuals().text_color(),
        ..Default::default()
    };
    let mark = TextFormat {
        color: ui.tokens().strong_fg_color,
        background: ui.visuals().warn_fg_color.gamma_multiply(0.45),
        ..plain.clone()
    };

    let mut job = LayoutJob::default();
    let mut rest = 0;
    if !search.is_empty() {
        // ASCII lowercasing keeps byte offsets, so matches index straight into `body`.
        let haystack = body.to_ascii_lowercase();
        for (start, found) in haystack.match_indices(&search.to_ascii_lowercase()) {
            let end = start + found.len();
            job.append(&body[rest..start], 0.0, plain.clone());
            job.append(&body[start..end], 0.0, mark.clone());
            rest = end;
        }
    }
    job.append(&body[rest..], 0.0, plain);
    job
}
