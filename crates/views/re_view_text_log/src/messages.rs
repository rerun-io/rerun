//! Shows whole messages, with those logged at the same time grouped into a turn.
//!
//! The scroll position is kept relative to a turn rather than to the top of the log. Turns that
//! load, fold or get measured above the viewport therefore never move what the user is reading.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use egui::NumExt as _;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, Galley, Pos2, Rect, Vec2, pos2, vec2};
use re_chunk_store::RowId;
use re_log_types::hash::Hash64;
use re_log_types::{TimeInt, TimelineName};
use re_sdk_types::blueprint::components::PlayState;
use re_sdk_types::components::TextLogLevel;
use re_viewer_context::{TimeControlCommand, ViewerContext, auto_color_for_entity_path};

use crate::visualizer_system::{Entry, TextLogEntries};

const PADDING: f32 = 10.0;
const TURN_GAP: f32 = 6.0;
const MESSAGE_GAP: f32 = 5.0;
const LABEL_WIDTH: f32 = 78.0;

/// Room for the "+12 lines" button.
const FOLD_WIDTH: f32 = 64.0;

/// Longer messages are folded to this many lines.
const MAX_LINES: usize = 12;

/// How much of the previous turns to keep in view when moving on to a turn.
const PEEK: f32 = 48.0;

/// Speed at which the view glides to a turn, in 1/seconds.
const GLIDE_SPEED: f32 = 9.0;

/// Turns to measure per frame in addition to those around the viewport.
const MEASURE_PER_FRAME: usize = 24;

/// Per-view state that is not saved in the blueprint.
#[derive(Clone, PartialEq, Default, re_byte_size::SizeBytes)]
pub struct MessagesState {
    timeline: Option<TimelineName>,
    cursor: Option<TimeInt>,

    /// The turn at the top of the viewport, and how far the viewport starts below its top.
    anchor: Option<(TimeInt, f32)>,

    /// The turn at the cursor.
    active: Option<TimeInt>,

    /// Set once the user scrolls, until they ask to follow the cursor again.
    detached: bool,

    /// Whether the view is still moving to the active turn.
    gliding: bool,

    /// Measured turn heights, with a hash of everything that determines them.
    heights: BTreeMap<TimeInt, (u64, f32)>,

    /// Messages the user folded or unfolded.
    toggled: BTreeSet<(RowId, usize)>,
}

impl MessagesState {
    /// Whether the user scrolled away from the cursor.
    pub fn is_detached(&self) -> bool {
        self.detached
    }
}

pub struct MessagesFormat<'a> {
    pub monospace: bool,

    /// Text to mark in each message, in ASCII lowercase.
    pub highlight: Option<&'a str>,

    pub show_labels: bool,

    /// Timelines shown in the header of each turn.
    pub timelines: Vec<TimelineName>,
}

/// All messages logged at the same time on the active timeline.
struct Turn<'a> {
    time: TimeInt,
    rows: Range<usize>,

    /// In the order they were logged.
    messages: Vec<&'a Entry>,
}

