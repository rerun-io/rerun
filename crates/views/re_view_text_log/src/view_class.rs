use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use egui::NumExt as _;
use re_data_ui::item_ui::{self, timeline_button};
use re_log::ResultExt as _;
use re_log_types::{EntityPath, TimeInt, TimelineName};
use re_sdk_types::blueprint::archetypes::{TextLogColumns, TextLogFormat, TextLogRows};
use re_sdk_types::blueprint::components::{Enabled, TextLogColumn, TimelineColumn};
use re_sdk_types::blueprint::encodings as bp_encodings;
use re_sdk_types::components::{Text, TextLogLevel};
use re_sdk_types::{View as _, ViewClassIdentifier};
use re_ui::list_item::LabelContent;
use re_ui::table::{apply_table_style_fixes, cell_ui, header_ui};
use re_ui::{Help, TableStyle, UiExt as _};
use re_viewer_context::{
    IdentifiedViewSystem as _, ViewClass, ViewClassExt as _, ViewClassRegistryError, ViewContext,
    ViewId, ViewQuery, ViewSpawnContext, ViewState, ViewStateExt as _, ViewSystemExecutionError,
    ViewerContext, level_to_rich_text,
};
use re_viewport_blueprint::ViewProperty;

use crate::text_log_navigation::{TextLogNavigationController, TextLogScroll};
use crate::text_log_row_heights::{RowHeightsKey, TextLogRowHeights};

use super::visualizer_system::{TextLogEntries, TextLogSystem, text_filter};

#[derive(Clone, PartialEq, Default, re_byte_size::SizeBytes)]
pub struct TextViewState {
    pub navigation: TextLogNavigationController,

    row_heights: TextLogRowHeights,

    /// Whether to show the search field even though there is no text filter.
    search_open: bool,

    /// Shared discovery labels remain independent of per-view navigation.
    levels: Arc<BTreeSet<TextLogLevel>>,
}

impl ViewState for TextViewState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn heap_size_bytes(&self) -> u64 {
        re_byte_size::SizeBytes::heap_size_bytes(self)
    }
}

#[derive(Default)]
pub struct TextView;

type ViewType = re_sdk_types::blueprint::views::TextLogView;

impl ViewClass for TextView {
    fn identifier() -> ViewClassIdentifier {
        ViewType::identifier()
    }

