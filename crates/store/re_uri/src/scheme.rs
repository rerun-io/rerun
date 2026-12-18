use re_log::debug_assert;

use crate::Error;

/// The different schemes supported by Rerun.
///
/// We support `rerun`, `rerun+http`, and `rerun+https`.
/// `rerun` and `rerun+https` parses to the same thing, but we prefer to display just `rerun`.
#[derive(
    Debug, PartialEq, Eq, Copy, Clone, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Scheme {
    RerunHttp,
    RerunHttps,
}

impl std::fmt::Display for Scheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RerunHttp => write!(f, "rerun+http"),
            Self::RerunHttps => write!(f, "rerun"),
        }
    }
}

impl Scheme {
    /// Converts a [`Scheme`] to either `http` or `https`.
    pub(crate) fn as_http_scheme(&self) -> &str {
        match self {
            Self::RerunHttps => "https",
            Self::RerunHttp => "http",
        }
    }

    /// Converts a rerun url into a canonical http or https url.
    pub(crate) fn canonical_url(&self, input: &str) -> String {
        match self {
            Self::RerunHttp => {
                debug_assert!(input.starts_with("rerun+http://"));
                input.replace("rerun+http://", "http://")
            }
            Self::RerunHttps => {
                if input.starts_with("rerun://") {
                    input.replace("rerun://", "https://")
                } else if input.starts_with("rerun+https://") {
                    input.replace("rerun+https://", "https://")
                } else {
                    debug_assert!(false, "unexpected url format: {input}");
                    input.to_owned()
                }
            }
        }
    }
}

impl std::str::FromStr for Scheme {
    type Err = Error;

    fn from_str(url: &str) -> Result<Self, Self::Err> {
        if url.starts_with("rerun+http://") {
            Ok(Self::RerunHttp)
        } else if url.starts_with("rerun://") || url.starts_with("rerun+https://") {
            Ok(Self::RerunHttps)
        } else {
            Err(crate::Error::InvalidScheme)
        }
    }
}
