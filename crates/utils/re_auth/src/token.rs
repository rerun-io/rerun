use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use jsonwebtoken::decode_header;

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("token does not seem to be a valid JWT token: {0}")]
    MalformedToken(#[source] jsonwebtoken::errors::Error),
}

/// Default `allowed_hosts` pattern for tokens that have no `allowed_hosts` claim.
pub const DEFAULT_ALLOWED_HOSTS: &str = ".cloud.rerun.io";

/// Environment variable to bypass the host check entirely.
pub const INSECURE_SKIP_HOST_CHECK_ENV: &str = "RERUN_INSECURE_SKIP_HOST_CHECK";

#[derive(Debug, thiserror::Error)]
#[error("token is not allowed for host '{host}'. Use a token issued for this host.")]
pub struct HostMismatchError {
    /// The host that the token must not be sent to.
    pub host: url::Host,
}

/// Which hosts a token may be sent to.
///
/// Uses RFC 6265 (cookie) domain matching semantics:
/// - A leading `.` means "this domain and all subdomains":
///   `.cloud.rerun.io` matches `api.acme.cloud.rerun.io` and
///   `acme.cloud.rerun.io`, but not `cloud.rerun.io` itself
///   or `mycloud.rerun.io`.
/// - Without a leading `.`, an exact match is required.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct HostPattern(String);

impl HostPattern {
    /// Wraps a pattern as it is written in the `allowed_hosts` claim of a token.
    ///
    /// Any text is accepted: a pattern that is not a valid host matches no valid host.
    pub fn new(pattern: impl Into<String>) -> Self {
        Self(pattern.into())
    }

    /// The pattern as it is written in the `allowed_hosts` claim of a token.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `host` matches this pattern.
    ///
    /// Both sides are normalized via [`url::Host::parse`] (IDNA / lowercase / punycode)
    /// before comparison, so `API.Acme.Cloud.Rerun.IO` matches `.cloud.rerun.io`.
    ///
    /// A `host` that is not a valid host matches nothing.
    pub fn matches(&self, host: &url::Host) -> bool {
        let pattern = self.0.as_str();

        // A hand-built `url::Host::Domain` can hold anything, so parse it again.
        let Ok(host) = url::Host::parse(&host.to_string()) else {
            return false;
        };
        let host_normalized = host.to_string();

        if let Some(suffix) = pattern.strip_prefix('.') {
            let suffix_normalized = url::Host::parse(suffix)
                .map(|h| h.to_string())
                .unwrap_or_else(|_| suffix.to_owned());

            // Work at the DNS label level to avoid partial-label matches.
            let suffix_labels: Vec<&str> = suffix_normalized.split('.').collect();
            let host_labels: Vec<&str> = host_normalized.split('.').collect();
            // The host must have strictly more labels than the suffix
            // (i.e. at least one subdomain label).
            host_labels.len() > suffix_labels.len() && host_labels.ends_with(&suffix_labels)
        } else {
            let pattern_normalized = url::Host::parse(pattern)
                .map(|h| h.to_string())
                .unwrap_or_else(|_| pattern.to_owned());
            host_normalized == pattern_normalized
        }
    }
}

/// A JWT that is used to authenticate the client.
///
/// `Debug` does not show the token: use [`Jwt::as_str`] or `Display` for the text.
///
/// Serialized as the token text.
#[derive(Clone, PartialEq, Eq, Hash, re_byte_size::SizeBytes, serde::Serialize)]
#[serde(transparent)]
#[repr(transparent)]
pub struct Jwt(pub(crate) String);

/// Error from decoding a JWT payload.
#[derive(Debug, thiserror::Error)]
pub enum JwtDecodeError {
    #[error("missing `.` separator between header and payload")]
    MissingHeaderPayloadSeparator,

    #[error("missing `.` separator between payload and signature")]
    MissingPayloadSignatureSeparator,