    fn display_name(&self) -> &'static str {
        "Text log"
    }

    fn icon(&self) -> &'static re_ui::Icon {
        &re_ui::icons::VIEW_LOG
    }

    fn help(&self, _os: egui::os::OperatingSystem) -> Help {
        Help::new("Text log view")
            .docs_link("https://rerun.com/docs/reference/types/views/text_log_view")
            .markdown(
                "TextLog entries over time.

Filter message types and toggle column visibility in a selection panel.",
            )
    }

    fn on_register(
        &self,
        system_registry: &mut re_viewer_context::ViewSystemRegistrator<'_>,
    ) -> Result<(), ViewClassRegistryError> {
        system_registry.register_array_fallback_provider(
            TextLogColumns::descriptor_timeline_columns().component,
            |ctx| {
                let active_timeline = ctx.viewer_ctx().time_ctrl.timeline_name();
                vec![TimelineColumn(bp_encodings::TimelineColumn {
                    visible: true.into(),
                    timeline: active_timeline.as_str().into(),
                })]
            },
        );

        system_registry.register_array_fallback_provider(
            TextLogColumns::descriptor_text_log_columns().component,
            |_ctx| {
                [
                    bp_encodings::TextLogColumnKind::EntityPath,
                    bp_encodings::TextLogColumnKind::LogLevel,
                    bp_encodings::TextLogColumnKind::Body,
                ]
                .map(|kind| {
                    TextLogColumn(bp_encodings::TextLogColumn {
                        kind,
                        visible: true.into(),
                    })
                })
            },
        );

        system_registry.register_array_fallback_provider(
            TextLogRows::descriptor_filter_by_log_level().component,
            |ctx| {
                let Ok(state) = ctx.view_state().downcast_ref::<TextViewState>() else {
                    re_log::error_once!(
                        "Failed to get `TextViewState` in text log view fallback, this is a bug."
                    );

                    return Vec::new();
                };
                state.levels.iter().cloned().collect::<Vec<_>>()
            },
        );
        system_registry.register_visualizer::<TextLogSystem>()
    }

    fn new_state(&self) -> Box<dyn ViewState> {
        Box::<TextViewState>::default()
    }

    fn preferred_tile_aspect_ratio(&self, _state: &dyn ViewState) -> Option<f32> {
        Some(2.0) // Make text logs wide
    }

    fn layout_priority(&self) -> re_viewer_context::ViewClassLayoutPriority {
        re_viewer_context::ViewClassLayoutPriority::Low
    }

    fn spawn_heuristics(
        &self,
        ctx: &ViewerContext<'_>,
        spawn_context: ViewSpawnContext,
    ) -> re_viewer_context::ViewSpawnHeuristics {
        re_viewer_context::suggest_root_view_if_indicated_for(
            ctx,
            spawn_context,
            [TextLogSystem::identifier()],
        )
    }

    fn selection_ui<'a>(
        &'a self,
        _view_ctx: &re_viewer_context::ViewContext<'_>,
    ) -> re_viewer_context::ViewSelectionUi<'a> {
        re_viewer_context::ViewSelectionUi::properties_ui(move |ui, ctx| {
            ui.list_item_scope("text_log_selection_ui", |ui| {
                re_view::view_property_ui::<TextLogColumns>(ctx, ui);
                view_property_ui_rows(ctx, ui);
                re_view::view_property_ui::<TextLogFormat>(ctx, ui);
            });

            Ok(())
        })
    }

    fn extra_title_bar_ui(
        &self,
        ctx: &ViewerContext<'_>,
        ui: &mut egui::Ui,
        state: &mut dyn ViewState,
        space_origin: &EntityPath,
        view_id: ViewId,
    ) -> Result<(), ViewSystemExecutionError> {
        let state = state.downcast_mut::<TextViewState>()?;
        let view_ctx = self.view_context(ctx, view_id, state, space_origin);
        let property = ViewProperty::from_archetype::<TextLogRows>(&view_ctx);
        let descriptor = TextLogRows::descriptor_filter_by_text();
        let saved = property
            .component_or_empty::<Text>(descriptor.component)?
            .map(|text| text.to_string())
            .unwrap_or_default();

        let mut opened = false;
        if ui
            .small_icon_button(&re_ui::icons::SEARCH, "Search messages")
            .clicked()
        {
            state.search_open = !state.search_open;
            opened = state.search_open;
            if !state.search_open && !saved.is_empty() {
                property.clear_blueprint_component(ctx, descriptor.clone());
            }
        }
        if state.search_open || !saved.is_empty() {
            let mut text = saved.clone();
            let response = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("Search messages…")
                    .desired_width(140.0),
            );
            if opened {
                response.request_focus();
            }
            if text != saved {
                state.search_open = true;
                if text.is_empty() {
                    property.clear_blueprint_component(ctx, descriptor);
                } else {
                    property.save_blueprint_component(ctx, &descriptor, &Text::from(text));
                }
            }
        }
        Ok(())
    }

    fn ui(
        &self,
        ctx: &ViewerContext<'_>,
        _missing_chunk_reporter: &re_viewer_context::MissingChunkReporter,
        ui: &mut egui::Ui,
        state: &mut dyn ViewState,
        query: &ViewQuery<'_>,
        system_output: re_viewer_context::SystemExecutionOutput,
    ) -> Result<re_viewer_context::ViewClassUiOutput, ViewSystemExecutionError> {
        re_tracing::profile_function!();

        let tokens = ui.tokens();
        let state = state.downcast_mut::<TextViewState>()?;
        let output = system_output
            .visualizer_data_or_default::<Arc<TextLogEntries>>(TextLogSystem::identifier())?;

        state.levels = output.levels.clone();

        let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
        let columns_property = ViewProperty::from_archetype::<TextLogColumns>(&view_ctx);
        let format_property = ViewProperty::from_archetype::<TextLogFormat>(&view_ctx);

        let monospace_body = format_property.component_or_fallback::<Enabled>(
            &view_ctx,
            TextLogFormat::descriptor_monospace_body().component,
        )?;
        let wrap_body = **format_property.component_or_fallback::<Enabled>(
            &view_ctx,
            TextLogFormat::descriptor_wrap_body().component,
        )?;
        let text_filter = text_filter(&view_ctx)?;
        let columns = columns_property.component_array_or_fallback::<TextLogColumn>(
            &view_ctx,
            TextLogColumns::descriptor_text_log_columns().component,
        )?;

        let timeline_columns = columns_property.component_array_or_fallback::<TimelineColumn>(
            &view_ctx,
            TextLogColumns::descriptor_timeline_columns().component,
        )?;

        state.navigation.observe(&output.navigation);

        egui::Frame {
            inner_margin: tokens.view_padding().into(),
            ..egui::Frame::default()
        }
        .show(ui, |ui| {
            re_tracing::profile_scope!("render table");

            // The table state lives in egui memory keyed on the parent `Ui`, so it is lost whenever
            // the view gets re-hosted (e.g. maximized or moved to another container). Re-scroll then.
            let table_id =
                egui_table::TableState::id(ui, egui::IdSalt::new(table_id_salt(query.view_id)));
            let table_is_new = egui_table::TableState::load(ui.ctx(), table_id).is_none();

            let scroll_to_row = state
                .navigation
                .scroll(&output.navigation, table_is_new)
                .map(|scroll| match scroll {
                    TextLogScroll::Center(row) => (row, egui::Align::Center),
                    TextLogScroll::Top(row) => (row, egui::Align::TOP),
                });

            let mut row_heights = std::mem::take(&mut state.row_heights);
            let view_ctx = self.view_context(ctx, query.view_id, state, query.space_origin);
            let visible_rows = table_ui(
                &view_ctx,
                ui,
                &timeline_columns,
                &columns,
                &BodyFormat {
                    monospace: **monospace_body,
                    highlight: text_filter,
                },
                wrap_body.then_some(&mut row_heights),
                &output,
                scroll_to_row,
            );
            let heights_changed = wrap_body && row_heights.changed();
            state.row_heights = row_heights;
            let was_seeking = state.navigation.is_seeking();

            let rows_changed = state.navigation.rendered(&output.navigation, visible_rows);
            if heights_changed && was_seeking {
                state.navigation.recenter();
            }
            if rows_changed || heights_changed {
                ui.ctx().request_repaint();
            }
        });

        Ok(Default::default())
    }
}

