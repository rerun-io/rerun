//! HTTP Client for Rerun's Auth API.

use std::sync::LazyLock;

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use url::Url;
use uuid::Uuid;

use super::{ClientId, OrganizationId, RefreshToken, SessionId, UserId};
use crate::{Jwt, Permission, oauth::OAUTH_CLIENT_ID};

/// The `OAuth` 2.0 grant that an `authenticate` request uses.
#[derive(Debug, Clone, Copy, serde::Serialize)]
enum GrantType {
    #[serde(rename = "authorization_code")]
    AuthorizationCode,

    #[serde(rename = "urn:ietf:params:oauth:grant-type:device_code")]
    DeviceCode,

    #[serde(rename = "refresh_token")]
    RefreshToken,
}

/// Panics on an invalid `RERUN_OAUTH_SERVER_URL`, rather than sending its auth traffic to the
/// production `WorkOS` API.
#[expect(clippy::panic)]
static WORKOS_API: LazyLock<Url> = LazyLock::new(|| {
    let url = std::env::var("RERUN_OAUTH_SERVER_URL")
        .unwrap_or_else(|_| "https://api.workos.com".to_owned());
    match Url::parse(&url) {
        Ok(parsed) if !parsed.cannot_be_a_base() => parsed,
        Ok(_) => panic!("RERUN_OAUTH_SERVER_URL={url:?} is not a base URL"),
        Err(err) => panic!("RERUN_OAUTH_SERVER_URL={url:?} is not a valid URL: {err}"),
    }
});

/// The `WorkOS` API endpoint at the path made of `segments`, relative to [`WORKOS_API`].
fn workos_url(segments: &[&str]) -> Url {
    join_path(&WORKOS_API, segments)
}

fn join_path(base: &Url, segments: &[&str]) -> Url {
    let mut url = base.clone();
    if let Ok(mut path) = url.path_segments_mut() {
        path.pop_if_empty().extend(segments);
    }
    url
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to serialize request: {0}")]
    Serialize(serde_json::Error),

    #[error("failed to deserialize response: {0}")]
    Deserialize(serde_json::Error),

    /// The server answered with an error status, and this response body.
    #[error("{status}: {body}")]
    Http {
        status: re_http::StatusCode,
        body: String,
    },

    /// The server answered with an error status, and an empty response body.
    #[error("{0}")]
    HttpStatus(re_http::StatusCode),

    #[error("{0}")]
    Request(re_http::Error),
}

/// Sends `req` in the background, and calls `on_response` with the result.
///
/// `on_response` runs on the thread that all HTTP requests share, so it must not block.
#[cfg(not(target_arch = "wasm32"))]
pub fn send_native<Req: IntoRequest>(
    req: Req,
    on_response: impl FnOnce(Result<Req::Res, Error>) + Send + 'static,
) {
    let request = req.into_request();
    re_http::spawn(async move {
        let res = match request {
            Ok(request) => send_request(request, Req::ALLOW_4XX).await,
            Err(err) => Err(err),
        };
        on_response(res);
    });
}

pub async fn send_async<Req: IntoRequest>(req: Req) -> Result<Req::Res, Error> {
    send_request(req.into_request()?, Req::ALLOW_4XX).await
}

async fn send_request<Res: serde::de::DeserializeOwned>(
    request: re_http::RequestBuilder,
    allow_4xx: bool,
) -> Result<Res, Error> {
    let res = re_http::fetch(request.timeout(re_http::SMALL_REQUEST_TIMEOUT))
        .await
        .map_err(Error::Request)?;

    let is_accepted = res.is_success() || (allow_4xx && res.status.is_client_error());
    if !is_accepted {
        return if res.bytes.is_empty() {
            Err(Error::HttpStatus(res.status))
        } else {
            re_log::trace!("error response: {:?}", res.text());
            Err(Error::Http {
                status: res.status,
                body: String::from_utf8_lossy(&res.bytes).into_owned(),
            })
        };
    }

    serde_json::from_slice(&res.bytes).map_err(Error::Deserialize)
}

fn post_json(
    url: impl re_http::IntoUrl,
    body: &impl serde::Serialize,
) -> Result<re_http::RequestBuilder, Error> {
    let body = serde_json::to_vec(body).map_err(Error::Serialize)?;
    Ok(re_http::client()
        .post(url)
        .header(re_http::header::CONTENT_TYPE, "application/json")
        .body(body))
}

pub trait IntoRequest: Sized {
    type Res: serde::de::DeserializeOwned;

    /// Whether to allow `4xx` error codes through.
    ///
    /// `Self::Res` must handle deserializing either the success or error responses.
    const ALLOW_4XX: bool = false;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error>;
}

