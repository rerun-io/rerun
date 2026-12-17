use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::error::Error as _;
use std::sync::Arc;

use re_auth::Jwt;
use re_auth::credentials::CredentialsProviderError;
use re_byte_size::SizeBytes as _;
use re_protos::capabilities::ServerCapabilities;
use re_protos::cloud::v1alpha1::{EntryFilter, FindEntriesRequest, WhoAmIRequest};
use re_protos::protocol_level::ProtocolLevel;
use re_uri::Origin;
use tokio::sync::RwLock;
use tonic::Code;

use crate::connection_client::{Connection, RedapClient};
use crate::grpc::RedapClientStack;
use crate::renamed_env_var::RenamedEnvVar;
use crate::{ApiError, ApiErrorKind, ApiResult, TonicStatusError};

/// The environment variable holding the token for Rerun DB.
pub const TOKEN_ENV_VAR: RenamedEnvVar = RenamedEnvVar {
    name: "RERUN_DB_TOKEN",
    legacy_name: "REDAP_TOKEN",
};

/// The origin to retry a failed connection with, if the user likely forgot the `api.` prefix.
///
/// Hosted Rerun DB instances serve their API at `api.<name>.rerun.io`, while `<name>.rerun.io`
/// is a web page, so connecting to the latter fails with a non-gRPC response, a 404, or a
/// refused connection.
fn api_retry_origin(err: &ApiError) -> Option<Origin> {
    let wrong_host_kind = match err.kind {
        ApiErrorKind::Connection
        | ApiErrorKind::InvalidServer
        | ApiErrorKind::Timeout
        | ApiErrorKind::Unimplemented => true,

        ApiErrorKind::AlreadyExists
        | ApiErrorKind::Deserialization
        | ApiErrorKind::FailedPrecondition
        | ApiErrorKind::Internal
        | ApiErrorKind::InvalidArguments
        | ApiErrorKind::NotFound
        | ApiErrorKind::PermissionDenied
        | ApiErrorKind::ResourcesExhausted
        | ApiErrorKind::Serialization
        | ApiErrorKind::Unauthenticated => false,
    };
    // A non-gRPC response (e.g. an HTML page) surfaces as `Code::Unknown`, which maps to `Internal`.
    let non_grpc_response = err
        .source()
        .and_then(|source| source.downcast_ref::<TonicStatusError>())
        .is_some_and(|status| status.as_ref().code() == Code::Unknown);
    if !wrong_host_kind && !non_grpc_response {
        return None;
    }

    let url::Host::Domain(host) = &err.origin.host else {
        return None;
    };
    if host.starts_with("api.") || !(host == "rerun.io" || host.ends_with(".rerun.io")) {
        return None;
    }

    Some(Origin {
        host: url::Host::Domain(format!("api.{host}")),
        ..err.origin.clone()
    })
}

/// The warning for the user of a client that the server at `origin` will stop serving.
fn deprecation_warning(
    origin: &Origin,
    deprecation: re_protos::cloud::v1alpha1::ClientDeprecation,
) -> String {
    let client_version = env!("CARGO_PKG_VERSION");
    let upgrade = match deprecation.min_non_deprecated_version {
        Some(version) => format!(
            "Upgrade to Rerun {} or later.",
            re_build_info::CrateVersion::from(version)
        ),
        None => "Upgrade to a newer version.".to_owned(),
    };
    format!(
        "The server will stop supporting this version of Rerun ({client_version}). {upgrade}\nServer: {origin}"
    )
}

//TODO(#11016): refactor this to achieve lazy auth retry.
pub struct ConnectionRegistry {
    /// The saved authentication tokens.
    ///
    /// These are the tokens explicitly set by the user, e.g. via `--token` or the UI. They may
    /// be persisted.
    ///
    /// When no saved token is available for a given server, we fall back to the
    /// [`TOKEN_ENV_VAR`] envvar if set. See [`crate::ConnectionHandle::client`].
    saved_credentials: HashMap<re_uri::Origin, Credentials>,

    /// Fallback token.
    ///
    /// If set, the fallback token is used when no specific token is registered for a given origin.
    fallback_token: Option<Jwt>,

    /// The cached remote connections, keyed by origin.
    ///
    /// Connections are much cheaper to clone than create (since the latter involves establishing an
    /// actual TCP connection), so we keep them around once created.
    remote_connections: HashMap<re_uri::Origin, Connection>,
}