// ---

fn table_id_salt(view_id: ViewId) -> impl egui::AsIdSalt {
    ("text_log", view_id)
}

/// `scroll_to_row` indicates how far down we want to scroll in terms of logical rows,
/// as opposed to a scroll offset in points, which `egui_table` computes from it.
fn table_ui(
    view_ctx: &ViewContext<'_>,
    ui: &mut egui::Ui,
    timeline_columns: &[TimelineColumn],
    columns: &[TextLogColumn],
    body_format: &BodyFormat,
    mut wrapped_rows: Option<&mut TextLogRowHeights>,
    visualizer_output: &TextLogEntries,
    scroll_to_row: Option<(usize, egui::Align)>,
) -> Option<Range<usize>> {
    let ctx = view_ctx.viewer_ctx;
    let tokens = ui.tokens();
    let table_style = TableStyle::Dense;

    let mut column_kinds = Vec::new();
    let mut table_columns = Vec::new();
    for col in timeline_columns {
        if !*col.visible {
            continue;
        }
        if let Some(timeline) = TimelineName::try_new(col.timeline.as_str()).ok_or_log_error_once()
        {
            table_columns.push(
                egui_table::Column::new(110.0)
                    .resizable(true)
                    .id(ui.make_persistent_id(("timeline", timeline))),
            );
            column_kinds.push(ColumnKind::Timeline(timeline));
        }
    }
    for col in columns {
        if !*col.visible {
            continue;
        }
        let width = match col.kind {
            bp_encodings::TextLogColumnKind::EntityPath => 120.0,
            bp_encodings::TextLogColumnKind::LogLevel => 50.0,
            bp_encodings::TextLogColumnKind::Body => 400.0,
        };
        table_columns.push(
            egui_table::Column::new(width)
                .resizable(true)
                .id(ui.make_persistent_id(col.kind)),
        );
        column_kinds.push(ColumnKind::Kind(col.kind));
    }

    if let Some(row_heights) = &mut wrapped_rows {
        let body_width = fit_body_column(ui, view_ctx.view_id, &column_kinds, &mut table_columns);
        row_heights.begin_frame(RowHeightsKey {
            layout: visualizer_output.navigation.layout,
            num_rows: visualizer_output.navigation.index.len(),
            body_width,
            text_filter_hash: re_log_types::hash::Hash64::hash(&body_format.highlight).hash64(),
        });
    }

    // Only draw the current time indicator when the active timeline is shown as a column.
    let (global_timeline, global_time) = (*ctx.time_ctrl.timeline_name(), ctx.time_ctrl.time_int());
    let marker_row = global_time
        .filter(|_| {
            column_kinds
                .iter()
                .any(|kind| matches!(kind, ColumnKind::Timeline(timeline) if *timeline == global_timeline))
        })
        .map(|global_time| visualizer_output.navigation.index.row_for_time(global_time, true) as u64);

    let num_rows = visualizer_output.navigation.index.len() as u64;
    let mut delegate = TextLogTableDelegate {
        view_ctx,
        table_style,
        row_height: tokens.table_row_height(table_style),
        column_kinds: &column_kinds,
        body_format,
        wrapped_rows,
        visualizer_output,
        num_rows,
        marker_row,

        // Going to be populated by the table delegate during the `prepare` phase.
        current_visible_rows: None,
    };

    apply_table_style_fixes(ui.style_mut());

    let mut table = egui_table::Table::new()
        .id_salt(table_id_salt(view_ctx.view_id))
        .columns(table_columns)
        .headers(vec![egui_table::HeaderRow::new(
            tokens.table_header_height(),
        )])
        .num_rows(num_rows);

    if let Some((scroll_to_row, align)) = scroll_to_row {
        table = table.scroll_to_row(scroll_to_row as u64, Some(align));
    }

    table.show(ui, &mut delegate);
    delegate.current_visible_rows
}

