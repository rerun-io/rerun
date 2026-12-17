//! Strongly-typed [`quiver::Quiver`] views of the dataframes exchanged by the cloud API.
//!
//! Each struct here describes the schema (column names, types, and metadata) of one
//! response dataframe. They are re-exported from `crate::cloud::v1alpha1::ext`.

use re_log_types::EntityPath;
use re_types_core::LayerName;

use crate::common::v1alpha1::TaskId;
use crate::common::v1alpha1::ext::SegmentId;

// --- QueryDatasetResponse ---

/// Strongly-typed view of the dataframe in [`crate::cloud::v1alpha1::QueryDatasetResponse`].
///
/// See [`crate::cloud::v1alpha1::QueryDatasetResponse`] for the column semantics.
/// The field names are the column names.
#[derive(quiver::Quiver)]
pub struct QueryDatasetDataframe {
    /// The id of the chunk ([`re_chunk::ChunkId`]).
    //
    // NOTE: these `rerun:kind` values must match `re_sorbet::metadata::RERUN_KIND` usage.
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_id: quiver::Column<re_chunk::ChunkId>,

    /// The segment this chunk belongs to.
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_segment_id: quiver::Column<SegmentId>,

    /// The layer this chunk belongs to.
    pub rerun_segment_layer: quiver::Column<LayerName>,

    /// Opaque key encoding where to fetch the chunk
    /// (see [`RrdChunkLocation`](crate::cloud::v1alpha1::ext::RrdChunkLocation)).
    pub chunk_key: quiver::Column<quiver::Binary>,

    /// The entity path of the chunk.
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_entity_path: quiver::Column<EntityPath>,

    /// Does this chunk hold static data?
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_is_static: quiver::Column<bool>,

    /// Byte length of the chunk within the source object.
    ///
    /// **Deprecated**: this is a denormalized projection of
    /// [`RrdChunkLocation`](crate::cloud::v1alpha1::ext::RrdChunkLocation),
    /// which new code decodes directly out of [`Self::chunk_key`].
    /// Still emitted (and required by old clients; see RR-2677)
    /// (as is the `chunk_byte_offset` column some servers include).
    pub chunk_byte_len: quiver::Column<u64>,

    /// Uncompressed size of the chunk, if known.
    pub chunk_byte_size_uncompressed: quiver::Column<Option<u64>>,

    /// Direct (presigned) URL for fetching the source object, if the server wants
    /// the client to fetch this row via direct HTTP Range.
    pub rerun_layer_direct_url: quiver::Column<Option<quiver::Dictionary<i32, quiver::Utf8>>>,

    /// When the direct URL expires, if any.
    pub rerun_layer_direct_url_expires_at: quiver::Column<Option<quiver::Dictionary<i32, i64>>>,

    /// Per-timeline `{timeline_name}:start` columns
    /// (see [`crate::cloud::v1alpha1::QueryDatasetResponse::field_timeline_start`]).
    #[quiver(extra_columns)]
    pub extra_columns: Vec<quiver::DynColumn>,
}

// --- FindChunksResponse ---

/// Strongly-typed view of the dataframe in [`crate::cloud::v1alpha1::FindChunksResponse`].
///
/// One row per candidate chunk; see [`crate::cloud::v1alpha1::FindChunksResponse`] for the row
/// semantics. The field names are the column names.
#[derive(quiver::Quiver)]
pub struct ChunkCandidatesDataframe {
    /// The id of the chunk ([`re_chunk::ChunkId`]).
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_id: quiver::Column<re_chunk::ChunkId>,

    /// The segment this chunk belongs to.
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_segment_id: quiver::Column<SegmentId>,

    /// The layer this chunk belongs to.
    pub rerun_segment_layer: quiver::Column<LayerName>,

    /// Opaque key encoding where to fetch the chunk
    /// (see [`RrdChunkLocation`](crate::cloud::v1alpha1::ext::RrdChunkLocation)).
    pub chunk_key: quiver::Column<quiver::Binary>,

    /// The entity path of the chunk.
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_entity_path: quiver::Column<EntityPath>,

    /// Does this chunk hold static data?
    #[quiver(metadata("rerun:kind" = "control"))]
    pub chunk_is_static: quiver::Column<bool>,

    /// Byte length of the chunk within the source object.
    pub chunk_byte_len: quiver::Column<u64>,

    /// Uncompressed size of the chunk, if known.
    pub chunk_byte_size_uncompressed: quiver::Column<Option<u64>>,

