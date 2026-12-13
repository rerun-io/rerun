use std::path::PathBuf;
use std::sync::Arc;

use arrow::array::ArrayData;
use arrow::pyarrow::PyArrowType;
use numpy::PyReadonlyArray2;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use re_sdk::EntityPath;
use re_sdk::external::re_importer::{
    JointTransform, JointValueCountMismatch, KinematicTree as _, UrdfTree, urdf_joint_transform,
};
use re_sdk::external::urdf_rs::{Joint, JointType, Link, Mimic};

use crate::chunk_stream::PyLazyChunkStreamInternal;
use crate::kinematic_tree;
use crate::python_bridge::PyRecordingStream;

/// A `.urdf` file loaded into memory (excluding any mesh files).
#[pyclass(name = "_UrdfTreeInternal", module = "rerun_bindings.rerun_bindings")]
pub struct PyUrdfTree(Arc<UrdfTree>);

#[pymethods]
impl PyUrdfTree {
    /// Load the URDF found at `path`.
    #[staticmethod]
    #[pyo3(signature = (path, entity_path_prefix=None, *, frame_prefix=None, static_transform_entity_path=None))]
    #[pyo3(
        text_signature = "(path, entity_path_prefix=None, *, frame_prefix=None, static_transform_entity_path=None)"
    )]
    pub fn from_file_path(
        path: PathBuf,
        entity_path_prefix: Option<String>,
        frame_prefix: Option<String>,
        static_transform_entity_path: Option<String>,
    ) -> PyResult<Self> {
        let mut tree = UrdfTree::from_file_path(path, entity_path_prefix.map(EntityPath::from))
            .map_err(|err| PyRuntimeError::new_err(format!("Failed to load URDF file: {err:#}")))?;
        if let Some(prefix) = frame_prefix {
            tree = tree.with_frame_prefix(prefix);
        }
        if let Some(entity_path) = static_transform_entity_path {
            tree = tree.with_static_transform_entity(entity_path);
        }
        Ok(Self(Arc::new(tree)))
    }

    /// Name of the robot defined in this URDF.
    #[getter]
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// The frame prefix, if set.
    #[getter]
    pub fn frame_prefix(&self) -> Option<&str> {
        self.0.frame_prefix()
    }

    /// Returns the root link of the URDF hierarchy.
    pub fn root_link(&self) -> PyUrdfLink {
        PyUrdfLink(self.0.root().clone())
    }

    /// Iterate over all joints defined in the URDF.
    pub fn joints(&self) -> Vec<PyUrdfJoint> {
        let frame_prefix = self.0.frame_prefix().map(str::to_owned);
        self.0
            .joints()
            .cloned()
            .map(|j| PyUrdfJoint {
                joint: j,
                frame_prefix: frame_prefix.clone(),
            })
            .collect()
    }

    /// Find a joint by name.
    pub fn get_joint_by_name(&self, joint_name: &str) -> Option<PyUrdfJoint> {
        self.0
            .get_joint_by_name(joint_name)
            .cloned()
            .map(|j| PyUrdfJoint {
                joint: j,
                frame_prefix: self.0.frame_prefix().map(str::to_owned),
            })
    }

    /// Returns the link that is the child of the given joint.
    pub fn get_joint_child(&self, joint: &PyUrdfJoint) -> PyUrdfLink {
        PyUrdfLink(self.0.get_joint_child(&joint.joint).clone())
    }

    /// Returns the link with the given name, if it exists.
    pub fn get_link_by_name(&self, link_name: &str) -> Option<PyUrdfLink> {
        self.0.get_link(link_name).cloned().map(PyUrdfLink)
    }

    /// Returns the entity paths for all visual geometries of the given link, if any.
    pub fn get_visual_geometry_paths(&self, link: &PyUrdfLink) -> Vec<String> {
        self.0
            .get_visual_geometries(&link.0)
            .unwrap_or_default()
            .into_iter()
            .map(|(entity_path, _)| entity_path.to_string())
            .collect()
    }

    /// Returns the entity paths for all collision geometries of the given link, if any.
    pub fn get_collision_geometry_paths(&self, link: &PyUrdfLink) -> Vec<String> {
        self.0
            .get_collision_geometries(&link.0)
            .unwrap_or_default()
            .into_iter()
            .map(|(entity_path, _)| entity_path.to_string())
            .collect()
    }

    /// Log the full robot model (geometry + static transforms) to a recording stream.
    ///
    /// Frame IDs respect the tree's `frame_prefix` if set.
    #[pyo3(signature = (recording=None))]
    pub(crate) fn log(&self, recording: Option<&PyRecordingStream>) -> PyResult<()> {
        kinematic_tree::log(self.0.as_ref(), recording)
    }

    /// Return a new lazy stream over all chunks emitted from this URDF tree.
    #[pyo3(signature = (*, include_joint_transforms = true))]
    pub(crate) fn stream(&self, include_joint_transforms: bool) -> PyLazyChunkStreamInternal {
        kinematic_tree::stream(Arc::clone(&self.0) as _, include_joint_transforms)
    }

    /// Compute transform batches from per-row joint name and value arrays.
    #[pyo3(signature = (names, values, *, clamp = false))]
    pub fn compute_joint_transform_batches(
        &self,
        py: Python<'_>,
        names: PyArrowType<ArrayData>,
        values: PyArrowType<ArrayData>,
        clamp: bool,
    ) -> PyResult<Py<PyAny>> {
        kinematic_tree::compute_joint_transform_batches(py, self.0.as_ref(), names, values, clamp)
    }

    fn __repr__(&self) -> String {
        format!("UrdfTree(name={:?})", self.0.name())
    }
}