struct BodyFormat {
    monospace: bool,

    /// Text to mark in each message, in ASCII lowercase.
    highlight: Option<String>,
}

/// Makes the body column fill what the other columns leave, and returns its width.
fn fit_body_column(
    ui: &egui::Ui,
    view_id: ViewId,
    column_kinds: &[ColumnKind],
    columns: &mut [egui_table::Column],
) -> f32 {
    const MIN_WIDTH: f32 = 120.0;

    let is_body = |kind: &ColumnKind| {
        matches!(
            kind,
            ColumnKind::Kind(bp_encodings::TextLogColumnKind::Body)
        )
    };
    let table_id = egui_table::TableState::id(ui, egui::IdSalt::new(table_id_salt(view_id)));
    let table_state = egui_table::TableState::load(ui.ctx(), table_id);
    let others: f32 = std::iter::zip(column_kinds, columns.iter())
        .enumerate()
        .filter(|(_, (kind, _))| !is_body(kind))
        .map(|(i, (_, column))| {
            table_state
                .as_ref()
                .and_then(|state| state.columns.get(&column.id_for(i)))
                .map_or(column.current, |state| state.width)
        })
        .sum();
    let width = (ui.available_width() - others).at_least(MIN_WIDTH).floor();
    for (kind, column) in std::iter::zip(column_kinds, columns) {
        if is_body(kind) {
            // A separate id keeps the width that the user gave the unwrapped column.
            *column = egui_table::Column::new(width)
                .range(egui::Rangef::point(width))
                .resizable(false)
                .id(ui.make_persistent_id("wrapped_body"));
        }
    }
    width
}

/// `body` with every match of `highlight` marked.
fn body_layout(
    ui: &egui::Ui,
    body: &str,
    color: Option<egui::Color32>,
    format: &BodyFormat,
) -> egui::text::LayoutJob {
    let style = if format.monospace {
        egui::TextStyle::Monospace
    } else {
        egui::TextStyle::Body
    };
    let plain = egui::text::TextFormat {
        font_id: style.resolve(ui.style()),
        color: color.unwrap_or_else(|| ui.visuals().text_color()),
        ..Default::default()
    };
    let marked = egui::text::TextFormat {
        background: ui.visuals().warn_fg_color.gamma_multiply(0.45),
        ..plain.clone()
    };

    let mut job = egui::text::LayoutJob::default();
    let mut rest = 0;
    if let Some(needle) = &format.highlight {
        // ASCII lowercasing keeps byte offsets, so matches index straight into `body`.
        for (start, found) in body.to_ascii_lowercase().match_indices(needle.as_str()) {
            job.append(&body[rest..start], 0.0, plain.clone());
            rest = start + found.len();
            job.append(&body[start..rest], 0.0, marked.clone());
        }
    }
    job.append(&body[rest..], 0.0, plain);
    job
}