    /// The chunk's minimum on the request's selection timeline, in that timeline's unit.
    ///
    /// Null in `Static` mode, for static chunks, and for chunks without that timeline.
    #[quiver(metadata("rerun:kind" = "index"))]
    pub chunk_timeline_start: quiver::Column<Option<i64>>,

    /// Direct URL for fetching the source object, if the server wants
    /// the client to fetch this row via direct HTTP Range.
    pub rerun_layer_direct_url: quiver::Column<Option<quiver::Dictionary<i32, quiver::Utf8>>>,

    /// When the direct URL expires, if any.
    pub rerun_layer_direct_url_expires_at: quiver::Column<Option<quiver::Dictionary<i32, i64>>>,
}

// --- QueryTasksResponse ---

/// Strongly-typed view of the dataframe in [`crate::cloud::v1alpha1::QueryTasksResponse::data`].
///
/// One row per task. The field names are the column names.
#[derive(quiver::Quiver)]
pub struct QueryTasksDataframe {
    /// The unique id of the task.
    pub task_id: quiver::Column<TaskId>,

    /// The kind of task, e.g. `create_partition_manifest`.
    pub kind: quiver::Column<Option<quiver::Utf8>>,

    /// Task-specific data.
    pub data: quiver::Column<Option<quiver::Utf8>>,

    /// The execution status of the task, e.g. `pending`, `success`, or `error`.
    pub exec_status: quiver::Column<quiver::Utf8>,

    /// Any messages produced by the task, e.g. the error message if it failed.
    pub msgs: quiver::Column<Option<quiver::Utf8>>,

    /// Task output bytes. Null for tasks without output.
    pub blob: quiver::Column<Option<quiver::Binary>>,

    /// Who currently holds the lease on this task, if anyone.
    pub lease_owner: quiver::Column<Option<quiver::Utf8>>,

    /// When the current lease expires, if any.
    pub lease_expiration: quiver::Column<Option<quiver::TimestampNanosecond>>,

    /// How many times this task has been attempted.
    pub attempts: quiver::Column<u8>,

    /// When the task was created.
    pub creation_time: quiver::Column<Option<quiver::TimestampNanosecond>>,

    /// When the task was last updated.
    pub last_update_time: quiver::Column<Option<quiver::TimestampNanosecond>>,
}

// --- RegisterWithDatasetResponse ---

/// Strongly-typed view of the dataframe in [`crate::cloud::v1alpha1::RegisterWithDatasetResponse::data`].
///
/// One row per registered data source. The field names are the column names.
#[derive(quiver::Quiver)]
pub struct RegisterWithDatasetDataframe {
    /// The id of the segment the data source was registered to.
    pub rerun_segment_id: quiver::Column<SegmentId>,

    /// The layer the data source was registered as.
    pub rerun_segment_layer: quiver::Column<LayerName>,

    /// The kind of data source, e.g. `rrd`.
    pub rerun_segment_type: quiver::Column<quiver::Utf8>,

    /// Where the data source's data is stored.
    pub rerun_storage_url: quiver::Column<quiver::Utf8>,

    /// The id of the task that performs the registration.
    pub rerun_task_id: quiver::Column<TaskId>,
}

impl RegisterWithDatasetDataframe {
    /// One row per registered data source; all columns must have the same length.
    pub fn new(
        segment_ids: impl IntoIterator<Item = SegmentId>,
        segment_layers: impl IntoIterator<Item = LayerName>,
        segment_types: impl IntoIterator<Item = impl Into<String>>,
        storage_urls: impl IntoIterator<Item = impl Into<String>>,
        task_ids: impl IntoIterator<Item = TaskId>,
    ) -> Self {
        Self {
            rerun_segment_id: Self::COLUMN_RERUN_SEGMENT_ID.new_from_values(segment_ids),
            rerun_segment_layer: Self::COLUMN_RERUN_SEGMENT_LAYER.new_from_values(segment_layers),
            rerun_segment_type: Self::COLUMN_RERUN_SEGMENT_TYPE.new_from_values(segment_types),
            rerun_storage_url: Self::COLUMN_RERUN_STORAGE_URL.new_from_values(storage_urls),
            rerun_task_id: Self::COLUMN_RERUN_TASK_ID.new_from_values(task_ids),
        }
    }
}

// --- ScanSegmentTableResponse ---

/// Strongly-typed view of the dataframe in [`crate::cloud::v1alpha1::ScanSegmentTableResponse::data`].
///
/// One row per segment; all the segment's layers are folded into the list columns.
/// The field names are the column names.
#[derive(quiver::Quiver)]
pub struct ScanSegmentTableDataframe {
    /// The unique identifier of the segment.
    pub rerun_segment_id: quiver::Column<SegmentId>,