/// Returns the visible rows.
pub fn messages_ui(
    ctx: &ViewerContext<'_>,
    ui: &mut egui::Ui,
    state: &mut MessagesState,
    output: &TextLogEntries,
    format: &MessagesFormat<'_>,
) -> Range<usize> {
    re_tracing::profile_function!();

    let timeline = *ctx.time_ctrl.timeline_name();
    if state.timeline != Some(timeline) {
        *state = MessagesState {
            timeline: Some(timeline),
            toggled: std::mem::take(&mut state.toggled),
            ..Default::default()
        };
    }

    let turns = group_turns(output, timeline);
    if turns.is_empty() {
        let text = if format.highlight.is_some() {
            "No matching messages"
        } else {
            "No messages"
        };
        ui.centered_and_justified(|ui| ui.weak(text));
        return 0..0;
    }

    let cursor = ctx.time_ctrl.time_int();
    let active = cursor.and_then(|cursor| {
        turns
            .partition_point(|turn| turn.time <= cursor)
            .checked_sub(1)
    });
    let is_first_frame = state.anchor.is_none();
    if state.cursor != cursor {
        state.cursor = cursor;
        // Moving the cursor by hand is a request to see what is there.
        if ctx.time_ctrl.play_state() == PlayState::Paused {
            state.detached = false;
        }
    }

    let view_size = ui.available_size();
    let anchor = state.anchor.map_or(0, |(time, _)| {
        turns
            .partition_point(|turn| turn.time < time)
            .at_most(turns.len() - 1)
    });
    let layouter = TurnLayouter {
        ctx,
        format,
        toggled: &state.toggled,
        width: view_size.x,
        ui,
    };
    let measured_all = measure(
        &layouter,
        &turns,
        [anchor, active.unwrap_or(anchor)],
        view_size.y,
        &mut state.heights,
    );
    let tops = turn_tops(&turns, &state.heights);
    let content_height = tops.last().copied().unwrap_or_default();
    let max_offset = (content_height - view_size.y).at_least(0.0);

    let mut offset = tops[anchor] + state.anchor.map_or(0.0, |(_, below)| below);

    let active_time = active.map(|active| turns[active].time);
    let active_changed = state.active != active_time;
    state.active = active_time;
    if let Some(active) = active.filter(|_| !state.detached) {
        let (top, bottom) = (tops[active], tops[active + 1]);
        let target = (top - PEEK).clamp(0.0, max_offset);
        // The highlight walks down the page, and the view only moves once it would leave it.
        let in_view = offset <= top && (bottom <= offset + view_size.y || top <= offset + PEEK);
        if is_first_frame {
            offset = target;
        } else if active_changed && !in_view {
            state.gliding = true;
        }
        if state.gliding {
            // Gliding across many pages is just a blur, so jump most of the way.
            offset = offset.clamp(target - view_size.y, target + view_size.y);
            let dt = ui.input(|input| input.stable_dt).at_most(0.1);
            offset = egui::lerp(offset..=target, 1.0 - (-GLIDE_SPEED * dt).exp());
            if (offset - target).abs() < 0.5 {
                offset = target;
                state.gliding = false;
            }
        }
    }
    let offset = offset.clamp(0.0, max_offset);

    let view_rect = ui.available_rect_before_wrap();
    let mut clicked_turn = None;
    let mut clicked_fold = None;
    let scroll = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .vertical_scroll_offset(offset)
        .show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            ui.set_width(view_size.x);
            ui.set_height(content_height);

            let first = first_visible(&tops, viewport.min.y);
            for (i, turn) in turns.iter().enumerate().skip(first) {
                if tops[i] > viewport.max.y {
                    break;
                }
                let rect = Rect::from_min_max(
                    origin + vec2(0.0, tops[i]),
                    origin + vec2(view_size.x, tops[i + 1] - TURN_GAP),
                );
                let layout = TurnLayouter {
                    ctx,
                    format,
                    toggled: &state.toggled,
                    width: view_size.x,
                    ui,
                }
                .layout(turn);
                let id = ui.make_persistent_id(("text_log_turn", turn.time));
                let response = ui
                    .interact(rect, id, egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, &layout.header)
                });
                if response.clicked() {
                    clicked_turn = Some(turn.time);
                }
                let when = match active {
                    Some(active) if i < active => When::Past,
                    Some(active) if i == active => When::Active,
                    _ => When::Future,
                };
                layout.paint(ui, rect, when, response.hovered());
                for (fold_rect, message) in layout.folds {
                    let response = ui
                        .interact(
                            fold_rect.translate(rect.min.to_vec2()),
                            id.with(message),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        clicked_fold = Some(message);
                    }
                }
            }
        });

    let new_offset = scroll.state.clamped_offset().y;
    if (new_offset - offset).abs() > 0.5 {
        state.detached = true;
        state.gliding = false;
    }
    let first = first_visible(&tops, new_offset);
    state.anchor = Some((turns[first].time, new_offset - tops[first]));

    if state.detached && follow_button_ui(ui, view_rect) {
        state.detached = false;
        state.gliding = true;
    }
    if let Some(time) = clicked_turn {
        state.detached = false;
        ctx.send_time_commands([TimeControlCommand::SetTime(time.into())]);
    }
    if let Some(message) = clicked_fold
        && !state.toggled.remove(&message)
    {
        state.toggled.insert(message);
    }
    if state.gliding || !measured_all || clicked_fold.is_some() {
        ui.ctx().request_repaint();
    }

    let last = first_visible(&tops, new_offset + view_size.y);
    turns[first].rows.start..turns[last].rows.end
}

