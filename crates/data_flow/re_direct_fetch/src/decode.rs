use bytes::Bytes;
use re_chunk::Chunk;

use crate::DirectFetchError;

/// Decode a single chunk from the bytes of one RRD message.
///
/// `bytes` must start with the message's `MessageHeader`, as a `chunk_key` span does.
///
/// An uncompressed chunk keeps `bytes` alive, so it should be the chunk's own buffer rather than
/// a slice of something larger (see [`re_protos::common::v1alpha1::ext::record_batch_from_ipc_bytes`]).
#[tracing::instrument(level = "debug", skip_all)]
pub fn decode_chunk_from_bytes(bytes: Bytes) -> Result<Chunk, DirectFetchError> {
    re_tracing::profile_function!();
    use re_log_encoding::Decodable as _;
    let raw_msg = Option::<re_protos::log_msg::v1alpha1::log_msg::Msg>::from_rrd_bytes(bytes)
        .map_err(|err| DirectFetchError::decode(format!("Msg::from_rrd_bytes failed: {err}")))?
        .ok_or_else(|| DirectFetchError::decode("empty msg"))?;
    let re_protos::log_msg::v1alpha1::log_msg::Msg::ArrowMsg(arrow_msg) = raw_msg else {
        return Err(DirectFetchError::decode("invalid msg type"));
    };

    use re_log_encoding::ToApplication as _;
    let app_msg = arrow_msg.to_application(()).map_err(|err| {
        DirectFetchError::decode(format!("ArrowMsg::to_application() failed: {err}"))
    })?;

    Chunk::from_arrow_msg(&app_msg)
        .map_err(|err| DirectFetchError::decode(format!("Chunk::from_arrow_msg failed: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DirectFetchErrorKind;

    #[test]
    fn decode_failures_have_the_decode_kind() {
        use re_log_encoding::rrd::{Encodable as _, MessageHeader, MessageKind};
        use re_protos::log_msg::v1alpha1::{ArrowMsg, SetStoreInfo, log_msg::Msg};

        fn rrd_bytes(msg: &Msg) -> Vec<u8> {
            let mut out = Vec::new();
            msg.to_rrd_bytes(&mut out).unwrap();
            out
        }

        let mut end_of_stream = Vec::new();
        MessageHeader {
            kind: MessageKind::End,
            len: 0,
        }
        .to_rrd_bytes(&mut end_of_stream)
        .unwrap();

        let cases = [
            ("truncated header", vec![0; 3]),
            ("end-of-stream message", end_of_stream),
            (
                "not an ArrowMsg",
                rrd_bytes(&Msg::SetStoreInfo(SetStoreInfo::default())),
            ),
            (
                "empty ArrowMsg",
                rrd_bytes(&Msg::ArrowMsg(ArrowMsg::default())),
            ),
        ];
        for (name, bytes) in cases {
            let err = decode_chunk_from_bytes(bytes.into()).unwrap_err();
            assert_eq!(err.kind(), DirectFetchErrorKind::Decode, "{name}: {err}");
        }
    }
}