/// Wrapper around a URDF joint.
#[pyclass(
    name = "_UrdfJointInternal",
    from_py_object,
    module = "rerun_bindings.rerun_bindings"
)]
#[derive(Clone)]
pub struct PyUrdfJoint {
    pub joint: Joint,
    pub frame_prefix: Option<String>,
}

impl PyUrdfJoint {
    fn compute(
        &self,
        values: &[f64],
        clamp: bool,
    ) -> Result<JointTransform, JointValueCountMismatch> {
        Ok(
            urdf_joint_transform::compute_joint_transform_from_values(&self.joint, values, clamp)?
                .with_frame_prefix(self.frame_prefix.as_deref()),
        )
    }
}

#[pymethods]
impl PyUrdfJoint {
    /// Name of the joint.
    #[getter]
    pub fn name(&self) -> &str {
        &self.joint.name
    }

    /// Type of the joint.
    #[getter]
    pub fn joint_type(&self) -> &'static str {
        match self.joint.joint_type {
            JointType::Revolute => "revolute",
            JointType::Continuous => "continuous",
            JointType::Prismatic => "prismatic",
            JointType::Fixed => "fixed",
            JointType::Floating => "floating",
            JointType::Planar => "planar",
            JointType::Spherical => "spherical",
        }
    }

    /// Name of the parent link.
    #[getter]
    pub fn parent_link(&self) -> &str {
        &self.joint.parent.link
    }

    /// Name of the child link.
    #[getter]
    pub fn child_link(&self) -> &str {
        &self.joint.child.link
    }

    /// Axis of the joint.
    #[getter]
    pub fn axis(&self) -> (f64, f64, f64) {
        self.joint.axis.xyz.0.into()
    }

    /// Origin of the joint (translation).
    #[getter]
    pub fn origin_xyz(&self) -> (f64, f64, f64) {
        self.joint.origin.xyz.0.into()
    }

    /// Origin of the joint (rotation in roll, pitch, yaw).
    #[getter]
    pub fn origin_rpy(&self) -> (f64, f64, f64) {
        self.joint.origin.rpy.0.into()
    }

    /// Lower limit of the joint.
    #[getter]
    pub fn limit_lower(&self) -> f64 {
        self.joint.limit.lower
    }

    /// Upper limit of the joint.
    #[getter]
    pub fn limit_upper(&self) -> f64 {
        self.joint.limit.upper
    }

    /// Effort limit of the joint.
    #[getter]
    pub fn limit_effort(&self) -> f64 {
        self.joint.limit.effort
    }

    /// Velocity limit of the joint.
    #[getter]
    pub fn limit_velocity(&self) -> f64 {
        self.joint.limit.velocity
    }

    /// Mimic-tag specification, or `None` if this joint is not a mimic joint.
    #[getter]
    pub fn mimic(&self) -> Option<PyUrdfMimic> {
        self.joint.mimic.clone().map(PyUrdfMimic)
    }

    /// The number of values that pose this joint, e.g. 1 for a revolute joint and 7 for a floating joint.
    #[getter]
    pub fn num_values(&self) -> usize {
        urdf_joint_transform::num_joint_values(&self.joint)
    }

    /// Compute the transform components for this joint at the given values.
    ///
    /// Returns a dict, see [`kinematic_tree::joint_transform_dict`].
    ///
    /// If `clamp` is true, values outside joint limits will be clamped and a warning is generated.
    /// If `clamp` is false (default), values outside limits are used as-is without warnings.
    #[pyo3(signature = (values, clamp = false))]
    #[allow(clippy::needless_pass_by_value)] // PyO3 requires owned Vec for Python list extraction
    pub fn compute_transform(
        &self,
        py: Python<'_>,
        values: Vec<f64>,
        clamp: bool,
    ) -> PyResult<Py<PyAny>> {
        let transform = self
            .compute(&values, clamp)
            .map_err(|err| PyValueError::new_err(err.to_string()))?;
        kinematic_tree::joint_transform_dict(py, transform)
    }

    /// Compute transforms for this joint at each row of `values`, a C-contiguous array of shape `(N, num_values)`.
    ///
    /// Returns a dict, see [`kinematic_tree::joint_transform_columns`].
    #[pyo3(signature = (values, *, clamp = false))]
    #[allow(clippy::needless_pass_by_value)] // PyO3 extracts the array by value
    pub fn compute_transform_columns(
        &self,
        py: Python<'_>,
        values: PyReadonlyArray2<'_, f64>,
        clamp: bool,
    ) -> PyResult<Py<PyAny>> {
        kinematic_tree::joint_transform_columns(py, &values, |values| {
            Ok(self.compute(values, clamp)?)
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "UrdfJoint(name={:?}, type={}, parent={:?}, child={:?})",
            self.joint.name,
            self.joint_type(),
            self.joint.parent.link,
            self.joint.child.link
        )
    }
}