enum ColumnKind {
    Timeline(TimelineName),
    Kind(bp_encodings::TextLogColumnKind),
}

struct TextLogTableDelegate<'a> {
    view_ctx: &'a ViewContext<'a>,
    table_style: TableStyle,
    row_height: f32,
    column_kinds: &'a [ColumnKind],
    body_format: &'a BodyFormat,

    /// Set when showing whole messages instead of one line per message.
    wrapped_rows: Option<&'a mut TextLogRowHeights>,
    visualizer_output: &'a TextLogEntries,
    current_visible_rows: Option<Range<usize>>,
    num_rows: u64,

    /// Paint the current time indicator at the top of this row
    /// (or at the bottom of the last row if this is one past the end).
    marker_row: Option<u64>,
}

impl egui_table::TableDelegate for TextLogTableDelegate<'_> {
    fn prepare(&mut self, info: &egui_table::PrefetchInfo) {
        self.current_visible_rows =
            Some(info.visible_rows.start as usize..info.visible_rows.end as usize);
    }

    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        let col_nr = cell.col_range.start;
        let is_last = col_nr + 1 == self.column_kinds.len();
        header_ui(ui, self.table_style, is_last, |ui| {
            match &self.column_kinds[col_nr] {
                ColumnKind::Timeline(timeline) => {
                    timeline_button(&self.view_ctx.viewer_ctx.app_ctx, ui, timeline);
                }
                ColumnKind::Kind(kind) => {
                    ui.strong(kind.name());
                }
            }
        });
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let col_nr = cell.col_nr;
        let is_last = col_nr + 1 == self.column_kinds.len();
        cell_ui(ui, self.table_style, is_last, |ui| {
            let Some(entry) = self.visualizer_output.entry(cell.row_nr as usize) else {
                if matches!(
                    self.column_kinds[col_nr],
                    ColumnKind::Kind(bp_encodings::TextLogColumnKind::Body)
                ) {
                    ui.weak("Loading…");
                }
                return;
            };

            match &self.column_kinds[col_nr] {
                ColumnKind::Timeline(timeline) => {
                    ui.set_truncate_style();
                    if let Some(row_time) = entry.timepoint.get(timeline) {
                        item_ui::time_button(
                            self.view_ctx.viewer_ctx,
                            ui,
                            timeline,
                            TimeInt::from(row_time),
                        );
                    }
                }
                ColumnKind::Kind(bp_encodings::TextLogColumnKind::EntityPath) => {
                    ui.set_truncate_style();
                    item_ui::entity_path_button(
                        &self
                            .view_ctx
                            .viewer_ctx
                            .active_recording_store_view_context(),
                        ui,
                        None,
                        &entry.entity_path,
                    );
                }
                ColumnKind::Kind(bp_encodings::TextLogColumnKind::LogLevel) => {
                    if let Some(lvl) = &entry.level {
                        ui.label(level_to_rich_text(ui, lvl));
                    } else {
                        ui.label("-");
                    }
                }
                ColumnKind::Kind(bp_encodings::TextLogColumnKind::Body) => {
                    let body = entry.body.as_str();
                    let color = entry.color.map(egui::Color32::from);
                    if let Some(row_heights) = &mut self.wrapped_rows {
                        let mut job = body_layout(ui, body, color, self.body_format);
                        job.wrap.max_width = ui.available_width();
                        let galley = ui.painter().layout_job(job);
                        let line_height =
                            galley.rows.first().map_or(0.0, |row| row.rect().height());
                        let extra = (galley.size().y - line_height).round();
                        ui.label(galley);
                        if row_heights.set_extra(cell.row_nr, extra) {
                            // The row was laid out with the wrong height, so don't show this pass.
                            ui.ctx().request_discard("Text log row height changed");
                        }
                        return;
                    }

                    // Rows have a fixed height; show only the first line of multi-line bodies.
                    let (first_line, truncated) = match body.split_once('\n') {
                        Some((first_line, _)) => (first_line, true),
                        None => (body, false),
                    };

                    let response = if truncated {
                        let line = format!("{first_line} …");
                        ui.label(body_layout(ui, &line, color, self.body_format))
                    } else {
                        ui.label(body_layout(ui, first_line, color, self.body_format))
                    };
                    self.view_ctx.show_view_tooltip_for(&response, || {
                        response.clone().on_hover_text(body);
                    });
                }
            }
        });

        // Painted per cell rather than in `row_ui`, so that it ends up on top of the cell separators.
        let num_rows = self.num_rows;
        let paint_marker_at = if self.marker_row == Some(cell.row_nr) {
            Some(ui.max_rect().top())
        } else if cell.row_nr + 1 == num_rows && self.marker_row == Some(num_rows) {
            // The time cursor is past all rows: draw the marker below the last one.
            Some(ui.max_rect().bottom())
        } else {
            None
        };

        if let Some(y) = paint_marker_at {
            let stroke = egui::Stroke::new(1.0, ui.tokens().strong_fg_color);

            // The table clips cells to its content, so a marker on the outer edge
            // of the first or last row would be clipped away.
            let visible_y = ui.clip_rect().shrink(0.5 * stroke.width).y_range();
            let y = y.at_least(visible_y.min).at_most(visible_y.max);

            ui.painter().hline(ui.max_rect().x_range(), y, stroke);
        }
    }

    fn row_top_offset(&self, _ctx: &egui::Context, _table_id: egui::Id, row_nr: u64) -> f32 {
        row_nr as f32 * self.row_height
            + self
                .wrapped_rows
                .as_ref()
                .map_or(0.0, |rows| rows.extra_above(row_nr))
    }

    fn default_row_height(&self) -> f32 {
        self.row_height
    }
}

