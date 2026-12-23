//! Catalog table creation, lookup, and writes.

use arrow::array::RecordBatch;
use arrow::datatypes::SchemaRef;
use re_log_types::{EntryId, EntryName};
use re_protos::cloud::v1alpha1::ext::{
    StorageLocationAlias, TableDetails, TableEntry, TableInsertMode,
};
use re_redap_client::ApiResult;
use tokio_stream::Stream;

use crate::CatalogClient;

impl CatalogClient {
    /// Create a table entry.
    ///
    /// The server stores the table in `storage_location`, or in its default location for tables
    /// when `None`.
    pub async fn create_table(
        &self,
        name: EntryName,
        storage_location: Option<StorageLocationAlias>,
        schema: SchemaRef,
    ) -> ApiResult<TableEntry> {
        self.client()
            .await?
            .create_table_entry(name, storage_location, schema)
            .await
    }

    /// Get information on a table entry.
    pub async fn read_table(&self, entry_id: EntryId) -> ApiResult<TableEntry> {
        self.client().await?.read_table_entry(entry_id).await
    }

    /// Update the details of a table entry.
    pub async fn update_table(
        &self,
        entry_id: EntryId,
        details: TableDetails,
    ) -> ApiResult<TableEntry> {
        self.client()
            .await?
            .update_table_entry(entry_id, details)
            .await
    }

    /// Write the batches of `stream` to a table entry.
    ///
    /// `insert_mode` decides how the new rows combine with the rows already in the table.
    ///
    /// `stream` must never block when polled: see [`re_redap_client::ConnectionClient::write_table`].
    pub async fn write_table(
        &self,
        stream: impl Stream<Item = RecordBatch> + Send + 'static,
        entry_id: EntryId,
        insert_mode: TableInsertMode,
    ) -> ApiResult {
        self.client()
            .await?
            .write_table(stream, entry_id, insert_mode)
            .await
    }
}