fn group_turns(output: &TextLogEntries, timeline: TimelineName) -> Vec<Turn<'_>> {
    let mut turns: Vec<Turn<'_>> = Vec::new();
    for (i, entry) in output.entries.iter().enumerate() {
        let Some(entry) = entry else { continue };
        let Some(time) = entry.timepoint.get(&timeline).map(TimeInt::from) else {
            continue;
        };
        let row = output.first_entry + i;
        match turns.last_mut() {
            Some(turn) if turn.time == time => {
                turn.rows.end = row + 1;
                turn.messages.push(entry);
            }
            _ => turns.push(Turn {
                time,
                rows: row..row + 1,
                messages: vec![entry],
            }),
        }
    }
    for turn in &mut turns {
        turn.messages.sort_by_key(|entry| entry.id);
    }
    turns
}

/// Measures all turns around the given ones, and some of the others.
/// Returns whether all turns have been measured.
fn measure(
    layouter: &TurnLayouter<'_>,
    turns: &[Turn<'_>],
    centers: [usize; 2],
    view_height: f32,
    heights: &mut BTreeMap<TimeInt, (u64, f32)>,
) -> bool {
    let around = |center: usize| {
        // Turns are never this small, so this covers more than a page in each direction.
        let reach = (view_height / 40.0) as usize + 2;
        center.saturating_sub(reach)..(center + reach).at_most(turns.len())
    };
    let near = centers.map(around);

    let mut budget = MEASURE_PER_FRAME;
    let mut complete = true;
    for (i, turn) in turns.iter().enumerate() {
        let hash = layouter.hash(turn);
        let known = heights.get(&turn.time);
        if known.is_some_and(|(known, _)| *known == hash) {
            continue;
        }
        let height = if near.iter().any(|range| range.contains(&i)) {
            layouter.layout(turn).height
        } else if budget > 0 {
            budget -= 1;
            layouter.layout(turn).height
        } else {
            complete = false;
            continue;
        };
        heights.insert(turn.time, (hash, height));
    }
    complete
}

/// The top of each turn, followed by the end of the content.
fn turn_tops(turns: &[Turn<'_>], heights: &BTreeMap<TimeInt, (u64, f32)>) -> Vec<f32> {
    let mut top = 0.0;
    let mut tops = Vec::with_capacity(turns.len() + 1);
    for turn in turns {
        tops.push(top);
        top += heights.get(&turn.time).map_or_else(
            || 40.0 + 22.0 * turn.messages.len() as f32,
            |(_, height)| *height,
        ) + TURN_GAP;
    }
    tops.push(top);
    tops
}

/// The turn at the given offset from the top of the content.
fn first_visible(tops: &[f32], offset: f32) -> usize {
    let num_turns = tops.len() - 1;
    tops[1..]
        .partition_point(|bottom| *bottom <= offset)
        .at_most(num_turns - 1)
}

fn follow_button_ui(ui: &egui::Ui, view_rect: Rect) -> bool {
    let text = "Follow playback";
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE);
    let rect = Align2::CENTER_BOTTOM.anchor_size(
        view_rect.center_bottom() - vec2(0.0, 12.0),
        galley.size() + vec2(24.0, 10.0),
    );
    let response = ui
        .interact(
            rect,
            ui.scope_id().with("follow_playback"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    ui.painter()
        .rect_filled(rect, 12.0, ui.visuals().selection.bg_fill);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
    response.clicked()
}

/// When a turn happens relative to the time cursor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum When {
    Past,
    Active,
    Future,
}

/// Everything to paint for one turn, relative to its top left corner.
struct TurnLayout {
    height: f32,
    header: String,
    rects: Vec<(Rect, f32, Color32)>,
    texts: Vec<(Pos2, Arc<Galley>)>,

    /// Buttons that fold or unfold a message.
    folds: Vec<(Rect, (RowId, usize))>,
}

impl TurnLayout {
    fn text(&mut self, pos: Pos2, galley: Arc<Galley>) {
        self.texts.push((pos, galley));
    }

    fn paint(&self, ui: &egui::Ui, rect: Rect, when: When, hovered: bool) {
        let mut painter = ui.painter().clone();
        let accent = ui.visuals().selection.bg_fill;
        if when == When::Active {
            painter.rect_filled(rect, 6.0, accent.gamma_multiply(0.22));
            painter.rect_filled(rect.with_max_x(rect.min.x + 3.0), 2.0, accent);
        } else if hovered {
            painter.rect_filled(rect, 6.0, ui.visuals().text_color().gamma_multiply(0.05));
        }
        if when == When::Future && !hovered {
            painter.multiply_opacity(0.65);
        }
        let offset = rect.min.to_vec2();
        for (rect, rounding, color) in &self.rects {
            painter.rect_filled(rect.translate(offset), *rounding, *color);
        }
        for (pos, galley) in &self.texts {
            painter.galley(*pos + offset, galley.clone(), Color32::PLACEHOLDER);
        }
    }
}

struct TurnLayouter<'a> {
    ctx: &'a ViewerContext<'a>,
    ui: &'a egui::Ui,
    format: &'a MessagesFormat<'a>,
    toggled: &'a BTreeSet<(RowId, usize)>,
    width: f32,
}

impl TurnLayouter<'_> {
    /// Changes whenever the height of the turn may change.
    fn hash(&self, turn: &Turn<'_>) -> u64 {
        let messages: Vec<_> = turn
            .messages
            .iter()
            .map(|entry| {
                (
                    entry.id,
                    entry.fields.len(),
                    entry.level.as_ref().map(|level| level.as_str()),
                    self.toggled.contains(&entry.id),
                )
            })
            .collect();
        Hash64::hash((
            messages,
            self.width.to_bits(),
            self.format.monospace,
            self.format.highlight,
            self.format.show_labels,
            self.format.timelines.len(),
        ))
        .hash64()
    }

    fn layout(&self, turn: &Turn<'_>) -> TurnLayout {
        let mut layout = TurnLayout {
            height: 0.0,
            header: String::new(),
            rects: Vec::new(),
            texts: Vec::new(),
            folds: Vec::new(),
        };
        let mut y = 6.0;
        y += self.header(turn, y, &mut layout) + MESSAGE_GAP;
        for entry in &turn.messages {
            y += self.message(entry, y, &mut layout) + MESSAGE_GAP;
        }
        layout.height = (y + 3.0).ceil();
        layout
    }

    /// The time of the turn on each shown timeline.
    fn header(&self, turn: &Turn<'_>, y: f32, layout: &mut TurnLayout) -> f32 {
        let visuals = self.ui.visuals();
        let active = *self.ctx.time_ctrl.timeline_name();
        let mut job = LayoutJob::default();
        for timeline in &self.format.timelines {
            let Some(time) = turn
                .messages
                .first()
                .and_then(|entry| entry.timepoint.get(timeline))
            else {
                continue;
            };
            let time = self
                .ctx
                .recording()
                .timeline_type(timeline)
                .format(TimeInt::from(time), self.ctx.app_options().timestamp_format);
            let color = if *timeline == active {
                visuals.strong_text_color()
            } else {
                visuals.weak_text_color()
            };
            let space = if job.is_empty() { 0.0 } else { 14.0 };
            let name = format!("{timeline} ");
            job.append(&name, space, self.small(visuals.weak_text_color()));
            job.append(&time, 0.0, self.small(color));
        }
        layout.header.clone_from(&job.text);
        let galley = self.ui.painter().layout_job(job);
        let height = galley.size().y;
        layout.text(pos2(PADDING, y), galley);
        height
    }

    fn message(&self, entry: &Entry, top: f32, layout: &mut TurnLayout) -> f32 {
        let visuals = self.ui.visuals();
        let level = entry.level.as_ref().map(|level| level.as_str());
        let is_quiet = matches!(level, Some(TextLogLevel::DEBUG | TextLogLevel::TRACE));
        let is_alert = matches!(
            level,
            Some(TextLogLevel::WARN | TextLogLevel::ERROR | TextLogLevel::CRITICAL)
        );
        let level_color = level.filter(|_| is_alert).map(|level| match level {
            TextLogLevel::WARN => visuals.warn_fg_color,
            _ => visuals.error_fg_color,
        });
        let color = entry
            .color
            .map(Color32::from)
            .or(level_color)
            .unwrap_or_else(|| auto_color_for_entity_path(&entry.entity_path).into());
        // Messages with a color of their own stand out. The others only get a colored label.
        let is_tinted = !is_quiet && (entry.color.is_some() || is_alert);
        let text_color = if is_quiet {
            visuals.weak_text_color()
        } else if is_tinted {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
        };

        let inner = if is_tinted { 5.0 } else { 0.0 };
        let mut left = PADDING + 10.0;
        let right = self.width - PADDING - 6.0;
        let y = top + inner;

        if self.format.show_labels {
            let name = entry
                .entity_path
                .last()
                .map_or_else(|| "log".to_owned(), |part| part.ui_string());
            let mut job = LayoutJob::simple_singleline(name, self.small(color).font_id, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(LABEL_WIDTH - 8.0);
            let galley = self.ui.painter().layout_job(job);
            layout.text(pos2(left, y + 1.5), galley);
            left += LABEL_WIDTH;
        }

        let max_lines = if is_quiet { 1 } else { MAX_LINES };
        let body = entry.body.trim_end();
        let mut galley = self.body(body, text_color, right - left, usize::MAX);
        let num_lines = galley.rows.len();
        let mut width = right - left;
        if num_lines > max_lines {
            width -= FOLD_WIDTH;
            // Never hide what the user searched for.
            let has_match = self.format.highlight.is_some();
            let folded = self.toggled.contains(&entry.id) == has_match;
            galley = self.body(
                body,
                text_color,
                width,
                if folded { max_lines } else { usize::MAX },
            );
            let text = if folded {
                format!("+{} lines", num_lines - max_lines)
            } else {
                "show less".to_owned()
            };
            let button = self.ui.painter().layout_no_wrap(
                text,
                self.small(text_color).font_id,
                visuals.hyperlink_color,
            );
            let rect = Align2::RIGHT_TOP.anchor_size(pos2(right, y + 1.0), button.size());
            layout.text(rect.min, button);
            layout.folds.push((rect.expand(4.0), entry.id));
        }

        let body_size = galley.size();
        let one_line = galley.rows.len() <= 1;
        layout.text(pos2(left, y), galley);
        let mut height = body_size.y;
        if !entry.fields.is_empty() {
            // Short messages such as the name of an action share a line with their values.
            let start = if body.is_empty() {
                Vec2::ZERO
            } else if one_line && body_size.x < 0.5 * width {
                vec2(body_size.x + 10.0, 0.0)
            } else {
                vec2(0.0, body_size.y + 5.0)
            };
            let bottom = self.fields(entry, pos2(left, y), start, width, layout);
            height = height.at_least(bottom);
        }

        height += 2.0 * inner;
        let rect =
            Rect::from_min_size(pos2(PADDING, top), vec2(self.width - 2.0 * PADDING, height));
        if is_tinted {
            layout.rects.push((rect, 4.0, color.gamma_multiply(0.13)));
        }
        let bar = color.gamma_multiply(if is_quiet { 0.45 } else { 1.0 });
        layout
            .rects
            .push((rect.with_max_x(rect.min.x + 3.0), 1.5, bar));
        height
    }

    /// Values logged next to the text. Returns the bottom of the last one, relative to `origin`.
    fn fields(
        &self,
        entry: &Entry,
        origin: Pos2,
        start: Vec2,
        width: f32,
        layout: &mut TurnLayout,
    ) -> f32 {
        let visuals = self.ui.visuals();
        let margin = vec2(6.0, 1.0);
        let mut at = start;
        let mut bottom = start.y;
        for (name, value) in &entry.fields {
            let mut job = LayoutJob::default();
            job.append(name, 0.0, self.small(visuals.weak_text_color()));
            job.append(value, 5.0, self.small(visuals.strong_text_color()));
            job.wrap = egui::text::TextWrapping::truncate_at_width(width - 2.0 * margin.x);
            let galley = self.ui.painter().layout_job(job);
            let size = galley.size() + 2.0 * margin;
            if at.x > 0.0 && at.x + size.x > width {
                at = vec2(0.0, at.y + size.y + 4.0);
            }
            let rect = Rect::from_min_size(origin + at, size);
            layout
                .rects
                .push((rect, 4.0, visuals.text_color().gamma_multiply(0.12)));
            layout.text(rect.min + margin, galley);
            bottom = bottom.max(at.y + size.y);
            at.x += size.x + 4.0;
        }
        bottom
    }

    fn body(&self, body: &str, color: Color32, width: f32, max_rows: usize) -> Arc<Galley> {
        let mut job = marked_text(
            self.ui,
            body,
            color,
            self.format.monospace,
            self.format.highlight,
        );
        job.wrap.max_width = width.at_least(40.0);
        job.wrap.max_rows = max_rows;
        self.ui.painter().layout_job(job)
    }

    fn small(&self, color: Color32) -> TextFormat {
        let mut font_id = egui::TextStyle::Body.resolve(self.ui.style());
        font_id.size = (font_id.size - 1.0).at_least(9.0);
        TextFormat {
            font_id,
            color,
            ..Default::default()
        }
    }
}

/// `body` with every match of `highlight` marked, which must be in ASCII lowercase.
pub fn marked_text(
    ui: &egui::Ui,
    body: &str,
    color: Color32,
    monospace: bool,
    highlight: Option<&str>,
) -> LayoutJob {
    let style = if monospace {
        egui::TextStyle::Monospace
    } else {
        egui::TextStyle::Body
    };
    let plain = TextFormat {
        font_id: style.resolve(ui.style()),
        color,
        ..Default::default()
    };
    let marked = TextFormat {
        background: ui.visuals().warn_fg_color.gamma_multiply(0.45),
        ..plain.clone()
    };

    let mut job = LayoutJob::default();
    let mut rest = 0;
    if let Some(needle) = highlight {
        // ASCII lowercasing keeps byte offsets, so matches index straight into `body`.
        for (start, found) in body.to_ascii_lowercase().match_indices(needle) {
            job.append(&body[rest..start], 0.0, plain.clone());
            rest = start + found.len();
            job.append(&body[start..rest], 0.0, marked.clone());
        }
    }
    job.append(&body[rest..], 0.0, plain);
    job
}
