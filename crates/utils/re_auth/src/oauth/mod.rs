use serde::{Deserialize, Serialize};

use crate::token::JwtDecodeError;
use crate::{Jwt, Permission};

pub mod api;
mod ids;
mod storage;

pub use ids::{ClientId, OrganizationId, SessionId, UserId};

#[cfg(not(target_arch = "wasm32"))]
pub mod login_flow;

/// Tokens with fewer than this number of seconds left before expiration
/// are considered expired. This ensures tokens don't become expired
/// during network transit.
const SOFT_EXPIRE_SECS: i64 = 60;

pub(crate) static OAUTH_CLIENT_ID: std::sync::LazyLock<ClientId> = std::sync::LazyLock::new(|| {
    ClientId::new(
        std::env::var("RERUN_OAUTH_CLIENT_ID")
            .ok()
            .unwrap_or_else(|| "client_01JZ3JVR1PEVQMS73V86MC4CE2".to_owned()),
    )
});

#[cfg(not(target_arch = "wasm32"))]
pub(crate) static OAUTH_ISSUER_URL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    std::env::var("RERUN_OAUTH_ISSUER_URL")
        .ok()
        .unwrap_or_else(|| {
            format!(
                "https://api.workos.com/user_management/{}",
                OAUTH_CLIENT_ID.as_str()
            )
        })
});

