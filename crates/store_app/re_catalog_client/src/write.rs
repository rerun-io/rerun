//! Upload and registration lifecycle for finite RRD sources.

use std::path::PathBuf;
use std::time::Duration;

use re_async::AsyncReadAt;
use re_log_types::{EntryId, StoreId, StoreKind};
use re_protos::cloud::v1alpha1::ext::{
    DataSource, DataSourceKind, InvalidObjectKeyError, ObjectKey, StorageLocationAlias,
};
use re_protos::common::v1alpha1::ext::{DatasetKind, IfDuplicateBehavior, SegmentId};
use re_redap_client::ApiError;
use re_types_core::LayerName;

use crate::registration::{check_segment_id_override, check_server_level_for_store_id};
use crate::{CatalogClient, RegistrationError, RegistrationHandle, StagingError};

/// An uploaded RRD whose registration may still be running.
#[must_use = "registration continues asynchronously; wait for it"]
#[derive(Clone, Debug)]
pub struct WriteHandle {
    /// The dataset the segments are registered into.
    ///
    /// For assets and blueprints this is the asset or blueprint dataset, not the dataset passed
    /// to the write call.
    pub dataset_id: EntryId,

    /// The uploaded object's URL, retained even if no new segments are registered.
    pub storage_url: url::Url,

    /// Alias confirmed by the upload grant, if the server reports one.
    // TODO(RR-6379): Require an alias once deployments without keychains are retired.
    pub storage_location: Option<StorageLocationAlias>,

    registration: RegistrationHandle,
}

impl WriteHandle {
    /// The ids of the segments being registered, in submission order.
    ///
    /// These are known before registration finishes.
    pub fn segment_ids(&self) -> impl Iterator<Item = &SegmentId> {
        self.registration
            .descriptors()
            .iter()
            .map(|descriptor| &descriptor.segment_id)
    }

    /// Wait for the uploaded RRD to be registered.
    pub async fn wait(&self, timeout: Duration) -> Result<Vec<SegmentId>, RegistrationError> {
        self.registration.wait(timeout).await
    }
}

/// What a write uploads from its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Upload {
    /// The source bytes unchanged. A multi-store RRD stays multi-store.
    ///
    /// The server picks the store to register out of the uploaded object.
    Verbatim,

    /// The registered store alone, re-encoded with the object-store optimization profile.
    ///
    /// Other stores and input control messages are not uploaded.
    /// Requires an RRD footer. Run `rerun rrd migrate <path>` on footerless files first.
    /// Not supported on web.
    Optimized,
}

/// A failure uploading or registering an RRD.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("invalid RRD for catalog write: {0}")]
    InvalidRrd(#[source] Box<dyn std::error::Error + Send + Sync>),

    #[error("failed to prepare RRD for upload: {0}")]
    Prepare(#[source] Box<dyn std::error::Error + Send + Sync>),

    #[error("failed to create an upload key: {0}")]
    Key(#[source] InvalidObjectKeyError),

    #[error("failed to open source: {source}\nFile path: {}", .path.display())]
    Open {
        #[source]
        source: std::io::Error,
        path: PathBuf,
    },

    #[error(
        "failed to register uploaded RRD: {source}\nDataset: {dataset_id}\nStaged URL: {storage_url}"
    )]
    Register {
        dataset_id: EntryId,
        storage_url: url::Url,

        #[source]
        source: Box<ApiError>,
    },

    #[error("failed to resolve {} for write: {source}\nDataset: {dataset_id}", kind.name())]
    ResolveDataset {
        dataset_id: EntryId,
        kind: DatasetKind,

        #[source]
        source: Box<ApiError>,
    },

    #[error("failed to upload: {0}")]
    Upload(#[source] StagingError),

    #[error("cannot write with a segment id: {0}")]
    SegmentIdOverride(#[source] Box<ApiError>),

    /// The server could not be asked to register `store_id` out of an [`Upload::Verbatim`] object.
    #[error(
        "cannot register a named store without optimizing the upload: {source}\nStore: {store_id}"
    )]
    NameStore {
        store_id: StoreId,

        #[source]
        source: Box<ApiError>,
    },

    /// `store_id` is not of the kind that the target dataset registers, which is `expected`.
    #[error(
        "cannot register store {store_id}: the target dataset registers stores of kind {expected}"
    )]
    StoreKindMismatch {
        store_id: StoreId,
        expected: StoreKind,
    },
}

