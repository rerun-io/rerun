//! Rerun's renderer.
//!
//! A wgpu based renderer [wgpu](https://github.com/gfx-rs/wgpu/) for all your visualization needs.
//! Used in `re_runner` to display the contents of any view contents other than pure UI.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!
//! ## Draw recording overview
//!
//! [`ViewBuilder`] are the main entry point for all draw operations.
//! Each [`ViewBuilder`] represents a rectangular screen area that is composited into the target surface
//! via [`ViewBuilder::composite`].
//!
//! A user supplies [`renderer::DrawData`]s to the [`ViewBuilder`].
//! Upon submission, the [`ViewBuilder`] collects the [`Drawable`]s from the [`QueueableDrawData`] and
//! adds them to the appropriate work queues of each draw phase.
//! [`Drawable`]s map roughly 1:1 to wgpu draw calls and have a [`renderer::DrawData`] type specific payload
//! that identifies them within their [`renderer::DrawData`].
//!
//! Depending on the [`DrawPhase`] sorting of drawables may occur:
//! for instance [`DrawPhase::Transparent`] sorts far to near to facilitate blending, whereas other phases aggressively
//! bundle by [`renderer::DrawData`] types to minimize state changes.
//!
//! Each [`renderer::DrawData`] is associated with a single [`renderer::Renderer`].
//! These encapsulate the knowledge (i.e. renderpipelines etc.) of how to render a certain kind of primitive.
//! Unlike [`renderer::DrawData`]s, [`renderer::Renderer`]s are immutable and long-lived.
//!
//! ## Renderer registration
//!
//! Built-in renderer types are registered automatically when creating a [`RenderContext`].
//! Custom renderer types must be registered explicitly with [`Renderers::register`] through
//! [`RenderContext::renderers_mut`] before they are used.
//! Registered renderers are initialized lazily on first access.

// TODO(#3408): remove unwrap()
#![expect(clippy::unwrap_used)]

mod allocator;
pub mod device_caps;
pub mod importer;
pub mod mesh;
pub mod renderer;
pub mod resource_managers;
pub mod texture_info;
pub mod texture_readback;
pub mod video;
pub mod view_builder;
pub mod wgpu_buffer_types;

mod color;
mod colormap;
mod context;
mod depth_offset;
mod draw_phases;
mod error_handling;
mod file_resolver;
mod file_server;
mod file_system;
mod gaussian_splat_builder;
mod global_bindings;
mod label;
mod line_drawable_builder;
mod point_cloud_builder;
mod queueable_draw_data;
mod rect;
mod renderers;
mod robust_bounds;
mod shape_builder;
mod size;
mod transform;
mod transparent_sort;
pub mod util;
mod wgpu_resources;

#[cfg(test)]
mod context_test;

#[cfg(not(load_shaders_from_disk))]
#[rustfmt::skip] // it's auto-generated
mod workspace_shaders;

// ---------------------------------------------------------------------------
// Exports