/// URDF `<mimic>` tag: this joint's value is derived from a driver joint.
#[pyclass(
    name = "_UrdfMimicInternal",
    from_py_object,
    module = "rerun_bindings.rerun_bindings"
)]
#[derive(Clone)]
pub struct PyUrdfMimic(pub Mimic);

#[pymethods]
impl PyUrdfMimic {
    /// Name of the driver joint.
    #[getter]
    pub fn joint(&self) -> &str {
        &self.0.joint
    }

    /// Multiplier applied to the driver joint's value.
    ///
    /// Defaults to `1.0` per the URDF spec when the `<mimic>` tag omits `multiplier`.
    #[getter]
    pub fn multiplier(&self) -> f64 {
        self.0.multiplier.unwrap_or(1.0)
    }

    /// Offset added after multiplying the driver joint's value.
    ///
    /// Defaults to `0.0` per the URDF spec when the `<mimic>` tag omits `offset`.
    #[getter]
    pub fn offset(&self) -> f64 {
        self.0.offset.unwrap_or(0.0)
    }

    fn __repr__(&self) -> String {
        format!(
            "UrdfMimic(joint={:?}, multiplier={}, offset={})",
            self.0.joint,
            self.multiplier(),
            self.offset()
        )
    }
}

/// URDF link
#[pyclass(
    name = "_UrdfLinkInternal",
    from_py_object,
    module = "rerun_bindings.rerun_bindings"
)]
#[derive(Clone)]
pub struct PyUrdfLink(pub Link);

#[pymethods]
impl PyUrdfLink {
    /// Name of the link.
    #[getter]
    pub fn name(&self) -> &str {
        &self.0.name
    }

    fn __repr__(&self) -> String {
        format!("UrdfLink(name={:?})", self.0.name)
    }
}

/// Register the `rerun.urdf` module.
pub fn register(_py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyUrdfTree>()?;
    m.add_class::<PyUrdfJoint>()?;
    m.add_class::<PyUrdfMimic>()?;
    m.add_class::<PyUrdfLink>()?;

    Ok(())
}