impl ConnectionRegistry {
    /// Create a new connection registry and return a handle to it.
    ///
    /// This version uses stored credentials by default if they are available.
    /// You should prefer to use this instead of [`Self::new_without_stored_credentials`]
    /// if there is no reason not to.
    pub fn new_with_stored_credentials() -> ConnectionRegistryHandle {
        ConnectionRegistryHandle {
            inner: Arc::new(RwLock::new(Self {
                saved_credentials: HashMap::new(),
                fallback_token: None,
                remote_connections: HashMap::new(),
            })),
            internal: None,
            use_stored_credentials: true,
            client_name: None,
            default_connection_pool_size: crate::grpc::DEFAULT_CONNECTION_POOL_SIZE,
        }
    }

    /// Create a new connection registry and return a handle to it.
    ///
    /// This version does not use stored credentials by default if they are available.
    /// You should prefer to use [`Self::new_with_stored_credentials`] instead,
    /// if there is no reason not to.
    pub fn new_without_stored_credentials() -> ConnectionRegistryHandle {
        ConnectionRegistryHandle {
            inner: Arc::new(RwLock::new(Self {
                saved_credentials: HashMap::new(),
                fallback_token: None,
                remote_connections: HashMap::new(),
            })),
            internal: None,
            use_stored_credentials: false,
            client_name: None,
            default_connection_pool_size: crate::grpc::DEFAULT_CONNECTION_POOL_SIZE,
        }
    }
}

impl re_byte_size::MemUsageTreeCapture for ConnectionRegistry {
    fn capture_mem_usage_tree(&self) -> re_byte_size::MemUsageTree {
        let Self {
            saved_credentials,
            fallback_token,
            remote_connections,
        } = self;

        re_byte_size::MemUsageNode::default()
            .with_child("saved_credentials", saved_credentials.total_size_bytes())
            .with_child("fallback_token", fallback_token.total_size_bytes())
            .with_child("remote_connections", remote_connections.total_size_bytes())
            .into_tree()
    }
}

impl re_byte_size::MemUsageTreeCapture for ConnectionRegistryHandle {
    fn capture_mem_usage_tree(&self) -> re_byte_size::MemUsageTree {
        wrap_blocking_lock(|| self.inner.blocking_read().capture_mem_usage_tree())
    }
}

/// Possible errors when creating a connection.
#[derive(Debug, thiserror::Error)]
pub enum ClientCredentialsError {
    #[error("{}", re_error::format_with_details("error when refreshing credentials", .0.to_string()))]
    RefreshError(TonicStatusError),

    #[error("the credentials are expired")]
    SessionExpired,

    #[error("{}", re_error::format_with_details("the server requires an authentication token but none was provided", .0.to_string()))]
    UnauthenticatedMissingToken(TonicStatusError),

    #[error("{}", re_error::format_with_details("the server rejected the provided authentication token", .status.to_string()))]
    UnauthenticatedBadToken {
        status: TonicStatusError,
        credentials: SourcedCredentials,
    },

    #[error("{0}")]
    HostMismatch(re_auth::HostMismatchError),

    #[error("the server requires authentication for read access")]
    NotAuthorized,
}

/// Owns shared connection and credential state for redap origins.
///
/// Use [`ConnectionRegistryHandle::connection_handle`] to bind this state to one origin for
/// application workflows. This registry is cheap to clone.
#[derive(Clone)]
pub struct ConnectionRegistryHandle {
    inner: Arc<RwLock<ConnectionRegistry>>,

    /// The in-process internal catalog connection, if enabled.
    internal: Option<Arc<InternalConnection>>,

    /// Whether to use credentials stored on the host machine by default.
    /// Since some tests run on a single-threaded tokio runtime and this is never updated,
    /// it lives outside the `RwLock`.
    use_stored_credentials: bool,

    /// Overrides the client name sent in `x-rerun-client-version` by every connection of this registry.
    client_name: Option<String>,

    /// Default number of HTTP/2 connections per origin when `RERUN_DB_CONNECTION_POOL_SIZE` is unset.
    default_connection_pool_size: usize,
}

