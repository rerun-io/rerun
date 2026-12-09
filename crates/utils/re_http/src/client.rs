use std::sync::LazyLock;
use std::time::Duration;

use crate::Client;

/// Fail fast on unreachable hosts, instead of waiting for the OS default of about a minute.
#[cfg(not(target_arch = "wasm32"))]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A total timeout for small requests, like API calls.
///
/// Large downloads and uploads should not use it, since they can take longer on a slow connection.
pub const SMALL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

static CLIENT: LazyLock<Client> = LazyLock::new(|| build_client(builder));

/// Builds a client from `builder`, with a fallback for a system without CA certificates.
fn build_client(builder: impl Fn() -> crate::reqwest::ClientBuilder) -> Client {
    builder().build().unwrap_or_else(|err| {
        let reason = re_error::format_ref(&err);
        cfg_select! {
            target_arch = "wasm32" => panic!("Failed to initialize the browser HTTP client: {reason}"),
            _ => {
                let client = builder_without_tls_roots(&builder).build().unwrap_or_else(|fallback_err| {
                    panic!(
                        "Failed to initialize the HTTP client: {reason}. \
                         Initialization without TLS roots also failed: {}",
                        re_error::format_ref(&fallback_err)
                    )
                });
                re_log::warn!(
                    "All HTTPS requests will fail, because TLS could not be set up: {reason}. \
                     On Linux, install the `ca-certificates` package, or set `SSL_CERT_FILE`."
                );
                client
            }
        }
    })
}

fn builder() -> crate::reqwest::ClientBuilder {
    cfg_select! {
        target_arch = "wasm32" => Client::builder(),
        _ => {
            re_tls::install_default_crypto_provider();
            // Some APIs, like GitHub's, reject requests without a `User-Agent`.
            // Browsers set their own.
            Client::builder()
                .user_agent(concat!("rerun/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(CONNECT_TIMEOUT)
        }
    }
}

/// A client that trusts no TLS root: plain HTTP works, and every HTTPS handshake fails.
#[cfg(not(target_arch = "wasm32"))]
fn builder_without_tls_roots(
    builder: impl Fn() -> crate::reqwest::ClientBuilder,
) -> crate::reqwest::ClientBuilder {
    builder().tls_certs_only([])
}

/// Connects directly to the plain HTTP server used in tests.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub fn loopback_client() -> Result<Client, crate::reqwest::Error> {
    builder_without_tls_roots(builder).no_proxy().build()
}

/// The process-wide HTTP client.
///
/// Pass requests built with it to [`crate::fetch()`] or [`crate::fetch_streaming()`].
/// Do not call `send` on them: on native that only works inside a Tokio runtime,
/// and it ties the pooled connection to that runtime.
/// See the [crate docs](crate#concurrency) for how many requests can run at once.
///
/// # Panics
///
/// Panics if the client cannot initialize even with an empty TLS root store on native,
/// or if the browser HTTP client cannot initialize.
pub fn client() -> &'static Client {
    &CLIENT
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// Without TLS roots, the client must still build and still serve plain HTTP.
    #[test]
    fn client_without_tls_roots_fetches_over_plain_http() -> Result<(), crate::Error> {
        let url = crate::test_server::serve_once(tiny_http::Response::from_string("hello"));
        let client = loopback_client()?;
        let response = futures::executor::block_on(crate::fetch(client.get(url)))?;
        assert_eq!(response.text(), Some("hello"));
        Ok(())
    }

    /// A client that cannot build with the system CA certificates must fall back, not panic.
    #[test]
    fn a_client_that_does_not_build_falls_back() {
        // reqwest only allows this together with `tls_certs_only`, which the fallback adds.
        let builder = || builder().tls_danger_accept_invalid_hostnames(true);
        assert!(builder().build().is_err());
        build_client(builder);
    }
}