pub use allocator::{
    CpuWriteGpuReadBelt, CpuWriteGpuReadBuffer, CpuWriteGpuReadError, DataTextureSource,
    DataTextureSourceWriteError, GpuReadbackBuffer, GpuReadbackError, GpuReadbackIdentifier,
    create_and_fill_uniform_buffer, create_and_fill_uniform_buffer_batch,
};
pub use color::{Rgba32Unmul, UnalignedColor32};
pub use colormap::{
    Colormap, colormap_cyan_to_yellow_srgba, colormap_inferno_srgba, colormap_magma_srgba,
    colormap_plasma_srgba, colormap_srgba, colormap_turbo_srgba, colormap_viridis_srgba,
    grayscale_srgba,
};
pub use context::{
    MsaaMode, RenderConfig, RenderContext, RenderContextError, adapter_info_summary,
};
pub use depth_offset::DepthOffset;
pub use draw_phases::{
    DrawPhase, DrawPhaseManager, Drawable, DrawableCollector, OutlineConfig, OutlineMaskPreference,
    OutlineMaskProcessor, PickingLayerId, PickingLayerInstanceId, PickingLayerObjectId,
    PickingLayerProcessor, ScreenshotProcessor,
};
#[doc(hidden)]
pub use file_server::crate_relative_path;
pub use label::Label;
pub use renderers::{RendererRegistrationError, RendererTypeId, Renderers};
pub use resource_managers::AlphaChannelUsage;
pub use texture_readback::{TextureReadback, poll_read_texture, schedule_read_texture};
pub use transparent_sort::SortOrderCache;
// Re-export used color types directly.
pub use ecolor::{Color32, Hsva, Rgba};
pub use gaussian_splat_builder::{GaussianSplatBatchBuilder, GaussianSplatBuilder};
pub use global_bindings::GlobalBindings;
pub use importer::{CpuModel, CpuModelMeshKey};
pub use line_drawable_builder::{LineBatchBuilder, LineDrawableBuilder, LineStripBuilder};
pub use point_cloud_builder::{PointCloudBatchBuilder, PointCloudBuilder};
pub use queueable_draw_data::QueueableDrawData;
// Re-export `Span`, which is used in many public interfaces.
pub use re_span::Span;
pub use rect::{RectF32, RectInt};
pub use renderer::gpu_data::{GaussianShCoefficient, PositionRadius};
pub use robust_bounds::RobustBounds;
pub use shape_builder::ShapeBuilder;
pub use size::Size;
pub use texture_info::{Texture2DBufferInfo, Texture3DBufferInfo};
pub use transform::RectTransform;
pub use view_builder::{
    BlendWithBackground, RenderMode, ViewBuilder, ViewBuilderId, ViewPickingConfiguration,
};
pub use wgpu_resources::{
    BindGroupDesc, BindGroupEntry, BindGroupLayoutDesc, GpuBindGroup, GpuBindGroupLayoutHandle,
    GpuPipelineLayoutPool, GpuRenderPipelineHandle, GpuRenderPipelinePool,
    GpuRenderPipelinePoolAccessor, GpuShaderModuleHandle, GpuShaderModulePool, GpuTexture,
    GpuTextureHandle, PipelineLayoutDesc, RenderPipelineDesc, ShaderModuleDesc, VertexBufferLayout,
    WgpuResourcePoolStatistics,
};

pub use self::file_resolver::{
    FileResolver, ImportClause, RecommendedFileResolver, SearchPath,
    new_recommended as new_recommended_file_resolver,
};
pub use self::file_server::FileServer;
#[allow(clippy::allow_attributes, unused_imports)] // they can be handy from time to time
use self::file_system::MemFileSystem;
pub use self::file_system::{FileSystem, get_filesystem};

#[cfg(load_shaders_from_disk)]
use self::file_system::OsFileSystem;

pub mod external {
    pub use {anyhow, bytemuck, re_video, smallvec, wgpu};
}

// ---------------------------------------------------------------------------

/// Pad `RGB` to `RGBA` with the given alpha.
pub fn pad_rgb_to_rgba<T: Copy>(rgb: &[T], alpha: T) -> Vec<T> {
    re_tracing::profile_function!();
    if cfg!(debug_assertions) {
        // fastest version in debug builds.
        // 5x faster in debug builds, but 2x slower in release
        let mut rgba = vec![alpha; rgb.len() / 3 * 4];
        for i in 0..(rgb.len() / 3) {
            rgba[4 * i] = rgb[3 * i];
            rgba[4 * i + 1] = rgb[3 * i + 1];
            rgba[4 * i + 2] = rgb[3 * i + 2];
        }
        rgba
    } else {
        // fastest version in optimized builds
        rgb.as_chunks::<3>()
            .0
            .iter()
            .flat_map(|chunk| [chunk[0], chunk[1], chunk[2], alpha])
            .collect()
    }
}
