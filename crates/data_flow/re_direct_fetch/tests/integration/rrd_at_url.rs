//! Reading the chunks of an RRD at a URL.

#![expect(clippy::unwrap_used)]

use re_chunk::{Chunk, ChunkId, RowId, TimePoint, Timeline};
use re_chunk_index::ChunkProvider as _;
use re_direct_fetch::testing::{RangeServer, RangeServerOptions};
use re_direct_fetch::{
    DIRECT_FETCH_HTTP_CLIENT, DirectFetchError, DirectFetchErrorKind, HttpRangeReader,
};
use re_log_encoding::RrdChunkProvider;
use re_log_msg::{LogMsg, SetStoreInfo, StoreInfo, StoreSource};
use re_log_types::example_components::{MyPoint, MyPoints};
use re_log_types::{EntityPath, StoreId, StoreKind};

/// An RRD with one recording of `num_chunks` chunks of `points_per_chunk` incompressible points.
fn encode_rrd(num_chunks: i64, points_per_chunk: usize) -> Vec<u8> {
    let store_id = StoreId::random(StoreKind::Recording, "rrd_at_url_test");
    let timeline = Timeline::new_sequence("frame");

    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32
    };

    let mut bytes = Vec::new();
    let mut encoder = re_log_encoding::Encoder::new_eager(
        re_build_info::CrateVersion::LOCAL,
        re_log_encoding::EncodingOptions::PROTOBUF_COMPRESSED,
        &mut bytes,
    )
    .unwrap();
    encoder
        .append(&LogMsg::SetStoreInfo(SetStoreInfo {
            row_id: *RowId::ZERO,
            info: StoreInfo::new(store_id.clone(), StoreSource::Unknown),
        }))
        .unwrap();
    for frame in 0..num_chunks {
        let points: Vec<MyPoint> = (0..points_per_chunk)
            .map(|_| MyPoint::new(random(), random()))
            .collect();
        let chunk = Chunk::builder(EntityPath::from("/points"))
            .with_sparse_component_batches(
                RowId::new(),
                TimePoint::STATIC.with(timeline, frame),
                [(MyPoints::descriptor_points(), Some(&points as _))],
            )
            .build()
            .unwrap();
        encoder
            .append(&LogMsg::ArrowMsg(
                store_id.clone(),
                chunk.to_arrow_msg().unwrap(),
            ))
            .unwrap();
    }
    encoder.finish().unwrap();
    drop(encoder);
    bytes
}

/// How much of the tail the tests cache: enough for a test RRD's footer, less than its chunks.
const TAIL_BYTES: u64 = 4 * 1024;

async fn open_reader(url: &url::Url) -> Result<HttpRangeReader, DirectFetchError> {
    HttpRangeReader::open_with_tail(DIRECT_FETCH_HTTP_CLIENT.clone(), url.clone(), TAIL_BYTES).await
}

fn provider_over(
    reader: HttpRangeReader,
    manifest: re_chunk_index::RawRrdManifest,
) -> RrdChunkProvider<HttpRangeReader> {
    let source = reader.redacted_url();
    RrdChunkProvider::from_reader(reader, source, std::sync::Arc::new(manifest)).unwrap()
}

