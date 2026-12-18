use std::net::SocketAddr;

use re_byte_size::SizeBytes;

use crate::{Error, Scheme};

/// `scheme://hostname:port`
#[derive(
    Debug, PartialEq, Eq, Clone, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Origin {
    pub scheme: Scheme,
    pub host: url::Host<String>,
    pub port: u16,
}

impl SizeBytes for Origin {
    fn heap_size_bytes(&self) -> u64 {
        let Self {
            scheme: _,
            host,
            port: _,
        } = self;

        match host {
            url::Host::Domain(s) => s.heap_size_bytes(),
            url::Host::Ipv4(_) | url::Host::Ipv6(_) => 0,
        }
    }
}

impl Origin {
    /// `rerun+http://127.0.0.1:{port}`
    pub fn http_local_host(port: u16) -> Self {
        Self::from_scheme_and_socket_addr(
            Scheme::RerunHttp,
            SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port)),
        )
    }

    /// A dummy origin, for tests that need one but don't connect to anything.
    ///
    /// Should only be used in tests and examples.
    pub fn test() -> Self {
        Self {
            scheme: Scheme::RerunHttps,
            host: url::Host::Domain("example.com".to_owned()),
            port: 443,
        }
    }

    pub fn from_scheme_and_socket_addr(scheme: Scheme, socket_addr: SocketAddr) -> Self {
        Self {
            scheme,
            host: match socket_addr.ip() {
                std::net::IpAddr::V4(ipv4_addr) => url::Host::Ipv4(ipv4_addr),
                std::net::IpAddr::V6(ipv6_addr) => url::Host::Ipv6(ipv6_addr),
            },
            port: socket_addr.port(),
        }
    }

    pub fn is_localhost(&self) -> bool {
        is_host_localhost(&self.host)
    }

    /// Converts the [`Origin`] to a URL that starts with either `http` or `https`.
    ///
    /// This is the URL to connect to. An ip of "0.0.0.0" will be shown as "127.0.0.1".
    pub fn as_url(&self) -> String {
        let Self { scheme, host, port } = self;
        let http_scheme = match scheme {
            Scheme::RerunHttp => "http",
            Scheme::RerunHttps => "https",
        };
        let host = format_host(host);
        format!("{http_scheme}://{host}:{port}")
    }

    pub fn format_host(&self) -> String {
        format_host(&self.host)
    }

    /// Converts the [`Origin`] to a `http` URL.
    ///
    /// In most cases you want to use [`Origin::as_url()`] instead.
    pub fn coerce_http_url(&self) -> String {
        let Self {
            scheme: _,
            host,
            port,
        } = self;
        let host = format_host(host);
        format!("http://{host}:{port}")
    }

    /// Parse a Rerun DB server URL as a user would type it: like [`std::str::FromStr`], but also
    /// accepting plain `http(s)://` for `rerun+http(s)://`, a scheme in any case, and
    /// surrounding whitespace.
    pub fn from_user_input(input: &str) -> Result<Self, Error> {
        let input = input.trim();
        let input = match input.split_once("://") {
            Some((scheme, rest)) => format!("{}://{rest}", scheme.to_ascii_lowercase()),
            None => input.to_owned(),
        };
        if input.starts_with("http://") || input.starts_with("https://") {
            format!("rerun+{input}").parse()
        } else {
            input.parse()
        }
    }

    /// Parses a URL and returns the [`crate::Origin`] and the canonical URL (i.e. one that
    ///  starts with `http://` or `https://`).
    pub(crate) fn replace_and_parse(
        input: &str,
        default_localhost_port: Option<u16>,
    ) -> Result<(Self, url::Url), Error> {
        let has_scheme = input.contains("://");
        let (scheme, rewritten) = if has_scheme {
            let scheme: Scheme = input.parse()?;
            (scheme, scheme.canonical_url(input))
        } else {
            // No scheme - make a guess:
            if input.contains("localhost") || input.contains("127.0.0.1") {
                // Assume `rerun+http://`, because that is the default for localhost
                (Scheme::RerunHttp, format!("http://{input}"))
            } else if input.contains("rerun.io") || input.contains("rerun.com") {
                // Default to `rerun://` (gRPC over TLS)
                (Scheme::RerunHttps, format!("https://{input}"))
            } else {
                return Err(Error::InvalidScheme);
            }
        };

        // We have to first rewrite the endpoint, because `Url` does not allow
        // `.set_scheme()` for non-opaque origins, nor does it return a proper
        // `Origin` in that case.
        let mut http_url = url::Url::parse(&rewritten)?;

        let default_port = if is_origin_localhost(&http_url.origin()) {
            default_localhost_port
        } else if rewritten.starts_with("https://") {
            Some(443)
        } else if rewritten.starts_with("http://") {
            Some(80)
        } else {
            None
        };

        if let Some(default_port) = default_port {
            // Parsing with a non-standard scheme is a hack to work around the `url` crate bug.
            // TODO(servo/rust-url#706): stop doing this when the bug is fixed.
            let has_port = if let Some(rest) = http_url.to_string().strip_prefix("http://") {
                url::Url::parse(&format!("foobarbaz://{rest}"))?
                    .port()
                    .is_some()
            } else if let Some(rest) = http_url.to_string().strip_prefix("https://") {
                url::Url::parse(&format!("foobarbaz://{rest}"))?
                    .port()
                    .is_some()
            } else {
                true // Should not happen.
            };

            if !has_port {
                http_url.set_port(Some(default_port)).ok();
            }
        }

        let url::Origin::Tuple(_, host, port) = http_url.origin() else {
            return Err(Error::UnexpectedOpaqueOrigin(input.to_owned()));
        };

        let origin = Self { scheme, host, port };

        Ok((origin, http_url))
    }
}