// NOTE: We use PKCE, so refresh token doesn't require client secret.
#[derive(serde::Serialize)]
pub struct AuthenticateWithRefresh<'a> {
    grant_type: GrantType,
    client_id: &'a ClientId,
    refresh_token: &'a RefreshToken,

    #[serde(skip_serializing_if = "Option::is_none")]
    organization_id: Option<&'a OrganizationId>,
}

impl IntoRequest for AuthenticateWithRefresh<'_> {
    type Res = RefreshResponse;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error> {
        post_json(workos_url(&["user_management", "authenticate"]), &self)
    }
}

#[derive(serde::Deserialize)]
pub struct RefreshResponse {
    pub user: super::User,
    pub organization_id: Option<OrganizationId>,

    pub access_token: Jwt,
    pub refresh_token: RefreshToken,
}

pub(crate) async fn refresh(
    refresh_token: &RefreshToken,
    organization_id: Option<&OrganizationId>,
) -> Result<RefreshResponse, Error> {
    send_async(AuthenticateWithRefresh {
        grant_type: GrantType::RefreshToken,
        client_id: &OAUTH_CLIENT_ID,
        refresh_token,
        organization_id,
    })
    .await
}

struct JwksRequest;

impl IntoRequest for JwksRequest {
    type Res = jsonwebtoken::jwk::JwkSet;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error> {
        Ok(re_http::client().get(workos_url(&["sso", "jwks", OAUTH_CLIENT_ID.as_str()])))
    }
}

pub async fn jwks() -> Result<jsonwebtoken::jwk::JwkSet, Error> {
    send_async(JwksRequest).await
}

pub struct Pkce {
    /// random string of bytes
    code_verifier: String,

    /// base64-encoded sha256 hash of `code_verifier`
    code_challenge: String,
}

const CHARSET: &[u8] = b"\
    ABCDEFGHIJKLMNOPQRSTUVWXYZ\
    abcdefghijklmnopqrstuvwxyz\
    0123456789-.~_\
";

impl Pkce {
    pub fn new() -> Self {
        // verifier needs to be large enough to make reversing the hash impractical

        let code_verifier = {
            // generate 128-byte string
            const LEN: usize = 128;
            let mut indices = [0u8; LEN];
            getrandom::fill(&mut indices).expect("failed to generate random numbers");

            String::from_utf8(
                indices
                    .into_iter()
                    .map(|idx| CHARSET[(idx as usize) % CHARSET.len()])
                    .collect::<Vec<u8>>(),
            )
            .expect("invalid charset")
        };

        let code_challenge = {
            // base64url(sha256(code_verifier))
            let mut sha = Sha256::new();
            sha.update(&code_verifier);
            let code_verifier_hash = sha.finalize();
            BASE64_URL_SAFE_NO_PAD.encode(code_verifier_hash)
        };

        Self {
            code_verifier,
            code_challenge,
        }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

/// Construct the `WorkOS` logout URL for a given session ID.
///
/// Redirecting the user's browser to this URL will end their `WorkOS` session.
/// If `return_to` is provided, the user will be redirected there after logout.
pub fn logout_url(session_id: &SessionId, return_to: Option<&Url>) -> Url {
    let mut url = workos_url(&["user_management", "sessions", "logout"]);
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("session_id", session_id.as_str());
        if let Some(return_to) = return_to {
            query.append_pair("return_to", return_to.as_str());
        }
    }
    url
}

pub fn authorization_url(redirect_uri: &Url, state: Uuid, pkce: &Pkce) -> Url {
    let mut url = workos_url(&["user_management", "authorize"]);
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", OAUTH_CLIENT_ID.as_str())
        .append_pair("redirect_uri", redirect_uri.as_str())
        .append_pair("state", &state.to_string())
        .append_pair("provider", "authkit")
        .append_pair("code_challenge", &pkce.code_challenge)
        .append_pair("code_challenge_method", "S256");
    url
}

#[derive(serde::Serialize)]
pub struct AuthenticateWithCode<'a> {
    grant_type: GrantType,
    client_id: &'a ClientId,
    code: &'a str,
    code_verifier: &'a str,
}

impl<'a> AuthenticateWithCode<'a> {
    pub fn new(code: &'a str, pkce: &'a Pkce) -> Self {
        Self {
            grant_type: GrantType::AuthorizationCode,
            client_id: &OAUTH_CLIENT_ID,
            code,
            code_verifier: &pkce.code_verifier,
        }
    }
}

