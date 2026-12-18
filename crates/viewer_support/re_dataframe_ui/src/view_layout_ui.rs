//! Shows table records in a view from the table blueprint.

use std::sync::Arc;

use itertools::Itertools as _;
use re_byte_size::{MemUsageTree, MemUsageTreeCapture};
use re_chunk_store::LatestAtQuery;
use re_chunk_store::external::re_chunk::ChunkError;
use re_entity_db::EntityDb;
use re_entity_db::entity_db::EntityDbClass;
use re_log_types::{EntityPath, StoreId, StoreKind};
use re_ui::egui_ext::garbage_collect::EguiMemoryGarbageCollector;
use re_ui::{HoverCard, ShortcutText, UiExt as _, icons};
use re_viewer_context::{
    ActiveStoreContext, AppContext, Cache, Item, StoreCache, SystemCommand,
    SystemCommandSender as _, TimeControl, ViewId, ViewStates,
};

use crate::DisplayRecordBatch;
use crate::blueprint::ViewLayout;
use crate::cards_view::CellChangeEvent;
use crate::datafusion_adapter::{DataFusionQueryResult, Generation, SegmentLinksSpec};
use crate::datafusion_table_widget::{DataColumns, EditableColumn, find_row_batch};
use crate::prepared_views::{OncePerFrameCache, PreparedViews, ViewInteraction};
use crate::preview_renderer::SegmentPreviewRenderer;
use crate::table_rows_chunk::{
    QueryColumn, ROWS_ENTITY_PATH, RowsColumns, rows_chunk, rows_recording_num_rows,
};

/// The [`RowsColumns`] of a table, with the [`DataFusionQueryResult::generation`] they were
/// built from.
///
/// Kept in the caches of the rows recording of the table.
/// The rows recording has [`RowsColumns::num_rows`] rows.
#[derive(Default)]
struct RowsColumnsCache {
    latest: Option<(Generation, Arc<RowsColumns>)>,
}

impl Cache for RowsColumnsCache {
    fn name(&self) -> &'static str {
        "RowsColumnsCache"
    }

    fn purge_memory(&mut self) {
        // The columns are in use while the rows recording exists.
    }
}

impl MemUsageTreeCapture for RowsColumnsCache {
    fn capture_mem_usage_tree(&self) -> MemUsageTree {
        let size = self
            .latest
            .as_ref()
            .map_or(0, |(_, columns)| columns.built_values_size_bytes());
        MemUsageTree::Bytes(size)
    }
}

/// The table that [`view_layout_ui`] shows in the view of its view layout.
pub struct ViewLayoutTable<'a> {
    pub blueprint_db: &'a EntityDb,
    pub blueprint_query: &'a LatestAtQuery,
    pub view_layout: &'a ViewLayout<'a>,
    pub data_columns: &'a DataColumns<'a>,
    pub query_result: &'a DataFusionQueryResult,

    /// The rows of the table, in the order of the query result.
    pub display_record_batches: &'a [DisplayRecordBatch],
    pub view_renderers: &'a [SegmentPreviewRenderer<'a>],
    pub editable_columns: &'a [EditableColumn],
    pub segment_links: Option<&'a SegmentLinksSpec>,
    pub session_id: egui::Id,
}

impl ViewLayoutTable<'_> {
    /// The index of the column whose URL is opened for a selected record.
    ///
    /// The `link` of the view layout, else the column of segment links.
    fn link_column(&self) -> Option<usize> {
        if let Some(link) = &self.view_layout.card.link {
            crate::cards_view::lookup_column(
                self.data_columns,
                link,
                crate::cards_view::CardColumnRole::Link,
            )
        } else {
            let segment_links = self.segment_links?;
            crate::cards_view::lookup_column(
                self.data_columns,
                &segment_links.column_name,
                crate::cards_view::CardColumnRole::SegmentLink,
            )
        }
    }

    fn num_rows(&self) -> usize {
        self.display_record_batches
            .iter()
            .map(DisplayRecordBatch::num_rows)
            .sum()
    }
}

