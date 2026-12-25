use std::str::FromStr as _;

use pyo3::exceptions::PyTypeError;
use pyo3::{Py, PyErr, PyResult, Python, pyclass, pymethods};
use re_log_types::EntryId;
use re_protos::cloud::v1alpha1::ext;
use re_protos::cloud::v1alpha1::ext::EntryDetails;
use re_protos::cloud::v1alpha1::{EntryFilter, EntryKind};

use crate::catalog::PyCatalogClientInternal;
use crate::catalog::errors::NotFoundError;

/// A unique identifier for an entry in the catalog.
#[pyclass(
    eq,
    from_py_object,
    name = "EntryId",
    module = "rerun_bindings.rerun_bindings"
)]
#[derive(Clone, PartialEq, Eq)]
pub struct PyEntryId {
    pub id: EntryId,
}

#[pymethods]
impl PyEntryId {
    /// Create a new `EntryId` from a string.
    #[new]
    #[pyo3(text_signature = "(self, id)")]
    pub fn new(id: String) -> PyResult<Self> {
        Ok(Self {
            id: re_tuid::Tuid::from_str(id.as_str())
                .map_err(|err| PyTypeError::new_err(format!("invalid Tuid: {err}")))?
                .into(),
        })
    }

    /// Entry id as a string.
    pub fn __str__(&self) -> String {
        self.id.to_string()
    }

    /// Return the raw 16-byte representation.
    pub fn as_bytes<'py>(&self, py: Python<'py>) -> pyo3::Bound<'py, pyo3::types::PyBytes> {
        pyo3::types::PyBytes::new(py, &self.id.id.as_bytes())
    }
}

impl From<EntryId> for PyEntryId {
    fn from(id: EntryId) -> Self {
        Self { id }
    }
}

// ---

/// The kinds of entries that can be stored in the catalog.
#[pyclass(
    name = "EntryKind",
    from_py_object,
    eq,
    eq_int,
    module = "rerun_bindings.rerun_bindings"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::EnumIter)]
pub enum PyEntryKind {
    #[pyo3(name = "DATASET")]
    Dataset = 1,

    #[pyo3(name = "DATASET_VIEW")]
    DatasetView = 2,

    #[pyo3(name = "TABLE")]
    Table = 3,

    #[pyo3(name = "TABLE_VIEW")]
    TableView = 4,

    #[pyo3(name = "BLUEPRINT_DATASET")]
    BlueprintDataset = 5,

    #[pyo3(name = "ASSET_DATASET")]
    AssetDataset = 6,
}

#[pymethods]
impl PyEntryKind {
    // This allows for EntryType.DATASET syntax in Python
    #[classattr]
    pub const DATASET: Self = Self::Dataset;

    #[classattr]
    pub const DATASET_VIEW: Self = Self::DatasetView;

    #[classattr]
    pub const TABLE: Self = Self::Table;

    #[classattr]
    pub const TABLE_VIEW: Self = Self::TableView;
}

impl TryFrom<EntryKind> for PyEntryKind {
    type Error = PyErr;

    fn try_from(value: EntryKind) -> Result<Self, Self::Error> {
        match value {
            EntryKind::Unspecified => Err(PyTypeError::new_err("EntryType is unspecified")),
            EntryKind::Dataset => Ok(Self::Dataset),
            EntryKind::DatasetView => Ok(Self::DatasetView),
            EntryKind::Table => Ok(Self::Table),
            EntryKind::TableView => Ok(Self::TableView),
            EntryKind::BlueprintDataset => Ok(Self::BlueprintDataset),
            EntryKind::AssetDataset => Ok(Self::AssetDataset),
        }
    }
}

impl From<PyEntryKind> for EntryKind {
    fn from(value: PyEntryKind) -> Self {
        match value {
            PyEntryKind::Dataset => Self::Dataset,
            PyEntryKind::DatasetView => Self::DatasetView,
            PyEntryKind::Table => Self::Table,
            PyEntryKind::TableView => Self::TableView,
            PyEntryKind::BlueprintDataset => Self::BlueprintDataset,
            PyEntryKind::AssetDataset => Self::AssetDataset,
        }
    }
}

// ---

#[pyclass(
    name = "EntryDetailsInternal",
    module = "rerun_bindings.rerun_bindings"
)]
pub struct PyEntryDetails(pub EntryDetails);

#[pymethods]
impl PyEntryDetails {
    #[getter]
    fn id(&self) -> PyEntryId {
        self.0.id.into()
    }

    #[getter]
    fn name(&self) -> &str {
        self.0.name.as_str()
    }

    /// The entry's kind.
    #[getter]
    pub fn kind(&self) -> PyResult<PyEntryKind> {
        self.0.kind.try_into()
    }

    /// The entry's creation date and time.
    #[getter]
    pub fn created_at(&self) -> jiff::Timestamp {
        self.0.created_at
    }

    /// The entry's last updated date and time.
    #[getter]
    pub fn updated_at(&self) -> jiff::Timestamp {
        self.0.updated_at
    }
}

// ---

pub fn set_entry_name(
    py: Python<'_>,
    name: String,
    entry_details: &mut EntryDetails,
    client: &Py<PyCatalogClientInternal>,
) -> PyResult<()> {
    let entry_id = entry_details.id;
    let connection = client.borrow_mut(py).connection().clone();

    let entry_name = re_protos::EntryName::new(name)
        .map_err(|err| pyo3::exceptions::PyValueError::new_err(err.to_string()))?;
    let entry_details_update = ext::EntryDetailsUpdate {
        name: Some(entry_name),
    };

    let updated_entry_details = connection.update_entry(py, entry_id, entry_details_update)?;
    *entry_details = updated_entry_details;

    Ok(())
}

/// Fetch the latest [`EntryDetails`] for `entry_details.id` and replace the cached snapshot.
pub fn refresh_entry_details(
    py: Python<'_>,
    entry_details: &mut EntryDetails,
    client: &Py<PyCatalogClientInternal>,
) -> PyResult<()> {
    let entry_id = entry_details.id;
    let kind = entry_details.kind;
    let connection = client.borrow(py).connection().clone();

    // Asset datasets are omitted from kind-less `FindEntries` results, so the kind must be explicit.
    let entries = connection.find_entries(
        py,
        EntryFilter::new()
            .with_id(entry_id)
            .with_entry_kinds([kind]),
    )?;

    let Some(fresh) = entries.into_iter().find(|details| details.id == entry_id) else {
        return Err(NotFoundError::new_err(format!(
            "No entry found with id {entry_id}"
        )));
    };

    *entry_details = fresh;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_entry_kind_and_py_entry_kind_have_same_representation() {
        use strum::IntoEnumIterator as _;

        for kind in PyEntryKind::iter() {
            let entry_kind: EntryKind = kind.into();
            assert_eq!(
                kind as i32, entry_kind as i32,
                "Mismatched numerical representation for kind: {kind:?}",
            );
        }
    }
}
