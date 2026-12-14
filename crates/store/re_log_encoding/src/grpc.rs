//! Encoding log messages for gRPC streams, which limit the size of each message.

use std::sync::Arc;

use re_byte_size::SizeBytes as _;
use re_chunk::Chunk;
use re_log_msg::LogMsg;
use re_log_types::StoreId;
use re_protos::external::prost::Message as _;
use re_protos::log_msg::v1alpha1::LogMsg as LogMsgProto;
use re_sorbet::LatencyMetadata;
use re_span::Span;

use crate::ToTransport as _;
use crate::rrd::{CodecError, Compression};

/// The largest encoded message we send over gRPC in one piece.
///
/// `h2` refuses any write larger than the maximum HTTP/2 flow-control window (2³¹ − 1 bytes) with
/// `PayloadTooBig`, and the stream then stalls forever.
/// The 1 MiB margin leaves room for the request or response that wraps the message, gRPC
/// framing, and up to 32 KiB of earlier messages that `tonic` puts into the same write.
///
/// The server forwards each message wrapped in a `ReadMessagesResponse`.
/// That response must also stay under the server's own limit,
/// which is 64 KiB below the `h2` limit.
pub const MAX_GRPC_MESSAGE_SIZE: usize = (1 << 31) - 1 - 1024 * 1024;

/// Encodes `log_msg` into transport messages of at most [`MAX_GRPC_MESSAGE_SIZE`] bytes each.
///
/// Arrow messages that encode larger than that are split by rows.
/// A single row that is still too large is dropped, with an error in the log.
pub fn to_grpc_transport(
    log_msg: &LogMsg,
    compression: Compression,
) -> Result<Vec<LogMsgProto>, CodecError> {
    to_transport_split(log_msg, compression, MAX_GRPC_MESSAGE_SIZE)
}

fn to_transport_split(
    log_msg: &LogMsg,
    compression: Compression,
    max_size: usize,
) -> Result<Vec<LogMsgProto>, CodecError> {
    re_tracing::profile_function!();

    let message = LogMsgProto {
        msg: Some(log_msg.to_transport(compression)?),
    };
    let size = message.encoded_len();
    if size <= max_size {
        return Ok(vec![message]);
    }
    drop(message);

    let kind = match log_msg {
        LogMsg::ArrowMsg(store_id, arrow_msg) => {
            return split_chunk(
                store_id,
                arrow_msg.batch.latency_metadata(),
                &Chunk::from_arrow_msg(arrow_msg)?,
                compression,
                max_size,
            );
        }
        LogMsg::SetStoreInfo(_) => "SetStoreInfo",
        LogMsg::BlueprintActivationCommand(_) => "BlueprintActivationCommand",
    };
    re_log::error!(
        "Dropping a {kind} message of {}: it is larger than the gRPC message limit of {}",
        re_format::format_bytes(size as f64),
        re_format::format_bytes(max_size as f64),
    );
    Ok(Vec::new())
}

/// Splits `chunk`, which encodes to more than `max_size` bytes, in half by rows until each piece
/// encodes to at most `max_size` bytes.
///
/// A single row that is still too large is dropped, with an error in the log.
/// Each piece gets `latency_metadata`, which belongs to the message `chunk` came from.
fn split_chunk(
    store_id: &StoreId,
    latency_metadata: &LatencyMetadata,
    chunk: &Chunk,
    compression: Compression,
    max_size: usize,
) -> Result<Vec<LogMsgProto>, CodecError> {
    re_tracing::profile_function!();

    let mut messages = Vec::new();

    // The last piece is the next one, so the pieces are sent in row order.
    let mut pending = Vec::new();
    split_or_drop(chunk, max_size, &mut pending);

    while let Some(chunk) = pending.pop() {
        // Encoding is slow, so skip it for pieces that are over the limit before compression.
        // A single row cannot be split, so compression is its last chance.
        if chunk.num_rows() == 1 || chunk.heap_size_bytes() <= max_size as u64 {
            let mut arrow_msg = chunk.to_arrow_msg()?;
            Arc::make_mut(&mut arrow_msg.batch).extend_latency_metadata(latency_metadata);
            let piece = LogMsg::ArrowMsg(store_id.clone(), arrow_msg);
            let message = LogMsgProto {
                msg: Some(piece.to_transport(compression)?),
            };
            if message.encoded_len() <= max_size {
                messages.push(message);
                continue;
            }
        }

        split_or_drop(&chunk, max_size, &mut pending);
    }

    Ok(messages)
}

/// Pushes the two halves of `chunk` onto `pending`, with the first half last.
///
/// A single row cannot be split, so it is dropped, with an error in the log.
fn split_or_drop(chunk: &Chunk, max_size: usize, pending: &mut Vec<Chunk>) {
    let num_rows = chunk.num_rows();
    if num_rows < 2 {
        re_log::error!(
            "Dropping a row of {} logged to {}: it is larger than the gRPC message limit of {}. Log the data in smaller rows.",
            re_format::format_bytes(chunk.heap_size_bytes() as f64),
            chunk.entity_path(),
            re_format::format_bytes(max_size as f64),
        );
        return;
    }

    let half = num_rows / 2;
    pending.push(chunk.row_sliced_deep(Span::from_start_end(half, num_rows)));
    pending.push(chunk.row_sliced_deep(Span::from_start_end(0, half)));
}

#[cfg(test)]
mod tests {
    use re_chunk::{RowId, TimePoint, Timeline};
    use re_log_types::StoreKind;
    use re_log_types::example_components::{MyPoint, MyPoints};

