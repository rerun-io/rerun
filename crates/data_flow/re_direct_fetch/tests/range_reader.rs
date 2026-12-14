//! Reading an object at a URL with range requests, against a local HTTP server.

#![expect(clippy::unwrap_used)]

use re_async::AsyncReadAt as _;
use re_direct_fetch::testing::{RangeServer, RangeServerOptions};
use re_direct_fetch::{
    DIRECT_FETCH_HTTP_CLIENT, DirectFetchError, DirectFetchErrorKind, HttpRangeReader,
    SharedReaders,
};
use re_span::Span;

/// How much of the tail the tests cache.
const TAIL_BYTES: u64 = 4 * 1024;

/// An object whose every byte tells its offset apart from its neighbors'.
fn object(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

async fn open_reader(url: &url::Url) -> Result<HttpRangeReader, DirectFetchError> {
    HttpRangeReader::open_with_tail(DIRECT_FETCH_HTTP_CLIENT.clone(), url.clone(), TAIL_BYTES).await
}

fn read_error(err: &std::io::Error) -> &DirectFetchError {
    err.get_ref()
        .and_then(|err| err.downcast_ref::<DirectFetchError>())
        .unwrap()
}

#[tokio::test]
async fn reads_spans_and_serves_the_head_and_tail_from_its_cache() {
    let object = object(64 * 1024);
    let server = RangeServer::serve(object.clone(), RangeServerOptions::default()).await;
    let reader = open_reader(server.url()).await.unwrap();
    assert_eq!(reader.size(), object.len() as u64);

    let requests_at_open = server.requests();
    let size = object.len() as u64;
    for span in [
        Span::from_start_len(0, 10),
        Span::from_start_len(size - TAIL_BYTES, TAIL_BYTES),
    ] {
        let bytes = reader.read_exact_at(span).await.unwrap();
        assert_eq!(bytes, object[span.start as usize..span.end() as usize]);
    }
    assert_eq!(server.requests(), requests_at_open);

    let span = Span::from_start_len(1000, 500);
    let bytes = reader.read_exact_at(span).await.unwrap();
    assert_eq!(bytes, object[1000..1500]);
    assert_eq!(server.requests(), requests_at_open + 1);
}

/// `HEAD` is how the object's size is learned when `Content-Range` is hidden.
#[tokio::test]
async fn learns_the_size_with_head_when_content_range_is_hidden() {
    let object = object(64 * 1024);
    let server = RangeServer::serve(
        object.clone(),
        RangeServerOptions {
            hide_content_range: true,
            ..Default::default()
        },
    )
    .await;

    server.fail_next_head(2, 500);
    let reader = open_reader(server.url()).await.unwrap();
    assert_eq!(reader.size(), object.len() as u64);

    // A range read of the head, three `HEAD`s, and a range read of the tail.
    assert_eq!(server.requests(), 5);
}

#[tokio::test]
async fn server_errors_and_throttling_are_retried() {
    let server = RangeServer::serve(object(64 * 1024), RangeServerOptions::default()).await;
    let reader = open_reader(server.url()).await.unwrap();

    for status in [500, 503] {
        server.fail_next(2, status);
        let span = Span::from_start_len(1000, 10);
        assert!(reader.read_exact_at(span).await.is_ok(), "{status}");
    }
}

#[tokio::test]
async fn refuses_a_server_that_ignores_ranges() {
    let server = RangeServer::serve(
        object(64 * 1024),
        RangeServerOptions {
            ignore_ranges: true,
            ..Default::default()
        },
    )
    .await;

    let err = open_reader(server.url()).await.unwrap_err();
    assert_eq!(err.kind(), DirectFetchErrorKind::Permanent, "{err}");
    assert_eq!(server.requests(), 1);
}

/// A chunked body declares no length, so only reading it shows it is too long.
#[tokio::test]
async fn refuses_a_range_answered_with_more_bytes() {
    for hide_content_range in [false, true] {
        for chunked in [false, true] {
            let server = RangeServer::serve(
                object(64 * 1024),
                RangeServerOptions {
                    overlong_ranges: true,
                    hide_content_range,
                    chunked,
                    ..Default::default()
                },
            )
            .await;

            let err = open_reader(server.url()).await.unwrap_err();
            assert_eq!(err.kind(), DirectFetchErrorKind::Permanent, "{err}");
            assert_eq!(server.requests(), 1);
        }
    }
}

/// Servers shorten a range past the end of the object, and without `Content-Range` the
/// shortened body is the only sign of it.
#[tokio::test]
async fn an_object_too_small_for_a_header_fails_after_one_request() {
    for len in [0, 10] {
        for hide_content_range in [false, true] {
            let server = RangeServer::serve(
                object(len),
                RangeServerOptions {
                    hide_content_range,
                    ..Default::default()
                },
            )
            .await;

            let err = open_reader(server.url()).await.unwrap_err();
            assert!(!err.is_retryable(), "{len} bytes: {err}");
            assert_eq!(server.requests(), 1, "{len} bytes");
        }
    }
}

/// Without `If-Match`, as on the web, the response's version tells the replacement apart.
#[tokio::test]
async fn a_read_after_the_object_was_replaced_is_reported_as_changed() {
    for ignore_if_match in [false, true] {
        let server = RangeServer::serve(
            object(64 * 1024),
            RangeServerOptions {
                ignore_if_match,
                ..Default::default()
            },
        )
        .await;
        let reader = open_reader(server.url()).await.unwrap();

        server.replace(object(32 * 1024));
        let err = reader
            .read_exact_at(Span::from_start_len(1000, 10))
            .await
            .unwrap_err();
        let err = read_error(&err);
        assert_eq!(err.kind(), DirectFetchErrorKind::SourceChanged, "{err}");
    }
}

#[tokio::test]
async fn opening_the_same_url_again_soon_reuses_the_reader() {
    let server = RangeServer::serve(object(64 * 1024), RangeServerOptions::default()).await;
    let shared = SharedReaders::default();

    shared
        .open(DIRECT_FETCH_HTTP_CLIENT.clone(), server.url().clone())
        .await
        .unwrap();
    let requests_at_first_open = server.requests();
    shared
        .open(DIRECT_FETCH_HTTP_CLIENT.clone(), server.url().clone())
        .await
        .unwrap();
    assert_eq!(server.requests(), requests_at_first_open);
}
