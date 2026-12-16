//! Rerun importer and utilities for URDF files.

pub mod joint_transform;
#[cfg(feature = "mcap")]
mod robot_description_parser;
mod urdf_tree;
// Only consumed by importer_mcap's `robot_description` topic decoding.
#[cfg(feature = "mcap")]
pub(crate) use robot_description_parser::build_urdf_chunks_from_xml;
pub use urdf_tree::UrdfTree;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use crossbeam::channel::Sender;
use re_chunk::{Chunk, ChunkBuilder, ChunkId, EntityPath, RowId, TimePoint};
use re_sdk_types::archetypes::{Asset3D, CoordinateFrame, InstancePoses3D, Transform3D};
use re_sdk_types::components::Color;
use re_sdk_types::encodings::{Rgba32, Vec3D};
use re_sdk_types::external::glam;
use re_sdk_types::{Component as _, ComponentDescriptor};
use urdf_rs::{Geometry, Joint, Vec3, Vec4};

use crate::kinematic_tree::{emit_archetype, emit_static_transforms_batch};
use crate::{ImportedData, Importer, ImporterError, KinematicTree as _};

fn is_urdf_file(path: impl AsRef<Path>) -> bool {
    path.as_ref()
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("urdf"))
}

fn emit_chunk_builder(emit: &mut dyn FnMut(Chunk), chunk: ChunkBuilder) -> anyhow::Result<()> {
    emit(chunk.build()?);
    Ok(())
}

/// An [`Importer`] for [URDF](https://en.wikipedia.org/wiki/URDF) (Unified Robot Description Format),
/// common in ROS.
pub struct UrdfImporter;

impl Importer for UrdfImporter {
    fn name(&self) -> crate::ImporterName {
        "rerun.importers.Urdf".to_owned()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn import_from_path(
        &self,
        settings: &crate::ImporterSettings,
        filepath: std::path::PathBuf,
        tx: Sender<ImportedData>,
    ) -> Result<(), crate::ImporterError> {
        if !is_urdf_file(&filepath) {
            return Err(ImporterError::Incompatible(filepath));
        }

        re_tracing::profile_function!(filepath.display().to_string());

        let robot = urdf_rs::read_file(&filepath)
            .with_context(|| format!("Path: {}", filepath.display()))?;

        let store_id = settings.opened_store_id_or_recommended();
        let mut send_error = None;
        let mut emit = |chunk| {
            if send_error.is_none() {
                send_error = re_quota_channel::send_crossbeam(
                    &tx,
                    ImportedData::Chunk {
                        importer_name: Self.name(),
                        store_id: store_id.clone(),
                        chunk,
                    },
                )
                .err();
            }
        };

        emit_robot(
            &mut emit,
            robot,
            filepath.parent().map(|path| path.to_path_buf()),
            settings.entity_path_prefix.as_ref(),
            &settings.timepoint.clone().unwrap_or(TimePoint::STATIC),
            true,
        )
        .with_context(|| "Failed to load URDF file!")?;

        if let Some(err) = send_error {
            return Err(anyhow::anyhow!(err.to_string()).into());
        }

        Ok(())
    }

    fn import_from_file_contents(
        &self,
        settings: &crate::ImporterSettings,
        filepath: std::path::PathBuf,
        contents: std::borrow::Cow<'_, [u8]>,
        tx: Sender<ImportedData>,
    ) -> Result<(), crate::ImporterError> {
        if !is_urdf_file(&filepath) {
            return Err(ImporterError::Incompatible(filepath));
        }

        re_tracing::profile_function!(filepath.display().to_string());

        let robot = urdf_rs::read_from_string(&String::from_utf8_lossy(&contents))
            .with_context(|| format!("Path: {}", filepath.display()))?;

        let store_id = settings.opened_store_id_or_recommended();
        let mut send_error = None;
        let mut emit = |chunk| {
            if send_error.is_none() {
                send_error = re_quota_channel::send_crossbeam(
                    &tx,
                    ImportedData::Chunk {
                        importer_name: Self.name(),
                        store_id: store_id.clone(),
                        chunk,
                    },
                )
                .err();
            }
        };

        emit_robot(
            &mut emit,
            robot,
            filepath.parent().map(|path| path.to_path_buf()),
            settings.entity_path_prefix.as_ref(),
            &settings.timepoint.clone().unwrap_or(TimePoint::STATIC),
            true,
        )
        .with_context(|| "Failed to load URDF file!")?;

        if let Some(err) = send_error {
            return Err(anyhow::anyhow!(err.to_string()).into());
        }

        Ok(())
    }
}

pub(crate) fn emit_robot(
    emit: &mut dyn FnMut(Chunk),
    robot: urdf_rs::Robot,
    urdf_dir: Option<PathBuf>,
    entity_path_prefix: Option<&EntityPath>,
    timepoint: &TimePoint,
    include_joint_transforms: bool,
) -> anyhow::Result<()> {
    let urdf_tree = UrdfTree::new(robot, urdf_dir, entity_path_prefix.cloned())
        .with_context(|| "Failed to build URDF tree!")?;

    urdf_tree.emit(emit, timepoint, include_joint_transforms)
}

/// Describes why loading a ROS resource failed.
#[derive(Debug, Ord, PartialOrd, Eq, PartialEq, thiserror::Error)]
enum RosResourceError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("Could not resolve package URI using `ROS_PACKAGE_PATH` or `AMENT_PREFIX_PATH`")]
    PackageUriResolution,

    #[cfg(not(target_arch = "wasm32"))]
    #[error("No root directory set for URDF")]
    MissingRootDirectory,

    #[cfg(target_arch = "wasm32")]
    #[error("Loading ROS resources is not supported in WebAssembly")]
    UnsupportedInWasm,

    #[cfg(not(target_arch = "wasm32"))]
    #[error("{0}")]
    Other(String),
}

