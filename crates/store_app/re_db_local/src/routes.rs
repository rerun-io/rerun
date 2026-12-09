//! The regular HTTP routes that we serve next to the gRPC interface.

use std::sync::Arc;

use crate::storage::LocalStorageLocations;

use axum::{
    body::Body,
    extract::{Path, State},
};
use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use futures::StreamExt as _;
use hmac::{Hmac, Mac as _};
use http::{HeaderMap, HeaderValue, StatusCode, header::IF_NONE_MATCH};
use re_protos::cloud::v1alpha1::ext::{ObjectKey, StorageLocationAlias};
use sha2::Sha256;
use tokio::io::AsyncWriteExt as _;

/// Grants have the form `{encoded_claims}.{signature}`.
type Grant = String;

#[derive(serde::Deserialize, serde::Serialize)]
struct UploadClaims {
    storage_location: StorageLocationAlias,
    object_key: String,
    expires_at: jiff::Timestamp,
}

type HmacSha256 = Hmac<Sha256>;

const GRANT_VALIDITY: jiff::SignedDuration = jiff::SignedDuration::from_mins(15);

#[derive(Clone)]
pub(crate) struct WriteAccessGrants {
    verifier: HmacSha256,
    storage_locations: Arc<LocalStorageLocations>,
}

impl WriteAccessGrants {
    pub fn new(storage_locations: Arc<LocalStorageLocations>) -> anyhow::Result<Self> {
        let mut key = hmac::digest::Key::<HmacSha256>::default();
        getrandom::fill(&mut key)
            .map_err(|err| anyhow::anyhow!("failed to generate upload HMAC key: {err}"))?;
        let verifier = HmacSha256::new(&key);

        Ok(Self {
            verifier,
            storage_locations,
        })
    }

    pub async fn issue(
        &self,
        object_key: &ObjectKey,
        storage_location: Option<&StorageLocationAlias>,
    ) -> tonic::Result<re_protos::cloud::v1alpha1::ext::GetWriteAccessGrantResponse> {
        use re_protos::cloud::v1alpha1::ext::{
            AccessGrant, GetWriteAccessGrantResponse, HttpRequest, Redemption, UrlSigning,
        };

        let (alias, dir) = self.storage_locations.writable(storage_location)?;
        // Storage locations are trusted: symlinks within them can redirect writes outside the root.
        let destination = dir.path.join(object_key.to_string());
        if tokio::fs::try_exists(&destination).await.map_err(|err| {
            tonic::Status::internal(format!("failed to check upload destination: {err}"))
        })? {
            return Err(tonic::Status::already_exists(
                "cannot issue write access grant: object already exists",
            ));
        }

        let expires_at = jiff::Timestamp::now()
            .checked_add(GRANT_VALIDITY)
            .map_err(|err| tonic::Status::internal(format!("failed to set grant expiry: {err}")))?;
        let claims = bincode::serialize(&UploadClaims {
            storage_location: alias.clone(),
            object_key: object_key.to_string(),
            expires_at,
        })
        .map_err(|err| tonic::Status::internal(format!("failed to serialize grant: {err}")))?;

        let mut signer = self.verifier.clone();
        signer.update(&claims);
        let signature = signer.finalize().into_bytes();
        let grant = format!(
            "{}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(claims),
            BASE64_URL_SAFE_NO_PAD.encode(signature)
        );

        let path_and_query = format!("/upload/{grant}").parse().map_err(|err| {
            tonic::Status::internal(format!("failed to build upload path: {err}"))
        })?;
        let storage_url = url::Url::from_file_path(destination)
            .map_err(|()| tonic::Status::internal("failed to build storage URL"))?;

        Ok(GetWriteAccessGrantResponse {
            storage_location: Some(alias.clone()),
            storage_url,
            grant: AccessGrant {
                expires_at,
                signing: UrlSigning::Signed,
                redemption: Redemption::HttpRequest(HttpRequest::SameOrigin {
                    method: http::Method::PUT,
                    path_and_query,
                    headers: HeaderMap::from_iter([(IF_NONE_MATCH, HeaderValue::from_static("*"))]),
                }),
            },
        })
    }
}