impl std::str::FromStr for Origin {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::replace_and_parse(value, None).map(|(origin, _)| origin)
    }
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { scheme, host, port } = self;
        let host = format_host(host);
        write!(f, "{scheme}://{host}:{port}")
    }
}

fn format_host(host: &url::Host<String>) -> String {
    if is_host_unspecified(host) {
        // We usually cannot connect to "0.0.0.0" so we swap it for:
        "127.0.0.1".to_owned()
    } else {
        host.to_string()
    }
}

fn is_host_unspecified(host: &url::Host) -> bool {
    match host {
        url::Host::Domain(_domain) => false,
        url::Host::Ipv4(ip) => ip.is_unspecified(),
        url::Host::Ipv6(ip) => ip.is_unspecified(),
    }
}

fn is_origin_localhost(origin: &url::Origin) -> bool {
    match origin {
        url::Origin::Opaque(_) => false,
        url::Origin::Tuple(_, host, _) => is_host_localhost(host),
    }
}

fn is_host_localhost(host: &url::Host) -> bool {
    match host {
        url::Host::Domain(domain) => domain == "localhost",
        url::Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
        url::Host::Ipv6(ip) => ip.is_loopback() || ip.is_unspecified(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_input_accepts_plain_http_urls() {
        let parsed = |input: &str| Origin::from_user_input(input).map(|origin| origin.to_string());
        assert_eq!(
            parsed(" http://127.0.0.1:51234 ").ok().as_deref(),
            Some("rerun+http://127.0.0.1:51234")
        );
        assert_eq!(
            parsed("https://example.com").ok().as_deref(),
            Some("rerun://example.com:443")
        );
        assert_eq!(
            parsed("rerun+http://127.0.0.1:51234").ok().as_deref(),
            Some("rerun+http://127.0.0.1:51234")
        );
        assert!(parsed("ftp://example.com").is_err());
    }

    #[test]
    fn user_input_scheme_in_any_case() {
        assert_eq!(
            Origin::from_user_input("HTTPS://example.com")
                .ok()
                .map(|origin| origin.to_string())
                .as_deref(),
            Some("rerun://example.com:443")
        );
    }

    #[test]
    fn user_input_without_scheme() {
        assert_eq!(
            Origin::from_user_input("127.0.0.1:51234")
                .ok()
                .map(|origin| origin.to_string())
                .as_deref(),
            Some("rerun+http://127.0.0.1:51234")
        );
    }

    #[test]
    fn test_origin_format() {
        assert_eq!(
            Origin::from_scheme_and_socket_addr(
                Scheme::RerunHttps,
                "192.168.0.2:1234".parse().unwrap()
            )
            .to_string(),
            "rerun://192.168.0.2:1234"
        );
        assert_eq!(
            Origin::from_scheme_and_socket_addr(
                Scheme::RerunHttps,
                "0.0.0.0:1234".parse().unwrap()
            )
            .to_string(),
            "rerun://127.0.0.1:1234"
        );
    }

    #[test]
    fn test_rerun_alias() {
        let https = "rerun+https://some.url.io:443".parse::<Origin>().unwrap();
        let rerun = "rerun://some.url.io:443".parse::<Origin>().unwrap();
        assert_eq!(https, rerun);
    }
}