impl IntoRequest for AuthenticateWithCode<'_> {
    type Res = AuthenticateWithCodeResponse;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error> {
        post_json(workos_url(&["user_management", "authenticate"]), &self)
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct AuthenticateWithCodeResponse {
    user: User,
    organization_id: Option<OrganizationId>,

    access_token: Jwt,
    refresh_token: RefreshToken,
}

impl From<AuthenticateWithCodeResponse> for RefreshResponse {
    fn from(value: AuthenticateWithCodeResponse) -> Self {
        let AuthenticateWithCodeResponse {
            user,
            organization_id,
            access_token,
            refresh_token,
        } = value;
        Self {
            user: user.into(),
            organization_id,
            access_token,
            refresh_token,
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct User {
    id: UserId,
    email: String,
}

impl From<User> for crate::oauth::User {
    fn from(value: User) -> Self {
        Self {
            id: value.id,
            email: value.email,
            org_name: None,
        }
    }
}

#[derive(Debug, serde::Serialize)]
pub struct GetDeviceAuthUrl<'a> {
    pub client_id: &'a ClientId,
}

#[derive(serde::Deserialize)]
pub struct GetDeviceAuthUrlResponse {
    pub device_code: String,
    pub expires_in: i64,

    #[serde(rename = "interval")]
    pub interval_seconds: i64,
    pub user_code: String,
    pub verification_uri: Url,
    pub verification_uri_complete: Url,
}

impl IntoRequest for GetDeviceAuthUrl<'_> {
    type Res = GetDeviceAuthUrlResponse;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error> {
        post_json(
            workos_url(&["user_management", "authorize", "device"]),
            &self,
        )
    }
}

#[derive(serde::Serialize)]
pub struct AuthenticateWithDeviceCode<'a> {
    client_id: &'a ClientId,
    device_code: &'a str,
    grant_type: GrantType,
}

impl<'a> AuthenticateWithDeviceCode<'a> {
    pub fn new(client_id: &'a ClientId, device_code: &'a str) -> Self {
        Self {
            client_id,
            device_code,
            grant_type: GrantType::DeviceCode,
        }
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
pub enum AuthenticateWithDeviceCodeResponse {
    Success {
        user: super::User,
        organization_id: Option<OrganizationId>,

        access_token: Jwt,
        refresh_token: RefreshToken,
    },
    Error {
        error: DeviceCodeFlowStatus,
        error_description: String,
    },
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceCodeFlowStatus {
    AuthorizationPending,
    SlowDown,
    AccessDenied,
    ExpiredToken,
    InvalidRequest,
    InvalidClient,
    InvalidGrant,
    UnsupportedGrantType,
}

impl IntoRequest for AuthenticateWithDeviceCode<'_> {
    type Res = AuthenticateWithDeviceCodeResponse;

    const ALLOW_4XX: bool = true;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error> {
        post_json(workos_url(&["user_management", "authenticate"]), &self)
    }
}

pub struct GenerateToken<'a> {
    pub server: url::Origin,
    pub token: &'a str,
    pub expiration: jiff::Span,
    pub permission: Permission,
}

#[derive(serde::Deserialize)]
pub struct GenerateTokenResponse {
    pub token: Jwt,
}

impl IntoRequest for GenerateToken<'_> {
    type Res = GenerateTokenResponse;

    fn into_request(self) -> Result<re_http::RequestBuilder, Error> {
        #[derive(serde::Serialize)]
        struct Body {
            expiration: jiff::Span,
            permission: Permission,
        }

        let req = post_json(
            format!(
                "{origin}/generate-token",
                origin = self.server.ascii_serialization()
            ),
            &Body {
                expiration: self.expiration,
                permission: self.permission,
            },
        )?;

        Ok(req.bearer_auth(self.token))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_types_keep_their_wire_names() {
        let json =
            |grant_type: GrantType| serde_json::to_string(&grant_type).expect("serializable");
        assert_eq!(
            json(GrantType::AuthorizationCode),
            r#""authorization_code""#
        );
        assert_eq!(
            json(GrantType::DeviceCode),
            r#""urn:ietf:params:oauth:grant-type:device_code""#
        );
        assert_eq!(json(GrantType::RefreshToken), r#""refresh_token""#);
    }

    #[test]
    fn join_path_appends_segments() {
        let join =
            |base: &str| join_path(&Url::parse(base).expect("valid URL"), &["a", "b"]).to_string();
        assert_eq!(join("http://h:8080"), "http://h:8080/a/b");
        assert_eq!(join("http://h:8080/"), "http://h:8080/a/b");
        assert_eq!(join("http://h/prefix"), "http://h/prefix/a/b");
        assert_eq!(join("http://h/prefix/"), "http://h/prefix/a/b");
    }

    #[test]
    fn logout_url_escapes_return_to() {
        let return_to = Url::parse("https://example.com/out?a=1&b=2#frag").expect("valid URL");
        let url = logout_url(&SessionId::new("sid&x=y"), Some(&return_to));
        let pairs: Vec<_> = url.query_pairs().into_owned().collect();
        assert_eq!(
            pairs,
            [
                ("session_id".to_owned(), "sid&x=y".to_owned()),
                ("return_to".to_owned(), return_to.to_string()),
            ]
        );
        assert_eq!(url.fragment(), None);
    }
}