fn verify_signature(
    verifier: &HmacSha256,
    claims: &[u8],
    signature: &[u8],
) -> Result<(), hmac::digest::MacError> {
    let mut verifier = verifier.clone();
    verifier.update(claims);
    verifier.verify_slice(signature)
}

async fn write_upload(
    storage_dir: &std::path::Path,
    object_key: &ObjectKey,
    body: Body,
) -> Result<(), (StatusCode, String)> {
    let destination_path = storage_dir.join(object_key.to_string());
    let parent = destination_path.parent().ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Upload destination has no parent: {}",
                destination_path.display()
            ),
        )
    })?;
    tokio::fs::create_dir_all(parent).await.map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Failed to create upload directory: {err:#}\nPath: {}",
                parent.display()
            ),
        )
    })?;

    let temporary_file = tempfile::NamedTempFile::new_in(parent).map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Failed to create temporary upload file: {err:#}\nPath: {}",
                parent.display()
            ),
        )
    })?;
    let (file, temporary_path) = temporary_file.keep().map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Failed to retain temporary upload file: {:#}\nPath: {}",
                err.error,
                parent.display()
            ),
        )
    })?;
    let file = tokio::fs::File::from_std(file);

    let result = async {
        write_upload_body(file, body)
            .await
            .map_err(|(status, message)| {
                (
                    status,
                    format!("{message}\nPath: {}", destination_path.display()),
                )
            })?;
        tokio::fs::hard_link(&temporary_path, &destination_path)
            .await
            .map_err(|err| {
                let status = match err.kind() {
                    std::io::ErrorKind::AlreadyExists => StatusCode::PRECONDITION_FAILED,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                (
                    status,
                    format!(
                        "Failed to publish upload: {err:#}\nPath: {}",
                        destination_path.display()
                    ),
                )
            })
    }
    .await;

    if let Err(err) = tokio::fs::remove_file(&temporary_path).await {
        re_log::warn!(%object_key, path = %temporary_path.display(), "Failed to remove temporary upload: {err:#}");
    }

    result
}

async fn write_upload_body(
    mut file: tokio::fs::File,
    body: Body,
) -> Result<(), (StatusCode, String)> {
    let mut body = body.into_data_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                format!("Failed to read upload body: {err:#}"),
            )
        })?;
        file.write_all(&chunk).await.map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to write upload body: {err:#}"),
            )
        })?;
    }

    file.flush().await.map_err(|err| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Failed to flush upload file: {err:#}"),
        )
    })
}

fn upload_error_response((status, message): (StatusCode, String)) -> (StatusCode, String) {
    if status.is_server_error() {
        (status, "Internal server error".to_owned())
    } else {
        (status, message)
    }
}

pub fn write_upload_route(state: WriteAccessGrants) -> axum::routing::MethodRouter {
    axum::routing::put(put_upload)
        .with_state(state)
        .layer(axum::extract::DefaultBodyLimit::disable())
}

#[tracing::instrument(skip_all)]
async fn put_upload(
    State(state): State<WriteAccessGrants>,
    Path(grant): Path<Grant>,
    headers: HeaderMap,
    body: Body,
) -> Result<StatusCode, (StatusCode, String)> {
    let Some((encoded_claims, encoded_signature)) = grant.split_once('.') else {
        return Err((StatusCode::BAD_REQUEST, "Malformed upload grant".to_owned()));
    };

    let decoded_claims = BASE64_URL_SAFE_NO_PAD
        .decode(encoded_claims)
        .map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                format!("Failed to decode upload claims: {err:#}"),
            )
        })?;

    let decoded_signature = BASE64_URL_SAFE_NO_PAD
        .decode(encoded_signature)
        .map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                format!("Failed to decode upload signature: {err:#}"),
            )
        })?;

    verify_signature(&state.verifier, &decoded_claims, &decoded_signature).map_err(|err| {
        (
            StatusCode::FORBIDDEN,
            format!("Invalid upload signature: {err:#}"),
        )
    })?;

    let UploadClaims {
        storage_location,
        object_key,
        expires_at,
    } = bincode::deserialize(&decoded_claims).map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            format!("Failed to deserialize upload claims: {err:#}"),
        )
    })?;
    let object_key = ObjectKey::try_new(object_key).map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            format!("Invalid upload object key: {err:#}"),
        )
    })?;
    if expires_at <= jiff::Timestamp::now() {
        return Err((StatusCode::FORBIDDEN, "Upload grant has expired".to_owned()));
    }

    // The grant authorizes only create-if-absent uploads; clients cannot remove this condition.
    let mut conditions = headers.get_all(IF_NONE_MATCH).iter();
    if conditions.next() != Some(&HeaderValue::from_static("*")) || conditions.next().is_some() {
        return Err((
            StatusCode::FORBIDDEN,
            "Upload requires If-None-Match: *".to_owned(),
        ));
    }

    let (_, dir) = state
        .storage_locations
        .get(Some(&storage_location))
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                "Unknown upload storage location".to_owned(),
            )
        })?;
    write_upload(&dir.path, &object_key, body)
        .await
        .map_err(|err| {
            re_log::warn!(%object_key, status = %err.0, "Upload failed: {}", err.1);
            upload_error_response(err)
        })?;
    Ok(StatusCode::OK)
}