    #[error("failed to decode base64 payload: {0}")]
    Base64(#[from] base64::DecodeError),

    /// JWT claims must form a JSON object.
    #[error("expected a JSON object for JWT claims")]
    ExpectedClaimsObject,

    #[error("failed to deserialize payload: {0}")]
    Serde(#[from] serde_json::Error),
}

impl Jwt {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Decode the JWT payload into any deserializable type without verifying
    /// the signature.
    pub fn decode_claims<T: serde::de::DeserializeOwned>(&self) -> Result<T, JwtDecodeError> {
        let (_header, rest) = self
            .0
            .split_once('.')
            .ok_or(JwtDecodeError::MissingHeaderPayloadSeparator)?;
        let (payload, _signature) = rest
            .split_once('.')
            .ok_or(JwtDecodeError::MissingPayloadSignatureSeparator)?;
        let payload = BASE64_URL_SAFE_NO_PAD.decode(payload)?;
        if !payload.trim_ascii_start().starts_with(b"{") {
            return Err(JwtDecodeError::ExpectedClaimsObject);
        }
        Ok(serde_json::from_slice(&payload)?)
    }

    /// Returns the token string only if its `allowed_hosts` claim permits `host`.
    ///
    /// Use this whenever sending a token to a remote server to prevent
    /// accidentally leaking tokens to unintended recipients.
    pub fn for_host(&self, host: &url::Host) -> Result<&str, HostMismatchError> {
        if token_allowed_for_host(self, host) {
            Ok(&self.0)
        } else {
            Err(HostMismatchError { host: host.clone() })
        }
    }
}

impl TryFrom<String> for Jwt {
    type Error = TokenError;

    fn try_from(token: String) -> Result<Self, Self::Error> {
        // We first check if the general structure of the token is correct.
        let token = token.trim();
        let _ = decode_header(token).map_err(Self::Error::MalformedToken)?;
        Ok(Self(token.to_owned()))
    }
}

impl<'de> serde::Deserialize<'de> for Jwt {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let token: String = serde::Deserialize::deserialize(deserializer)?;
        Self::try_from(token).map_err(serde::de::Error::custom)
    }
}

impl std::fmt::Debug for Jwt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Jwt").field(&"…").finish()
    }
}

impl std::fmt::Display for Jwt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

// --- Host checking ---

/// Extract the `allowed_hosts` claim from a JWT without verifying its signature.
///
/// Handles both single-string and array-of-strings representations.
fn extract_allowed_hosts_from_jwt(jwt: &Jwt) -> Result<Vec<HostPattern>, JwtDecodeError> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        One(HostPattern),
        Many(Vec<HostPattern>),
    }

    #[derive(serde::Deserialize)]
    struct AllowedHostsOnly {
        #[serde(default = "default_hosts")]
        allowed_hosts: StringOrVec,
    }

    fn default_hosts() -> StringOrVec {
        StringOrVec::One(HostPattern::new(DEFAULT_ALLOWED_HOSTS))
    }

    Ok(
        match jwt.decode_claims::<AllowedHostsOnly>()?.allowed_hosts {
            StringOrVec::One(pattern) => vec![pattern],
            StringOrVec::Many(patterns) => patterns,
        },
    )
}

/// Check if a token's `allowed_hosts` claim permits the given host.
///
/// Works for both Rerun DB tokens (RS256, from `WorkOS`) and Redap
/// machine tokens (HS256, from `generate-token`).
///
/// Returns `true` if:
/// - The `RERUN_INSECURE_SKIP_HOST_CHECK` env var is set to `"1"`
/// - Any of the token's `allowed_hosts` values matches the host
///   (or [`DEFAULT_ALLOWED_HOSTS`] if no `allowed_hosts` claim is present)
///
/// Returns `false` if the host restrictions cannot be read or no pattern matches.
pub fn token_allowed_for_host(jwt: &Jwt, host: &url::Host) -> bool {
    if std::env::var(INSECURE_SKIP_HOST_CHECK_ENV).ok().as_deref() == Some("1") {
        re_log::debug!("{INSECURE_SKIP_HOST_CHECK_ENV} is set, skipping host check");
        return true;
    }

    claims_allow_host(jwt, host)
}

