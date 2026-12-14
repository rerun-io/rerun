//! Shows table records in a view from the table blueprint.

use std::sync::Arc;

use re_byte_size::{MemUsageTree, MemUsageTreeCapture};
use re_chunk_store::LatestAtQuery;
use re_chunk_store::external::re_chunk::ChunkError;
use re_entity_db::EntityDb;
use re_entity_db::entity_db::EntityDbClass;
use re_log_types::{StoreId, StoreKind};
use re_ui::UiExt as _;
use re_viewer_context::{
    ActiveStoreContext, AppContext, Cache, StoreCache, SystemCommand, SystemCommandSender as _,
    TimeControl, ViewStates,
};

use crate::blueprint::ViewLayout;
use crate::datafusion_adapter::{DataFusionQueryResult, Generation};
use crate::datafusion_table_widget::DataColumns;
use crate::prepared_views::{OncePerFrameCache, PreparedViews, ViewInteraction};
use crate::table_rows_chunk::{QueryColumn, RowsColumns, rows_chunk, rows_recording_num_rows};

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

/// Shows the records of `query_result` in the view layout's view.
#[expect(clippy::too_many_arguments)]
pub fn view_layout_ui(
    ctx: &AppContext<'_>,
    ui: &mut egui::Ui,
    blueprint_db: &re_entity_db::EntityDb,
    blueprint_query: &LatestAtQuery,
    view_layout: &ViewLayout,
    data_columns: &DataColumns<'_>,
    query_result: &DataFusionQueryResult,
    session_id: egui::Id,
    view_states: &mut ViewStates,
) {
    let view_id = view_layout.view_id;
    let rows = match rows(ctx, ui, data_columns, query_result, session_id) {
        Ok(Some(rows)) => rows,
        Ok(None) => {
            ui.loading_indicator("Loading rows");
            return;
        }
        Err(err) => {
            ui.error_label(err.to_string());
            return;
        }
    };

    let time_ctrl = TimeControl::for_recording(rows.entity_db, None);
    let store_context = ActiveStoreContext {
        blueprint: blueprint_db,
        default_blueprint: None,
        recording: rows.entity_db,
        caches: rows.caches,
        time_ctrl: &time_ctrl,
    };
    let mut once_per_frame_cache = OncePerFrameCache::default();
    let prepared = PreparedViews::new(
        ctx,
        store_context,
        blueprint_query,
        &[view_id],
        view_states,
        &mut once_per_frame_cache,
        ViewInteraction::Interactive,
    )
    .with_table_columns(view_id, rows.columns as _);

    // The view fills the rest of the table area.
    let rect = ui.available_rect_before_wrap();
    let mut view_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if prepared.view_class(view_id).is_some() {
        prepared.show_view(&mut view_ui, view_id, view_states, (session_id, view_id));
    } else {
        view_ui.error_label("The view of the view layout is missing from the blueprint");
    }
    ui.advance_cursor_after_rect(rect);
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