/// Tracks affected ROS resource paths per error for summary warnings.
#[derive(Default)]
struct RosResourceErrorTracker {
    paths_per_error: BTreeMap<RosResourceError, BTreeSet<String>>,
}

impl RosResourceErrorTracker {
    /// Adds a ROS resource-loading failure and records its resource path.
    fn add(&mut self, err: RosResourceError, resource_path: &str) {
        self.paths_per_error
            .entry(err)
            .or_default()
            .insert(resource_path.to_owned());
    }

    /// Formats one warning message for each collected error.
    ///
    /// Details are listed on lines starting with `- …` to show up in a details dropdown in the viewer
    /// (see [`re_error::StructuredError::parse`]).
    fn summaries(&self) -> Vec<String> {
        self.paths_per_error
            .iter()
            .map(|(error, resource_paths)| {
                let mut paths = String::new();
                for resource_path in resource_paths {
                    write!(paths, "\n- {resource_path}").ok();
                }
                format!("{error} ({}x){paths}", resource_paths.len())
            })
            .collect()
    }

    /// Logs one warning for each collected error.
    fn log_summaries(&self) {
        for summary in self.summaries() {
            re_log::warn!("{summary}");
        }
    }
}

impl UrdfTree {
    /// Emit the full robot model (geometry + transforms) as [`Chunk`]s.
    pub fn emit(
        &self,
        emit: &mut dyn FnMut(Chunk),
        timepoint: &TimePoint,
        include_joint_transforms: bool,
    ) -> anyhow::Result<()> {
        let mut error_tracker = RosResourceErrorTracker::default();

        // The robot's root coordinate frame_id.
        emit_archetype(
            emit,
            self.log_paths.root.clone(),
            timepoint,
            &CoordinateFrame::update_fields()
                .with_frame(self.apply_frame_prefix(&self.root().name)),
        )?;

        // Emit all transforms as rows in a single chunk.
        let transforms = walk_tree(emit, self, timepoint, &self.root().name, &mut error_tracker)?;
        if include_joint_transforms && !transforms.is_empty() {
            emit_static_transforms_batch(emit, &self.log_paths.transforms, &transforms)?;
        }

        error_tracker.log_summaries();

        Ok(())
    }
}

