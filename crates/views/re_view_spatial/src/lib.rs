//! Rerun Spatial Views
//!
//! Views that show entities in a 2D or 3D spatial relationship.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

mod background;
mod caches;
mod contexts;
mod default_bounds_2d;
mod eye;
mod heuristics;
mod max_image_dimension_subscriber;
mod mesh_loader;
mod pickable_textured_rect;
mod picking;
mod picking_ui;
mod picking_ui_pixel;
mod pinhole;
mod pinhole_wrapper;
mod proc_mesh;
mod scene_bounding_boxes;
mod shared_fallbacks;
mod spatial_topology;
mod ui;
mod ui_2d;
mod ui_3d;
mod view_2d;
mod view_3d;
mod visualizers;

pub(crate) use pickable_textured_rect::{PickableRectSourceData, PickableTexturedRect};
pub(crate) use pinhole::Pinhole;
pub use ui::SpatialViewState;
pub use view_2d::SpatialView2D;
pub use view_3d::SpatialView3D;

// Export some other types that are useful for extensions.
pub use contexts::{EntityDepthOffsets, TransformTreeContext};

/// Whether a space is 2D or 3D.
/// Also used for subspaces, e.g. 2D pinhole subspace in 3D.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    TwoD,
    ThreeD,
}

impl SpaceKind {
    /// The view class that shows this kind of space.
    pub fn view_class_identifier(self) -> re_sdk_types::ViewClassIdentifier {
        use re_viewer_context::ViewClass as _;

        match self {
            Self::TwoD => SpatialView2D::identifier(),
            Self::ThreeD => SpatialView3D::identifier(),
        }
    }
}