    /// Layer names for this segment, one per layer.
    ///
    /// Same length as [`Self::rerun_storage_urls`].
    #[quiver(metadata("rerun:component_type" = "rerun.components.LayerName"))]
    pub rerun_layer_names: quiver::Column<quiver::List<LayerName>>,

    /// Storage URLs for this segment, one per layer.
    ///
    /// Same length as [`Self::rerun_layer_names`].
    pub rerun_storage_urls: quiver::Column<quiver::List<quiver::Utf8>>,

    /// Keeps track of the most recent time any layer belonging to this segment
    /// was updated in any way.
    pub rerun_last_updated_at: quiver::Column<quiver::TimestampNanosecond>,

    /// Total number of chunks for this segment.
    pub rerun_num_chunks: quiver::Column<u64>,

    /// Total size in bytes for this segment.
    pub rerun_size_bytes: quiver::Column<u64>,

    /// Any per-dataset property and index-range columns appended at runtime.
    #[quiver(extra_columns)]
    pub extra_columns: Vec<quiver::DynColumn>,
}

// --- ScanDatasetManifestResponse ---

/// Strongly-typed view of the dataframe in [`crate::cloud::v1alpha1::ScanDatasetManifestResponse::data`].
///
/// See [`crate::cloud::v1alpha1::ScanDatasetManifestResponse`] for the row semantics
/// (one row per (layer, segment) pair).
/// The field names are the column names.
#[derive(quiver::Quiver)]
pub struct ScanDatasetManifestDataframe {
    /// The name of the layer.
    pub rerun_layer_name: quiver::Column<LayerName>,

    /// The segment this row belongs to.
    pub rerun_segment_id: quiver::Column<SegmentId>,

    /// Where the data of this row's source is stored.
    pub rerun_storage_url: quiver::Column<quiver::Utf8>,

    /// The alias of the storage location that holds [`Self::rerun_storage_url`], as the server
    /// recorded it when this row's source was registered. Null when it recorded none.
    ///
    /// Servers older than Rerun 0.47 / Rerun DB 0.22 don't send this column.
    #[quiver(null_if_missing)]
    pub rerun_storage_location: quiver::Column<Option<quiver::Utf8>>,

    /// The kind of data source backing this row, e.g. `rrd`
    /// (see [`DataSourceKind`](crate::cloud::v1alpha1::ext::DataSourceKind)).
    pub rerun_layer_type: quiver::Column<quiver::Utf8>,

    /// Time at which this row's source was initially registered.
    pub rerun_registration_time: quiver::Column<quiver::TimestampNanosecond>,

    /// When was this row of the manifest modified last?
    pub rerun_last_updated_at: quiver::Column<quiver::TimestampNanosecond>,

    /// Total number of chunks in this row's source.
    ///
    /// Nullable: only set once the source has been processed. A segment whose
    /// registration errored carries a null here; the server must not choke on
    /// those rows when scanning the manifest.
    pub rerun_num_chunks: quiver::Column<Option<u64>>,

    /// Total size in bytes of this row's source. Nullable for the same reason as
    /// [`Self::rerun_num_chunks`].
    pub rerun_size_bytes: quiver::Column<Option<u64>>,

    /// SHA-256 hash of the schema of this row's source. Nullable for the same
    /// reason as [`Self::rerun_num_chunks`].
    pub rerun_schema_sha256: quiver::Column<Option<re_sorbet::SchemaId>>,

    /// The registration status of this row's source
    /// (see [`LayerRegistrationStatus`](crate::cloud::v1alpha1::ext::LayerRegistrationStatus)).
    // TODO(RR-6731): Remove this column once the manifest no longer lists failed registrations.
    pub rerun_registration_status: quiver::Column<quiver::Utf8>,

    /// Any per-dataset property and index-range columns appended at runtime.
    ///
    /// Older servers send no index-range columns, see
    /// [`crate::cloud::v1alpha1::ScanDatasetManifestResponse::data`].
    #[quiver(extra_columns)]
    pub extra_columns: Vec<quiver::DynColumn>,
}

