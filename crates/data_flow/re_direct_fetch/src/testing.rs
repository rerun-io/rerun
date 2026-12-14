//! An HTTP server for tests that read an object through range requests.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use re_mutex::Mutex;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// How a [`RangeServer`] answers range requests.
#[derive(Clone, Copy, Default)]
pub struct RangeServerOptions {
    /// Answer `Range` with `200 OK` and the whole object's length, like a server without range
    /// support.
    ///
    /// The response claims the whole object's length but sends no body.
    pub ignore_ranges: bool,

    /// Leave `Content-Range` out of `206` responses, like a host that does not expose it to the
    /// browser.
    pub hide_content_range: bool,

    /// Answer each range with one more byte than it asked for, when the object has one.
    pub overlong_ranges: bool,

    /// Ignore `If-Match`, like the web, where requests carry none.
    pub ignore_if_match: bool,

    /// Send `206` bodies chunked, with no `Content-Length`.
    pub chunked: bool,
}

/// Serves one object at one URL, for as long as it lives, answering `GET` and `HEAD`.
///
/// Every response carries an `ETag` derived from the object's bytes, and a request whose
/// `If-Match` does not match it gets `412 Precondition Failed`.
pub struct RangeServer {
    url: url::Url,
    state: Arc<State>,
}

struct State {
    options: RangeServerOptions,

    /// `None` once the object was removed.
    object: Mutex<Option<Object>>,

    requests: AtomicU64,
    body_bytes: AtomicU64,

    failures: Mutex<Failures>,

    /// Requests whose target contains this lowercase text are refused with `403`.
    forbidden: Mutex<Option<String>>,
}

/// The next requests to fail.
#[derive(Default)]
struct Failures {
    count: u64,
    status: u16,

    /// Fail only `HEAD` requests.
    head_only: bool,
}

#[derive(Clone)]
struct Object {
    body: Arc<Vec<u8>>,
    etag: String,
}

impl Object {
    fn new(body: Vec<u8>) -> Self {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in &body {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Self {
            body: Arc::new(body),
            etag: format!("\"{hash:016x}\""), // NOLINT: an ETag value is quoted
        }
    }
}

impl RangeServer {
    /// Start serving `body` on a local port.
    pub async fn serve(body: Vec<u8>, options: RangeServerOptions) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("test server should bind");
        let url = url::Url::parse(&format!(
            "http://{}/recording.rrd",
            listener
                .local_addr()
                .expect("bound server should have an address")
        ))
        .expect("test server URL should parse");

        let state = Arc::new(State {
            options,
            object: Mutex::new(Some(Object::new(body))),
            requests: AtomicU64::new(0),
            body_bytes: AtomicU64::new(0),
            failures: Mutex::new(Failures::default()),
            forbidden: Mutex::new(None),
        });

        let weak = Arc::downgrade(&state);
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let Some(state) = weak.upgrade() else {
                    return;
                };
                tokio::spawn(answer(socket, state));
            }
        });

        Self { url, state }
    }

    /// The object's URL.
    pub fn url(&self) -> &url::Url {
        &self.url
    }

    /// How many requests the server received.
    pub fn requests(&self) -> u64 {
        self.state.requests.load(Ordering::SeqCst)
    }

    /// How many body bytes the server sent.
    pub fn body_bytes(&self) -> u64 {
        self.state.body_bytes.load(Ordering::SeqCst)
    }

    /// Serve `body` from now on, with a new `ETag`.
    pub fn replace(&self, body: Vec<u8>) {
        *self.state.object.lock() = Some(Object::new(body));
    }

    /// Answer `404 Not Found` from now on.
    pub fn remove(&self) {
        *self.state.object.lock() = None;
    }

    /// Answer the next `n` requests with `status`.
    pub fn fail_next(&self, n: u64, status: u16) {
        *self.state.failures.lock() = Failures {
            count: n,
            status,
            head_only: false,
        };
    }

    /// Answer the next `n` `HEAD` requests with `status`.
    pub fn fail_next_head(&self, n: u64, status: u16) {
        *self.state.failures.lock() = Failures {
            count: n,
            status,
            head_only: true,
        };
    }

    /// Answer `403 Forbidden` to requests whose target contains `text`, like an expired presigned
    /// URL.
    ///
    /// The match ignores case.
    pub fn forbid(&self, text: &str) {
        *self.state.forbidden.lock() = Some(text.to_lowercase());
    }
}