    use super::*;
    use crate::ToApplication as _;
    use crate::rrd::test_util::make_incompressible_points;

    const MAX_SIZE: usize = 100 * 1024;

    /// `num_points` identical points, at 8 bytes each, which LZ4 shrinks to almost nothing.
    fn same_points(num_points: usize) -> Vec<MyPoint> {
        vec![MyPoint::new(1.0, 2.0); num_points]
    }

    /// An Arrow message with one row per entry in `rows`.
    fn test_msg(rows: &[Vec<MyPoint>]) -> (LogMsg, Vec<RowId>) {
        let timeline = Timeline::new_sequence("frame");
        let mut builder = Chunk::builder("/test/entity");
        for (frame, points) in std::iter::zip(0_i64.., rows) {
            builder = builder.with_sparse_component_batches(
                RowId::new(),
                TimePoint::STATIC.with(timeline, frame),
                [(MyPoints::descriptor_points(), Some(points as _))],
            );
        }
        let chunk = builder.build().unwrap();

        let msg = LogMsg::ArrowMsg(
            StoreId::random(StoreKind::Recording, "test"),
            chunk.to_arrow_msg().unwrap(),
        );
        (msg, chunk.row_ids().collect())
    }

    /// Encodes `msg`, and returns the row ids of each piece.
    ///
    /// Also checks that each piece fits in `max_size`, and keeps the latency timestamps of `msg`.
    fn pieces(msg: &LogMsg, compression: Compression, max_size: usize) -> Vec<Vec<RowId>> {
        let LogMsg::ArrowMsg(_, original) = msg else {
            panic!("Expected an Arrow message");
        };
        let latency_metadata = original.batch.latency_metadata();

        to_transport_split(msg, compression, max_size)
            .unwrap()
            .iter()
            .map(|message| {
                let size = message.encoded_len();
                assert!(size <= max_size, "A piece of {size} B is over the limit");

                let Some(re_protos::log_msg::v1alpha1::log_msg::Msg::ArrowMsg(arrow_msg)) =
                    &message.msg
                else {
                    panic!("Expected an Arrow message");
                };
                let arrow_msg = arrow_msg.to_application(()).unwrap();
                for (location, time) in latency_metadata.iter() {
                    assert_eq!(
                        arrow_msg.batch.latency_metadata().get(location),
                        Some(time),
                        "A piece lost its {location:?} timestamp"
                    );
                }
                Chunk::from_arrow_msg(&arrow_msg)
                    .unwrap()
                    .row_ids()
                    .collect()
            })
            .collect()
    }

    fn one_row_per_piece(row_ids: &[RowId]) -> Vec<Vec<RowId>> {
        row_ids.iter().map(|&row_id| vec![row_id]).collect()
    }

    #[test]
    fn small_message_is_not_split() {
        let (msg, row_ids) = test_msg(&[same_points(2048), same_points(2048)]);
        assert_eq!(pieces(&msg, Compression::Off, MAX_SIZE), vec![row_ids]);
    }

    #[test]
    fn uneven_rows_are_split_until_each_piece_fits() {
        // One 64 KiB row among 16 KiB rows.
        let rows = [2048, 2048, 8192, 2048, 2048, 2048, 2048, 2048].map(same_points);
        let (mut msg, row_ids) = test_msg(&rows);
        msg.track_latency(re_sorbet::LatencyLocation::IPCEncode);
        assert_eq!(
            pieces(&msg, Compression::Off, MAX_SIZE),
            vec![
                row_ids[0..2].to_vec(),
                row_ids[2..4].to_vec(),
                row_ids[4..8].to_vec(),
            ]
        );
    }

    #[test]
    fn oversized_row_is_dropped_and_the_rest_is_kept() {
        // A 160 KiB row between two 16 KiB rows.
        let (msg, row_ids) = test_msg(&[2048, 20_480, 2048].map(same_points));
        assert_eq!(
            pieces(&msg, Compression::Off, MAX_SIZE),
            vec![vec![row_ids[0]], vec![row_ids[2]]]
        );
    }

    #[test]
    fn oversized_row_is_kept_if_it_fits_after_compression() {
        // A compressible 160 KiB row after two incompressible 64 KiB rows.
        let random_points = make_incompressible_points(2 * 8192);
        let (msg, row_ids) = test_msg(&[
            random_points[..8192].to_vec(),
            random_points[8192..].to_vec(),
            same_points(20_480),
        ]);
        assert_eq!(
            pieces(&msg, Compression::LZ4, MAX_SIZE),
            one_row_per_piece(&row_ids)
        );
    }

    #[test]
    fn piece_is_split_if_only_its_encoding_is_too_large() {
        let (msg, row_ids) = test_msg(&[2048; 4].map(same_points));

        // A limit that the first two rows fit before encoding, but not after.
        let LogMsg::ArrowMsg(store_id, arrow_msg) = &msg else {
            panic!("Expected an Arrow message");
        };
        let first_half = Chunk::from_arrow_msg(arrow_msg)
            .unwrap()
            .row_sliced_deep(Span::from_start_end(0, 2));
        let max_size = first_half.heap_size_bytes() as usize;
        let first_half = LogMsg::ArrowMsg(store_id.clone(), first_half.to_arrow_msg().unwrap());
        let first_half_size = LogMsgProto {
            msg: Some(first_half.to_transport(Compression::Off).unwrap()),
        }
        .encoded_len();
        assert!(
            max_size < first_half_size,
            "The test needs encoding to add more bytes than the size estimate"
        );

        assert_eq!(
            pieces(&msg, Compression::Off, max_size),
            one_row_per_piece(&row_ids)
        );
    }
}
