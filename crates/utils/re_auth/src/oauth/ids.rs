//! The identifiers that the auth provider hands out.
//!
//! All of them are opaque: only the auth provider knows how to read them.

/// Defines an ID as a newtype of the text that the auth provider uses for it.
macro_rules! auth_provider_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Wraps an ID that came from the auth provider.
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            /// The ID as the auth provider writes it.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

auth_provider_id! {
    /// Identifies this application to the auth provider, e.g. `client_01JZ…`.
    ClientId
}

auth_provider_id! {
    /// Identifies an organization at the auth provider, e.g. `org_01JZ…`.
    OrganizationId
}

auth_provider_id! {
    /// Identifies a login session at the auth provider, e.g. `session_01JZ…`.
    SessionId
}

auth_provider_id! {
    /// Identifies a user at the auth provider, e.g. `user_01JZ…`.
    ///
    /// This is NOT a human-readable name.
    UserId
}