/// We need this to be a custom ui to be able to use the view state to get seen text log levels.
///
/// This could potentially be avoided if we could add component ui's from this crate.
fn view_property_ui_rows(ctx: &ViewContext<'_>, ui: &mut egui::Ui) {
    let property = ViewProperty::from_archetype::<TextLogRows>(ctx);

    let reflection = ctx.viewer_ctx.reflection();
    let Some(reflection) = reflection.archetypes.get(&property.archetype_name) else {
        ui.error_label(format!(
            "Missing reflection data for archetype {}.",
            property.archetype_name
        ));
        return;
    };

    let query_ctx = property.query_context(ctx);

    let sub_prop_ui = |ui: &mut egui::Ui| {
        for field in &reflection.fields {
            if field
                .component_descriptor(property.archetype_name)
                .component
                == TextLogRows::descriptor_filter_by_log_level().component
            {
                re_view::view_property_component_ui_custom(
                    &query_ctx,
                    ui,
                    &property,
                    field.display_name,
                    field,
                    &|_| {},
                    Some(&|ui| {
                        let Ok(state) = ctx.view_state.downcast_ref::<TextViewState>() else {
                            ui.error_label("Failed to get text log view state");
                            return;
                        };

                        let Ok(levels) = property.component_array_or_fallback::<TextLogLevel>(
                            ctx,
                            TextLogRows::descriptor_filter_by_log_level().component,
                        ) else {
                            ui.error_label("Failed to query text log levels component");
                            return;
                        };

                        let mut new_levels = std::iter::chain(
                            state
                                .levels
                                .iter()
                                .map(|lvl| (lvl.clone(), levels.contains(lvl))),
                            levels
                                .iter()
                                .filter(|lvl| !state.levels.contains(*lvl))
                                .map(|lvl| (lvl.clone(), true)),
                        )
                        .collect::<Vec<_>>();

                        let mut any_change = false;
                        for (lvl, active) in &mut new_levels {
                            any_change |=
                                ui.checkbox(active, level_to_rich_text(ui, lvl)).changed();
                        }

                        if any_change {
                            let log_levels: Vec<_> = new_levels
                                .into_iter()
                                .filter(|(_, active)| *active)
                                .map(|(lvl, _)| lvl)
                                .collect();

                            property.save_blueprint_component(
                                ctx.viewer_ctx,
                                &TextLogRows::descriptor_filter_by_log_level(),
                                &log_levels,
                            );
                        }
                    }),
                );
            } else {
                re_view::view_property_component_ui(
                    &query_ctx,
                    ui,
                    &property,
                    field.display_name,
                    field,
                );
            }
        }
    };

    if reflection.fields.len() == 1 {
        sub_prop_ui(ui);
    } else {
        ui.list_item()
            .interactive(false)
            .show_hierarchical_with_children(
                ui,
                ui.make_persistent_id(property.archetype_name.full_name()),
                true,
                LabelContent::new(reflection.display_name),
                sub_prop_ui,
            );
    }
}

#[test]
fn test_help_view() {
    re_test_context::TestContext::test_help_view(|ctx| TextView.help(ctx));
}
