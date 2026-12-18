//! Python owns the dataset and segment resource handles and their object-oriented API.
//!
//! Handles retain the Python catalog client or Python connection handle so that connection
//! state and credentials stay shared. Delegate high-level operations to
//! [`re_catalog_client::CatalogClient`], with explicit dataset and segment IDs.
//! [`re_redap_client::ConnectionClient`] is the low-level protocol API.
//!
//! NOTE: Existing bindings still call the low-level client directly in some paths.

#![expect(clippy::needless_pass_by_value)] // A lot of arguments to #[pyfunction] need to be by value

mod catalog_client;
mod chunk_indexing_policy;
mod component_columns;
mod connection_handle;
mod dataframe_rendering;
mod datafusion_catalog;
mod dataset_entry;
mod dataset_info;
mod dataset_selection;
mod entry;
mod errors;
mod index_columns;
mod layer;
mod object_store;
mod policy_handle;
mod registration_handle;
mod schema;
mod segment;
mod segment_url_udf;
mod table_entry;
mod table_provider_adapter;
mod type_aliases;
mod unregistration_handle;
mod write_operation;

use errors::{AlreadyExistsError, ChunkNotIndexedError, NotFoundError};
use pyo3::prelude::*;
use re_catalog_client::{BlueprintKind, BlueprintName, RegisteredBlueprint};
use re_protos::cloud::v1alpha1::ext::{
    ASSET_MODE_COMPONENT, ASSET_PROPERTY, ASSET_SEGMENTS_COMPONENT, AssetMode,
};

pub use self::catalog_client::PyCatalogClientInternal;
pub use self::component_columns::{PyComponentColumnDescriptor, PyComponentColumnSelector};
pub(crate) use self::connection_handle::PyConnectionHandle;
pub use self::dataframe_rendering::PyRerunHtmlTable;
pub use self::dataset_entry::PyDatasetEntryInternal;
pub use self::dataset_info::PyDatasetInfoInternal;
pub use self::dataset_selection::{PyDatasetSelectionInternal, parse_content_filter};
pub use self::entry::{PyEntryDetails, PyEntryId, PyEntryKind};
pub use self::errors::to_py_err;
pub use self::index_columns::{PyIndexColumnDescriptor, PyIndexColumnSelector};
pub use self::layer::PyLayerInternal;
pub use self::object_store::{AnyObjectStoreAuthenticator, BearerTokenObjectStoreAuthenticator};
pub use self::policy_handle::PyDatasetPolicyHandleInternal;
pub use self::registration_handle::{PyRegistrationHandleInternal, PyRegistrationIterator};
pub use self::schema::PySchemaInternal;
pub use self::segment::PySegmentInternal;
pub use self::segment_url_udf::PySegmentUrlUdfInternal;
pub use self::table_entry::{PyTableEntryInternal, PyTableInsertModeInternal};
pub use self::table_provider_adapter::PyTableProviderAdapterInternal;
pub use self::type_aliases::{AnyComponentColumn, IndexValuesLike, PyIndexValuesLikeInternal};
pub use self::unregistration_handle::PyUnregistrationHandleInternal;

/// The ID of a blueprint, which is its segment ID in the blueprint dataset, its name, and its kind.
///
/// The name is `None` for a blueprint without a name. The kind is `"recording"` or `"table"`.
type BlueprintFields = (String, Option<String>, &'static str);

fn blueprint_fields(blueprint: RegisteredBlueprint) -> BlueprintFields {
    (
        blueprint.segment_id.to_string(),
        blueprint.name.map(BlueprintName::into_string),
        blueprint.kind.unwrap_or_default().as_str(),
    )
}

/// The [`BlueprintKind`] with this name, or a `ValueError` for any other string.
fn parse_blueprint_kind(input: &str) -> PyResult<BlueprintKind> {
    BlueprintKind::parse(input).ok_or_else(|| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "Unknown blueprint kind {input:?}, expected \"recording\" or \"table\""
        ))
    })
}

/// Register the `rerun.catalog` module.
pub(crate) fn register(_py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyCatalogClientInternal>()?;
    m.add_class::<BearerTokenObjectStoreAuthenticator>()?;

    m.add_class::<PyEntryId>()?;
    m.add_class::<PyEntryKind>()?;
    m.add_class::<PyEntryDetails>()?;
    m.add_class::<PyDatasetEntryInternal>()?;
    m.add_class::<PySegmentInternal>()?;
    m.add_class::<PyDatasetInfoInternal>()?;
    m.add_class::<PyLayerInternal>()?;
    m.add_class::<PyTableEntryInternal>()?;
    m.add_class::<PyTableInsertModeInternal>()?;
    m.add_class::<PyRegistrationHandleInternal>()?;
    m.add_class::<PyUnregistrationHandleInternal>()?;
    m.add_class::<PyDatasetPolicyHandleInternal>()?;
    m.add_class::<write_operation::PyWriteOperationInternal>()?;
    m.add_class::<PyRegistrationIterator>()?;
    m.add_class::<PyTableProviderAdapterInternal>()?;
    m.add_class::<PySegmentUrlUdfInternal>()?;
    m.add_class::<PyDatasetSelectionInternal>()?;
    m.add_class::<PyRerunHtmlTable>()?;

    // schema
    m.add_class::<PySchemaInternal>()?;
    m.add_class::<PyIndexColumnDescriptor>()?;
    m.add_class::<PyIndexColumnSelector>()?;
    m.add_class::<PyComponentColumnDescriptor>()?;
    m.add_class::<PyComponentColumnSelector>()?;
    m.add_class::<chunk_indexing_policy::PyChunkIndexingPolicyInternal>()?;

    // testing
    m.add_function(wrap_pyfunction!(
        catalog_client::_get_write_access_grant,
        m
    )?)?;
    m.add_class::<PyIndexValuesLikeInternal>()?;

    // register exceptions generated with the [`pyo3::create_exception!`] macro
    m.add("NotFoundError", _py.get_type::<NotFoundError>())?;
    m.add("AlreadyExistsError", _py.get_type::<AlreadyExistsError>())?;
    m.add(
        "ChunkNotIndexedError",
        _py.get_type::<ChunkNotIndexedError>(),
    )?;

    // The `asset` property layout, so the SDK writes what `GetAssetsForSegment` reads.
    m.add("ASSET_PROPERTY", ASSET_PROPERTY)?;
    m.add("ASSET_MODE_COMPONENT", ASSET_MODE_COMPONENT)?;
    m.add("ASSET_SEGMENTS_COMPONENT", ASSET_SEGMENTS_COMPONENT)?;
    m.add("ASSET_MODE_OPT_IN", AssetMode::OptIn.as_str())?;
    m.add("ASSET_MODE_OPT_OUT", AssetMode::OptOut.as_str())?;

    Ok(())
}
