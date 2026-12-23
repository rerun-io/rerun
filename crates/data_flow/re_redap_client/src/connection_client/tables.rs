use arrow::array::RecordBatch;
use arrow::datatypes::SchemaRef;
use re_log_types::EntryId;
use re_protos::EntryName;
use re_protos::cloud::v1alpha1::ext::{
    CreateTableEntryRequest, ProviderDetails, ReadTableEntryResponse, StorageLocationAlias,
    TableDetails, TableEntry, TableInsertMode, UpdateTableEntryRequest, UpdateTableEntryResponse,
};
use re_protos::cloud::v1alpha1::{EntryKind, ReadTableEntryRequest, WriteTableRequest};
use re_protos::external::prost::bytes::Bytes;
use re_protos::headers::RerunHeadersInjectorExt as _;
use tokio_stream::{Stream, StreamExt as _};
use tonic::IntoStreamingRequest as _;
use tonic::codegen::{Body, StdError};

use super::RedapClient;
use super::client::TonicResponseExt;
use crate::{ApiError, ApiResult};

impl<T> RedapClient<T>
where
    T: tonic::client::GrpcService<tonic::body::Body> + Clone,
    T::Error: Into<StdError>,
    T::ResponseBody: Body<Data = Bytes> + std::marker::Send + 'static,
    <T::ResponseBody as Body>::Error: Into<StdError> + std::marker::Send,
{
    /// Get information on a table entry.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn read_table_entry(&mut self, entry_id: EntryId) -> ApiResult<TableEntry> {
        let (inner, trace_id) = TonicResponseExt::into_inner_and_trace_id(
            self.inner()
                .read_table_entry(
                    tonic::Request::new(ReadTableEntryRequest::default()).with_entry_id(entry_id),
                )
                .await
                .map_err(|err| ApiError::tonic(&self.origin, err, "/ReadTableEntry"))?,
        );
        let response: ReadTableEntryResponse = inner.try_into().map_err(|err| {
            ApiError::deserialization_with_source(
                &self.origin,
                trace_id,
                err,
                "failed parsing /ReadTableEntry response",
            )
        })?;

        Ok(response.table_entry)
    }

    /// Update the details of a table entry.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn update_table_entry(
        &mut self,
        entry_id: EntryId,
        table_details: TableDetails,
    ) -> ApiResult<TableEntry> {
        let (inner, trace_id) = TonicResponseExt::into_inner_and_trace_id(
            self.inner()
                .update_table_entry(
                    tonic::Request::new(
                        UpdateTableEntryRequest {
                            id: entry_id,
                            table_details,
                        }
                        .into(),
                    )
                    .with_entry_id(entry_id),
                )
                .await
                .map_err(|err| ApiError::tonic(&self.origin, err, "/UpdateTableEntry"))?,
        );
        let response: UpdateTableEntryResponse = inner.try_into().map_err(|err| {
            ApiError::deserialization_with_source(
                &self.origin,
                trace_id,
                err,
                "failed parsing /UpdateTableEntry response",
            )
        })?;

        Ok(response.table_entry)
    }

    #[tracing::instrument(level = "info", skip_all)]
    pub async fn get_table_names(&mut self) -> ApiResult<Vec<EntryName>> {
        Ok(self
            .find_entries(re_protos::cloud::v1alpha1::EntryFilter {
                // Pass both `entry_kind` (deprecated) and `entry_kinds`
                // to be compatible with old Rerun DB versions.
                // Drop `entry_kind` when no customer has a 0.14 deployment
                // or older of Rerun DB.
                entry_kind: Some(EntryKind::Table.into()),
                entry_kinds: vec![EntryKind::Table.into()],
                ..Default::default()
            })
            .await?
            .into_iter()
            .map(|entry| entry.name.clone())
            .collect())
    }

    /// Write the batches of `stream` to a table entry.
    ///
    /// `insert_mode` decides how the new rows combine with the rows already in the table.
    ///
    /// `stream` must never block when polled.
    /// It may be polled on the task that sends every request of the connection, so a stream that
    /// blocks on another request to the same server never gets the response.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn write_table(
        &mut self,
        stream: impl Stream<Item = RecordBatch> + Send + 'static,
        table_id: EntryId,
        insert_mode: TableInsertMode,
    ) -> ApiResult {
        let insert_mode = re_protos::cloud::v1alpha1::TableInsertMode::from(insert_mode).into();
        let stream = stream
            .map(move |batch| WriteTableRequest {
                dataframe_part: Some(batch.into()),
                insert_mode,
            })
            .into_streaming_request()
            .with_entry_id(table_id);

        self.inner()
            .write_table(stream)
            .await
            .map(|_| ())
            .map_err(|err| ApiError::tonic(&self.origin, err, "/WriteTable"))
    }

    /// Create a table entry.
    ///
    /// The server stores the table in `storage_location`, or in its default location for tables
    /// when `None`. A server that predates storage locations for tables ignores it.
    #[tracing::instrument(level = "info", skip_all)]
    pub async fn create_table_entry(
        &mut self,
        name: EntryName,
        storage_location: Option<StorageLocationAlias>,
        schema: SchemaRef,
    ) -> ApiResult<TableEntry> {
        let request = CreateTableEntryRequest {
            name,
            schema: schema.as_ref().clone(),
            // TODO(RR-6671): Remove `provider_details` from the request.
            provider_details: None,
            storage_location: storage_location.clone(),
        };

        let origin = self.origin.clone();
        let (resp, trace_id) = self
            .inner()
            .create_table_entry(tonic::Request::new(request.try_into().map_err(|err| {
                ApiError::internal_with_source(&origin, None, err, "/CreateTableEntry")
            })?))
            .await
            .map_err(|err| ApiError::tonic(&self.origin, err, "failed to create table"))?
            .into_inner_and_trace_id();

        let table: TableEntry = resp
            .table
            .ok_or_else(|| {
                ApiError::deserialization(
                    &self.origin,
                    trace_id,
                    "entry ID not set in the /CreateTable response",
                )
            })?
            .try_into()
            .map_err(|err| {
                ApiError::internal_with_source(&self.origin, trace_id, err, "/CreateTable")
            })?;

        if let Some(requested) = storage_location {
            let reported = match &table.provider_details {
                ProviderDetails::LanceTable(lance) => lance.storage_location.as_ref(),
                ProviderDetails::SystemTable(_) => None,
            };
            let id = table.details.id;
            match reported {
                None => re_log::warn!(
                    "Created table {id} but could not confirm storage location '{requested}'."
                ),
                Some(actual) if actual != &requested => re_log::warn!(
                    "Created table {id} in storage location '{actual}' instead of '{requested}'."
                ),
                Some(_) => {}
            }
        }

        Ok(table)
    }
}
