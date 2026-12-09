use std::fs::File;
use std::io::BufWriter;
use std::sync::Arc;

use futures::TryStreamExt as _;
use re_async::{AsyncReadAt, AsyncRuntimeHandle};
use re_chunk_index::RawRrdManifest;
use re_chunk_optimizer::OptimizationSettings;
use re_chunk_store::OptimizationProfile;
use re_log_encoding::{
    CrateVersion, Encoder, EncodingOptions, RrdChunkProvider, find_first_rrd_store, read_rrd_footer,
};
use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo};
use re_log_types::{StoreId, StoreKind};

use crate::WriteError;

/// Optimize one store of `source` into a private file for upload.
///
/// `store_id` selects the source store, or the first store of `kind` in stream order if omitted.
/// Other stores and input control messages are not uploaded.
pub async fn optimize_for_upload(
    runtime: &AsyncRuntimeHandle,
    source: impl AsyncReadAt + 'static,
    kind: StoreKind,
    store_id: Option<StoreId>,
) -> Result<File, WriteError> {
    // Encoding and positioned file reads are blocking.
    let handle = runtime.inner().clone();
    // Without a store ID, prepare the first indexed store of this kind in stream order.
    runtime
        .inner()
        .spawn_blocking(move || handle.block_on(prepare_rrd(source, kind, store_id.as_ref())))
        .await
        .map_err(prepare_error)?
}

