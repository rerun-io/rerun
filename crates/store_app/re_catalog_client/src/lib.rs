//! High-level Rust APIs for Rerun catalogs, shared by the SDK and viewer.
//!
//! Consider both the Python SDK (`rerun_py`) and the viewer when adding features so the API serves both well.
//! Keep this crate focused on generally applicable catalog operations rather than single-use helpers.
//!
//! Downstream crates are encouraged to extend `CatalogClient` with their own extension traits.
//! As common needs emerge, those features can be generalized into `re_catalog_client`.
//!
//! Give this crate the same API design and review scrutiny as the crates in `crates/top`, since it may move there in the future.

mod asset;
mod blueprint;
mod dataset;
mod dataset_info;
mod dataset_selection;
mod entry;
mod layer;
mod manifest;
#[cfg(not(target_arch = "wasm32"))]
mod optimized;
mod registration;
mod segment;
mod staging;
mod table;
mod write;
mod write_operation;

use re_async::AsyncRuntimeHandle;
use re_redap_client::{ApiResult, ConnectionClient, ConnectionHandle};

pub use re_protos::cloud::v1alpha1::ext::{
    StorageBucketName, StorageLocation, StorageLocations, StoragePrefix, StorageRegion,
};

pub use self::asset::{
    AssetCoverage, AssetRegistrationError, DEFAULT_ASSET_TASK_TIMEOUT, RegisteredAssets,
    asset_data_source,
};
pub use self::blueprint::{BlueprintName, InvalidBlueprintNameError, RegisteredBlueprint};
pub use self::dataset_info::{DatasetInfo, LayerInfo, TimelineInfo};
pub use self::dataset_selection::{DatasetSelection, SegmentSelection};
pub use self::manifest::{ManifestLayer, ManifestSegment};
pub use self::registration::{RegistrationError, RegistrationHandle, SegmentRegistrationResult};
pub use self::staging::{StageOpt, StagingError};
pub use self::write::{Upload, WriteError, WriteHandle};
pub use self::write_operation::{WriteOperation, WriteOperationError, WriteResult, WriteStatus};
pub use re_protos::cloud::v1alpha1::ext::BlueprintKind;

/// High-level catalog operations backed by a short-lived protocol client per request.
#[derive(Clone, Debug)]
pub struct CatalogClient {
    connection: ConnectionHandle,
    runtime: AsyncRuntimeHandle,
}

impl CatalogClient {
    /// A client for the catalog at the origin of `connection`.
    ///
    /// The application must keep `runtime` running for background writes and cancellation cleanup.
    /// Ordinary async methods run on the caller's executor.
    pub fn new(connection: ConnectionHandle, runtime: AsyncRuntimeHandle) -> Self {
        Self {
            connection,
            runtime,
        }
    }

    /// Access low-level RPCs and shared connection state for this catalog's origin.
    pub fn connection(&self) -> &ConnectionHandle {
        &self.connection
    }

    /// The application-supplied executor for background tasks.
    pub fn runtime(&self) -> &AsyncRuntimeHandle {
        &self.runtime
    }

    /// The server this client talks to.
    pub fn origin(&self) -> &re_uri::Origin {
        self.connection.origin()
    }

    /// Lists storage locations, sorted by alias.
    ///
    /// Does not verify reachability or upload support.
    pub async fn get_storage_locations(&self) -> ApiResult<StorageLocations> {
        self.client().await?.get_storage_locations().await
    }

    /// A short-lived [`ConnectionClient`] for low-level RPCs against this catalog's origin.
    ///
    /// Acquire a new one per request rather than holding on to it.
    pub async fn client(&self) -> ApiResult<ConnectionClient> {
        self.connection.client().await
    }
}