impl WriteError {
    fn name_store(store_id: &StoreId, source: ApiError) -> Self {
        Self::NameStore {
            store_id: store_id.clone(),
            source: Box::new(source),
        }
    }

    fn register(dataset_id: EntryId, storage_url: &url::Url, source: ApiError) -> Self {
        Self::Register {
            dataset_id,
            storage_url: storage_url.clone(),
            source: Box::new(source),
        }
    }
}

/// The directory of a storage location that holds uploaded files, next to `__tables__`.
const FILES_DIR: &str = "__files__";

/// Generate a fresh object key relative to catalog storage.
///
/// Keys follow `__files__/{storage_prefix}/{write_id}.{extension}`.
/// Fails only if the prefix leaves too little room for the write ID within [`ObjectKey::MAX_LEN`].
///
/// Each call generates a new write ID, so replacing a catalog layer need not overwrite
/// an object referenced by an earlier registration.
fn new_write_key(
    storage_prefix: Option<&ObjectKey>,
    extension: &str,
) -> Result<ObjectKey, WriteError> {
    let write_id = re_tuid::Tuid::new();
    let key = match storage_prefix {
        None => format!("{FILES_DIR}/{write_id}.{extension}"),
        Some(prefix) => format!("{FILES_DIR}/{prefix}/{write_id}.{extension}"),
    };
    ObjectKey::try_new(key).map_err(WriteError::Key)
}

impl CatalogClient {
    /// Upload a local RRD file and submit its recordings for registration.
    ///
    /// Generates a fresh `__files__/{storage_prefix}/{write_id}.rrd` key in catalog storage.
    /// Keep the file unchanged until the upload finishes.
    /// See [`Self::write_segment`] for `store_kind`, `store_id` and `segment_id`.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn write_segment_path(
        &self,
        dataset_id: EntryId,
        store_kind: StoreKind,
        path: PathBuf,
        store_id: Option<StoreId>,
        upload: Upload,
        storage_prefix: Option<&ObjectKey>,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, Box<WriteError>> {
        let file =
            std::fs::File::open(&path).map_err(|source| WriteError::Open { source, path })?;
        self.write_segment(
            dataset_id,
            store_kind,
            file,
            store_id,
            upload,
            storage_prefix,
            storage_location,
            layer,
            segment_id,
            on_duplicate,
        )
        .await
        .map_err(Box::new)
    }