fn walk_tree(
    emit: &mut dyn FnMut(Chunk),
    urdf_tree: &UrdfTree,
    timepoint: &TimePoint,
    link_name: &str,
    error_tracker: &mut RosResourceErrorTracker,
) -> anyhow::Result<Vec<Transform3D>> {
    let link = urdf_tree
        .get_link(link_name)
        .with_context(|| format!("Link {link_name:?} missing from map"))?;
    re_log::debug_assert_eq!(link_name, link.name);

    emit_link(urdf_tree, timepoint, link, emit, error_tracker)?;

    let Some(joints) = urdf_tree.get_children(link_name) else {
        // if there's no more joints connecting this link to anything else we've reached the end of this branch.
        return Ok(Vec::new());
    };

    let mut joint_transforms_for_link = Vec::new();
    for joint in joints {
        joint_transforms_for_link.push(get_joint_transform(urdf_tree, joint));

        // Recurse
        let mut child_transforms =
            walk_tree(emit, urdf_tree, timepoint, &joint.child.link, error_tracker)?;
        joint_transforms_for_link.append(&mut child_transforms);
    }

    Ok(joint_transforms_for_link)
}

fn get_joint_transform(urdf_tree: &UrdfTree, joint: &Joint) -> Transform3D {
    let Joint {
        name: _,
        joint_type: _,
        origin,
        parent,
        child,
        axis: _,
        limit: _,
        calibration: _,
        dynamics: _,
        mimic: _,
        safety_controller: _,
    } = joint;

    transform_from_pose(
        origin,
        urdf_tree.apply_frame_prefix(&parent.link),
        urdf_tree.apply_frame_prefix(&child.link),
    )
}

fn transform_from_pose(
    origin: &urdf_rs::Pose,
    parent_frame: String,
    child_frame: String,
) -> Transform3D {
    let urdf_rs::Pose { xyz, rpy } = origin;
    Transform3D::update_fields()
        .with_translation([xyz[0] as f32, xyz[1] as f32, xyz[2] as f32])
        .with_quaternion(quat_from_rpy(&rpy.0).to_array())
        .with_parent_frame(parent_frame)
        .with_child_frame(child_frame)
}

fn instance_poses_from_pose(origin: &urdf_rs::Pose, scale: Option<Vec3D>) -> InstancePoses3D {
    let urdf_rs::Pose { xyz, rpy } = origin;
    let mut poses = InstancePoses3D::update_fields()
        .with_translations(vec![Vec3D::new(
            xyz[0] as f32,
            xyz[1] as f32,
            xyz[2] as f32,
        )])
        .with_quaternions(vec![quat_from_rpy(&rpy.0).to_array()]);

    if let Some(scale) = scale {
        poses = poses.with_scales(vec![scale]);
    }

    poses
}

fn emit_instance_pose_with_frame(
    emit: &mut dyn FnMut(Chunk),
    entity_path: EntityPath,
    timepoint: &TimePoint,
    origin: &urdf_rs::Pose,
    parent_frame: String,
    scale: Option<Vec3D>,
) -> anyhow::Result<()> {
    emit_archetype(
        emit,
        entity_path.clone(),
        timepoint,
        &instance_poses_from_pose(origin, scale),
    )?;
    emit_archetype(
        emit,
        entity_path,
        timepoint,
        &CoordinateFrame::update_fields().with_frame(parent_frame),
    )
}

fn extract_instance_scale(geometry: &Geometry) -> Option<Vec3D> {
    match geometry {
        Geometry::Mesh {
            scale: Some(Vec3([x, y, z])),
            ..
        } => Some(Vec3D::new(*x as f32, *y as f32, *z as f32)),
        _ => None,
    }
}