#[cfg(test)]
mod tests {
    use re_protos::cloud::v1alpha1::ext::{HttpRequest, Redemption};

    use super::*;

    fn grants_for(root: &std::path::Path) -> anyhow::Result<WriteAccessGrants> {
        let location = crate::LocalStorageLocation::new("default".parse()?, root.to_owned())
            .map_err(anyhow::Error::msg)?;
        WriteAccessGrants::new(Arc::new(LocalStorageLocations::new(vec![location])?))
    }

    #[tokio::test]
    async fn writes_upload_to_object_key() {
        let storage_dir = tempfile::tempdir().expect("failed to create storage directory");
        let object_key = ObjectKey::try_new("project/recording.rrd").expect("valid object key");

        let grants = grants_for(storage_dir.path()).expect("valid grants");
        let first = grants.issue(&object_key, None).await.expect("first grant");
        let second = grants.issue(&object_key, None).await.expect("second grant");
        let mut requests = Vec::new();
        for response in [first, second] {
            let Redemption::HttpRequest(HttpRequest::SameOrigin {
                path_and_query,
                headers,
                ..
            }) = response.grant.redemption
            else {
                panic!("expected same-origin grant");
            };
            assert_eq!(headers[IF_NONE_MATCH], "*");
            let grant = path_and_query
                .path()
                .strip_prefix("/upload/")
                .expect("upload URL")
                .to_owned();
            requests.push((grant, headers));
        }
        let (grant, headers) = &requests[0];
        // A valid grant cannot authorize an unconditional upload if its required header is omitted or changed.
        for invalid_headers in [
            HeaderMap::new(),
            HeaderMap::from_iter([(IF_NONE_MATCH, HeaderValue::from_static("other"))]),
        ] {
            let (status, _) = put_upload(
                State(grants.clone()),
                Path(grant.clone()),
                invalid_headers,
                Body::from("invalid"),
            )
            .await
            .expect_err("missing or changed condition must fail");
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert!(!storage_dir.path().join(object_key.to_string()).exists());
        }
        let status = put_upload(
            State(grants.clone()),
            Path(grant.clone()),
            headers.clone(),
            Body::from("content"),
        )
        .await
        .expect("upload should succeed");
        assert_eq!(status, StatusCode::OK);

        let (grant, headers) = &requests[1];
        let (status, _) = put_upload(
            State(grants.clone()),
            Path(grant.clone()),
            headers.clone(),
            Body::from("new"),
        )
        .await
        .expect_err("overwriting should fail");
        assert_eq!(status, StatusCode::PRECONDITION_FAILED);

        let contents = tokio::fs::read(storage_dir.path().join("project/recording.rrd"))
            .await
            .expect("failed to read uploaded object");
        assert_eq!(contents, b"content");
        let err = grants
            .issue(&object_key, None)
            .await
            .expect_err("existing object must reject grant");
        assert_eq!(err.code(), tonic::Code::AlreadyExists);
        let default_alias = "default".parse().unwrap();
        assert_eq!(
            grants
                .issue(&object_key, Some(&default_alias))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::AlreadyExists
        );
    }

