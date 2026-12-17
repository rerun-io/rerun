use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use arrow::array::{BinaryArray, RecordBatch, RecordBatchOptions};
use arrow::datatypes::Schema;
use arrow::error::ArrowError;
use itertools::Itertools as _;
use re_byte_size::SizeBytes as _;
use re_chunk_index::{ChunkProvider as _, RawRrdManifest, RrdManifestBuilder};
use re_log_types::{AbsoluteTimeRange, Timeline};
use re_protos::cloud::v1alpha1::ext::{DataSourceKind, StorageLocationAlias};
use url::Url;

use crate::store::LayerInfo;

use super::StoreSlotId;
use super::resolved_store::ResolvedStore;

/// The contents of a ([`re_types_core::SegmentId`], [`re_types_core::LayerName`]) pair.
///
/// A dataset is a table, where the columns are segments, and the rows layers.
/// This is the content of a single cell in that table.
pub struct Source {
    store_slot_id: StoreSlotId,

    resolved: ResolvedStore,

    registration_time: jiff::Timestamp,

    /// .rrd, .mcap, …
    data_source_kind: DataSourceKind,

    /// The URI this layer was registered from.
    ///
    /// Re-registering a store through a `memory://` URI keeps that URI, even if the store
    /// was originally loaded from a file.
    storage_url: Url,

    /// The storage location that holds [`Self::storage_url`], if any does.
    storage_location: Option<StorageLocationAlias>,

    /// All sources in the same layer share the same [`LayerInfo`].
    layer_info: Arc<LayerInfo>,

    /// Computed once: the backing store is never mutated after registration, so the schema
    /// is fixed for the lifetime of the source.
    schema_sha256: re_sorbet::SchemaId,
}

impl Source {
    pub fn new(
        store_slot_id: StoreSlotId,
        resolved: ResolvedStore,
        data_source_kind: DataSourceKind,
        storage_url: Url,
        storage_location: Option<StorageLocationAlias>,
        layer_info: Arc<LayerInfo>,
        registration_time: jiff::Timestamp,
    ) -> Result<Self, ArrowError> {
        let schema_sha256 =
            RawRrdManifest::compute_sorbet_schema_sha256(&schema_of_store(&resolved))?;

        Ok(Self {
            store_slot_id,
            resolved,
            registration_time,
            data_source_kind,
            storage_url,
            storage_location,
            layer_info,
            schema_sha256,
        })
    }

    pub fn data_source_kind(&self) -> DataSourceKind {
        self.data_source_kind
    }

    pub fn layer_info(&self) -> &LayerInfo {
        &self.layer_info
    }

    pub fn store_slot_id(&self) -> StoreSlotId {
        self.store_slot_id
    }

    pub fn storage_url(&self) -> &Url {
        &self.storage_url
    }

    pub fn storage_location(&self) -> Option<&StorageLocationAlias> {
        self.storage_location.as_ref()
    }

    pub fn resolved_store(&self) -> &ResolvedStore {
        &self.resolved
    }

    pub fn registration_time(&self) -> jiff::Timestamp {
        self.registration_time
    }

    pub fn last_updated_at(&self) -> jiff::Timestamp {
        //TODO(ab): change this if we ever mutate a layer somehow?
        self.registration_time
    }

    pub fn num_chunks(&self) -> u64 {
        match &self.resolved {
            ResolvedStore::Eager(h) => h.read().num_physical_chunks() as u64,
            ResolvedStore::Lazy(l) => l.num_chunks() as u64,
        }
    }

    /// Approximate size of this layer.
    ///
    /// The unit differs by backing store and the two values are **not directly comparable**:
    ///
    /// - **Eager** layers report the in-memory heap size of the materialized chunks.
    /// - **Lazy** layers report the RRD-encoded IPC byte length from the manifest, including
    ///   each chunk's message header. Chunks are not materialized.
    ///
    /// Treat this as a rough load indicator, not a precise accounting.
    pub fn size_bytes(&self) -> u64 {
        match &self.resolved {
            ResolvedStore::Eager(h) => h
                .read()
                .iter_physical_chunks()
                .map(|chunk| chunk.heap_size_bytes())
                .sum(),

            ResolvedStore::Lazy(l) => {
                let header = re_log_encoding::MessageHeader::ENCODED_SIZE_BYTES as u64;
                l.manifest()
                    .col_chunk_byte_size()
                    .iter()
                    .map(|size| size + header)
                    .sum()
            }
        }
    }