fn claims_allow_host(jwt: &Jwt, host: &url::Host) -> bool {
    let allowed_hosts = match extract_allowed_hosts_from_jwt(jwt) {
        Ok(hosts) => hosts,
        Err(err) => {
            re_log::debug!("failed to parse token for host check: {err}");
            return false;
        }
    };

    allowed_hosts.iter().any(|pattern| pattern.matches(host))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_matches_pattern(pattern: &str, host: &str) -> bool {
        let host = url::Host::parse(host).expect("valid host");
        HostPattern::new(pattern).matches(&host)
    }

    #[test]
    fn only_a_missing_host_claim_uses_the_default_hosts() {
        let host = domain("api.example.cloud.rerun.io");
        for (claims, allowed) in [
            (r#"{}"#, true),
            (r#"{"allowed_hosts": "api.example.cloud.rerun.io"}"#, true),
            (r#"{"allowed_hosts": ["other.example"]}"#, false),
            (r#"{"allowed_hosts": []}"#, false),
            (r#"{"allowed_hosts": null}"#, false),
            (r#"{"allowed_hosts": 123}"#, false),
            (r#"[]"#, false),
        ] {
            let payload = BASE64_URL_SAFE_NO_PAD.encode(claims);
            let jwt = Jwt(format!("e30.{payload}.sig"));
            assert_eq!(claims_allow_host(&jwt, &host), allowed, "{claims}");
        }
    }

    #[test]
    fn test_host_pattern_domain_match() {
        // Typical customer deployments
        assert!(host_matches_pattern(
            ".cloud.rerun.io",
            "api.acme.cloud.rerun.io"
        ));
        assert!(host_matches_pattern(
            ".cloud.rerun.io",
            "api.bigcorp.cloud.rerun.io"
        ));
        // Dev environments
        assert!(host_matches_pattern(
            ".dev.rerun.io",
            "api.jleibs.dev.rerun.io"
        ));
    }

    #[test]
    fn test_host_pattern_domain_no_match() {
        // The domain itself should not match (need at least one subdomain)
        assert!(!host_matches_pattern(".cloud.rerun.io", "cloud.rerun.io"));
        // Partial label overlap must not match
        assert!(!host_matches_pattern(".cloud.rerun.io", "mycloud.rerun.io"));
        // Completely different host
        assert!(!host_matches_pattern(".cloud.rerun.io", "evil.com"));
        assert!(!host_matches_pattern(".cloud.rerun.io", "localhost"));
    }

    #[test]
    fn test_host_pattern_exact_match() {
        assert!(host_matches_pattern(
            "api.acme.cloud.rerun.io",
            "api.acme.cloud.rerun.io"
        ));
        assert!(!host_matches_pattern(
            "api.acme.cloud.rerun.io",
            "api.bigcorp.cloud.rerun.io"
        ));
    }

    #[test]
    fn test_host_pattern_case_insensitive() {
        assert!(host_matches_pattern(
            ".cloud.rerun.io",
            "API.Acme.Cloud.Rerun.IO"
        ));
        assert!(host_matches_pattern(
            ".CLOUD.RERUN.IO",
            "api.acme.cloud.rerun.io"
        ));
        assert!(host_matches_pattern(
            "API.ACME.CLOUD.RERUN.IO",
            "api.acme.cloud.rerun.io"
        ));
    }

    #[test]
    fn test_host_pattern_hand_built_host() {
        let pattern = HostPattern::new(".cloud.rerun.io");
        assert!(pattern.matches(&url::Host::Domain("API.Cloud.Rerun.io".to_owned())));
        assert!(!pattern.matches(&url::Host::Domain("evil.com/x.cloud.rerun.io".to_owned())));
        assert!(!pattern.matches(&url::Host::Domain(String::new())));
    }

    #[test]
    fn test_host_pattern_trailing_dot() {
        assert!(!host_matches_pattern(
            ".cloud.rerun.io",
            "api.acme.cloud.rerun.io."
        ));
        assert!(!host_matches_pattern(
            "api.acme.cloud.rerun.io",
            "api.acme.cloud.rerun.io."
        ));
    }

    #[test]
    fn test_host_pattern_ipv6() {
        let host = url::Host::Ipv6(std::net::Ipv6Addr::LOCALHOST);
        assert!(HostPattern::new("[::1]").matches(&host));
        assert!(!HostPattern::new("[::2]").matches(&host));
        assert!(!HostPattern::new(".cloud.rerun.io").matches(&host));
    }

    #[test]
    fn test_host_pattern_empty() {
        assert!(!host_matches_pattern("", "api.acme.cloud.rerun.io"));
        assert!(!host_matches_pattern("", "localhost"));
    }

    fn jwt_with_claims(claims_json: &str) -> Jwt {
        let payload = BASE64_URL_SAFE_NO_PAD.encode(claims_json);
        Jwt(format!("e30.{payload}.sig"))
    }

    #[test]
    fn test_jwt_debug_hides_the_token() {
        let jwt = jwt_with_claims("{}");
        assert_eq!(format!("{jwt:?}"), r#"Jwt("…")"#);
    }

    #[test]
    fn test_jwt_is_serialized_as_its_text() {
        let jwt = jwt_with_claims("{}");
        assert_eq!(
            serde_json::to_string(&jwt).ok().as_deref(),
            Some(r#""e30.e30.sig""#)
        );
    }

    fn domain(host: &str) -> url::Host {
        url::Host::Domain(host.to_owned())
    }

    #[test]
    fn test_token_allowed_for_default_hosts() {
        let jwt = jwt_with_claims("{}");
        assert!(token_allowed_for_host(
            &jwt,
            &domain("api.acme.cloud.rerun.io")
        ));
        assert!(!token_allowed_for_host(&jwt, &domain("cloud.rerun.io")));
        assert!(!token_allowed_for_host(&jwt, &domain("evil.com")));
    }

    #[test]
    fn test_for_host_single_string_claim() {
        let jwt = jwt_with_claims(r#"{"allowed_hosts": "redap.example.com"}"#);
        assert_eq!(
            jwt.for_host(&domain("redap.example.com")).ok(),
            Some(jwt.as_str())
        );

        // An `allowed_hosts` claim replaces the default hosts.
        let other_host = domain("api.acme.cloud.rerun.io");
        assert_eq!(
            jwt.for_host(&other_host).map_err(|err| err.host),
            Err(other_host)
        );
    }
}
