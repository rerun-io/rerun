//! Lens definitions for converting third-party semantic schemas to Rerun components and archetypes.

use re_lenses_core::function_registry::{FunctionRegistry, FunctionRegistryError};

pub mod foxglove;
pub mod ros2msg;

/// Suffix appended to frame IDs for image planes.
///
/// This matches the Rerun model for named pinhole frames, where the image plane has its own frame ID.
const IMAGE_PLANE_SUFFIX: &str = "_image_plane";

mod helpers;
mod image_helpers;

pub(crate) fn register_functions(
    registry: &mut FunctionRegistry,
) -> Result<(), FunctionRegistryError> {
    registry.merge("image", image_helpers::functions()?)?;
    registry.merge("ros2", ros2msg::functions()?)?;
    registry.merge("foxglove", foxglove::functions()?)?;
    registry.register("binary_to_list_uint8", crate::op::binary_to_list_uint8)?;
    registry.register("rgba_struct_to_uint32", crate::op::rgba_struct_to_uint32)?;
    registry.register("lat_lon_to_position", helpers::lat_lon_struct_to_fixed)?;
    Ok(())
}
