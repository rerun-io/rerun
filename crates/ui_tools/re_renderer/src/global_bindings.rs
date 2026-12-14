use bytemuck::{Pod, Zeroable};
use smallvec::smallvec;

use crate::wgpu_buffer_types;
use crate::wgpu_resources::{
    BindGroupDesc, BindGroupEntry, BindGroupLayoutDesc, GpuBindGroup, GpuBindGroupLayoutHandle,
    GpuSamplerHandle, SamplerDesc, WgpuResourcePools,
};

/// Mirrors the GPU contents of a frame-global uniform buffer.
///
/// Contains information that is constant for a single frame like camera.
/// (does not contain information that is special to a particular renderer)
#[repr(C)]
#[derive(Clone, Copy, Zeroable, Pod)]
pub struct FrameUniformBuffer {
    pub view_from_world: wgpu_buffer_types::Mat4x3,
    pub projection_from_view: wgpu_buffer_types::Mat4,
    pub projection_from_world: wgpu_buffer_types::Mat4,

    /// Scales world space along the camera's x and y axes,
    /// so that a pixel has the same world size in x and y.
    ///
    /// Identity unless a pixel covers a different world size in x and y.
    /// Shaders that span geometry with sizes in UI points do so in this space.
    pub aspect_corrected_from_world: wgpu_buffer_types::Mat4,

    /// `projection_from_world` times the inverse of `aspect_corrected_from_world`.
    pub projection_from_aspect_corrected: wgpu_buffer_types::Mat4,

    /// Camera position in world space.
    pub camera_position: glam::Vec3,

    /// For perspective: Multiply this with a camera distance to get a measure of how wide a pixel is in world units.
    /// For orthographic: This is the world size value, independent of distance.
    ///
    /// Measured in the space of `aspect_corrected_from_world`.
    pub pixel_world_size_from_camera_distance: f32,

    /// Camera direction in world space.
    /// Same as `-view_from_world.row(2).truncate()`
    pub camera_forward: glam::Vec3,

    /// How many pixels there are per point.
    /// I.e. the UI zoom factor
    pub pixels_per_point: f32,

    /// `(tan(fov_y / 2) * aspect_ratio, tan(fov_y /2))`, i.e. half ratio of screen dimension to screen distance in x & y.
    /// Both values are set to f32max for orthographic projection
    pub tan_half_fov: glam::Vec2,

    /// `re_renderer` defined device tier.
    pub device_tier: u32,

    /// boolean (0/1): set to true for snapshot tests to minimize
    /// GPU/driver-specific stuff like alpha-to-coverage.
    pub deterministic_rendering: u32,

    /// Screen resolution in pixels.
    pub framebuffer_resolution: glam::Vec2,

    /// `framebuffer_resolution / (2 * tan_half_fov)`.
    ///
    /// Zero for orthographic projection.
    pub focal_length_in_pixels: glam::Vec2,

    pub end_padding: [wgpu_buffer_types::PaddingRow; 32 - 24],
}

/// Global bindings which are always available on bind group 0 for all [`crate::renderer::Renderer`].
pub struct GlobalBindings {
    pub layout: GpuBindGroupLayoutHandle,
    nearest_neighbor_sampler_repeat: GpuSamplerHandle,
    nearest_neighbor_sampler_clamped: GpuSamplerHandle,
    trilinear_sampler_repeat: GpuSamplerHandle,
}

impl GlobalBindings {
    pub fn new(pools: &WgpuResourcePools, device: &wgpu::Device) -> Self {
        Self {
            layout: pools.bind_group_layouts.get_or_create(
                device,
                &BindGroupLayoutDesc {
                    label: "GlobalBindings::layout".into(),

                    // Needs to be kept in sync with `global_bindings.wgsl` / `create_bind_group`
                    entries: vec![
                        // The global per-frame uniform buffer.
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::VERTEX, // TODO(gfx-rs/wgpu#7708): We want to use `all()`, but can't since it includes shader stages that aren't available on WebGPU.
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: (std::mem::size_of::<FrameUniformBuffer>()
                                    as u64)
                                    .try_into()
                                    .ok(),
                            },
                            count: None,
                        },
                        // Sampler without any filtering, repeat.
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                            count: None,
                        },
                        // Sampler without any filtering, clamped.
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                            count: None,
                        },
                        // Trilinear sampler, repeat.
                        wgpu::BindGroupLayoutEntry {
                            binding: 3,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                    ],
                },
            ),
            nearest_neighbor_sampler_repeat: pools.samplers.get_or_create(
                device,
                &SamplerDesc {
                    label: "GlobalBindings::nearest_neighbor_sampler".into(),
                    address_mode_u: wgpu::AddressMode::Repeat,
                    address_mode_v: wgpu::AddressMode::Repeat,
                    address_mode_w: wgpu::AddressMode::Repeat,
                    ..Default::default()
                },
            ),
            nearest_neighbor_sampler_clamped: pools.samplers.get_or_create(
                device,
                &SamplerDesc {
                    label: "GlobalBindings::nearest_neighbor_sampler_clamped".into(),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    address_mode_w: wgpu::AddressMode::ClampToEdge,
                    ..Default::default()
                },
            ),
            trilinear_sampler_repeat: pools.samplers.get_or_create(
                device,
                &SamplerDesc {
                    label: "GlobalBindings::trilinear_sampler".into(),
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    address_mode_u: wgpu::AddressMode::Repeat,
                    address_mode_v: wgpu::AddressMode::Repeat,
                    address_mode_w: wgpu::AddressMode::Repeat,
                    ..Default::default()
                },
            ),
        }
    }

    /// Creates a bind group that follows the global bind group layout.
    pub fn create_bind_group(
        &self,
        pools: &WgpuResourcePools,
        device: &wgpu::Device,
        frame_uniform_buffer_binding: BindGroupEntry,
    ) -> GpuBindGroup {
        pools.bind_groups.alloc(
            device,
            pools,
            // Needs to be kept in sync with `global_bindings.wgsl` / `self.layout`
            &BindGroupDesc {
                label: "GlobalBindings::create_bind_group".into(),
                entries: smallvec![
                    frame_uniform_buffer_binding,
                    BindGroupEntry::Sampler(self.nearest_neighbor_sampler_repeat),
                    BindGroupEntry::Sampler(self.nearest_neighbor_sampler_clamped),
                    BindGroupEntry::Sampler(self.trilinear_sampler_repeat),
                ],
                layout: self.layout,
            },
        )
    }
}