#[derive(Debug, thiserror::Error)]
#[error("failed to load credentials: {0}")]
pub struct CredentialsLoadError(#[from] storage::LoadError);

/// Load credentials from storage.
pub fn load_credentials() -> Result<Option<Credentials>, CredentialsLoadError> {
    if let Some(credentials) = storage::load()? {
        re_log::debug_once!("Found credentials for {}", credentials.user.email);
        Ok(Some(credentials))
    } else {
        re_log::debug_once!("No credentials stored locally");
        Ok(None)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("failed to load credentials: {0}")]
pub struct CredentialsClearError(#[from] storage::ClearError);

/// Result of a successful [`clear_credentials`] call that had stored credentials.
pub struct LogoutOutcome {
    /// The `WorkOS` logout URL to open in the user's browser.
    pub logout_url: url::Url,

    /// On native, a handle to the background callback server thread.
    ///
    /// Join this handle to keep the process alive until the browser has
    /// loaded the "logged out" landing page (or the server times out).
    #[cfg(not(target_arch = "wasm32"))]
    pub server_handle: Option<std::thread::JoinHandle<()>>,
}

/// Clear stored credentials and return the `WorkOS` logout URL, if available.
///
/// On native, this also starts a local callback server so the browser has
/// somewhere to redirect after the `WorkOS` session is cleared.
///
/// On web, `signed_out_url` is used as the post-logout redirect. If `None`,
/// no `return_to` is included in the logout URL.
///
/// The logout URL should be opened in the user's browser to also end the
/// `WorkOS` session. If no credentials were stored (or the session ID could
/// not be determined), `Ok(None)` is returned.
/// `signed_out_url` is only used on web — on native, it is ignored.
pub fn clear_credentials(
    signed_out_url: Option<&url::Url>,
) -> Result<Option<LogoutOutcome>, CredentialsClearError> {
    let _ = &signed_out_url; // only used on web

    // Load credentials before clearing so we can extract the session ID.
    let outcome = storage::load().ok().flatten().map(|creds| {
        cfg_select! {
            target_arch = "wasm32" => LogoutOutcome {
                logout_url: api::logout_url(&creds.claims.sid, signed_out_url),
            },
            _ => {
                // On native, start a local callback server so WorkOS can redirect
                // back to a "logged out" landing page.
                match crate::callback_server::start_logout_server(&creds.claims.sid) {
                    Ok((url, handle)) => LogoutOutcome {
                        logout_url: url,
                        server_handle: Some(handle),
                    },
                    Err(err) => {
                        re_log::warn!("Failed to start logout callback server: {err}");
                        LogoutOutcome {
                            logout_url: api::logout_url(&creds.claims.sid, None),
                            server_handle: None,
                        }
                    }
                }
            }
        }
    });

    crate::credentials::oauth::clear_cache();
    crate::credentials::oauth::auth_update(None);
    storage::clear()?;
    re_analytics::set_logged_in(false);

    Ok(outcome)
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialsRefreshError {
    #[error("failed to refresh credentials: {0}")]
    Api(#[from] api::Error),

    #[error("failed to store credentials: {0}")]
    Store(#[from] storage::StoreError),

    #[error("failed to deserialize credentials: {0}")]
    MalformedToken(#[from] JwtDecodeError),

    #[error("no refresh token available")]
    NoRefreshToken,
}

/// Refresh credentials if they are expired.
pub async fn refresh_credentials(
    credentials: Credentials,
) -> Result<Credentials, CredentialsRefreshError> {
    refresh_credentials_with_org(credentials, None).await
}

/// Refresh credentials, optionally switching to a different organization.
///
/// If `organization_id` is `Some`, a refresh is always performed (even if the
/// token hasn't expired) to obtain a token scoped to the specified org.
pub async fn refresh_credentials_with_org(
    credentials: Credentials,
    organization_id: Option<&OrganizationId>,
) -> Result<Credentials, CredentialsRefreshError> {
    // If no org switch is requested, don't refresh unless the access token has expired
    if organization_id.is_none() && !credentials.access_token().is_expired() {
        re_log::debug!(
            "skipping credentials refresh: credentials expire in {} seconds",
            credentials.access_token().remaining_duration_secs()
        );
        return Ok(credentials);
    }

    if organization_id.is_none() {
        re_log::debug!(
            "expired {} seconds ago",
            -credentials.access_token().remaining_duration_secs()
        );
    }

    let Some(refresh_token) = &credentials.refresh_token else {
        return Err(CredentialsRefreshError::NoRefreshToken);
    };

    let response = api::refresh(refresh_token, organization_id).await?;
    let credentials = Credentials::from_auth_response(response)?
        .ensure_stored()
        .map_err(|err| CredentialsRefreshError::Store(err.0))?;
    re_log::debug!("credentials refreshed successfully");
    Ok(credentials)
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialsError {
    #[error("failed to load credentials: {0}")]
    Load(#[from] CredentialsLoadError),

    #[error("{0}")]
    Refresh(#[from] CredentialsRefreshError),
}

/// Load and immediately refresh credentials, if needed.
pub async fn load_and_refresh_credentials() -> Result<Option<Credentials>, CredentialsError> {
    match load_credentials()? {
        Some(credentials) => Ok(refresh_credentials(credentials).await.map(Some)?),
        None => Ok(None),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FetchJwksError {
    #[error("{0}")]
    Request(String),

    #[error("failed to deserialize JWKS: {0}")]
    Deserialize(#[from] serde_json::Error),
}

#[allow(clippy::allow_attributes, dead_code)] // fields may become used at some point in the near future
#[derive(Debug, Serialize, Deserialize)]
pub struct RerunCloudClaims {
    /// Issuer
    pub iss: String,

    /// Subject
    pub sub: String,

    /// Actor
    pub act: Option<Act>,

    /// Organization ID
    pub org_id: OrganizationId,

    pub permissions: Vec<Permission>,

    pub entitlements: Option<Vec<String>>,

    /// Session ID
    pub sid: SessionId,

    /// Token ID
    pub jti: String,

    /// Expires at
    pub exp: i64,

    /// Issued at
    pub iat: i64,

    /// Subject's email address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,

    /// Organization name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_name: Option<String>,
}

impl RerunCloudClaims {
    pub const REQUIRED: &'static [&'static str] =
        &["iss", "sub", "org_id", "permissions", "exp", "iat"];

    pub fn try_from_unverified_jwt(jwt: &Jwt) -> Result<Self, JwtDecodeError> {
        jwt.decode_claims()
    }
}

#[allow(clippy::allow_attributes, dead_code)] // fields may become used at some point in the near future
#[derive(Debug, Serialize, Deserialize)]
pub struct Act {
    sub: String,
}

/// In-memory credential storage
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    user: User,

    // Refresh token is optional because it may not be available in some cases,
    // like the Jupyter notebook Wasm viewer. In that case, the SDK handles
    // token refreshes.
    refresh_token: Option<RefreshToken>,

    access_token: AccessToken,
    claims: RerunCloudClaims,
}

pub struct InMemoryCredentials(Credentials);

#[derive(Debug, thiserror::Error)]
#[error("failed to store credentials: {0}")]
pub struct CredentialsStoreError(#[from] storage::StoreError);

impl InMemoryCredentials {
    /// Ensure credentials are persisted to disk before using them.
    pub fn ensure_stored(self) -> Result<Credentials, CredentialsStoreError> {
        // Link the analytics ID to the authenticated user.
        self.0.link_analytics_id_to_user();

        storage::store(&self.0)?;

        // Normally if re_analytics discovers this is a brand-new configuration,
        // we show an analytics diclaimer. But, during SDK usage with the Catalog
        // it's possible to hit this code-path during a first run in a new
        // environment. Given the user already has a Rerun identity (or else there
        // would be no credentials to store!), we assume they are already aware of
        // rerun analytics and do not need a disclaimer. They can still use the shell
        // to run `rerun analytics disable` if they wish to opt out.
        //
        // By manually forcing the creation of the analytics config we bypass the first_run check.
        if let Ok(config) = re_analytics::Config::load_or_default()
            && config.is_first_run()
        {
            config.save().ok();
        }

        crate::credentials::oauth::auth_update(Some(&self.0.user));

        Ok(self.0)
    }
}

impl Credentials {
    /// Deserializes credentials from an authentication response.
    ///
    /// Assumes the credentials are valid and not expired.
    ///
    /// The authentication response must come from a trusted source, such
    /// as the authentication API.
    pub fn from_auth_response(
        res: api::RefreshResponse,
    ) -> Result<InMemoryCredentials, JwtDecodeError> {
        let claims = RerunCloudClaims::try_from_unverified_jwt(&res.access_token)?;
        let access_token = AccessToken::try_from_unverified_jwt(res.access_token)?;
        let mut user: User = res.user;
        user.org_name.clone_from(&claims.org_name);
        Ok(InMemoryCredentials(Self {
            user,
            refresh_token: Some(res.refresh_token),
            access_token,
            claims,
        }))
    }

    /// Creates credentials from the raw text of an access token.
    ///
    /// The credentials have no refresh token: whoever handed out the access token must
    /// also replace it before it expires.
    ///
    /// Warning: it does not check the signature of the access token.
    pub fn try_new(
        access_token: String,
        email: String,
    ) -> Result<InMemoryCredentials, JwtDecodeError> {
        let access_token = Jwt(access_token);
        let claims = RerunCloudClaims::try_from_unverified_jwt(&access_token)?;

        let user = User {
            id: UserId::new(claims.sub.clone()),
            email,
            org_name: claims.org_name.clone(),
        };
        let access_token = AccessToken {
            token: access_token,
            expires_at: claims.exp,
        };

        Ok(InMemoryCredentials(Self {
            user,
            refresh_token: None,
            access_token,
            claims,
        }))
    }

    pub fn access_token(&self) -> &AccessToken {
        &self.access_token
    }

    /// The currently authenticated user.
    pub fn user(&self) -> &User {
        &self.user
    }

    /// Link the current analytics ID to this user credentials.
    pub fn link_analytics_id_to_user(&self) {
        re_log::debug!("Linking analytics ID to user: '{}'", self.user.email);
        re_analytics::set_logged_in(true);
        re_analytics::record(|| re_analytics::event::SetPersonProperty {
            email: self.user.email.clone(),
            organization_id: self.claims.org_id.to_string(),
        });
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct User {
    /// Opaque user identifier from the auth provider (e.g. `"user_01JZ…"`).
    ///
    /// This is NOT a human-readable name; use [`Self::email`] for display purposes.
    pub id: UserId,

    pub email: String,
    pub org_name: Option<String>,
}

/// An access token which was valid at some point in the past.
///
/// Every time it's used, you should first check if it's expired, and refresh it if so.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub struct AccessToken {
    token: Jwt,
    expires_at: i64,
}

static_assertions::assert_not_impl_any!(AccessToken: std::fmt::Display);

impl AccessToken {
    pub fn jwt(&self) -> Jwt {
        self.token.clone()
    }

    pub fn as_str(&self) -> &str {
        self.token.as_str()
    }

    pub fn is_expired(&self) -> bool {
        self.remaining_duration_secs() <= SOFT_EXPIRE_SECS
    }

    pub fn remaining_duration_secs(&self) -> i64 {
        use re_int::SaturatingInto as _;

        // Time in seconds since unix epoch
        let now: i64 = jsonwebtoken::get_current_timestamp().saturating_into();
        self.expires_at - now
    }

    /// Construct an [`AccessToken`] without verifying it.
    ///
    /// The token should come from a trusted source, like the Rerun auth API.
    pub(crate) fn try_from_unverified_jwt(jwt: Jwt) -> Result<Self, JwtDecodeError> {
        let claims = RerunCloudClaims::try_from_unverified_jwt(&jwt)?;
        Ok(Self {
            token: jwt,
            expires_at: claims.exp,
        })
    }
}

impl std::fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccessToken")
            .field("token", &"…")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// A token that the auth provider exchanges for a new access token.
///
/// It is opaque: only the auth provider knows how to read it.
/// `Debug` does not show the token.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct RefreshToken(String);

static_assertions::assert_not_impl_any!(RefreshToken: std::fmt::Display);

impl std::fmt::Debug for RefreshToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RefreshToken").field(&"…").finish()
    }
}

#[cfg(test)]
mod tests {
    use super::AccessToken;

    #[test]
    fn access_token_is_validated_when_loaded() -> Result<(), serde_json::Error> {
        let json = r#"{"token":"eyJhbGciOiJIUzI1NiJ9.e30.sig","expires_at":1}"#;
        let token: AccessToken = serde_json::from_str(json)?;
        assert_eq!(serde_json::to_string(&token)?, json);

        let header_without_alg = r#"{"token":"e30.e30.sig","expires_at":1}"#;
        assert!(serde_json::from_str::<AccessToken>(header_without_alg).is_err());
        Ok(())
    }
}