fn emit_link(
    urdf_tree: &UrdfTree,
    timepoint: &TimePoint,
    link: &urdf_rs::Link,
    emit: &mut dyn FnMut(Chunk),
    error_tracker: &mut RosResourceErrorTracker,
) -> anyhow::Result<()> {
    let urdf_rs::Link {
        name: link_name,
        inertial: _,
        visual: _,
        collision: _,
    } = link;

    let frame_id = urdf_tree.apply_frame_prefix(link_name);

    for (visual_entity_path, visual) in urdf_tree.get_visual_geometries(link).unwrap_or_default() {
        let urdf_rs::Visual {
            name: _,
            origin,
            geometry,
            material,
        } = visual;

        let instance_scale = extract_instance_scale(geometry);
        // Prefer inline defined material properties if present, otherwise fall back to global material.
        let material = material.as_ref().and_then(|mat| {
            if mat.color.is_some() || mat.texture.is_some() {
                Some(mat)
            } else {
                urdf_tree.get_material(&mat.name)
            }
        });

        // A visual geometry has no frame ID of its own and has a constant pose,
        // so we attach it to the link using an instance pose.
        emit_instance_pose_with_frame(
            emit,
            visual_entity_path.clone(),
            timepoint,
            origin,
            frame_id.clone(),
            instance_scale,
        )?;

        emit_geometry(
            emit,
            urdf_tree,
            visual_entity_path,
            geometry,
            material,
            timepoint,
            error_tracker,
        )?;
    }

    for (collision_entity_path, collision) in
        urdf_tree.get_collision_geometries(link).unwrap_or_default()
    {
        let urdf_rs::Collision {
            name: _,
            origin,
            geometry,
        } = collision;
        let instance_scale = extract_instance_scale(geometry);

        // A collision geometry has no frame ID of its own and has a constant pose,
        // so we attach it to the link using an instance pose.
        emit_instance_pose_with_frame(
            emit,
            collision_entity_path.clone(),
            timepoint,
            origin,
            frame_id.clone(),
            instance_scale,
        )?;

        emit_geometry(
            emit,
            urdf_tree,
            collision_entity_path.clone(),
            geometry,
            None,
            timepoint,
            error_tracker,
        )?;

        if false {
            // TODO(michael): consider hiding collision geometries by default.
            // TODO(#6541): the viewer should respect the `Visible` component.
            emit_chunk_builder(
                emit,
                ChunkBuilder::new(ChunkId::new(), collision_entity_path).with_component_batch(
                    RowId::new(),
                    timepoint.clone(),
                    (
                        ComponentDescriptor {
                            archetype: None,
                            component: "visible".into(),
                            component_type: Some(re_sdk_types::components::Visible::name()),
                        },
                        &re_sdk_types::components::Visible::from(false),
                    ),
                ),
            )?;
        }
    }

    Ok(())
}