    /// Whether this layer holds any temporal data rather than only static data.
    pub fn has_temporal_chunks(&self) -> bool {
        !self.index_ranges().is_empty()
    }

    pub fn schema(&self) -> Schema {
        schema_of_store(&self.resolved)
    }

    pub fn schema_sha256(&self) -> re_sorbet::SchemaId {
        self.schema_sha256
    }

    pub async fn compute_properties(&self) -> Result<RecordBatch, super::Error> {
        self.resolved.extract_properties().await
    }

    /// Produce a [`RawRrdManifest`] for this layer, with a `chunk_key` column already populated.
    ///
    /// - **Lazy** layers clone the cached RRD footer manifest — no chunk materialization.
    /// - **Eager** layers rebuild the manifest by iterating every physical chunk.
    ///
    /// The `store_id` on the returned manifest is the layer's own store id; callers merging
    /// multiple layer manifests into a segment-scoped manifest should override it afterwards
    /// (see [`RawRrdManifest::merge`]).
    pub fn rrd_manifest(&self) -> Result<RawRrdManifest, super::Error> {
        match &self.resolved {
            ResolvedStore::Lazy(lazy) => self.rrd_manifest_from_lazy_cache(lazy),
            ResolvedStore::Eager(handle) => self.rrd_manifest_from_chunks(handle),
        }
    }

    fn rrd_manifest_from_lazy_cache(
        &self,
        lazy: &Arc<re_chunk_store::LazyStore>,
    ) -> Result<RawRrdManifest, super::Error> {
        let mut manifest = (**lazy.raw_manifest()).clone();

        let chunk_keys: Vec<_> = manifest
            .col_chunk_id_iter()
            .map_err(|err| super::Error::RrdLoadingError(err.into()))?
            .map(|chunk_id| {
                super::ChunkKey {
                    chunk_id,
                    store_slot_id: self.store_slot_id,
                }
                .encode()
            })
            .try_collect()?;

        append_chunk_key_column(&mut manifest, &chunk_keys)?;
        Ok(manifest)
    }

    fn rrd_manifest_from_chunks(
        &self,
        handle: &re_chunk_store::ChunkStoreHandle,
    ) -> Result<RawRrdManifest, super::Error> {
        let store = handle.read();
        let chunks: Vec<Arc<re_chunk_store::Chunk>> =
            store.iter_physical_chunks().cloned().collect();
        let store_id = store.id().clone();
        drop(store);

        let mut builder = RrdManifestBuilder::default();
        let mut chunk_keys = Vec::with_capacity(chunks.len());
        let mut offset = 0;

        for chunk in &chunks {
            let chunk_batch = chunk
                .to_chunk_batch()
                .map_err(|err| super::Error::RrdLoadingError(anyhow::anyhow!(err)))?;

            // There's no compression on Rerun DB Local (no disk), so "compressed size" equals
            // uncompressed size. The chunk_key is what's used to actually fetch data.
            let byte_size_uncompressed = chunk.heap_size_bytes();
            let uncompressed_byte_span =
                re_span::Span::from_start_len(offset, byte_size_uncompressed);
            offset += byte_size_uncompressed;

            builder
                .append(&chunk_batch, uncompressed_byte_span, byte_size_uncompressed)
                .map_err(|err| super::Error::RrdLoadingError(err.into()))?;

            chunk_keys.push(
                super::ChunkKey {
                    chunk_id: chunk.id(),
                    store_slot_id: self.store_slot_id,
                }
                .encode()?,
            );
        }

        let mut manifest = builder
            .build(store_id)
            .map_err(|err| super::Error::RrdLoadingError(err.into()))?;

        append_chunk_key_column(&mut manifest, &chunk_keys)?;
        Ok(manifest)
    }