async fn answer(mut socket: tokio::net::TcpStream, state: Arc<State>) {
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match socket.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buf[..n]),
        }
    }
    state.requests.fetch_add(1, Ordering::SeqCst);

    let request = String::from_utf8_lossy(&request).to_lowercase();
    let target = request.lines().next().unwrap_or_default().to_owned();
    let header = |name: &str| {
        request
            .lines()
            .find_map(|line| line.trim().strip_prefix(name))
            .map(str::trim)
    };

    let status_only = |status: u16| {
        format!("HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .into_bytes()
    };

    let failure = {
        let mut failures = state.failures.lock();
        let applies = !failures.head_only || target.starts_with("head ");
        (failures.count > 0 && applies).then(|| {
            failures.count -= 1;
            failures.status
        })
    };
    let forbidden = state
        .forbidden
        .lock()
        .as_ref()
        .is_some_and(|text| target.contains(text.as_str()));
    let object = state.object.lock().clone();

    let response = if let Some(status) = failure {
        status_only(status)
    } else if forbidden {
        status_only(403)
    } else if let Some(object) = object {
        if !state.options.ignore_if_match
            && header("if-match:").is_some_and(|if_match| if_match != object.etag)
        {
            status_only(412)
        } else {
            object_response(&state, &object, &target, header("range: bytes="))
        }
    } else {
        status_only(404)
    };

    socket.write_all(&response).await.ok();
    socket.shutdown().await.ok();
}

fn object_response(state: &State, object: &Object, target: &str, range: Option<&str>) -> Vec<u8> {
    let is_head = target.starts_with("head ");
    let body = &object.body;
    let size = body.len() as u64;
    let etag = &object.etag;

    if state.options.ignore_ranges && range.is_some() && !is_head {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
        );
        return head.into_bytes();
    }

    let range = range.filter(|_| !state.options.ignore_ranges);
    if range.is_some_and(|range| parse_range(range, size).is_none()) {
        return format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
    }
    let range = range.and_then(|range| parse_range(range, size));

    let range = range.map(|(first, last)| {
        if state.options.overlong_ranges {
            (first, (last + 1).min(size - 1))
        } else {
            (first, last)
        }
    });
    let (head, payload): (String, &[u8]) = if let Some((first, last)) = range {
        let content_range = if state.options.hide_content_range {
            String::new()
        } else {
            format!("Content-Range: bytes {first}-{last}/{size}\r\n")
        };
        let payload = &body[first as usize..=last as usize];
        if state.options.chunked && !is_head {
            let mut response = format!(
                "HTTP/1.1 206 Partial Content\r\n{content_range}Transfer-Encoding: chunked\r\n\
                 ETag: {etag}\r\nConnection: close\r\n\r\n{:x}\r\n",
                payload.len()
            )
            .into_bytes();
            response.extend_from_slice(payload);
            response.extend_from_slice(b"\r\n0\r\n\r\n");
            state
                .body_bytes
                .fetch_add(payload.len() as u64, Ordering::SeqCst);
            return response;
        }
        (
            format!(
                "HTTP/1.1 206 Partial Content\r\n{content_range}Content-Length: {}\r\n\
                 ETag: {etag}\r\nConnection: close\r\n\r\n",
                payload.len()
            ),
            payload,
        )
    } else {
        (
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
            ),
            &body[..],
        )
    };

    let mut response = head.into_bytes();
    if !is_head {
        response.extend_from_slice(payload);
        state
            .body_bytes
            .fetch_add(payload.len() as u64, Ordering::SeqCst);
    }
    response
}

/// Parse the `first-last` form of a single byte range, clamped to `size`.
fn parse_range(range: &str, size: u64) -> Option<(u64, u64)> {
    let (first, last) = range.trim().split_once('-')?;
    let first: u64 = first.parse().ok()?;
    let last: u64 = last.parse::<u64>().ok()?.min(size.checked_sub(1)?);
    (first <= last).then_some((first, last))
}
