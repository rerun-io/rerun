use re_uri::{Origin, Scheme};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};

/// A failed gRPC connection to a viewer or a standalone relay.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ConnectionError(re_error::StructuredError);

impl ConnectionError {
    fn viewer(origin: &Origin, transport: &tonic::transport::Error) -> Self {
        let refused = connection_refused(transport).is_some();
        Self::new(origin, transport, viewer_summary(origin, refused))
    }

    pub fn relay(origin: &Origin, transport: &tonic::transport::Error) -> Self {
        Self::new(
            origin,
            transport,
            "Failed to connect to the Rerun Relay.".to_owned(),
        )
    }

    fn new(origin: &Origin, transport: &tonic::transport::Error, summary: String) -> Self {
        let cause = connection_refused(transport)
            .map_or_else(|| re_error::format_ref(transport), ToString::to_string);
        Self(
            re_error::StructuredError::from_summary(summary)
                .with_detail(cause)
                .with_detail(format!("Endpoint: {origin}")),
        )
    }
}

fn connection_refused(transport: &tonic::transport::Error) -> Option<&std::io::Error> {
    re_error::downcast_source::<std::io::Error>(transport)
        .filter(|err| err.kind() == std::io::ErrorKind::ConnectionRefused)
}

fn viewer_summary(origin: &Origin, refused: bool) -> String {
    let local_http = match origin.scheme {
        Scheme::RerunHttp => origin.is_localhost(),
        Scheme::RerunHttps => false,
    };
    if refused && local_http {
        format!(
            "Failed to connect to the Rerun Viewer. Start a local viewer with `rerun --port {}` or check the port.",
            origin.port
        )
    } else {
        "Failed to connect to the Rerun Viewer. Check the viewer URL and verify that the viewer is reachable.".to_owned()
    }
}

/// Open a channel shared by the viewer's relay and control services.
pub async fn viewer_channel(origin: &Origin) -> Result<Channel, ConnectionError> {
    let tls = ClientTlsConfig::new()
        .with_enabled_roots()
        .assume_http2(true);

    connect(origin, Some(tls))
        .await
        .map_err(|err| ConnectionError::viewer(origin, &err))
}

/// Open a channel to read log messages from a Rerun Relay.
pub async fn relay_channel(origin: &Origin) -> Result<Channel, ConnectionError> {
    connect(origin, None)
        .await
        .map_err(|err| ConnectionError::relay(origin, &err))
}

async fn connect(
    origin: &Origin,
    tls: Option<ClientTlsConfig>,
) -> Result<Channel, tonic::transport::Error> {
    re_tls::install_default_crypto_provider();

    let mut endpoint = Endpoint::new(origin.as_url())?;
    if let Some(tls) = tls {
        endpoint = endpoint.tls_config(tls)?;
    }
    endpoint = endpoint.http2_adaptive_window(true);

    if false {
        // Larger initial HTTP/2 windows had no noticeable effect in benchmarks.
        endpoint = endpoint.initial_stream_window_size(Some(4 * 1024 * 1024));
        endpoint = endpoint.initial_connection_window_size(Some(16 * 1024 * 1024));
    }

    endpoint.connect().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refused_local_http_connection_suggests_starting_a_viewer() {
        let local = Origin::http_local_host(12345);
        assert_eq!(
            viewer_summary(&local, true),
            "Failed to connect to the Rerun Viewer. Start a local viewer with `rerun --port 12345` or check the port."
        );

        let remote = "rerun+http://example.com:12345".parse().unwrap();
        let tls = "rerun://127.0.0.1:12345".parse().unwrap();
        for (origin, refused) in [(&remote, true), (&tls, true), (&local, false)] {
            assert_eq!(
                viewer_summary(origin, refused),
                "Failed to connect to the Rerun Viewer. Check the viewer URL and verify that the viewer is reachable."
            );
        }
    }

    #[tokio::test]
    async fn relay_failure_reports_the_cause_without_viewer_advice() {
        let origin = Origin::http_local_host(0);
        let err = relay_channel(&origin).await.unwrap_err();
        let err = crate::StreamError::from(err);
        let message = re_error::StructuredError::parse(re_error::format_ref(&err));
        assert_eq!(message.summary, "Failed to connect to the Rerun Relay.");
        assert_eq!(message.details.len(), 2);
        assert_ne!(message.details[0], "transport error");
        assert_eq!(message.details[1], format!("Endpoint: {origin}"));
    }
}
