use crate::{StatusCode, Url, header};

/// A response whose body has been fully downloaded.
#[derive(Clone, Debug)]
pub struct BufferedResponse {
    /// The final URL, after redirects.
    pub url: Url,

    /// The HTTP status code.
    pub status: StatusCode,

    /// The response headers.
    pub headers: header::HeaderMap,

    /// The response body.
    pub bytes: bytes::Bytes,
}

impl BufferedResponse {
    /// Whether the status code is in the `2xx` range.
    pub fn is_success(&self) -> bool {
        self.status.is_success()
    }

    /// The value of the header `name`, if it exists and is valid UTF-8.
    pub fn header(&self, name: impl header::AsHeaderName) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The `Content-Type` header, if any.
    pub fn content_type(&self) -> Option<&str> {
        self.header(header::CONTENT_TYPE)
    }

    /// The body as UTF-8, if it is valid UTF-8.
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok()
    }
}
