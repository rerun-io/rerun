//! Helpers for `ReverseViewerControlService`, defined by `reverse_viewer_control.proto`.

use subtle::ConstantTimeEq as _;

/// The query parameter of a web viewer link that holds the endpoint of
/// `ReverseViewerControlService` to subscribe to.
pub const LINK_ENDPOINT_PARAMETER: &str = "viewer_control";

/// The key in the fragment of a web viewer link that holds the secret to subscribe with.
///
/// A fragment, so that the browser does not send the secret to the server of the web viewer.
pub const LINK_SECRET_KEY: &str = "viewer_control_secret";

/// What a viewer must send in [`RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET`], in its [`Display`] form.
///
/// A v4 UUID, with 122 random bits.
///
/// [`RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET`]: crate::headers::RERUN_HTTP_HEADER_VIEWER_CONTROL_SECRET
/// [`Display`]: std::fmt::Display
#[derive(Clone)]
pub struct Secret(uuid::Uuid);

impl Secret {
    /// A new random secret.
    pub fn random() -> Self {
        Self(uuid::Uuid::new_v4())
    }

    /// Whether `candidate` is this secret, in its [`Display`](std::fmt::Display) form.
    ///
    /// Constant time, so that the time to refuse a guess does not leak the secret.
    pub fn is(&self, candidate: &[u8]) -> bool {
        let mut buffer = uuid::Uuid::encode_buffer();
        let secret = self.0.simple().encode_lower(&mut buffer);
        candidate.ct_eq(secret.as_bytes()).into()
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0.simple(), f)
    }
}

impl std::str::FromStr for Secret {
    type Err = uuid::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        uuid::Uuid::try_parse(s).map(Self)
    }
}

pub mod v1alpha1 {
    pub use crate::v1alpha1::rerun_reverse_viewer_control_v1alpha1::*;
}

#[cfg(test)]
mod tests {
    use super::Secret;

    #[test]
    fn secret_survives_its_display_form() {
        let secret = Secret::random();
        let text = secret.to_string();
        let parsed: Secret = text.parse().expect("a secret parses its own display form");
        assert!(parsed.is(text.as_bytes()));
        assert!(!parsed.is(&text.as_bytes()[1..]));
    }
}
