//! Rich table widget over `datafusion`.

mod blueprint;
mod cards_view;
mod column_sorting;
mod datafusion_adapter;
mod datafusion_table_widget;
mod display_record_batch;
mod filters;
mod header_tooltip;
mod no_cards_ui;
mod pending_upserts;
mod prepared_views;
mod preview_renderer;
mod re_table;
mod re_table_utils;
mod streaming_cache;
mod table_blueprints;
mod table_rows_chunk;
mod table_selection;
mod view_layout_ui;

pub use self::blueprint::TableColumn;
pub use self::datafusion_adapter::InvalidFilter;
pub use self::datafusion_table_widget::{DataFusionTableWidget, TableSchemaColumn, TableStatus};
pub use self::display_record_batch::{DisplayRecordBatch, DisplayRecordBatchError};
// for testing purposes
pub use self::column_sorting::{SortBy, SortDirection};
pub use self::filters::{
    ColumnFilter, ComparisonOperator, FloatFilter, IntFilter, NonNullableBooleanFilter,
    Nullability, NullableBooleanFilter, StringFilter, StringOperator, TimestampFilter, TypedFilter,
    parse_sql_expr,
};
pub use self::header_tooltip::column_header_tooltip_ui;
pub use self::pending_upserts::write_pending_upserts;
pub use self::re_table::ReTable;
pub use self::streaming_cache::StreamingCacheTableProvider;
pub use self::table_blueprints::{TableBlueprintError, TableBlueprints};
pub use self::table_rows_chunk::ROWS_ENTITY_PATH;
pub use self::view_layout_ui::is_shown_record;
pub use re_sdk_types::blueprint::components::TableLayoutKind;
