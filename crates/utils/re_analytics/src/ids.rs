//! The identifiers that every analytics event is sent with.

use std::sync::Arc;

use uuid::Uuid;

/// Identifies one installation of Rerun, without saying who uses it.
///
/// Not a UUID on purpose: it is sometimes useful to use handcrafted IDs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct AnalyticsId(String);

impl AnalyticsId {
    /// A new ID that nothing else uses.
    pub fn new_random() -> Self {
        Self(Uuid::new_v4().simple().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AnalyticsId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Identifies one run of the application.
///
/// Text, and not a [`Uuid`], because the IDs of earlier sessions are read back from the names of
/// the files that hold their pending events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionId(Arc<str>);

impl SessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<Uuid> for SessionId {
    fn from(uuid: Uuid) -> Self {
        Self(uuid.to_string().into())
    }
}

impl From<&str> for SessionId {
    fn from(id: &str) -> Self {
        Self(id.into())
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