    pub fn index_ranges(&self) -> BTreeMap<Timeline, AbsoluteTimeRange> {
        match &self.resolved {
            ResolvedStore::Eager(h) => {
                let mut ranges = BTreeMap::new();
                for chunk in h.read().iter_physical_chunks() {
                    for time_col in chunk.timelines().values() {
                        let timeline = time_col.timeline().to_owned();
                        let range = time_col.time_range();
                        let entry = ranges.entry(timeline).or_insert(range);
                        *entry = entry.union(range);
                    }
                }
                ranges
            }
            ResolvedStore::Lazy(l) => {
                let mut ranges = BTreeMap::new();
                for per_entity in l.manifest().temporal_map().values() {
                    for (timeline, per_component) in per_entity {
                        for per_chunk in per_component.values() {
                            for entry in per_chunk.values() {
                                let range = entry.time_range;
                                let e = ranges.entry(*timeline).or_insert(range);
                                *e = e.union(range);
                            }
                        }
                    }
                }
                ranges
            }
        }
    }
}

fn schema_of_store(resolved: &ResolvedStore) -> Schema {
    let fields = resolved.schema().chunk_column_descriptors().arrow_fields();
    Schema::new_with_metadata(fields, HashMap::default())
}

/// Append the server-synthesized `chunk_key` column to a [`RawRrdManifest`].
///
/// The keys must be aligned with `manifest.data`'s existing rows.
fn append_chunk_key_column(
    manifest: &mut RawRrdManifest,
    chunk_keys: &[Vec<u8>],
) -> Result<(), super::Error> {
    let (schema, mut columns, num_rows) = manifest.data.clone().into_parts();

    let schema = {
        let mut schema = Arc::unwrap_or_clone(schema);
        let mut fields = schema.fields.to_vec();
        fields.push(RawRrdManifest::COLUMN_CHUNK_KEY.arrow_field_ref());
        schema.fields = fields.into();
        schema
    };

    let keys_array = BinaryArray::from_iter_values(chunk_keys.iter());
    columns.push(Arc::new(keys_array));

    manifest.data = RecordBatch::try_new_with_options(
        Arc::new(schema),
        columns,
        &RecordBatchOptions::new().with_row_count(Some(num_rows)),
    )?;

    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use re_chunk_store::{Chunk, ChunkStore, ChunkStoreConfig, ChunkStoreHandle, LazyStore};
    use re_log_encoding::EncodingOptions;
    use re_log_encoding::RrdChunkProvider;
    use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo, StoreSource};
    use re_log_types::{
        EntityPath, StoreId, StoreKind, TimePoint,
        example_components::{MyPoint, MyPoints},
    };
    use re_types_core::ChunkId;

    use super::*;
    use crate::store::ChunkKey;

    fn build_chunks() -> (StoreId, Vec<Arc<Chunk>>) {
        let store_id = StoreId::random(StoreKind::Recording, "test");
        let timeline = Timeline::new_sequence("frame");
        let mut chunks = Vec::new();
        for entity_idx in 0..2 {
            for frame_idx in 0..3i64 {
                let entity_path = EntityPath::from(format!("/entity_{entity_idx}"));
                let points = MyPoint::from_iter(
                    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    {
                        (frame_idx as u32)..=(frame_idx as u32)
                    },
                );
                let chunk = Chunk::builder(entity_path)
                    .with_sparse_component_batches(
                        re_chunk::RowId::new(),
                        TimePoint::STATIC.with(timeline, frame_idx),
                        [(MyPoints::descriptor_points(), Some(&points as _))],
                    )
                    .build()
                    .expect("test chunk should be valid");
                chunks.push(Arc::new(chunk));
            }
        }
        (store_id, chunks)
    }

    fn write_rrd(path: &Path, store_id: &StoreId, chunks: &[Arc<Chunk>]) {
        let set_store_info = LogMsg::SetStoreInfo(SetStoreInfo {
            row_id: *re_chunk::RowId::ZERO,
            info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
        });
        let mut file = std::fs::File::create(path).expect("failed to create test RRD file");
        let mut encoder = re_log_encoding::Encoder::new_eager(
            re_log_encoding::CrateVersion::LOCAL,
            EncodingOptions::PROTOBUF_COMPRESSED,
            &mut file,
        )
        .expect("failed to create test RRD encoder");
        encoder
            .append(&set_store_info)
            .expect("failed to write test store info");
        for chunk in chunks {
            let arrow_msg = chunk
                .to_arrow_msg()
                .expect("test chunk should encode as arrow");
            let msg = LogMsg::ArrowMsg(store_id.clone(), arrow_msg);
            encoder.append(&msg).expect("failed to write test chunk");
        }
        encoder.finish().expect("failed to finish test RRD");
    }

    /// Single-layer equivalence: a Lazy-backed layer and an Eager-backed layer holding the same
    /// chunks must produce manifests that are equivalent on the axes clients care about (chunk
    /// IDs, entity paths, staticness, row counts, schema shape, decodable `chunk_key`s).
    ///
    /// Byte-size/offset columns are intentionally NOT compared: per the `RawRrdManifest`
    /// docstring, Lazy reports RRD-encoded IPC sizes while Eager reports heap sizes.
    #[tokio::test]
    async fn rrd_manifest_lazy_and_eager_produce_equivalent_output() {
        let (store_id, chunks) = build_chunks();

        // Eager backend: in-memory `ChunkStore`. `ALL_DISABLED` matches `LazyStore`'s internal
        // config, so both sides hold the same chunk set (otherwise compaction on insert would
        // merge them and the manifests would no longer be row-wise comparable).
        let mut eager_store = ChunkStore::new(store_id.clone(), ChunkStoreConfig::ALL_DISABLED);
        for chunk in &chunks {
            eager_store
                .insert_chunk(chunk)
                .expect("failed to insert test chunk");
        }
        let test_layer_info = Arc::new(LayerInfo {
            name: re_types_core::LayerName::base(),
        });
        let eager_layer = Source::new(
            StoreSlotId::new(),
            ResolvedStore::Eager(ChunkStoreHandle::new(eager_store)),
            DataSourceKind::Rrd,
            Url::parse("memory:///store/eager").expect("valid url"),
            None,
            test_layer_info.clone(),
            jiff::Timestamp::UNIX_EPOCH,
        )
        .expect("failed to create eager test layer");

        // Lazy backend: same chunks, written to an RRD file with footer, then loaded lazily.
        let dir = tempfile::tempdir().expect("failed to create temp dir");
        let rrd_path = dir.path().join("test.rrd");
        write_rrd(&rrd_path, &store_id, &chunks);

        let footer_file = std::fs::File::open(&rrd_path).expect("failed to open test RRD");
        let footer = re_log_encoding::read_rrd_footer(&footer_file)
            .await
            .expect("failed to read test RRD footer")
            .expect("test RRD should have a footer");
        let raw_manifest = Arc::new(footer.manifests[&store_id].clone());
        let store_file = std::fs::File::open(&rrd_path).expect("failed to open test RRD");
        let provider = Arc::new(
            RrdChunkProvider::from_reader(store_file, rrd_path.display().to_string(), raw_manifest)
                .expect("failed to create test RRD chunk provider"),
        );
        let lazy = Arc::new(LazyStore::new(provider));
        let lazy_layer = Source::new(
            StoreSlotId::new(),
            ResolvedStore::Lazy(lazy),
            DataSourceKind::Rrd,
            Url::from_file_path(&rrd_path).expect("test RRD path should be absolute"),
            None,
            test_layer_info,
            jiff::Timestamp::UNIX_EPOCH,
        )
        .expect("failed to create lazy test layer");

        let lazy_manifest = lazy_layer
            .rrd_manifest()
            .expect("lazy layer should produce a manifest");
        let eager_manifest = eager_layer
            .rrd_manifest()
            .expect("eager layer should produce a manifest");

        // Row counts match.
        assert_eq!(
            lazy_manifest.data.num_rows(),
            eager_manifest.data.num_rows(),
            "row counts differ"
        );

        // Chunk IDs match as sets (per-row order is not part of the contract).
        let lazy_ids: BTreeSet<ChunkId> = lazy_manifest
            .col_chunk_id_iter()
            .expect("lazy manifest should contain chunk IDs")
            .collect();
        let eager_ids: BTreeSet<ChunkId> = eager_manifest
            .col_chunk_id_iter()
            .expect("eager manifest should contain chunk IDs")
            .collect();
        assert_eq!(lazy_ids, eager_ids, "chunk IDs differ");

        // Compare per-chunk metadata. Both manifests may list chunks in different orders, so
        // sort by chunk_id first.
        let sort_by_chunk_id = |manifest: &RawRrdManifest| -> Vec<usize> {
            let mut indexed: Vec<(usize, ChunkId)> = manifest
                .col_chunk_id_iter()
                .expect("manifest should contain chunk IDs")
                .enumerate()
                .collect();
            indexed.sort_by_key(|(_, id)| *id);
            indexed.into_iter().map(|(i, _)| i).collect()
        };
        let lazy_order = sort_by_chunk_id(&lazy_manifest);
        let eager_order = sort_by_chunk_id(&eager_manifest);

        let lazy_entity_paths = lazy_manifest
            .col_chunk_entity_path()
            .expect("lazy manifest should contain entity paths");
        let eager_entity_paths = eager_manifest
            .col_chunk_entity_path()
            .expect("eager manifest should contain entity paths");
        let lazy_is_static = lazy_manifest
            .col_chunk_is_static()
            .expect("lazy manifest should contain static flags");
        let eager_is_static = eager_manifest
            .col_chunk_is_static()
            .expect("eager manifest should contain static flags");
        let lazy_num_rows = lazy_manifest
            .col_chunk_num_rows()
            .expect("lazy manifest should contain row counts");
        let eager_num_rows = eager_manifest
            .col_chunk_num_rows()
            .expect("eager manifest should contain row counts");

        for (li, ei) in std::iter::zip(&lazy_order, &eager_order) {
            assert_eq!(
                lazy_entity_paths.value(*li),
                eager_entity_paths.value(*ei),
                "entity_path differs"
            );
            assert_eq!(
                lazy_is_static.value(*li),
                eager_is_static.value(*ei),
                "is_static differs"
            );
            assert_eq!(
                lazy_num_rows.value(*li),
                eager_num_rows.value(*ei),
                "num_rows differs"
            );
        }

        // Sorbet schema SHA matches: both paths describe the same logical recording schema.
        assert_eq!(
            lazy_manifest.sorbet_schema_sha256, eager_manifest.sorbet_schema_sha256,
            "sorbet schema SHA differs between lazy and eager"
        );

        // Manifest RecordBatch schemas match too: same columns (chunk_fetcher base columns,
        // dynamically-emitted per-timeline/component index columns, plus the appended
        // `chunk_key`). If either code path forgets a column or reorders fields, we'd diverge.
        assert_eq!(
            lazy_manifest.data.schema(),
            eager_manifest.data.schema(),
            "manifest RecordBatch schema differs between lazy and eager"
        );

        // `chunk_key` column is present on both and decodes to in-manifest chunk IDs.
        let decode_keys = |manifest: &RawRrdManifest| -> BTreeSet<ChunkId> {
            let keys = RawRrdManifest::COLUMN_CHUNK_KEY
                .extract(&manifest.data)
                .unwrap();
            keys.iter()
                .map(|key| {
                    ChunkKey::decode(key)
                        .expect("chunk_key should decode")
                        .chunk_id
                })
                .collect()
        };
        assert_eq!(decode_keys(&lazy_manifest), lazy_ids);
        assert_eq!(decode_keys(&eager_manifest), eager_ids);
    }
}