    #[tokio::test]
    async fn named_grant_writes_to_selected_root() {
        let default = tempfile::tempdir().unwrap();
        let archive = tempfile::tempdir().unwrap();
        let locations = LocalStorageLocations::new(vec![
            crate::LocalStorageLocation::new("default".parse().unwrap(), default.path().into())
                .unwrap(),
            crate::LocalStorageLocation::new("archive".parse().unwrap(), archive.path().into())
                .unwrap(),
        ])
        .unwrap();
        let grants = WriteAccessGrants::new(Arc::new(locations)).unwrap();
        let key = ObjectKey::try_new("runs/a.rrd").unwrap();
        let alias = "archive".parse().unwrap();
        let response = grants.issue(&key, Some(&alias)).await.unwrap();
        let storage_path = response.storage_url.to_file_path().unwrap();
        let Redemption::HttpRequest(HttpRequest::SameOrigin {
            path_and_query,
            headers,
            ..
        }) = response.grant.redemption
        else {
            panic!("expected same-origin grant");
        };
        let grant = path_and_query.path().strip_prefix("/upload/").unwrap();
        put_upload(
            State(grants),
            Path(grant.to_owned()),
            headers,
            Body::from("archive content"),
        )
        .await
        .unwrap();
        assert_eq!(
            storage_path.canonicalize().unwrap(),
            archive.path().join("runs/a.rrd").canonicalize().unwrap()
        );
        assert_eq!(
            tokio::fs::read(archive.path().join("runs/a.rrd"))
                .await
                .unwrap(),
            b"archive content"
        );
        assert!(!default.path().join("runs/a.rrd").exists());
    }

    #[tokio::test]
    async fn read_only_default_refuses_write_grants() {
        let root = tempfile::tempdir().unwrap();
        let default =
            crate::LocalStorageLocation::new("default".parse().unwrap(), root.path().into())
                .unwrap()
                .read_only();
        let locations = LocalStorageLocations::new(vec![default]).unwrap();
        let grants = WriteAccessGrants::new(Arc::new(locations)).unwrap();
        let key = ObjectKey::try_new("a.rrd").unwrap();
        let alias = "default".parse().unwrap();
        for location in [None, Some(&alias)] {
            let err = grants.issue(&key, location).await.unwrap_err();
            assert_eq!(err.code(), tonic::Code::PermissionDenied);
            assert_eq!(err.message(), "storage location 'default' is read-only");
        }
    }

    #[tokio::test]
    async fn unknown_alias_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let grants = grants_for(root.path()).unwrap();
        let key = ObjectKey::try_new("a.rrd").unwrap();
        let alias = "missing".parse().unwrap();
        assert_eq!(
            grants.issue(&key, Some(&alias)).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        assert!(!root.path().join("a.rrd").exists());
    }