/// TODO(emilk): create a trait for this, so that one can use this URDF importer
/// from e.g. a ROS-bag importer.
#[cfg(target_arch = "wasm32")]
fn load_ros_resource(
    _root_dir: Option<&PathBuf>,
    _resource_path: &str,
) -> Result<Vec<u8>, RosResourceError> {
    Err(RosResourceError::UnsupportedInWasm)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_ros_resource(
    // Where the .urdf file is located.
    root_dir: Option<&PathBuf>,
    resource_path: &str,
) -> Result<Vec<u8>, RosResourceError> {
    if let Some((scheme, path)) = resource_path.split_once("://") {
        match scheme {
            "file" => std::fs::read(path)
                .with_context(|| format!("Failed to read file: {path}"))
                .map_err(|err| RosResourceError::Other(format!("{err:#}"))),
            "package" => read_ros_package_resource(root_dir, path),
            "http" | "https" => resource_path
                .parse()
                .context("Invalid URL")
                .and_then(|url| fetch_http_resource(&url, MAX_MESH_DOWNLOAD_SIZE))
                .map_err(|err| RosResourceError::Other(format!("{err:#}"))),
            _ => Err(RosResourceError::Other(format!(
                "Unknown resource scheme: {scheme:?} in {resource_path}"
            ))),
        }
    } else {
        // Relative path
        if let Some(root_dir) = &root_dir {
            let full_path = root_dir.join(resource_path);
            std::fs::read(&full_path)
                .with_context(|| format!("Failed to read file: {}", full_path.display()))
                .map_err(|err| RosResourceError::Other(format!("{err:#}")))
        } else {
            Err(RosResourceError::MissingRootDirectory)
        }
    }
}

/// Out-of-memory guard: loaders buffer the whole mesh, so cap what a single fetch can allocate.
#[cfg(not(target_arch = "wasm32"))]
const MAX_MESH_DOWNLOAD_SIZE: u64 = 512 * 1024 * 1024;

/// Fetch a mesh resource over HTTP or HTTPS, and block until all of it has arrived.
///
/// Fails on an HTTP error status, and on a body larger than `max_size`.
/// Never call this from a callback of `re_http`: those run on the one thread that sends all
/// requests, so blocking there would stop every request in the process.
#[cfg(not(target_arch = "wasm32"))]
fn fetch_http_resource(url: &re_http::Url, max_size: u64) -> anyhow::Result<Vec<u8>> {
    re_log::debug!("Fetching mesh resource from {url}");

    let bytes = futures::executor::block_on(async {
        let mut response = re_http::fetch_streaming(re_http::client().get(url.clone()))
            .await
            .context("Failed to download")?;
        anyhow::ensure!(response.status.is_success(), "HTTP {}", response.status);

        let mut bytes = Vec::new();
        while let Some(chunk) = response.next_chunk().await.context("Failed to download")? {
            anyhow::ensure!(
                (bytes.len() + chunk.len()) as u64 <= max_size,
                "Larger than {}",
                re_format::format_bytes(max_size as f64)
            );
            bytes.extend_from_slice(&chunk);
        }
        anyhow::Ok(bytes)
    })?;

    re_log::debug!(
        "Fetched {} from {url}",
        re_format::format_bytes(bytes.len() as f64)
    );

    Ok(bytes)
}

fn emit_geometry(
    emit: &mut dyn FnMut(Chunk),
    urdf_tree: &UrdfTree,
    entity_path: EntityPath,
    geometry: &Geometry,
    material: Option<&urdf_rs::Material>,
    timepoint: &TimePoint,
    error_tracker: &mut RosResourceErrorTracker,
) -> anyhow::Result<()> {
    match geometry {
        Geometry::Mesh { filename, scale: _ } => {
            use re_sdk_types::components::MediaType;

            let mesh_bytes = match load_ros_resource(urdf_tree.urdf_dir.as_ref(), filename) {
                Ok(bytes) => bytes,
                Err(err) => {
                    error_tracker.add(err, filename);
                    return Ok(());
                }
            };
            // Drop any URL query/fragment so extension detection works on presigned URLs.
            let media_type_hint = filename.split(['?', '#']).next().unwrap_or(filename);
            let mut asset3d = Asset3D::from_file_contents(
                mesh_bytes,
                MediaType::guess_from_path(media_type_hint),
            );

            if let Some(albedo_factor) = material_albedo_factor(material) {
                asset3d = asset3d.with_albedo_factor(albedo_factor);
            }

            if let Some(material) = material {
                let urdf_rs::Material {
                    name: _,
                    color: _,
                    texture,
                } = material;

                if texture.is_some() {
                    re_log::warn_once!("Material texture not supported"); // TODO(emilk): support textures
                }
            }

            emit_archetype(emit, entity_path, timepoint, &asset3d)?;
        }
        Geometry::Box {
            size: Vec3([x, y, z]),
        } => {
            emit_archetype(
                emit,
                entity_path,
                timepoint,
                &re_sdk_types::archetypes::Boxes3D::from_sizes([Vec3D::new(
                    *x as _, *y as _, *z as _,
                )])
                .with_colors([material_color(material)]),
            )?;
        }
        Geometry::Cylinder { radius, length } => {
            // URDF and Rerun both use Z as the main axis
            emit_archetype(
                emit,
                entity_path,
                timepoint,
                &re_sdk_types::archetypes::Cylinders3D::from_lengths_and_radii(
                    [*length as f32],
                    [*radius as f32],
                )
                .with_colors([material_color(material)]),
            )?;
        }
        Geometry::Capsule { radius, length } => {
            // URDF and Rerun both use Z as the main axis
            emit_archetype(
                emit,
                entity_path,
                timepoint,
                &re_sdk_types::archetypes::Capsules3D::from_lengths_and_radii(
                    [*length as f32],
                    [*radius as f32],
                )
                .with_colors([material_color(material)]),
            )?;
        }
        Geometry::Sphere { radius } => {
            emit_archetype(
                emit,
                entity_path,
                timepoint,
                &re_sdk_types::archetypes::Ellipsoids3D::from_radii([*radius as f32])
                    .with_colors([material_color(material)]),
            )?;
        }
    }
    Ok(())
}

/// Extracts the RGBA color from a URDF material. Falls back to white if no color is specified.
fn material_color(material: Option<&urdf_rs::Material>) -> Color {
    Color::new(material_albedo_factor(material).unwrap_or(Rgba32::WHITE))
}

/// Extracts the URDF material color for mesh albedo, if one is explicitly specified.
fn material_albedo_factor(material: Option<&urdf_rs::Material>) -> Option<Rgba32> {
    material
        .and_then(|material| material.color.as_ref())
        .map(|color| {
            let urdf_rs::Color {
                rgba: Vec4([r, g, b, a]),
            } = color;

            // RViz displays these values without converting them from linear space, so they are effectively sRGB.
            Rgba32::from_unmultiplied_rgba_f32(*r as f32, *g as f32, *b as f32, *a as f32)
        })
}

/// The joint's axis as a unit vector, or `None` if it is zero-length or not finite.
///
/// URDF does not require a unit axis, but rotations and slides must use one.
fn unit_joint_axis(joint: &Joint) -> Option<glam::Vec3> {
    let [x, y, z] = joint.axis.xyz.0;
    glam::Vec3::new(x as f32, y as f32, z as f32).try_normalize()
}

fn quat_from_rpy(rpy: &[f64; 3]) -> glam::Quat {
    glam::Quat::from_euler(
        glam::EulerRot::ZYX,
        rpy[2] as f32,
        rpy[1] as f32,
        rpy[0] as f32,
    )
}

/// Read ROS package resource using the `package://` URI scheme.
///
/// This function resolves the package URI by looking up the package in the
/// `ROS_PACKAGE_PATH` (for ROS1) or `AMENT_PREFIX_PATH` (for ROS2), and reads the
/// resource from the resolved path.
/// If the path is relative, it will be resolved relative to the `root_dir` provided.
#[cfg(not(target_arch = "wasm32"))]
fn read_ros_package_resource(
    root_dir: Option<&PathBuf>,
    resource_path: &str,
) -> Result<Vec<u8>, RosResourceError> {
    let resolved_path = resolve_package_uri(resource_path)?;

    if resolved_path.is_absolute() {
        std::fs::read(&resolved_path)
            .with_context(|| {
                format!(
                    "Failed to read package resource: {}",
                    resolved_path.display()
                )
            })
            .map_err(|err| RosResourceError::Other(format!("{err:#}")))
    } else if let Some(root_dir) = root_dir {
        // If the path is relative, resolve it relative to the `root_dir`.
        let full_path = root_dir.join(resolved_path);
        std::fs::read(&full_path)
            .with_context(|| format!("Failed to read file: {}", full_path.display()))
            .map_err(|err| RosResourceError::Other(format!("{err:#}")))
    } else {
        // If no `root_dir` is provided, we cannot resolve the relative path.
        Err(RosResourceError::MissingRootDirectory)
    }
}

/// Try to resolve the `pkg_name/rel/path` part of a ROS `package://` URI,
/// by scanning `ROS_PACKAGE_PATH` (ROS1) or `AMENT_PREFIX_PATH` (ROS2).
#[cfg(not(target_arch = "wasm32"))]
fn resolve_package_uri(uri: &str) -> Result<PathBuf, RosResourceError> {
    use std::env;

    let mut parts = uri.splitn(2, '/');
    let Some((pkg, rel)) = Option::zip(parts.next(), parts.next()) else {
        return Err(RosResourceError::PackageUriResolution);
    };

    let rel = PathBuf::from(rel);

    if rel.is_absolute() {
        // If the relative path is absolute, we can just return it.
        return Ok(rel);
    }

    // Try ROS1 and then ROS2 package paths, in case of a mixed environment.
    // ROS1: look in each entry of ROS_PACKAGE_PATH as `<entry>/pkg_name`
    if let Ok(val) = env::var("ROS_PACKAGE_PATH") {
        for root in env::split_paths(&val) {
            let candidate = root.join(pkg);
            if candidate.exists() {
                return Ok(candidate.join(rel));
            }
        }
    }

    // ROS2: look in each entry of AMENT_PREFIX_PATH as `<entry>/share/pkg_name`
    if let Ok(val) = env::var("AMENT_PREFIX_PATH") {
        for root in env::split_paths(&val) {
            let candidate = root.join("share").join(pkg);
            if candidate.exists() {
                return Ok(candidate.join(rel));
            }
        }
    }

    Err(RosResourceError::PackageUriResolution)
}

#[cfg(test)]
mod tests {
    use super::{RosResourceError, RosResourceErrorTracker, quat_from_rpy};

    /// Answers the first request with the raw HTTP `response`, and returns the URL to request.
    #[cfg(not(target_arch = "wasm32"))]
    fn serve_once(response: &'static str) -> re_http::Url {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mesh.stl", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        std::thread::Builder::new()
            .name("test_http_server".to_owned())
            .spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    let n = stream.read(&mut buf).unwrap();
                    request.extend_from_slice(&buf[..n]);
                }
                stream.write_all(response.as_bytes()).unwrap();
            })
            .unwrap();
        url
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fetch_http_resource_accepts_a_body_of_exactly_max_size() {
        let url = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n1234");
        assert_eq!(super::fetch_http_resource(&url, 4).unwrap(), b"1234");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fetch_http_resource_limits_the_sum_of_all_chunks() {
        let url = serve_once(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n",
        );
        let err = super::fetch_http_resource(&url, 4).unwrap_err();
        assert_eq!(format!("{err:#}"), "Larger than 4 B");
    }

    /// The reason is the grouping key of [`RosResourceErrorTracker`], so it must not contain the URL.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn http_error_status_is_the_reason() {
        let url = serve_once("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(
            super::load_ros_resource(None, url.as_str()),
            Err(RosResourceError::Other("HTTP 404 Not Found".to_owned()))
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn invalid_url_is_the_reason() {
        assert_eq!(
            super::load_ros_resource(None, "http://"),
            Err(RosResourceError::Other(
                "Invalid URL: empty host".to_owned()
            ))
        );
    }

    /// Checks that repeated ROS resource failures use unique paths in one warning per failure reason.
    #[test]
    fn ros_resource_errors_are_counted_by_reason() {
        let mut failures = RosResourceErrorTracker::default();
        failures.add(RosResourceError::PackageUriResolution, "package/z.stl");
        failures.add(RosResourceError::PackageUriResolution, "package/z.stl");
        failures.add(RosResourceError::PackageUriResolution, "package/a.stl");
        failures.add(RosResourceError::MissingRootDirectory, "meshes/b.stl");

        assert_eq!(
            failures.summaries(),
            vec![
                "Could not resolve package URI using `ROS_PACKAGE_PATH` or `AMENT_PREFIX_PATH` (2x)\n- package/a.stl\n- package/z.stl".to_owned(),
                "No root directory set for URDF (1x)\n- meshes/b.stl".to_owned(),
            ]
        );
    }

    /// Checks that a URDF 1.1 quaternion origin is converted to the expected rotation.
    ///
    /// See also: <https://github.com/ros/urdfdom#urdf-versioning>
    #[test]
    fn urdf_1_1_quaternion_origin() {
        let robot = urdf_rs::read_from_string(
            r#"
                <robot name="quaternion" version="1.1">
                    <link name="parent"/>
                    <link name="child"/>
                    <joint name="fixed" type="fixed">
                        <parent link="parent"/>
                        <child link="child"/>
                        <origin quat_xyzw="0 0 0.7071067811865476 0.7071067811865476"/>
                    </joint>
                </robot>
            "#,
        )
        .expect("URDF 1.1 quaternion origin should parse");

        // Note: `urdf-rs` converts quaternions to RPY during parsing.
        // See: https://github.com/openrr/urdf-rs#urdf-versions
        let quaternion = quat_from_rpy(&robot.joints[0].origin.rpy.0);
        let expected = super::glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        assert!(quaternion.abs_diff_eq(expected, 1e-6));
    }
}