impl ScanDatasetManifestDataframe {
    /// One row per (layer, segment) pair; all columns must have the same length.
    ///
    /// This convenience constructor is for callers whose rows are all fully
    /// processed (e.g. Rerun DB Local, where a registration only exists
    /// once it has succeeded), so `num_chunks` / `size_bytes` / `schema_sha256`
    /// are always present. They are wrapped as `Some` into the nullable columns.
    /// Callers that need to emit null (errored rows) build the columns
    /// directly against [`Self::max_schema`].
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        layer_names: Vec<LayerName>,
        segment_ids: Vec<SegmentId>,
        storage_urls: Vec<url::Url>,
        storage_locations: Vec<Option<crate::cloud::v1alpha1::ext::StorageLocationAlias>>,
        layer_types: Vec<crate::cloud::v1alpha1::ext::DataSourceKind>,
        registration_times: Vec<i64>,
        last_updated_at_times: Vec<i64>,
        num_chunks: Vec<u64>,
        size_bytes: Vec<u64>,
        schema_sha256s: Vec<re_sorbet::SchemaId>,
        registration_statuses: Vec<crate::cloud::v1alpha1::ext::LayerRegistrationStatus>,
    ) -> Self {
        Self {
            rerun_layer_name: Self::COLUMN_RERUN_LAYER_NAME.new_from_values(layer_names),
            rerun_segment_id: Self::COLUMN_RERUN_SEGMENT_ID.new_from_values(segment_ids),
            rerun_storage_url: Self::COLUMN_RERUN_STORAGE_URL.new_from_values(storage_urls),
            rerun_storage_location: Self::COLUMN_RERUN_STORAGE_LOCATION.new_from_values(
                storage_locations
                    .into_iter()
                    .map(|alias| alias.map(String::from)),
            ),
            rerun_layer_type: Self::COLUMN_RERUN_LAYER_TYPE.new_from_values(layer_types),
            rerun_registration_time: Self::COLUMN_RERUN_REGISTRATION_TIME
                .new_from_values(registration_times),
            rerun_last_updated_at: Self::COLUMN_RERUN_LAST_UPDATED_AT
                .new_from_values(last_updated_at_times),
            rerun_num_chunks: Self::COLUMN_RERUN_NUM_CHUNKS
                .new_from_values(num_chunks.into_iter().map(Some)),
            rerun_size_bytes: Self::COLUMN_RERUN_SIZE_BYTES
                .new_from_values(size_bytes.into_iter().map(Some)),
            rerun_schema_sha256: Self::COLUMN_RERUN_SCHEMA_SHA256
                .new_from_values(schema_sha256s.iter().copied().map(Some)),
            rerun_registration_status: Self::COLUMN_RERUN_REGISTRATION_STATUS.new_from_values(
                registration_statuses
                    .into_iter()
                    .map(|status| status.as_str()),
            ),
            extra_columns: vec![],
        }
    }
}

// --- Entries table ---

/// Strongly-typed view of the `__entries` table, with one row per catalog entry.
///
/// The field names are the column names.
#[derive(quiver::Quiver)]
pub struct EntriesTableDataframe {
    /// The unique identifier of the entry.
    pub id: quiver::Column<re_tuid::Tuid>,

    /// The name of the entry.
    pub name: quiver::Column<quiver::Utf8>,

    /// The kind of entry, as an [`EntryKind`](crate::cloud::v1alpha1::EntryKind) value.
    ///
    /// Stored as `u8`, the datatype of the `rerun.components.EntryKind` component.
    #[quiver(metadata("rerun:component_type" = "rerun.components.EntryKind"))]
    pub entry_kind: quiver::Column<u8>,

    /// When the entry was created.
    pub created_at: quiver::Column<quiver::TimestampNanosecond>,

    /// When the entry was last updated.
    pub updated_at: quiver::Column<quiver::TimestampNanosecond>,
}

impl EntriesTableDataframe {
    /// One row per entry, in the given order.
    pub fn new(entries: &[crate::cloud::v1alpha1::ext::EntryDetails]) -> Self {
        Self {
            id: Self::COLUMN_ID.new_from_values(entries.iter().map(|entry| entry.id.id)),
            name: Self::COLUMN_NAME
                .new_from_values(entries.iter().map(|entry| entry.name.as_str().to_owned())),
            entry_kind: Self::COLUMN_ENTRY_KIND
                .new_from_values(entries.iter().map(|entry| entry.kind as u8)),
            created_at: Self::COLUMN_CREATED_AT.new_from_values(
                entries
                    .iter()
                    .map(|entry| entry.created_at.as_nanosecond() as i64),
            ),
            updated_at: Self::COLUMN_UPDATED_AT.new_from_values(
                entries
                    .iter()
                    .map(|entry| entry.updated_at.as_nanosecond() as i64),
            ),
        }
    }
}