struct InternalConnection {
    connection: Connection,
    storage_dir: std::path::PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub enum Credentials {
    /// Explicit token
    Token(Jwt),

    /// Credentials from local storage
    Stored,
}

impl Credentials {
    /// Whether these credentials have write permission.
    ///
    /// Returns `None` for [`Credentials::Stored`] (resolved at connect time,
    /// permissions unknown) or if the token claims cannot be decoded.
    pub fn has_write_permission(&self) -> Option<bool> {
        match self {
            Self::Token(jwt) => {
                let claims: re_auth::Claims = jwt.decode_claims().ok()?;
                Some(claims.has_write_permission())
            }
            Self::Stored => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum CredentialSource {
    PerOrigin,
    Fallback,
    EnvVar,
}

impl std::fmt::Display for CredentialSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PerOrigin => f.write_str("per-origin"),
            Self::Fallback => f.write_str("fallback"),
            Self::EnvVar => f.write_str("env-var"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SourcedCredentials {
    pub source: CredentialSource,
    pub credentials: Credentials,
}

/// A client stack that passed the `/WhoAmI` check, and what that call said of the server.
struct ValidatedClientStack {
    client_stack: RedapClientStack,
    capabilities: ServerCapabilities,
    server_protocol_level: ProtocolLevel,
}

impl ConnectionRegistryHandle {
    pub fn set_credentials(&self, origin: &re_uri::Origin, credentials: Credentials) {
        wrap_blocking_lock(|| {
            let mut inner = self.inner.blocking_write();
            inner.saved_credentials.insert(origin.clone(), credentials);
            inner.remote_connections.remove(origin);
        });
    }

    pub fn credentials(&self, origin: &re_uri::Origin) -> Option<Credentials> {
        wrap_blocking_lock(|| {
            let inner = self.inner.blocking_read();
            inner.saved_credentials.get(origin).cloned()
        })
    }

    /// What the server at this origin implements and supports, for any caller.
    ///
    /// This says nothing about what the caller is allowed to do. Capabilities arrive when the
    /// connection is made, so an origin we have not connected to yet is
    /// [`ServerCapabilities::unknown`].
    pub fn capabilities(&self, origin: &re_uri::Origin) -> ServerCapabilities {
        if let Some(internal) = self.internal.as_deref()
            && internal.connection.origin() == origin
        {
            return internal.connection.capabilities().clone();
        }

        wrap_blocking_lock(|| {
            self.inner
                .blocking_read()
                .remote_connections
                .get(origin)
                .map_or_else(ServerCapabilities::unknown, |connection| {
                    connection.capabilities().clone()
                })
        })
    }

    pub fn remove_credentials(&self, origin: &re_uri::Origin) {
        wrap_blocking_lock(|| {
            let mut inner = self.inner.blocking_write();
            inner.saved_credentials.remove(origin);
            inner.remote_connections.remove(origin);
        });
    }

    pub fn set_fallback_token(&self, token: Jwt) {
        wrap_blocking_lock(|| {
            let mut inner = self.inner.blocking_write();
            inner.fallback_token = Some(token);
        });
    }

    pub fn should_use_stored_credentials(&self) -> bool {
        self.use_stored_credentials
    }

    /// Must be set before the first connection is made; existing connections keep their name.
    #[must_use]
    pub fn with_client_name(mut self, client_name: String) -> Self {
        self.client_name = Some(client_name);
        self
    }

    /// Default number of HTTP/2 connections opened per origin on native targets
    /// when `RERUN_DB_CONNECTION_POOL_SIZE` is not set.
    ///
    /// Must be set before the first connection is made; existing connections keep their pool size.
    #[must_use]
    pub fn with_default_connection_pool_size(mut self, pool_size: usize) -> Self {
        self.default_connection_pool_size = pool_size.max(1);
        self
    }

    pub fn with_internal(
        mut self,
        connection: Connection,
        storage_dir: std::path::PathBuf,
    ) -> Self {
        self.internal = Some(Arc::new(InternalConnection {
            connection,
            storage_dir,
        }));
        self
    }

    pub fn internal_origin(&self) -> Option<re_uri::Origin> {
        self.internal
            .as_deref()
            .map(|internal| internal.connection.origin().clone())
    }

    pub fn internal_storage_dir(&self) -> Option<&std::path::Path> {
        self.internal
            .as_deref()
            .map(|internal| internal.storage_dir.as_path())
    }

    pub fn connection_handle(&self, origin: re_uri::Origin) -> crate::ConnectionHandle {
        crate::ConnectionHandle::new(self.clone(), origin)
    }

    pub fn internal_connection_handle(&self) -> Option<crate::ConnectionHandle> {
        self.internal_origin()
            .map(|origin| self.connection_handle(origin))
    }

    pub fn is_internal_origin(&self, origin: &re_uri::Origin) -> bool {
        self.internal
            .as_deref()
            .is_some_and(|internal| internal.connection.origin() == origin)
    }

    /// Get a connection for the given origin, creating one if it doesn't exist yet.
    ///
    /// Note: although `ConnectionClient` is cheap to clone, callsites should generally *not* hold on
    /// to client instances for longer than the immediate needs. In the future, authentication may
    /// require periodic tokens refresh, so it is necessary to always get a "fresh" connection.
    ///
    /// If a token has already been registered for this origin, it will be used. Otherwise, it will attempt to
    /// use the following token, in this order:
    /// - The fallback token, if set via [`Self::set_fallback_token`].
    /// - The [`TOKEN_ENV_VAR`] environment variable, if set.
    /// - Local credentials for Rerun DB
    ///
    /// Failing that, no token will be used.
    #[tracing::instrument(level = "info", skip_all)]
    pub(crate) async fn connection(&self, origin: re_uri::Origin) -> ApiResult<Connection> {
        if let Some(internal) = self.internal.as_deref()
            && internal.connection.origin() == &origin
        {
            return Ok(internal.connection.clone());
        }

        {
            let inner = self.inner.read().await;
            if let Some(connection) = inner.remote_connections.get(&origin) {
                return Ok(connection.clone());
            }
        }

        // Don't hold the lock while creating the connection — this may take a while and we may
        // want to read the tokens in the meantime for other purposes.
        let (saved_credentials, fallback_token) = {
            let inner = self.inner.read().await;
            (
                inner.saved_credentials.get(&origin).cloned(),
                inner.fallback_token.clone(),
            )
        };

        let mut credentials_to_try = vec![];

        let add_cred = |creds: &mut Vec<SourcedCredentials>, cred: SourcedCredentials| {
            if !creds.iter().any(|c| c.credentials == cred.credentials) {
                creds.push(cred);
            }
        };

        for cred in [
            saved_credentials
                .clone()
                .map(|credentials| SourcedCredentials {
                    source: CredentialSource::PerOrigin,
                    credentials,
                }),
            fallback_token.clone().map(|token| SourcedCredentials {
                source: CredentialSource::Fallback,
                credentials: Credentials::Token(token),
            }),
            get_token_from_env().map(|token| SourcedCredentials {
                source: CredentialSource::EnvVar,
                credentials: Credentials::Token(token),
            }),
        ]
        .into_iter()
        .flatten()
        {
            add_cred(&mut credentials_to_try, cred);
        }

        let result = Self::try_connect_client_stack(
            origin.clone(),
            credentials_to_try.iter().cloned(),
            self.client_name.as_deref(),
            self.default_connection_pool_size,
        )
        .await;

        let (connected_origin, saved_credentials, validated) = match result {
            Ok(validated) => (origin.clone(), saved_credentials, validated),
            Err(err) => {
                let Some(retry_origin) = api_retry_origin(&err) else {
                    return Err(err);
                };
                re_log::warn!(
                    "Failed to connect, retrying with the `api.` prefix: {}. Server: {origin}, retrying: {retry_origin}",
                    re_error::format_ref(&err)
                );
                let retry_credentials = self
                    .inner
                    .read()
                    .await
                    .saved_credentials
                    .get(&retry_origin)
                    .cloned();
                if let Some(credentials) = retry_credentials.clone() {
                    credentials_to_try.retain(|cred| cred.credentials != credentials);
                    credentials_to_try.insert(
                        0,
                        SourcedCredentials {
                            source: CredentialSource::PerOrigin,
                            credentials,
                        },
                    );
                }
                // Credential host restrictions must be checked again for the new origin.
                let validated = Self::try_connect_client_stack(
                    retry_origin.clone(),
                    credentials_to_try.into_iter(),
                    self.client_name.as_deref(),
                    self.default_connection_pool_size,
                )
                .await?;
                (retry_origin, retry_credentials, validated)
            }
        };
        let (
            ValidatedClientStack {
                client_stack,
                capabilities,
                server_protocol_level,
            },
            successful_credentials,
        ) = validated;

        // We have a successful connection, so we cache it and remember about the successful token.
        //
        // Note: because we only acquire the lock now, another task may have connected to this origin
        // while we were validating ours. We then use its connection and drop ours: each connection
        // has its own chunk cache, and callers that already got the stored connection must keep
        // seeing the chunks cached through it. This is preferable to holding the lock for the entire
        // time, as the connection process can take a while.
        let connection = {
            let mut inner = self.inner.write().await;

            if let Some(connection) = inner.remote_connections.get(&origin) {
                return Ok(connection.clone());
            }

            let connection = Connection {
                client: RedapClient::new(
                    connected_origin.clone(),
                    crate::grpc::boxed_redap_grpc_client(tower::ServiceExt::map_err(
                        client_stack.clone(),
                        tonic::Status::from_error,
                    )),
                    Some(crate::ChunkCacheHandle::default()),
                ),
                analytics: Some(crate::ConnectionAnalyticsExporter::from_remote_service(
                    connected_origin.clone(),
                    client_stack,
                )),
                capabilities,
                server_protocol_level,
            };

            inner
                .remote_connections
                .insert(origin.clone(), connection.clone());

            let successful_credentials = successful_credentials.map(|c| c.credentials);

            if successful_credentials != saved_credentials {
                if let Some(successful_token) = successful_credentials {
                    inner
                        .saved_credentials
                        .insert(connected_origin, successful_token);
                } else {
                    inner.saved_credentials.remove(&connected_origin);
                }
            }

            connection
        };

        Ok(connection)
    }

    /// Try connecting with whatever credentials we have available.
    ///
    /// On success returns the configured client stack and the credentials specification that worked.
    #[tracing::instrument(level = "info", skip_all)]
    async fn try_connect_client_stack(
        origin: re_uri::Origin,
        possible_credentials: impl Iterator<Item = SourcedCredentials>,
        client_name: Option<&str>,
        default_connection_pool_size: usize,
    ) -> ApiResult<(ValidatedClientStack, Option<SourcedCredentials>)> {
        let mut first_failed_attempt = None;

        for credentials in possible_credentials {
            let result = Self::connect_and_validate_client_stack(
                origin.clone(),
                Some(credentials.clone()),
                client_name,
                default_connection_pool_size,
            )
            .await;

            match result {
                Ok(validated) => {
                    return Ok((validated, Some(credentials)));
                }

                Err(err) if err.is_client_credentials_error() => {
                    // remember about the first occurrence of this error but continue trying other
                    // tokens
                    if first_failed_attempt.is_none() {
                        first_failed_attempt = Some(err);
                    }
                }

                Err(err) => return Err(err),
            }
        }

        // Everything failed, last ditch effort without a token.
        let result = Self::connect_and_validate_client_stack(
            origin.clone(),
            None,
            client_name,
            default_connection_pool_size,
        )
        .await;

        match result {
            Ok(validated) => Ok((validated, None)),

            // Credential errors matter only when every attempt failed because of credentials.
            Err(err) if err.is_client_credentials_error() => {
                Err(first_failed_attempt.unwrap_or(err))
            }

            Err(err) => Err(err),
        }
    }

    #[tracing::instrument(level = "info", skip_all)]
    async fn connect_and_validate_client_stack(
        origin: re_uri::Origin,
        credentials: Option<SourcedCredentials>,
        client_name: Option<&str>,
        default_connection_pool_size: usize,
    ) -> ApiResult<ValidatedClientStack> {
        // Check the token's allowed hosts before wrapping it in a provider that
        // would blindly attach it to every outgoing request. If the host
        // doesn't match, return a credentials error so the caller can skip
        // this credential and try the next one.
        let host = &origin.host;
        let provider: Option<Arc<dyn re_auth::credentials::CredentialsProvider + Send + Sync>> =
            match credentials.as_ref().map(|c| &c.credentials) {
                Some(Credentials::Token(token)) => {
                    token.for_host(host).map_err(|err| {
                        ApiError::credentials_with_source(
                            &origin,
                            None,
                            ClientCredentialsError::HostMismatch(err),
                            format!("token not allowed for host '{host}'"),
                        )
                    })?;
                    Some(Arc::new(
                        re_auth::credentials::StaticCredentialsProvider::new(token.clone()),
                    ))
                }
                Some(Credentials::Stored) => {
                    // For stored credentials, load the token to check its allowed hosts
                    // before committing to using it.
                    if let Ok(Some(c)) = re_auth::oauth::load_credentials() {
                        c.access_token().jwt().for_host(host).map_err(|err| {
                            ApiError::credentials_with_source(
                                &origin,
                                None,
                                ClientCredentialsError::HostMismatch(err),
                                format!("stored token not allowed for host '{host}'"),
                            )
                        })?;
                    }
                    Some(Arc::new(re_auth::credentials::CliCredentialsProvider::new()))
                }
                None => None,
            };

        let client_stack = crate::grpc::connect_grpc_client(
            origin.clone(),
            provider,
            client_name.map(ToOwned::to_owned),
            default_connection_pool_size,
        )
        .await?;

        let mut grpc_client = crate::grpc::boxed_redap_grpc_client(tower::ServiceExt::map_err(
            client_stack.clone(),
            tonic::Status::from_error,
        ));

        // Call the WhoAmI endpoint to check that authentication is successful. It's ok to do
        // this since we're caching the client, so we're not spamming such a request unnecessarily.
        let request_result = grpc_client.who_am_i(WhoAmIRequest {}).await;

        // TODO(rerun-io/dataplatform#1069): remove the `FindEntries` fallback once all servers
        // have been updated to support the `WhoAmI` endpoint.
        let request_result = match request_result {
            Err(err) if err.code() == Code::Unimplemented => {
                re_log::debug_once!(
                    "Server at {origin} does not support WhoAmI, falling back to FindEntries"
                );
                grpc_client
                    .find_entries(FindEntriesRequest {
                        filter: Some(EntryFilter {
                            id: None,
                            name: None,
                            entry_kind: None,
                            entry_kinds: vec![],
                        }),
                    })
                    .await
                    .map(|_| (ServerCapabilities::unknown(), ProtocolLevel::BASELINE))
            }
            Ok(resp) => {
                let trace_id = crate::extract_trace_id(resp.metadata());
                let re_protos::cloud::v1alpha1::WhoAmIResponse {
                    user_id,
                    can_read,
                    can_write,
                    capabilities,
                    client_deprecation,
                    protocol_level,
                } = resp.into_inner();
                if let Some(client_deprecation) = client_deprecation {
                    re_log::warn_once!("{}", deprecation_warning(&origin, client_deprecation));
                }
                let is_anonymous = user_id.is_none();
                let user_id = user_id.as_deref().unwrap_or("<anonymous>");
                let capabilities =
                    capabilities.map_or_else(ServerCapabilities::unknown, Into::into);
                let server_protocol_level = ProtocolLevel::from(protocol_level);
                re_log::debug_once!(
                    "Connected to {origin}: {user_id}, can_read={can_read}, can_write={can_write}, capabilities={capabilities:?}, protocol_level={server_protocol_level}",
                );
                if !can_read {
                    if is_anonymous {
                        // Anonymous user without read access — treat as a credentials error
                        // so the auth flow is triggered.
                        return Err(ApiError::credentials_with_source(
                            &origin,
                            trace_id,
                            ClientCredentialsError::NotAuthorized,
                            "the server requires authentication for read access",
                        ));
                    }
                    return Err(ApiError::permission_denied(
                        &origin,
                        trace_id,
                        "the server reports that you do not have read access",
                    ));
                }
                Ok((capabilities, server_protocol_level))
            }
            Err(err) => Err(err),
        };

        match request_result {
            Ok((capabilities, server_protocol_level)) => Ok(ValidatedClientStack {
                client_stack,
                capabilities,
                server_protocol_level,
            }),

            // catch unauthenticated errors and forget the token if they happen
            Err(err) if err.code() == Code::Unauthenticated => {
                let trace_id = crate::extract_trace_id(err.metadata());
                if let Some(credentials) = credentials {
                    Err(ApiError::credentials_with_source(
                        &origin,
                        trace_id,
                        ClientCredentialsError::UnauthenticatedBadToken {
                            status: err.into(),
                            credentials,
                        },
                        "unauthenticated: bad token",
                    ))
                } else {
                    Err(ApiError::credentials_with_source(
                        &origin,
                        trace_id,
                        ClientCredentialsError::UnauthenticatedMissingToken(err.into()),
                        "unauthenticated: missing token",
                    ))
                }
            }

            Err(err) => {
                if let Some(cred_error) = err.source().and_then(|s| {
                    s.downcast_ref::<re_auth::credentials::CredentialsProviderError>()
                }) {
                    match cred_error {
                        CredentialsProviderError::SessionExpired => {
                            Err(ApiError::credentials_with_source(
                                &origin,
                                None,
                                ClientCredentialsError::SessionExpired,
                                "session expired",
                            ))
                        }
                        CredentialsProviderError::Custom(_) => {
                            Err(ApiError::credentials_with_source(
                                &origin,
                                None,
                                ClientCredentialsError::RefreshError(err.into()),
                                "refreshing credentials",
                            ))
                        }
                    }
                } else {
                    Err(ApiError::tonic(
                        &origin,
                        err,
                        "verifying connection to server",
                    ))
                }
            }
        }
    }

    /// Dump all tokens for persistence purposes.
    pub fn dump_tokens(&self) -> SerializedTokens {
        wrap_blocking_lock(|| {
            let this = self.inner.blocking_read();
            SerializedTokens {
                tokens_per_origin: this
                    .saved_credentials
                    .iter()
                    .map(|(origin, credentials)| (origin.clone(), credentials.clone()))
                    .collect(),
                fallback_token: this.fallback_token.clone(),
            }
        })
    }

    /// Load tokens from persistence.
    ///
    /// IMPORTANT: This will NOT overwrite any existing tokens, since it is assumed that existing
    /// tokens were explicitly set by the user (e.g. with `--token`).
    pub fn load_tokens(&self, tokens: SerializedTokens) {
        wrap_blocking_lock(|| {
            let mut inner = self.inner.blocking_write();
            for (origin, credentials) in tokens.tokens_per_origin {
                if let Entry::Vacant(e) = inner.saved_credentials.entry(origin.clone()) {
                    e.insert(credentials);
                } else {
                    re_log::trace!("Ignoring token for origin {origin} as it is already set");
                }
            }

            if let Some(fallback_token) = tokens.fallback_token
                && inner.fallback_token.is_none()
            {
                inner.fallback_token = Some(fallback_token);
            }
        });
    }

    /// Clears the chunk and schema caches of every connection.
    pub fn purge_memory(&self) {
        wrap_blocking_lock(|| {
            // Each cache has its own lock, so purging them only needs a read lock on the registry.
            let inner = self.inner.blocking_read();

            #[expect(clippy::iter_over_hash_type)]
            // Every cache is purged, so order isn't important.
            for connection in inner.remote_connections.values() {
                connection.client.purge_memory();
            }
        });
    }
}

/// Wraps code using blocking tokio locks.
///
/// This is required if the calling code is running on an async executor thread, see e.g.
/// [`tokio::sync::RwLock::blocking_write`].
#[inline]
fn wrap_blocking_lock<F, R>(inner: F) -> R
where
    F: FnOnce() -> R,
{
    cfg_select! {
        target_arch = "wasm32" => inner(),
        _ => tokio::task::block_in_place(inner),
    }
}

// ---

/// The tokens of a [`ConnectionRegistry`], in the form that is persisted.
///
/// A persisted token that is not a well-formed JWT is skipped when loading.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SerializedTokens {
    #[serde(with = "credentials_per_origin")]
    tokens_per_origin: Vec<(re_uri::Origin, Credentials)>,

    #[serde(default, deserialize_with = "deserialize_well_formed_token")]
    fallback_token: Option<Jwt>,
}

/// What [`Credentials::Stored`] is persisted as. A token is persisted as its text.
const STORED_CREDENTIALS: &str = "stored";

fn deserialize_well_formed_token<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Jwt>, D::Error> {
    let token: Option<String> = serde::Deserialize::deserialize(deserializer)?;
    Ok(token.and_then(|token| Jwt::try_from(token).ok()))
}

/// Persists each [`Credentials`] as a string, next to its origin.
mod credentials_per_origin {
    use super::{Credentials, Jwt, STORED_CREDENTIALS};

    pub fn serialize<S: serde::Serializer>(
        tokens: &[(re_uri::Origin, Credentials)],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(tokens.iter().map(|(origin, credentials)| {
            let text = match credentials {
                Credentials::Token(jwt) => jwt.as_str(),
                Credentials::Stored => STORED_CREDENTIALS,
            };
            (origin, text)
        }))
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<(re_uri::Origin, Credentials)>, D::Error> {
        let tokens: Vec<(re_uri::Origin, String)> = serde::Deserialize::deserialize(deserializer)?;
        Ok(tokens
            .into_iter()
            .filter_map(|(origin, text)| {
                if text == STORED_CREDENTIALS {
                    Some((origin, Credentials::Stored))
                } else if let Ok(jwt) = Jwt::try_from(text) {
                    Some((origin, Credentials::Token(jwt)))
                } else {
                    re_log::debug!("Failed to parse token for origin {origin}");
                    None
                }
            })
            .collect())
    }
}

// ---

#[cfg(not(target_arch = "wasm32"))]
fn get_token_from_env() -> Option<Jwt> {
    let (name, value) = TOKEN_ENV_VAR.get()?;
    re_auth::Jwt::try_from(value)
        .map_err(|err| {
            re_log::warn_once!("{name} env var is present, but the token is invalid: {err}");
        })
        .ok()
}

#[cfg(target_arch = "wasm32")]
fn get_token_from_env() -> Option<Jwt> {
    None
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{ConnectionRegistry, Credentials};
    use crate::ApiErrorKind;

    #[tokio::test(flavor = "multi_thread")]
    async fn connection_errors_take_precedence_over_credentials_errors() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("should find a free port")
            .port();
        let origin: re_uri::Origin = format!("rerun+http://127.0.0.1:{port}")
            .parse()
            .expect("origin should be valid");

        // A token without `allowed_hosts` is not valid for loopback.
        let token = re_auth::Jwt::try_from(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ4In0.c2ln".to_owned(),
        )
        .expect("token should be well-formed");

        let check = |credentials: Option<Credentials>| {
            let origin = origin.clone();
            async move {
                let registry = ConnectionRegistry::new_without_stored_credentials();
                if let Some(credentials) = &credentials {
                    registry.set_credentials(&origin, credentials.clone());
                }

                let err = registry
                    .connection(origin)
                    .await
                    .expect_err("connection should fail");
                assert_eq!(err.kind, ApiErrorKind::Connection, "{credentials:?}: {err}");
            }
        };

        tokio::join!(check(None), check(Some(Credentials::Token(token))));
    }

    #[test]
    fn persisted_tokens_keep_their_format_and_skip_malformed_tokens() {
        use super::{STORED_CREDENTIALS, SerializedTokens};

        const TOKEN: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.e30.sig";

        let origin = |url: &str| -> re_uri::Origin { url.parse().expect("origin should be valid") };
        let stored = origin("rerun+http://stored.example:1");
        let explicit = origin("rerun+http://explicit.example:2");
        let json = |token: &str| {
            serde_json::json!({
                "tokens_per_origin": [[stored, STORED_CREDENTIALS], [explicit, token]],
                "fallback_token": token,
            })
        };

        let tokens: SerializedTokens =
            serde_json::from_value(json(TOKEN)).expect("tokens should load");
        assert_eq!(
            tokens
                .tokens_per_origin
                .iter()
                .map(|(origin, _)| origin)
                .collect::<Vec<_>>(),
            [&stored, &explicit]
        );
        assert_eq!(
            serde_json::to_value(&tokens).expect("tokens should serialize"),
            json(TOKEN)
        );

        let tokens: SerializedTokens =
            serde_json::from_value(json("malformed")).expect("tokens should load");
        assert_eq!(tokens.tokens_per_origin, [(stored, Credentials::Stored)]);
        assert_eq!(tokens.fallback_token, None);
    }

    /// Only a failure that looks like a wrong host, against a `rerun.io` host without the `api.`
    /// prefix, is retried with the prefix.
    #[test]
    fn api_retry_origin_adds_api_prefix_for_rerun_io_hosts() {
        use crate::ApiError;

        let origin = |url: &str| -> re_uri::Origin { url.parse().expect("origin should be valid") };
        let foo = origin("rerun+https://foo.rerun.io");
        let api_foo = origin("rerun+https://api.foo.rerun.io");

        assert_eq!(
            super::api_retry_origin(&ApiError::connection(&foo, "test")),
            Some(api_foo.clone())
        );
        assert_eq!(
            super::api_retry_origin(&ApiError::tonic(&foo, tonic::Status::unknown("x"), "test")),
            Some(api_foo)
        );
        assert_eq!(
            super::api_retry_origin(&ApiError::tonic(
                &foo,
                tonic::Status::not_found("x"),
                "test"
            )),
            None
        );

        for url in [
            "rerun+https://api.foo.rerun.io",
            "rerun+https://foo.example.com",
            "rerun+https://notrerun.io",
            "rerun+http://127.0.0.1:51234",
        ] {
            assert_eq!(
                super::api_retry_origin(&ApiError::connection(&origin(url), "test")),
                None,
                "{url}"
            );
        }
    }

    /// The warning names the version to upgrade to when the server sends one, and ends with the
    /// server's address.
    #[test]
    fn deprecation_warning_names_the_version_to_upgrade_to() {
        use re_protos::cloud::v1alpha1::ClientDeprecation;

        let origin: re_uri::Origin = "rerun+http://127.0.0.1:51234"
            .parse()
            .expect("origin should be valid");
        let client_version = env!("CARGO_PKG_VERSION");

        let with_version = ClientDeprecation {
            min_non_deprecated_version: Some(re_build_info::CrateVersion::new(0, 45, 0).into()),
        };
        assert_eq!(
            super::deprecation_warning(&origin, with_version),
            format!(
                "The server will stop supporting this version of Rerun ({client_version}). Upgrade to Rerun 0.45.0 or later.\nServer: {origin}"
            )
        );

        let without_version = ClientDeprecation {
            min_non_deprecated_version: None,
        };
        assert_eq!(
            super::deprecation_warning(&origin, without_version),
            format!(
                "The server will stop supporting this version of Rerun ({client_version}). Upgrade to a newer version.\nServer: {origin}"
            )
        );
    }
}