/// Shows the records of the table in the view layout's view.
///
/// Can show a card when hovering a record in the view.
pub fn view_layout_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    table: &ViewLayoutTable<'_>,
    view_states: &mut ViewStates,
) -> Vec<CellChangeEvent> {
    let view_id = table.view_layout.view_id;
    let session_id = table.session_id;
    let query_changed = track_record_query(
        ui,
        session_id,
        view_id,
        table.query_result.query_generation(),
    );
    let rows = match rows(ctx, ui, table.data_columns, table.query_result, session_id) {
        Ok(Some(rows)) => rows,
        Ok(None) => {
            ui.loading_indicator("Loading rows");
            return Vec::new();
        }
        Err(err) => {
            ui.error_label(err.to_string());
            return Vec::new();
        }
    };

    let time_ctrl = TimeControl::for_recording(rows.entity_db, None);
    let store_context = ActiveStoreContext {
        blueprint: table.blueprint_db,
        default_blueprint: None,
        recording: rows.entity_db,
        caches: rows.caches,
        time_ctrl: &time_ctrl,
    };
    let mut once_per_frame_cache = OncePerFrameCache::default();
    let mut prepared = PreparedViews::new(
        ctx,
        store_context,
        table.blueprint_query,
        &[view_id],
        view_states,
        &mut once_per_frame_cache,
        ViewInteraction::Interactive,
    )
    .with_table_columns(view_id, rows.columns as _);

    // The table shows a card for a hovered record if the card has content.
    let shows_card = table.view_layout.card.has_content();
    if shows_card {
        prepared = prepared.with_record_card(view_id);
    }

    let num_rows = table.num_rows();
    let selected_rows: Vec<usize> = ctx
        .selection_state
        .selected_items()
        .iter_items()
        .filter_map(|item| record_row(item, view_id, num_rows))
        .unique()
        .collect();
    let hovered_row = ctx
        .selection_state
        .hovered_items()
        .single_item()
        .and_then(|item| record_row(item, view_id, num_rows));

    // The view fills the rest of the table area.
    // Read scrolling before the view consumes it.
    let rect = ui.available_rect_before_wrap();
    let card = (shows_card && !query_changed).then(|| {
        HoverCard::new(session_id.with("view_layout_record_card"), rect).begin(ui, hovered_row)
    });
    let mut view_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if prepared.view_class(view_id).is_some() {
        prepared.show_view(&mut view_ui, view_id, view_states, (session_id, view_id));
    } else {
        view_ui.error_label("The view of the view layout is missing from the blueprint");
    }
    ui.advance_cursor_after_rect(rect);

    let link_column = table.link_column();
    let cell_changes = card
        .and_then(|card| {
            card.show(ui, |ui, &row| {
                crate::cards_view::view_layout_card_ui(
                    ctx,
                    ui,
                    table,
                    view_states,
                    link_column,
                    row as u64,
                )
            })
        })
        .unwrap_or_default();

    if !query_changed && !selected_rows.is_empty() {
        selection_pill_ui(ctx, ui, rect, table, link_column, &selected_rows);
    }

    cell_changes
}

/// The query of the records in the view of a view layout, as the table showed it in its last
/// frame.
#[derive(Clone, Copy, Debug)]
struct RecordQuery {
    /// Whether the table showed a new query result in that frame.
    changed: bool,
}

/// The memory ID of the [`RecordQuery`] of the view `view_id`.
fn record_query_id(view_id: ViewId) -> egui::Id {
    egui::Id::unique(("view_layout_record_query", view_id))
}