fn invalid_rrd(err: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> WriteError {
    WriteError::InvalidRrd(err.into())
}

fn prepare_error(err: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> WriteError {
    WriteError::Prepare(err.into())
}

/// Optimize only `requested`, or, if `None`, the first indexed store of `expected_kind`
/// announced by a `SetStoreInfo` message in stream order.
async fn prepare_rrd<R: AsyncReadAt + 'static>(
    source: R,
    expected_kind: StoreKind,
    requested: Option<&StoreId>,
) -> Result<File, WriteError> {
    let mut footer = read_rrd_footer(&source)
        .await
        .map_err(invalid_rrd)?
        .ok_or_else(|| {
            invalid_rrd(
                "optimized uploads require an RRD footer; run `rerun rrd migrate <path>` first",
            )
        })?;
    let no_store = || invalid_rrd(format!("no {expected_kind} store found"));
    let is_candidate =
        |id: &StoreId| id.kind() == expected_kind && footer.manifests.contains_key(id);
    if let Some(id) = requested
        && !is_candidate(id)
    {
        return Err(invalid_rrd(format!(
            "requested {expected_kind} store {id:?} not found"
        )));
    }
    // Checked first, because not finding a store means reading every message header of the file.
    if !footer.manifests.keys().any(|id| id.kind() == expected_kind) {
        return Err(no_store());
    }
    // Stream order, like registration. The walk also yields the store's original info.
    let info = find_first_rrd_store(&source, |id| {
        requested.is_none_or(|requested| requested == id) && is_candidate(id)
    })
    .await
    .map_err(invalid_rrd)?
    .ok_or_else(no_store)?;
    let manifest = footer
        .manifests
        .remove(&info.store_id)
        .ok_or_else(no_store)?;
    optimize_store(source, info, manifest).await
}

/// Only the chunks indexed by `manifest` are passed to the optimizer. The manifest must
/// belong to `info.store_id`.
async fn optimize_store<R: AsyncReadAt + 'static>(
    source: R,
    info: StoreInfo,
    manifest: RawRrdManifest,
) -> Result<File, WriteError> {
    let store_id = info.store_id.clone();
    let provider = RrdChunkProvider::from_reader(source, "catalog write", Arc::new(manifest))
        .map_err(invalid_rrd)?;
    let settings = OptimizationSettings::from_profile(&OptimizationProfile::OBJECT_STORE);
    let chunks =
        re_chunk_optimizer::optimize(Arc::new(provider), &settings).map_err(invalid_rrd)?;
    let mut chunks = std::pin::pin!(chunks);

    let file = tempfile::tempfile().map_err(prepare_error)?;
    {
        let mut encoder = Encoder::new_eager(
            CrateVersion::LOCAL,
            EncodingOptions::PROTOBUF_COMPRESSED,
            BufWriter::new(&file),
        )
        .map_err(prepare_error)?;
        // Announce the selected store before its chunks so registration can find its ID.
        encoder
            .append(&LogMsg::SetStoreInfo(SetStoreInfo {
                row_id: re_tuid::Tuid::new(),
                info,
            }))
            .map_err(prepare_error)?;
        while let Some(chunk) = chunks.try_next().await.map_err(invalid_rrd)? {
            let msg =
                LogMsg::ArrowMsg(store_id.clone(), chunk.to_arrow_msg().map_err(invalid_rrd)?);
            encoder.append(&msg).map_err(prepare_error)?;
        }
        encoder.finish().map_err(prepare_error)?;
        encoder.flush_blocking().map_err(prepare_error)?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Seek as _};

    use super::*;
    use bytes::Bytes;
    use re_chunk::{Chunk, RowId, TimePoint, Timeline};
    use re_log_msg::{BlueprintActivationCommand, StoreSource};
    use re_log_types::example_components::{MyPoint, MyPoints};

    fn chunk(id: &StoreId, entity: &str, frame: i64) -> LogMsg {
        let points = MyPoint::from_iter([1]);
        let chunk = Chunk::builder(entity)
            .with_component_batches(
                RowId::new(),
                TimePoint::STATIC.with(Timeline::new_sequence("frame"), frame),
                [(MyPoints::descriptor_points(), &points as _)],
            )
            .build()
            .unwrap();
        LogMsg::ArrowMsg(id.clone(), chunk.to_arrow_msg().unwrap())
    }

    #[tokio::test]
    async fn optimization_requires_matching_indexed_store() {
        let id = StoreId::random(StoreKind::Recording, "app");
        let msg = chunk(&id, "/points", 0);
        let mut footerless = Encoder::local().unwrap();
        footerless.do_not_emit_footer();
        footerless.append(&msg).unwrap();
        footerless.finish().unwrap();
        let indexed = Bytes::from(Encoder::encode([Ok(msg)]).unwrap());
        let missing = StoreId::random(StoreKind::Recording, "missing");
        for (bytes, kind, requested, reason) in [
            (
                Bytes::from(footerless.into_inner().unwrap()),
                StoreKind::Recording,
                None,
                "rerun rrd migrate".to_owned(),
            ),
            (
                indexed.clone(),
                StoreKind::Blueprint,
                None,
                format!("no {} store", StoreKind::Blueprint),
            ),
            (
                indexed,
                StoreKind::Recording,
                Some(&missing),
                "not found".to_owned(),
            ),
        ] {
            let err = prepare_rrd(bytes, kind, requested).await.unwrap_err();
            assert!(err.to_string().contains(&reason), "{err}");
        }
    }

    #[tokio::test]
    async fn optimize_only_the_selected_store() {
        let first = StoreId::new(StoreKind::Blueprint, "z", "shared");
        let second = StoreId::new(StoreKind::Blueprint, "a", "shared");
        let info = |id: &StoreId| {
            LogMsg::SetStoreInfo(SetStoreInfo {
                row_id: re_tuid::Tuid::new(),
                info: StoreInfo::new(id.clone(), StoreSource::CSdk),
            })
        };
        let messages = [
            info(&first),
            chunk(&first, "/first", 0),
            info(&second),
            chunk(&second, "/second", 0),
            chunk(&second, "/second", 1),
            LogMsg::BlueprintActivationCommand(BlueprintActivationCommand {
                blueprint_id: second.clone(),
                make_active: true,
                make_default: true,
            }),
        ];
        let bytes = Bytes::from(Encoder::encode(messages.into_iter().map(Ok)).unwrap());

        for (requested, expected, entity) in [
            (None, &first, "/first"), // No ID: first blueprint in stream order.
            (Some(&second), &second, "/second"),
        ] {
            let mut file = prepare_rrd(bytes.clone(), StoreKind::Blueprint, requested)
                .await
                .unwrap();
            let footer = read_rrd_footer(&file).await.unwrap().unwrap();
            assert_eq!(footer.manifests.len(), 1);
            let paths = footer.manifests[expected]
                .col_chunk_entity_path_iter()
                .unwrap();
            assert_eq!(
                paths.collect::<std::collections::BTreeSet<_>>(),
                [re_log_types::EntityPath::from(entity)].into()
            );

            file.rewind().unwrap();
            let mut messages =
                re_log_encoding::DecoderApp::decode_lazy(BufReader::new(file)).map(Result::unwrap);
            assert!(matches!(messages.next(), Some(LogMsg::SetStoreInfo(msg))
                if &msg.info.store_id == expected && msg.info.store_source == StoreSource::CSdk));
            assert!(messages.all(|msg| matches!(msg, LogMsg::ArrowMsg(id, _) if &id == expected)));
        }
    }
}