    /// Upload an RRD and submit its recordings for registration.
    ///
    /// Generates a fresh `__files__/{storage_prefix}/{write_id}.rrd` key in catalog storage.
    /// Dropping the future stops local work but does not cancel submitted registration.
    /// Wait on the returned handle to confirm registration.
    ///
    /// `store_kind` must be the kind of store that the dataset registers, which is
    /// [`DatasetKind::store_kind`](re_protos::common::v1alpha1::ext::DatasetKind::store_kind).
    /// It is not checked against the dataset: [`Upload::Optimized`] uploads a store of that kind,
    /// which a dataset of another kind then fails to register.
    ///
    /// With `store_id`, that store of the source is registered instead of the first one of
    /// `store_kind`.
    /// A store of another kind is refused before the upload.
    /// [`Upload::Optimized`] finds the store before the upload, and fails if the source does not
    /// hold it.
    /// [`Upload::Verbatim`] names it to the server in [`DataSource::store_id`], whose server
    /// requirement is checked before the upload. A store that the source does not hold then
    /// fails registration, which leaves the uploaded object in catalog storage.
    ///
    /// With `segment_id`, the recording is registered as that segment instead of its recording
    /// id, which requires a server advertising
    /// [`re_protos::capabilities::CATALOG_WRITE_SEGMENT_ID_OVERRIDE`].
    pub async fn write_segment(
        &self,
        dataset_id: EntryId,
        store_kind: StoreKind,
        source: impl AsyncReadAt + 'static,
        store_id: Option<StoreId>,
        upload: Upload,
        storage_prefix: Option<&ObjectKey>,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, WriteError> {
        let key = new_write_key(storage_prefix, "rrd")?;
        self.upload_and_register(
            dataset_id,
            source,
            store_id,
            upload,
            store_kind,
            key,
            storage_location,
            layer,
            segment_id,
            on_duplicate,
        )
        .await
    }

    /// Upload a local RBL file to the dataset's blueprint dataset.
    ///
    /// Generates a fresh `__files__/{storage_prefix}/{write_id}.rbl` key in catalog storage.
    /// This does not change the dataset's default blueprints.
    /// Keep the file unchanged until the upload finishes.
    /// See [`Self::write_segment`] for `store_id` and `segment_id`.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn write_blueprint_path(
        &self,
        dataset_id: EntryId,
        path: PathBuf,
        store_id: Option<StoreId>,
        upload: Upload,
        storage_prefix: Option<&ObjectKey>,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, Box<WriteError>> {
        let file =
            std::fs::File::open(&path).map_err(|source| WriteError::Open { source, path })?;
        self.write_blueprint(
            dataset_id,
            file,
            store_id,
            upload,
            storage_prefix,
            storage_location,
            layer,
            segment_id,
            on_duplicate,
        )
        .await
        .map_err(Box::new)
    }

    /// Upload an RBL to the dataset's blueprint dataset and submit registration.
    ///
    /// Generates a fresh `__files__/{storage_prefix}/{write_id}.rbl` key in catalog storage.
    /// This does not change the dataset's default blueprints.
    /// Wait on the returned handle to confirm registration.
    /// See [`Self::write_segment`] for `store_id` and `segment_id`.
    pub async fn write_blueprint(
        &self,
        dataset_id: EntryId,
        source: impl AsyncReadAt + 'static,
        store_id: Option<StoreId>,
        upload: Upload,
        storage_prefix: Option<&ObjectKey>,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, WriteError> {
        let key = new_write_key(storage_prefix, "rbl")?;
        let blueprint_dataset = self
            .read_dataset(dataset_id)
            .await
            .and_then(|dataset| {
                dataset.dataset_details.blueprint_dataset.ok_or_else(|| {
                    ApiError::invalid_arguments(
                        self.origin(),
                        "a blueprint dataset is not configured for this dataset",
                    )
                })
            })
            .map_err(|source| WriteError::ResolveDataset {
                dataset_id,
                kind: DatasetKind::Blueprint,
                source: Box::new(source),
            })?;
        self.upload_and_register(
            blueprint_dataset,
            source,
            store_id,
            upload,
            StoreKind::Blueprint,
            key,
            storage_location,
            layer,
            segment_id,
            on_duplicate,
        )
        .await
    }

    /// Upload a local RRD file to the dataset's asset dataset.
    ///
    /// Generates a fresh `__files__/{storage_prefix}/{write_id}.rrd` key in catalog storage.
    /// This preserves existing asset coverage; new assets apply to every segment.
    /// Keep the file unchanged until the upload finishes.
    /// See [`Self::write_segment`] for `store_id` and `segment_id`.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn write_asset_path(
        &self,
        dataset_id: EntryId,
        path: PathBuf,
        store_id: Option<StoreId>,
        upload: Upload,
        storage_prefix: Option<&ObjectKey>,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, Box<WriteError>> {
        let file =
            std::fs::File::open(&path).map_err(|source| WriteError::Open { source, path })?;
        self.write_asset(
            dataset_id,
            file,
            store_id,
            upload,
            storage_prefix,
            storage_location,
            layer,
            segment_id,
            on_duplicate,
        )
        .await
        .map_err(Box::new)
    }

    /// Upload an RRD to the dataset's asset dataset and submit registration.
    ///
    /// Generates a fresh `__files__/{storage_prefix}/{write_id}.rrd` key in catalog storage.
    /// This preserves existing asset coverage; new assets apply to every segment.
    /// Wait on the returned handle to confirm registration.
    /// See [`Self::write_segment`] for `store_id` and `segment_id`.
    pub async fn write_asset(
        &self,
        dataset_id: EntryId,
        source: impl AsyncReadAt + 'static,
        store_id: Option<StoreId>,
        upload: Upload,
        storage_prefix: Option<&ObjectKey>,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, WriteError> {
        let key = new_write_key(storage_prefix, "rrd")?;
        let asset_dataset = self
            .ensure_asset_dataset(dataset_id)
            .await
            .map_err(|source| WriteError::ResolveDataset {
                dataset_id,
                kind: DatasetKind::Asset,
                source: Box::new(source),
            })?;
        self.upload_and_register(
            asset_dataset,
            source,
            store_id,
            upload,
            StoreKind::Recording,
            key,
            storage_location,
            layer,
            segment_id,
            on_duplicate,
        )
        .await
    }

    async fn upload_and_register(
        &self,
        dataset_id: EntryId,
        source: impl AsyncReadAt + 'static,
        store_id: Option<StoreId>,
        upload: Upload,
        kind: StoreKind,
        key: ObjectKey,
        storage_location: Option<StorageLocationAlias>,
        layer: LayerName,
        segment_id: Option<SegmentId>,
        on_duplicate: IfDuplicateBehavior,
    ) -> Result<WriteHandle, WriteError> {
        if let Some(store_id) = &store_id
            && store_id.kind() != kind
        {
            return Err(WriteError::StoreKindMismatch {
                store_id: store_id.clone(),
                expected: kind,
            });
        }

        // An optimized upload holds the selected store alone, which leaves the server none to pick.
        let registered_store_id = match upload {
            Upload::Verbatim => store_id.clone(),
            Upload::Optimized => None,
        };

        // Checked before uploading, so a field that the server does not support leaves no
        // orphaned object.
        if segment_id.is_some() {
            let connection = self.connection().connection().await;
            connection
                .and_then(|connection| check_segment_id_override(&connection))
                .map_err(|err| WriteError::SegmentIdOverride(Box::new(err)))?;
        }
        if let Some(store_id) = &registered_store_id {
            let connection = self.connection().connection().await;
            connection
                .and_then(|connection| check_server_level_for_store_id(&connection))
                .map_err(|source| WriteError::name_store(store_id, source))?;
        }

        let (staged_url, storage_location) = match upload {
            Upload::Verbatim => self.stage(key, source, storage_location).await,
            #[cfg(not(target_arch = "wasm32"))]
            Upload::Optimized => {
                let file =
                    crate::optimized::optimize_for_upload(&self.runtime, source, kind, store_id)
                        .await?;
                self.stage(key, file, storage_location).await
            }
            // TODO(RR-6602): Use OPFS temporary files to support optimized uploads on web.
            #[cfg(target_arch = "wasm32")]
            Upload::Optimized => {
                return Err(WriteError::Prepare(
                    format!(
                        "optimizing a {kind} store for upload is not supported on web: {store_id:?}"
                    )
                    .into(),
                ));
            }
        }
        .map_err(WriteError::Upload)?;
        let source = DataSource {
            storage_url: staged_url.clone(),
            is_prefix: false,
            layer,
            kind: DataSourceKind::Rrd,
            object_store_config: None,
            storage_location: storage_location.clone(),
            store_id: registered_store_id,
            segment_id_override: segment_id,
        };
        let registration = self
            .register_with_dataset(dataset_id, vec![source], on_duplicate)
            .await
            .map_err(|source| WriteError::register(dataset_id, &staged_url, source))?;
        Ok(WriteHandle {
            dataset_id,
            storage_url: staged_url,
            storage_location,
            registration,
        })
    }
}