/// Records the query generation that the table with `session_id` shows in the view `view_id`
/// in this frame, for [`is_shown_record`].
///
/// Returns whether the table shows a new query result.
fn track_record_query(
    ui: &egui::Ui,
    session_id: egui::Id,
    view_id: ViewId,
    query_generation: Generation,
) -> bool {
    let generation_id = session_id.with("view_layout_selected_records_query");
    let query_id = record_query_id(view_id);
    ui.ctx()
        .plugin_or_default::<EguiMemoryGarbageCollector>()
        .lock()
        .add(generation_id, move |egui_ctx| {
            egui_ctx.data_mut(|data| {
                data.remove::<Generation>(generation_id);
                data.remove::<RecordQuery>(query_id);
            });
        });
    ui.data_mut(|data| {
        let previous = data.get_temp::<Generation>(generation_id);
        data.insert_temp(generation_id, query_generation);
        let changed = previous.is_some_and(|previous| previous != query_generation);
        data.insert_temp(query_id, RecordQuery { changed });
        changed
    })
}

/// Whether a table still shows the record that `item` picks in the view of a view layout.
///
/// A selected record is a row index, which only means the same row within one query.
/// A record is gone once its table shows a new query result or stops showing.
/// Returns `None` if `item` picks no record.
pub fn is_shown_record(egui_ctx: &egui::Context, item: &Item) -> Option<bool> {
    let Item::DataResult(address) = item else {
        return None;
    };
    if address.instance_path.entity_path != EntityPath::from(ROWS_ENTITY_PATH) {
        return None;
    }
    let query =
        egui_ctx.data(|data| data.get_temp::<RecordQuery>(record_query_id(address.view_id)));
    Some(query.is_some_and(|query| !query.changed))
}

/// Whether `item` picks a record, or all records, in the view `view_id`.
fn is_record_item(item: &Item, view_id: ViewId) -> bool {
    matches!(
        item,
        Item::DataResult(address)
            if address.view_id == view_id
                && address.instance_path.entity_path == EntityPath::from(ROWS_ENTITY_PATH)
    )
}

/// The row of the record that `item` picks in the view `view_id`, if it picks one.
fn record_row(item: &Item, view_id: ViewId, num_rows: usize) -> Option<usize> {
    if !is_record_item(item, view_id) {
        return None;
    }
    let Item::DataResult(address) = item else {
        return None;
    };
    let row = match address.instance_path.instance.specific_index() {
        Some(instance) => usize::try_from(instance.get()).ok()?,

        // The view picks the record of a table with one row as the whole entity.
        None if num_rows == 1 => 0,

        None => return None,
    };
    (row < num_rows).then_some(row)
}

/// Shows the number of selected records at the bottom of `rect`, with a button that opens
/// their links and a button that clears the selection.
fn selection_pill_ui(
    ctx: &AppContext<'_>,
    ui: &egui::Ui,
    rect: egui::Rect,
    table: &ViewLayoutTable<'_>,
    link_column: Option<usize>,
    rows: &[usize],
) {
    let pill_contents = |ui: &mut egui::Ui| {
        ui.label(format!("{} selected", re_format::format_uint(rows.len())));

        if let Some(link_column) = link_column {
            ui.separator();
            let enter = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Enter);
            let icon = icons::EXTERNAL_LINK
                .as_image()
                .fit_to_exact_size(ui.tokens().small_icon_size);
            let shortcut = ShortcutText::keyboard_shortcut(ui.ctx().os(), enter);
            let open = ui.add(
                egui::Button::new((icon, "Open"))
                    .shortcut_text(shortcut)
                    .image_tint_follows_text_color(true),
            );
            let enter_pressed = ui.memory(|memory| memory.focused().is_none())
                && ui.input_mut(|input| input.consume_shortcut(&enter));

            // Several records always open in new tabs.
            let open_new_tab = if open.clicked_with_open_in_background() {
                Some(true)
            } else if open.clicked() || enter_pressed {
                Some(rows.len() > 1)
            } else {
                None
            };
            if let Some(new_tab) = open_new_tab {
                for &row in rows {
                    if let Some((batch, batch_index)) =
                        find_row_batch(table.display_record_batches, row)
                    {
                        crate::cards_view::open_link(
                            ctx,
                            ui,
                            batch,
                            batch_index,
                            link_column,
                            new_tab,
                        );
                    }
                }
            }
        }

        ui.separator();
        if ui
            .small_icon_button(&icons::CLOSE, "Clear selection")
            .clicked()
        {
            ctx.command_sender()
                .send_system(SystemCommand::clear_selection());
        }
    };

    let bottom_padding = egui::vec2(0.0, f32::from(ui.tokens().view_padding()));
    // The bar has rounded ends and padding around its controls.
    egui::Area::new(ui.make_persistent_id("view_layout_selection"))
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(rect.center_bottom() - bottom_padding)
        .constrain_to(rect)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .corner_radius(egui::CornerRadius::same(u8::MAX))
                .inner_margin(egui::Margin::symmetric(12, 4))
                .show(ui, |ui| ui.horizontal_centered(pill_contents));
        });
}