    #[tokio::test]
    async fn changing_signed_alias_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let archive = tempfile::tempdir().unwrap();
        let locations = LocalStorageLocations::new(vec![
            crate::LocalStorageLocation::new("default".parse().unwrap(), root.path().into())
                .unwrap(),
            crate::LocalStorageLocation::new("archive".parse().unwrap(), archive.path().into())
                .unwrap(),
        ])
        .unwrap();
        let grants = WriteAccessGrants::new(Arc::new(locations)).unwrap();
        let key = ObjectKey::try_new("a.rrd").unwrap();
        let response = grants.issue(&key, None).await.unwrap();
        let Redemption::HttpRequest(HttpRequest::SameOrigin {
            path_and_query,
            headers,
            ..
        }) = response.grant.redemption
        else {
            panic!("expected same-origin grant");
        };
        let grant = path_and_query.path().strip_prefix("/upload/").unwrap();
        let (encoded, signature) = grant.split_once('.').unwrap();
        let mut claims: UploadClaims =
            bincode::deserialize(&BASE64_URL_SAFE_NO_PAD.decode(encoded).unwrap()).unwrap();
        claims.storage_location = "archive".parse().unwrap();
        let forged = format!(
            "{}.{signature}",
            BASE64_URL_SAFE_NO_PAD.encode(bincode::serialize(&claims).unwrap())
        );
        let (status, _) = put_upload(State(grants), Path(forged), headers, Body::from("forged"))
            .await
            .unwrap_err();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!root.path().join("a.rrd").exists());
        assert!(!archive.path().join("a.rrd").exists());
    }

    #[tokio::test]
    async fn does_not_expose_upload_io_errors() {
        let storage_dir = tempfile::tempdir().expect("failed to create storage directory");
        let parent = storage_dir.path().join("project");
        let grants = grants_for(storage_dir.path()).expect("failed to create grants");
        let grant = grants
            .issue(
                &ObjectKey::try_new("project/recording.rrd").expect("valid object key"),
                None,
            )
            .await
            .expect("failed to issue grant");
        let Redemption::HttpRequest(HttpRequest::SameOrigin { path_and_query, .. }) =
            grant.grant.redemption
        else {
            panic!("expected same-origin HTTP grant");
        };
        let grant = path_and_query
            .path()
            .strip_prefix("/upload/")
            .expect("upload URL")
            .to_owned();

        tokio::fs::write(&parent, b"not a directory")
            .await
            .expect("failed to create blocking file");
        let headers = HeaderMap::from_iter([(IF_NONE_MATCH, HeaderValue::from_static("*"))]);
        let (status, message) =
            put_upload(State(grants), Path(grant), headers, Body::from("content"))
                .await
                .expect_err("upload should fail");
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(message, "Internal server error");
    }

    #[tokio::test]
    async fn reports_body_errors_and_removes_partial_upload() {
        let storage_dir = tempfile::tempdir().expect("failed to create storage directory");
        let object_key = ObjectKey::try_new("recording.rrd").expect("valid object key");
        let body = Body::from_stream(futures::stream::iter([
            Ok(bytes::Bytes::from_static(b"partial")),
            Err(std::io::Error::other("interrupted upload")),
        ]));

        let (status, message) = write_upload(storage_dir.path(), &object_key, body)
            .await
            .expect_err("upload should fail");
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(message.contains("Failed to read upload body"));
        assert!(message.contains("interrupted upload"));
        assert!(!storage_dir.path().join("recording.rrd").exists());
        assert!(
            tokio::fs::read_dir(storage_dir.path())
                .await
                .expect("failed to read storage directory")
                .next_entry()
                .await
                .expect("failed to read storage directory")
                .is_none()
        );
    }

    #[tokio::test]
    async fn rejects_invalid_and_expired_grants() {
        let storage_dir = tempfile::tempdir().expect("failed to create storage directory");
        let grants = grants_for(storage_dir.path()).expect("failed to create grants");
        let object_key = ObjectKey::try_new("recording.rrd").expect("valid object key");
        let grant = grants
            .issue(&object_key, None)
            .await
            .expect("failed to issue grant");
        let Redemption::HttpRequest(HttpRequest::SameOrigin { path_and_query, .. }) =
            grant.grant.redemption
        else {
            panic!("expected same-origin HTTP grant");
        };
        let grant = path_and_query
            .path()
            .strip_prefix("/upload/")
            .expect("upload URL")
            .to_owned();

        let (encoded_claims, _) = grant.split_once('.').expect("grant has signature");
        let invalid_grant = format!(
            "{encoded_claims}.{}",
            BASE64_URL_SAFE_NO_PAD.encode([0_u8; 32])
        );
        let (status, _) = put_upload(
            State(grants.clone()),
            Path(invalid_grant),
            HeaderMap::new(),
            Body::from("content"),
        )
        .await
        .expect_err("invalid grant should be rejected");
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _) = put_upload(
            State(grants.clone()),
            Path("malformed".to_owned()),
            HeaderMap::new(),
            Body::from("content"),
        )
        .await
        .expect_err("malformed grant should be rejected");
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let claims = UploadClaims {
            storage_location: "default".parse().expect("valid alias"),
            object_key: object_key.to_string(),
            expires_at: jiff::Timestamp::now()
                .checked_sub(GRANT_VALIDITY)
                .expect("valid expired timestamp"),
        };
        let claims = bincode::serialize(&claims).expect("failed to serialize claims");
        let mut signer = grants.verifier.clone();
        signer.update(&claims);
        let expired_grant = format!(
            "{}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(&claims),
            BASE64_URL_SAFE_NO_PAD.encode(signer.finalize().into_bytes())
        );
        let (status, _) = put_upload(
            State(grants),
            Path(expired_grant),
            HeaderMap::new(),
            Body::from("content"),
        )
        .await
        .expect_err("expired grant should be rejected");
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!storage_dir.path().join(object_key.to_string()).exists());
    }
}