/// The kind of the [`DirectFetchError`] behind a failed load.
fn fetch_error_kind(err: &re_chunk_index::ChunkProviderError) -> Option<DirectFetchErrorKind> {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err.0.as_ref());
    while let Some(err) = current {
        if let Some(fetch_err) = err.downcast_ref::<DirectFetchError>() {
            return Some(fetch_err.kind());
        }
        current = match err
            .downcast_ref::<std::io::Error>()
            .and_then(|io_err| io_err.get_ref())
        {
            Some(inner) => Some(inner as &(dyn std::error::Error + 'static)),
            None => err.source(),
        };
    }
    None
}

async fn open_provider(
    url: &url::Url,
) -> Result<RrdChunkProvider<HttpRangeReader>, DirectFetchError> {
    let reader = open_reader(url).await?;
    let footer = re_log_encoding::read_rrd_footer(&reader)
        .await
        .unwrap()
        .expect("the test RRD has a footer");
    let (_, manifest) = footer.manifests.into_iter().next().unwrap();
    Ok(provider_over(reader, manifest))
}

fn ids(provider: &RrdChunkProvider<HttpRangeReader>) -> Vec<ChunkId> {
    provider.manifest().col_chunk_ids().to_vec()
}

/// A file whose chunks lie outside the [`TAIL_BYTES`] the tests cache.
fn test_rrd() -> Vec<u8> {
    encode_rrd(8, 1_000)
}

#[tokio::test]
async fn loads_requested_chunks_with_range_requests() {
    let rrd = test_rrd();
    let size = rrd.len() as u64;
    let server = RangeServer::serve(rrd, RangeServerOptions::default()).await;
    let provider = open_provider(server.url()).await.unwrap();
    let requests_at_open = server.requests();

    let all = ids(&provider);
    let chunks = provider
        .load_chunks(&[all[1], all[2], all[2]])
        .await
        .unwrap();

    let mut loaded: Vec<ChunkId> = chunks.iter().map(|chunk| chunk.id()).collect();
    loaded.sort();
    let mut expected = vec![all[1], all[2]];
    expected.sort();
    assert_eq!(loaded, expected);
    assert!(
        server.body_bytes() < size,
        "{} of {size}",
        server.body_bytes()
    );
    // The two chunks are nearby, so they share one request.
    assert_eq!(server.requests(), requests_at_open + 1);
}

#[tokio::test]
async fn serves_a_small_file_from_what_it_read_at_open() {
    let server = RangeServer::serve(encode_rrd(3, 10), RangeServerOptions::default()).await;
    let reader = HttpRangeReader::open(DIRECT_FETCH_HTTP_CLIENT.clone(), server.url().clone())
        .await
        .unwrap();
    let footer = re_log_encoding::read_rrd_footer(&reader)
        .await
        .unwrap()
        .unwrap();
    let (_, manifest) = footer.manifests.into_iter().next().unwrap();
    let provider = provider_over(reader, manifest);

    let requests_at_open = server.requests();
    let all = ids(&provider);
    assert_eq!(provider.load_chunks(&all).await.unwrap().len(), all.len());
    assert_eq!(server.requests(), requests_at_open);
}

#[tokio::test]
async fn a_missing_or_refused_object_fails_after_one_request() {
    for (break_object, kind) in [
        (
            (|server: &RangeServer| server.remove()) as fn(&RangeServer),
            DirectFetchErrorKind::NotFound,
        ),
        (
            |server: &RangeServer| server.forbid("recording.rrd"),
            DirectFetchErrorKind::Refused,
        ),
    ] {
        let server = RangeServer::serve(test_rrd(), RangeServerOptions::default()).await;
        let provider = open_provider(server.url()).await.unwrap();

        break_object(&server);
        let before = server.requests();
        let err = provider
            .load_chunks(&ids(&provider)[..1])
            .await
            .unwrap_err();
        assert_eq!(fetch_error_kind(&err), Some(kind), "{err}");
        assert_eq!(server.requests(), before + 1, "{kind:?}");
    }
}

#[tokio::test]
async fn a_replaced_object_is_reported_as_changed() {
    let server = RangeServer::serve(test_rrd(), RangeServerOptions::default()).await;
    let provider = open_provider(server.url()).await.unwrap();

    server.replace(test_rrd());
    let err = provider
        .load_chunks(&ids(&provider)[..1])
        .await
        .unwrap_err();
    assert_eq!(
        fetch_error_kind(&err),
        Some(DirectFetchErrorKind::SourceChanged),
        "{err}"
    );
}

#[tokio::test]
async fn a_server_error_is_retried() {
    let server = RangeServer::serve(test_rrd(), RangeServerOptions::default()).await;
    let provider = open_provider(server.url()).await.unwrap();

    server.fail_next(2, 500);
    let wanted = ids(&provider)[..1].to_vec();
    assert_eq!(provider.load_chunks(&wanted).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_corrupt_chunk_fails_the_load() {
    let rrd = test_rrd();
    let server = RangeServer::serve(rrd.clone(), RangeServerOptions::default()).await;
    let provider = open_provider(server.url()).await.unwrap();

    // Same length, so the manifest still fits; the payloads no longer decode.
    let mut corrupt = rrd;
    let middle = corrupt.len() / 2;
    for byte in &mut corrupt[middle - 1000..middle + 1000] {
        *byte = !*byte;
    }
    let provider_on_corrupt = {
        server.replace(corrupt);
        let reader = open_reader(server.url()).await.unwrap();
        provider_over(reader, provider.raw_manifest().as_ref().clone())
    };

    let err = provider_on_corrupt
        .load_chunks(&ids(&provider))
        .await
        .unwrap_err();
    // A corrupt chunk is a codec failure, not a fetch failure.
    assert_eq!(fetch_error_kind(&err), None, "{err}");
    assert!(err.0.is::<re_log_encoding::CodecError>(), "{err}");
}
