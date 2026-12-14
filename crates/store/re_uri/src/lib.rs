//! Rerun uses its own URL scheme to access information across the network.
//!
//! The following schemes are supported: `rerun+http://`, `rerun+https://` and
//! `rerun://`, which is an alias for `rerun+https://`. These schemes are then
//! converted on the fly to either `http://` or `https://`. Rerun uses gRPC-based
//! protocols under the hood, which means that the paths (`/catalog`,
//! `/recording/12345`, …) are mapped to gRPC services and methods on the fly.
//!
//! <div class="warning">
//! In most cases locally running instances of Rerun will not have proper TLS
//! configuration. In these cases, the `rerun+http://` scheme can be used. Naturally,
//! this means that the underlying connection will not be encrypted.
//! </div>
//!
//! The following are examples of valid Rerun URIs:
//!
//! ```
//! for uri in [
//!     // Access the Rerun DB server.
//!     "rerun://rerun.io",
//!     "rerun://rerun.io:51234/catalog",
//!     "rerun+http://localhost:51234/catalog",
//!     "rerun+https://localhost:51234/catalog",
//!
//!     // Rerun Relay to send messages to another viewer.
//!     "rerun+http://localhost:51234/relay",
//!
//!     // Links to a dataset on the Rerun DB server.
//!     "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae",
//!
//!     // Links to the assets of a dataset.
//!     "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae/assets",
//!
//!     // Links to a recording within a dataset (optionally with a time selection).
//!     "rerun://127.0.0.1:1234/dataset/1830B33B45B963E7774455beb91701ae?segment_id=sid#time_selection=timeline@1.23s..72s",
//!
//!     // Links to a folder (dataset-name prefix) within the catalog.
//!     "rerun://rerun.io/folder/perception.detection",
//! ] {
//!     assert!(uri.parse::<re_uri::RedapUri>().is_ok());
//! }
//!
//! ```

mod dataset_hierarchy;
mod endpoints;
mod error;
mod fragment;
mod origin;
mod redap_uri;
mod scheme;
mod table_reference;
mod time_selection;

pub use self::dataset_hierarchy::{
    DATASET_HIERARCHY_SEPARATOR, dataset_hierarchy_leaf_name, split_dataset_hierarchy_path,
};
pub use self::endpoints::catalog::CatalogUri;
pub use self::endpoints::dataset::{DatasetResource, DatasetUri};
pub use self::endpoints::entry::EntryUri;
pub use self::endpoints::folder::FolderUri;
pub use self::endpoints::relay::RelayUri;
pub use self::error::Error;
pub use self::fragment::{Fragment, FragmentParseError};
pub use self::origin::Origin;
pub use self::redap_uri::RedapUri;
pub use self::scheme::Scheme;
pub use self::table_reference::TableReference;
pub use self::time_selection::TimeSelection;

pub mod external {
    pub use url;
}

/// The default port of a Rerun Relay.
pub const DEFAULT_RELAY_PORT: u16 = 9876;

// TODO(RR-6696): remove the deprecated `ProxyUri` alias.
/// Renamed to [`RelayUri`].
#[deprecated(since = "0.47.0", note = "renamed to `RelayUri`")]
pub type ProxyUri = RelayUri;

// TODO(RR-6696): remove the deprecated `DEFAULT_PROXY_PORT` alias.
/// Renamed to [`DEFAULT_RELAY_PORT`].
#[deprecated(since = "0.47.0", note = "renamed to `DEFAULT_RELAY_PORT`")]
pub const DEFAULT_PROXY_PORT: u16 = DEFAULT_RELAY_PORT;

/// The default port of a redap server.
pub const DEFAULT_REDAP_PORT: u16 = 51234;
