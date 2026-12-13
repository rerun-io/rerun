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

/// How long a download may get no body data before it fails with [`crate::Error::Stalled`].
///
/// A healthy server rarely pauses this long, and a dead connection should fail
/// before the user gives up on it.
/// Only the wait for body data counts: not sending the request, not the wait for the
/// response headers, and not the wait for a slow consumer of the body.
/// The stall is detected within twice this time.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(30);

static CLIENT: LazyLock<Client> = LazyLock::new(|| build_client(builder));

fn builder() -> crate::reqwest::ClientBuilder {
    cfg_select! {
        target_arch = "wasm32" => Client::builder(),
        _ => {
            // Some APIs, like GitHub's, reject requests without a `User-Agent`.
            // Browsers set their own.
            Client::builder()
                .user_agent(concat!("rerun/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(CONNECT_TIMEOUT)
        }
    }
}

/// Builds a client from `builder`, with a fallback for a system without CA certificates.
///
/// Use this for a client with a connection pool of its own, e.g. one with other timeouts.
/// `builder` must give a client that builds on a system with CA certificates.
/// If it does not build, e.g. on a Linux system without CA certificates,
/// this calls `builder` again for a client that trusts the bundled Mozilla CA certificates.
///
/// Installs the TLS crypto provider of `re_tls` first, which `reqwest` needs to build a client.
///
/// # Panics
///
/// Panics if the client cannot build even with the bundled CA certificates on native,
/// or if the browser HTTP client cannot build.
pub fn build_client(builder: impl Fn() -> crate::reqwest::ClientBuilder) -> Client {
    #[cfg(not(target_arch = "wasm32"))]
    re_tls::install_default_crypto_provider();

    builder().build().unwrap_or_else(|err| {
        let reason = re_error::format_ref(&err);
        cfg_select! {
            target_arch = "wasm32" => panic!("Failed to initialize the browser HTTP client: {reason}"),
            _ => {
                let client = builder_with_bundled_tls_roots(&builder)
                    .and_then(|builder| builder.build())
                    .unwrap_or_else(|fallback_err| {
                        panic!(
                            "Failed to initialize the HTTP client: {reason}. \
                             Initialization with the bundled CA certificates also failed: {}",
                            re_error::format_ref(&fallback_err)
                        )
                    });
                re_log::debug!("Using the bundled CA certificates instead of the system ones: {reason}");
                client
            }
        }
    })
}

/// A client with a connection pool of its own, for tests that talk to a local server.
///
/// It ignores the proxy settings, which would otherwise also apply to `127.0.0.1`.
#[cfg(not(target_arch = "wasm32"))]
pub fn test_client() -> Client {
    build_client(|| Client::builder().no_proxy())
}

/// A client builder that trusts only the Mozilla CA certificates bundled with Rerun.
#[cfg(not(target_arch = "wasm32"))]
fn builder_with_bundled_tls_roots(
    builder: impl Fn() -> crate::reqwest::ClientBuilder,
) -> Result<crate::reqwest::ClientBuilder, crate::reqwest::Error> {
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|cert| crate::reqwest::Certificate::from_der(cert.as_ref()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(builder().tls_certs_only(roots))
}

/// Connects directly to the plain HTTP server used in tests.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub fn loopback_client() -> Result<Client, crate::reqwest::Error> {
    re_tls::install_default_crypto_provider();
    builder_with_bundled_tls_roots(builder)?.no_proxy().build()
}

/// The process-wide HTTP client.
///
/// Pass requests built with it to [`crate::fetch()`] or [`crate::fetch_streaming()`].
/// Do not call `send` on them: on native that only works inside a Tokio runtime,
/// and it ties the pooled connection to that runtime.
/// For the same reason, do not give this client to other crates that send with it.
/// See the [crate docs](crate#concurrency) for how many requests can run at once.
///
/// # Panics
///
/// Panics if the client cannot initialize even with the bundled CA certificates on native,
/// or if the browser HTTP client cannot initialize.
pub fn client() -> &'static Client {
    &CLIENT
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// The fallback for a system without CA certificates must build, and serve plain HTTP.
    #[test]
    fn client_with_bundled_tls_roots_fetches_over_plain_http() -> Result<(), crate::Error> {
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
        re_tls::install_default_crypto_provider();
        assert!(builder().build().is_err());
        build_client(builder);
    }
}
