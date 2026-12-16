use std::io::Write;

use re_log_encoding::{Encoder, EncodingOptions};
use re_log_msg::{LogMsg, PythonVersion, SetStoreInfo, StoreInfo, StoreSource};
use re_log_types::{ApplicationId, RecordingId, StoreId, StoreKind};

use super::ChunkStream;

/// The store header of an RRD written by the chunk pipeline.
pub fn store_info(
    kind: StoreKind,
    application_id: &str,
    recording_id: RecordingId,
    python_version: PythonVersion,
) -> anyhow::Result<SetStoreInfo> {
    let app_id = ApplicationId::try_new(application_id)?;
    Ok(SetStoreInfo {
        row_id: re_tuid::Tuid::new(),
        info: StoreInfo::new(
            StoreId::new(kind, app_id, recording_id),
            StoreSource::PythonSdk(python_version),
        ),
    })
}

/// Write a single-store RRD, including its footer, and return the number of chunks written.
///
/// Success means the writer has been flushed.
pub fn write_rrd(
    writer: impl Write,
    store_info: SetStoreInfo,
    chunks: &mut dyn ChunkStream,
) -> anyhow::Result<usize> {
    let mut encoder = Encoder::new_eager(
        re_build_info::CrateVersion::LOCAL,
        EncodingOptions::PROTOBUF_COMPRESSED,
        writer,
    )?;
    let store_info = LogMsg::SetStoreInfo(store_info);
    encoder.append(&store_info)?;

    let mut num_chunks = 0;
    while let Some(chunk) = chunks.next()? {
        encoder.append(&LogMsg::ArrowMsg(
            store_info.store_id().clone(),
            chunk.to_arrow_msg()?,
        ))?;
        num_chunks += 1;
    }

    encoder.finish()?;
    encoder.into_inner()?.flush()?;
    Ok(num_chunks)
}
