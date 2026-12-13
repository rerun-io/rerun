use crate::{BufferedResponse, Error, StatusCode, Url, header};

/// Decodes a `data:` URL into the response a browser `fetch` would give for it.
pub fn decode_data_url(url: &Url) -> Result<BufferedResponse, Error> {
    let data_url = data_url::DataUrl::process(url.as_str())?;
    let (body, _fragment) = data_url.decode_to_vec()?;

    let mut headers = header::HeaderMap::new();
    if let Ok(content_type) = data_url.mime_type().to_string().parse() {
        headers.insert(header::CONTENT_TYPE, content_type);
    }

    Ok(BufferedResponse {
        url: url.clone(),
        status: StatusCode::OK,
        headers,
        bytes: body.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_data_urls() {
        let decode = |url: &str| decode_data_url(&url.parse().unwrap());

        let response = decode("data:application/octet-stream;base64,UlJEMAo=").unwrap();
        assert_eq!(response.content_type(), Some("application/octet-stream"));
        assert_eq!(&response.bytes[..], b"RRD0\n");

        let response = decode("data:,inline%20text").unwrap();
        assert_eq!(response.content_type(), Some("text/plain;charset=US-ASCII"));
        assert_eq!(&response.bytes[..], b"inline text");

        assert!(matches!(
            decode("data:;base64,not*base64"),
            Err(Error::DataUrlBase64(_))
        ));
        assert!(matches!(decode("data:no-comma"), Err(Error::DataUrl(_))));
    }
}
