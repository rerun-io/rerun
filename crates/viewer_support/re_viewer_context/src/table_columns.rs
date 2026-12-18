use std::sync::Arc;

use ahash::{HashMap, HashSet};
use arrow::array::ArrayRef;
use re_chunk::RowId;

use crate::ViewId;

/// The physical name of a column of a table.
#[derive(Clone, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct ColumnName(String);

impl ColumnName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ColumnName {
    fn from(name: String) -> Self {
        Self(name)
    }
}

impl From<&str> for ColumnName {
    fn from(name: &str) -> Self {
        Self(name.to_owned())
    }
}

impl std::fmt::Display for ColumnName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The values of a column of a table, one per record.
#[derive(Clone, Debug)]
pub struct ColumnValues {
    /// Changes whenever `values` changes, and stays the same as long as `values` stays the same.
    ///
    /// Views reuse their query results while the row id stays the same.
    pub row_id: RowId,

    /// Value `i` is the value of record `i`.
    pub values: ArrayRef,
}

/// The columns of the table whose records a view shows.
///
/// Mappings with a [`crate::MappingSource::Column`] source read these.
pub trait TableColumns: Send + Sync {
    /// The values of `column`.
    ///
    /// A cell with exactly one value gives that value, any other cell gives null.
    /// Returns `None` if the table has no such column.
    fn column(
        &self,
        column: &ColumnName,
    ) -> Option<Result<ColumnValues, Arc<dyn std::error::Error + Send + Sync>>>;
}

/// For each view that shows the records of a table, the columns of that table.
#[derive(Clone, Default)]
pub struct ActiveTables {
    columns: HashMap<ViewId, Arc<dyn TableColumns>>,

    /// The views for which the table shows its own card for the hovered record.
    record_cards: HashSet<ViewId>,
}

impl ActiveTables {
    /// Sets the columns of the table whose records the view `id` shows.
    pub fn insert(&mut self, id: ViewId, columns: Arc<dyn TableColumns>) {
        self.columns.insert(id, columns);
    }

    /// The columns of the table whose records the view `id` shows, if it shows one.
    pub fn get(&self, id: ViewId) -> Option<&dyn TableColumns> {
        self.columns.get(&id).map(|columns| columns.as_ref())
    }

    /// Records that the table shows its own card for the record hovered in the view `id`.
    pub fn insert_record_card(&mut self, id: ViewId) {
        self.record_cards.insert(id);
    }

    /// Whether the table shows its own card for the record hovered in the view `id`.
    pub fn shows_record_card(&self, id: ViewId) -> bool {
        self.record_cards.contains(&id)
    }
}