/// The columns of a query result, and the rows recording with the same number of rows.
struct Rows<'a> {
    columns: Arc<RowsColumns>,
    entity_db: &'a EntityDb,
    caches: &'a StoreCache,
}

/// The [`Rows`] of the table with `session_id`.
///
/// The columns are built again from the previous ones when the batches of `query_result`
/// change.
/// When the rows recording has another number of rows, this sends the new rows to the store
/// hub and returns the previous columns, or `None` if there are none.
fn rows<'a>(
    ctx: &AppContext<'a>,
    ui: &egui::Ui,
    data_columns: &DataColumns<'_>,
    query_result: &DataFusionQueryResult,
    session_id: egui::Id,
) -> Result<Option<Rows<'a>>, ChunkError> {
    let hub = ctx.storage_context.hub;
    let store_id = rows_store_id(session_id);
    let store = hub.table_rows_store(&store_id);
    let previous = store.and_then(|(_, caches)| {
        caches
            .memoizer_read(|cache: &RowsColumnsCache| cache.latest.clone())
            .flatten()
    });
    if let Some((entity_db, caches)) = store
        && let Some((generation, columns)) = &previous
        && *generation == query_result.generation()
    {
        return Ok(Some(Rows {
            columns: Arc::clone(columns),
            entity_db,
            caches,
        }));
    }

    let query_columns = data_columns
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| QueryColumn {
            name: column.physical_name().as_str().into(),
            index,
        });
    let previous = previous.map(|(_, columns)| columns);
    let columns = Arc::new(RowsColumns::new(
        query_result.sorbet_batches().iter().map(|batch| &**batch),
        query_columns,
        previous.as_deref(),
    ));

    let recording_num_rows = store.and_then(|(entity_db, _)| rows_recording_num_rows(entity_db));
    if let Some((entity_db, caches)) = store
        && recording_num_rows == Some(columns.num_rows())
    {
        caches.memoizer(|cache: &mut RowsColumnsCache| {
            cache.latest = Some((query_result.generation(), Arc::clone(&columns)));
        });
        return Ok(Some(Rows {
            columns,
            entity_db,
            caches,
        }));
    }

    ctx.command_sender
        .send_system(SystemCommand::AppendToStore {
            store_id,
            chunks: vec![rows_chunk(columns.num_rows())?],
            from_heuristics: false,
        });
    ui.ctx().request_repaint();

    Ok(
        Option::zip(store, previous).and_then(|((entity_db, caches), columns)| {
            (recording_num_rows == Some(columns.num_rows())).then_some(Rows {
                columns,
                entity_db,
                caches,
            })
        }),
    )
}

/// The id of the rows recording of the table with `session_id`.
fn rows_store_id(session_id: egui::Id) -> StoreId {
    StoreId::new(
        StoreKind::Recording,
        EntityDbClass::TABLE_ROWS_APPLICATION_ID,
        format!("{:x}", session_id.value()),
    )
}
