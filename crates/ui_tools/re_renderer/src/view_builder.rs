use crate::allocator::{GpuReadbackIdentifier, create_and_fill_uniform_buffer};
use crate::context::RenderContext;
use crate::draw_phases::{
    DepthResolveProcessor, DrawPhase, OutlineConfig, OutlineMaskProcessor, PickingLayerError,
    PickingLayerProcessor, ScreenshotProcessor,
};
use crate::global_bindings::FrameUniformBuffer;
use crate::queueable_draw_data::QueueableDrawData;
use crate::renderer::{CompositorDrawData, DebugOverlayDrawData, DrawableCollectionViewInfo};
use crate::transform::RectTransform;
use crate::wgpu_resources::{
    BindGroupDesc, BindGroupEntry, BindGroupLayoutDesc, GpuBindGroup, GpuBindGroupLayoutHandle,
    GpuTexture, PoolError, TextureDesc,
};
use crate::{DrawPhaseManager, Label, MsaaMode, RectInt, RenderConfig, Rgba};
use smallvec::smallvec;

#[derive(thiserror::Error, Clone, Debug)]
pub enum ViewBuilderError {
    #[error("Screenshot was already scheduled.")]
    ScreenshotAlreadyScheduled,

    #[error(transparent)]
    InvalidDebugOverlay(#[from] crate::renderer::DebugOverlayError),

    #[error(transparent)]
    Renderer(#[from] crate::RendererRegistrationError),

    #[error("Invalid initial depth: {0}")]
    InvalidInitialDepth(String),
}

/// The highest level rendering block in `re_renderer`.
/// Used to build up/collect various resources and then send them off for rendering of a single view.
pub struct ViewBuilder {
    setup: ViewTargetSetup,
    draw_phase_manager: DrawPhaseManager,

    // TODO(andreas): Consider making "render processors" a "thing" by establishing a form of hardcoded/limited-flexibility render-graph
    outline_mask_processor: Option<OutlineMaskProcessor>,
    screenshot_processor: Option<ScreenshotProcessor>,
    picking_processor: Option<PickingLayerProcessor>,
    depth_resolve_processor: DepthResolveProcessor,

    /// If set, the depth buffer is initialized with a copy of this instead of being cleared.
    initial_depth: Option<wgpu::Texture>,
}

/// Stable identity of a rendered view.
///
/// Reuse the same id when draw data is shared across frames so per-view renderer caches remain
/// associated with the correct camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, re_byte_size::SizeBytes)]
pub struct ViewBuilderId(u64);

impl ViewBuilderId {
    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

struct ViewTargetSetup {
    name: Label,
    view_id: ViewBuilderId,

    camera_position: glam::Vec3A,

    bind_group_0: GpuBindGroup,
    main_target_msaa: GpuTexture,

    /// The main target with MSAA resolved.
    /// If MSAA is disabled, this is the same as `main_target_msaa`.
    main_target_resolved: GpuTexture,
    depth_buffer: GpuTexture,

    resolution_in_pixel: [u32; 2],
}

/// Configures the camera placement in the orthographic frustum,
/// as well as the coordinate system convention.
#[derive(Debug, Clone, Copy)]
pub enum OrthographicCameraMode {
    /// Puts the view space origin into the middle of the screen.
    ///
    /// Near plane is at z==0, everything with view space z>0 is clipped.
    ///
    /// This is best for regular 3D content.
    ///
    /// Uses `RUB` (X=Right, Y=Up, Z=Back)
    NearPlaneCenter,

    /// Puts the view space origin at the top-left corner of the orthographic frustum and inverts the y axis,
    /// such that the bottom-right corner is at `glam::vec3(vertical_world_size * aspect_ratio, vertical_world_size, 0.0)` in view space.
    ///
    /// Near plane is at z==-far_plane_distance, allowing the same z range both negative and positive.
    ///
    /// This means that for an identity camera, world coordinates map directly to pixel coordinates
    /// (if [`Projection::Orthographic::vertical_world_size`] is set to the y resolution).
    /// Best for pure 2D content.
    ///
    /// Uses `RDF` (X=Right, Y=Down, Z=Forward)
    TopLeftCornerAndExtendZ,
}

/// How we project from 3D to 2D.
#[derive(Debug, Clone, Copy)]
pub enum Projection {
    /// Perspective camera looking along the negative z view space axis.
    Perspective {
        /// Viewing angle in view space y direction (which is the vertical screen axis) in radian.
        vertical_fov: f32,

        /// Distance of the near plane.
        near_plane_distance: f32,

        /// Aspect ratio of the perspective transformation.
        ///
        /// This is typically just resolution.y / resolution.x.
        /// Setting this to anything else is mostly useful when panning & zooming within a fixed transformation.
        aspect_ratio: f32,
    },

    /// Orthographic projection with the camera position at the near plane's center,
    /// looking along the negative z view space axis.
    Orthographic {
        camera_mode: OrthographicCameraMode,

        /// Size of the orthographic camera view space y direction (which is the vertical screen axis).
        vertical_world_size: f32,

        /// Distance of the far plane to the camera.
        far_plane_distance: f32,
    },
}

impl Projection {
    /// Returns the matrix that maps view space to NDC (normalized device coordinates).
    pub fn projection_from_view(self, resolution_in_pixel: [u32; 2]) -> glam::Mat4 {
        match self {
            Self::Perspective {
                vertical_fov,
                near_plane_distance,
                aspect_ratio,
            } => {
                // We use infinite reverse-z projection matrix
                // * great precision both with floating point and integer: https://developer.nvidia.com/content/depth-precision-visualized
                // * no need to worry about far plane
                glam::camera::rh::proj::directx::perspective_infinite_reverse(
                    vertical_fov,
                    aspect_ratio,
                    near_plane_distance,
                )
            }
            Self::Orthographic {
                camera_mode,
                vertical_world_size,
                far_plane_distance,
            } => {
                let aspect_ratio = resolution_in_pixel[0] as f32 / resolution_in_pixel[1] as f32;
                let horizontal_world_size = vertical_world_size * aspect_ratio;

                // Note that we inverse z (by swapping near and far plane) to be consistent with our perspective projection.
                match camera_mode {
                    OrthographicCameraMode::NearPlaneCenter => {
                        glam::camera::rh::proj::directx::orthographic(
                            -0.5 * horizontal_world_size,
                            0.5 * horizontal_world_size,
                            -0.5 * vertical_world_size,
                            0.5 * vertical_world_size,
                            far_plane_distance,
                            0.0,
                        )
                    }
                    OrthographicCameraMode::TopLeftCornerAndExtendZ => {
                        glam::camera::rh::proj::directx::orthographic(
                            0.0,
                            horizontal_world_size,
                            vertical_world_size,
                            0.0,
                            far_plane_distance,
                            -far_plane_distance,
                        )
                    }
                }
            }
        }
    }

    fn tan_half_fov(&self) -> glam::Vec2 {
        match self {
            Self::Perspective {
                vertical_fov,
                aspect_ratio,
                ..
            } => {
                // Calculate ratio between screen size and screen distance.
                // Great for getting directions from normalized device coordinates.
                // (btw. this is the same as [1.0 / projection_from_view[0].x, 1.0 / projection_from_view[1].y])
                glam::vec2(
                    (vertical_fov * 0.5).tan() * aspect_ratio,
                    (vertical_fov * 0.5).tan(),
                )
            }
            Self::Orthographic { .. } => glam::vec2(f32::MAX, f32::MAX), // Can't use infinity in shaders
        }
    }
}

/// Aim for beauty or determinism?
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderMode {
    /// Default render mode
    #[default]
    Beautiful,

    /// Try to produce consistent results across different GPUs and drivers.
    ///
    /// Used for more consistent snapshot tests.
    Deterministic,
}

/// How the `composite` step combines a view's render result with the background.
///
/// Discriminants are passed directly to `composite.wgsl` as a `u32` uniform — keep in sync.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendWithBackground {
    /// Don't blend; the view's result fully overwrites whatever was there before.
    #[default]
    No = 0,

    /// Blend with the background, applying a workaround for alpha-to-coverage MSAA.
    ///
    /// Use this for views whose content relies on alpha-to-coverage for anti-aliasing
    /// (e.g. 3D views with line/point primitives that use ATC).
    /// See [`ViewBuilder::MAIN_TARGET_ALPHA_TO_COVERAGE_COLOR_STATE`] for context.
    AlphaToCoverage = 1,

    /// Blend with the background, treating the view's result as already premultiplied alpha.
    ///
    /// Use this for views whose content uses regular alpha blending and does not depend on
    /// alpha-to-coverage (e.g. 2D plots rendered in screen space).
    Premultiplied = 2,
}

/// Basic configuration for a target view.
#[derive(Debug)]
pub struct TargetConfiguration {
    pub name: Label,

    /// Aim for beauty or determinism?
    pub render_mode: RenderMode,

    /// The viewport resolution in physical pixels.
    pub resolution_in_pixel: [u32; 2],
    pub view_from_world: re_math::IsoTransform,
    pub projection_from_view: Projection,

    /// Defines a viewport transformation from the projected space to the final image space.
    ///
    /// This can be used to implement pan & zoom independent of the camera projection.
    /// Meaning that this transform allows you to zoom in on a portion of a perspectively projected
    /// scene.
    ///
    /// Note only the relation of the rectangles in `RectTransform` is important.
    /// Scaling or moving both rectangles by the same amount does not change the result.
    ///
    /// Internally, this is used to transform the normalized device coordinates to the given portion.
    /// This transform is applied to the projection matrix.
    pub viewport_transformation: RectTransform,

    /// Flips the image along these axes when it is composited, and in screenshots.
    ///
    /// All render phases draw the image unflipped, so triangle winding and pixel sizes stay
    /// the same. Picking rects address the unflipped image.
    pub mirror: re_mirror::Mirror,

    /// How many pixels are there per point.
    ///
    /// I.e. the UI zoom factor.
    /// Note that this does not affect any of the camera & projection properties and is only used
    /// whenever point sizes were explicitly specified.
    pub pixels_per_point: f32,

    pub outline_config: Option<OutlineConfig>,

    /// How the `composite` step combines the view's result with the background.
    pub blend_with_background: BlendWithBackground,

    /// Configuration for the picking layer if any.
    ///
    /// If this is `None`, no picking layer will be created.
    /// For details see [`ViewPickingConfiguration`].
    pub picking_config: Option<ViewPickingConfiguration>,
}

impl Default for TargetConfiguration {
    fn default() -> Self {
        Self {
            name: "default view".into(),
            render_mode: RenderMode::Beautiful,
            resolution_in_pixel: [100, 100],
            view_from_world: Default::default(),
            projection_from_view: Projection::Perspective {
                vertical_fov: 70.0 * std::f32::consts::TAU / 360.0,
                near_plane_distance: 0.01,
                aspect_ratio: 1.0,
            },
            viewport_transformation: RectTransform::IDENTITY,
            mirror: re_mirror::Mirror::NONE,
            pixels_per_point: 1.0,
            outline_config: None,
            blend_with_background: BlendWithBackground::No,
            picking_config: None,
        }
    }
}

/// Configures the readback of a rectangle from the picking layer.
///
/// The picking result will still be valid if the rectangle is partially or fully outside of bounds.
/// Areas that are not overlapping with the primary target will be filled as-if the view's target was bigger,
/// i.e. all values are valid picking IDs, it is up to the user to discard anything that is out of bounds.
///
/// Data from the picking rect needs to be retrieved via [`crate::PickingLayerProcessor::readback_result`].
/// To do so, you need to pass the exact same `identifier` and type of user data.
///
/// Received data that isn't retrieved for more than a frame will be automatically discarded.
#[derive(Debug)]
pub struct ViewPickingConfiguration {
    /// The rectangle to read back from the picking layer.
    pub picking_rect: RectInt,

    /// Identifier to be passed to the readback result.
    pub readback_identifier: GpuReadbackIdentifier,

    /// Whether to draw a debug view of the picking layer when compositing the final view.
    pub show_debug_view: bool,
}

impl ViewBuilder {
    /// Color format used for the main target of the view builder.
    ///
    /// Eventually we'll want to make this an HDR format and apply tonemapping during composite.
    /// However, note that it is easy to run into subtle MSAA quality issues then:
    /// Applying MSAA resolve before tonemapping is problematic as it means we're doing msaa in linear.
    /// This is especially problematic at bright/dark edges where we may loose "smoothness"!
    /// For a nice illustration see [this blog post by MRP](https://therealmjp.github.io/posts/msaa-overview/)
    /// We either would need to keep the MSAA target and tonemap it, or
    /// apply a manual resolve where we inverse-tonemap non-fully-covered pixel before averaging.
    /// (an optimized variant of this is described [by AMD here](https://gpuopen.com/learn/optimized-reversible-tonemapper-for-resolve/))
    /// In any case, this gets us onto a potentially much costlier rendering path, especially for tiling GPUs.
    pub const MAIN_TARGET_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    /// Use this color state when targeting the main target with alpha-to-coverage.
    ///
    /// If blending with the background is enabled, we need alpha to indicate how much we overwrite the background.
    /// (i.e. when we do blending of the screen target with whatever was there during [`Self::composite`].)
    /// However, when using alpha-to-coverage, we need alpha to _also_ indicate the coverage of the pixel from
    /// which the samples are derived. What we'd like to happen is:
    /// * use alpha to indicate coverage == number of samples written to
    /// * write alpha==1.0 for each active sample despite what we set earlier
    ///
    /// This way, we'd get the correct alpha and end up with pre-multipltiplied color values during MSAA resolve,
    /// just like with opaque geometry!
    /// OpenGL exposes this as `GL_SAMPLE_ALPHA_TO_ONE`, Vulkan as `alphaToOne`. Unfortunately though, WebGPU does not support this!
    /// Instead, what happens is that alpha has a double meaning: Coverage _and_ alpha of all written samples.
    /// This means that anti-aliased edges (== alpha < 1.0) will _always_ creates "holes" into the target texture
    /// even if there was already an opaque object prior.
    /// To work around this, we accumulate alpha values with an additive blending operation, so that previous opaque
    /// objects won't be overwritten with alpha < 1.0. (this is obviously wrong for a variety of reasons, but it looks good enough)
    /// Another problem with this is that during MSAA resolve we now average those too low alpha values.
    /// This makes us end up with a premultiplied alpha value that looks like it has additive blending applied since
    /// the resulting alpha value is not what was used to determine the color!
    /// -> See workaround in `composite.wgsl`
    ///
    /// Ultimately, we have the following options to fix this properly sorted from most desirable to least:
    /// * don't use alpha-to-coverage, use instead `SampleMask`
    ///     * this is not supported on WebGL which either needs a special path, or more likely, has to just disable anti-aliasing in these cases
    ///     * as long as we use 4x MSAA, we have a pretty good idea where the samples are (see `jumpflooding_init_msaa.wgsl`),
    ///       so we can actually use this to **improve** the quality of the anti-aliasing a lot by turning on/off the samples that are actually covered.
    /// * figure out a way to never needing to blend with the background in [`Self::composite`].
    /// * figure out how to use `GL_SAMPLE_ALPHA_TO_ONE` after all. This involves bringing this up with the WebGPU spec team and won't work on WebGL.
    pub const MAIN_TARGET_ALPHA_TO_COVERAGE_COLOR_STATE: wgpu::ColorTargetState =
        wgpu::ColorTargetState {
            format: Self::MAIN_TARGET_COLOR_FORMAT,
            blend: Some(wgpu::BlendState {
                color: wgpu::BlendComponent::REPLACE,
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            write_mask: wgpu::ColorWrites::ALL,
        };

    /// The texture format used for screenshots.
    pub const SCREENSHOT_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// Depth format used for the main target of the view builder.
    ///
    /// [`wgpu::TextureFormat::Depth24Plus`] would be preferable for performance, see [Nvidia's Vulkan dos and don'ts](https://developer.nvidia.com/blog/vulkan-dos-donts/).
    /// However, the problem with being "24Plus" is that we no longer know what format we'll actually get, which is a problem e.g. for vertex shader determined depth offsets.
    /// (This is a real concern - for example on Metal we always get a floating point target with this!)
    /// [`wgpu::TextureFormat::Depth32Float`] on the other hand is widely supported and has the best possible precision (with reverse infinite z projection which we're already using).
    pub const MAIN_TARGET_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

    /// Default multisample state that any [`wgpu::RenderPipeline`] drawing to the main target needs to use.
    ///
    /// In rare cases, pipelines may want to enable alpha to coverage and/or sample masks.
    pub fn main_target_default_msaa_state(
        config: &RenderConfig,
        need_alpha_to_coverage: bool,
    ) -> wgpu::MultisampleState {
        let alpha_to_coverage_enabled = need_alpha_to_coverage && config.msaa_mode != MsaaMode::Off;

        wgpu::MultisampleState {
            count: config.msaa_mode.sample_count(),
            mask: !0,
            alpha_to_coverage_enabled,
        }
    }

    /// Default value for clearing depth buffer to infinity.
    ///
    /// 0.0 == far since we're using reverse-z.
    pub const DEFAULT_DEPTH_CLEAR: wgpu::LoadOp<f32> = wgpu::LoadOp::Clear(0.0);

    /// Default depth state for enabled depth write & read.
    pub const MAIN_TARGET_DEFAULT_DEPTH_STATE: wgpu::DepthStencilState = wgpu::DepthStencilState {
        format: Self::MAIN_TARGET_DEPTH_FORMAT,
        // It's important to set the depth test to GreaterEqual, not to Greater.
        // This way, we ensure that objects that are drawn later with the exact same depth value, can overwrite earlier ones!
        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
        depth_write_enabled: Some(true),
        stencil: wgpu::StencilState {
            front: wgpu::StencilFaceState::IGNORE,
            back: wgpu::StencilFaceState::IGNORE,
            read_mask: 0,
            write_mask: 0,
        },
        bias: wgpu::DepthBiasState {
            constant: 0,
            slope_scale: 0.0,
            clamp: 0.0,
        },
    };

    /// Default depth state for disabled depth write & read.
    pub const MAIN_TARGET_DEFAULT_DEPTH_STATE_NO_WRITE: wgpu::DepthStencilState =
        wgpu::DepthStencilState {
            depth_write_enabled: Some(false),
            ..Self::MAIN_TARGET_DEFAULT_DEPTH_STATE
        };

    /// Creates a view with an identity that can remain stable across builder instances.
    pub fn new(
        ctx: &RenderContext,
        config: TargetConfiguration,
        view_id: ViewBuilderId,
    ) -> Result<Self, ViewBuilderError> {
        re_tracing::profile_function!();

        // Can't handle 0 size resolution since this would imply creating zero sized textures.
        assert_ne!(config.resolution_in_pixel[0], 0);
        assert_ne!(config.resolution_in_pixel[1], 0);

        let render_cfg = ctx.render_config();
        let msaa_enabled = render_cfg.msaa_mode != MsaaMode::Off;
        let size = wgpu::Extent3d {
            width: config.resolution_in_pixel[0],
            height: config.resolution_in_pixel[1],
            depth_or_array_layers: 1,
        };

        // TODO(andreas): Should tonemapping preferences go here as well? Likely!
        let main_target_msaa = ctx.gpu_resources.textures.alloc(
            &ctx.device,
            &TextureDesc {
                label: format!("{:?} - main target", config.name).into(),
                size,
                mip_level_count: 1,
                sample_count: render_cfg.msaa_mode.sample_count(),
                dimension: wgpu::TextureDimension::D2,
                format: Self::MAIN_TARGET_COLOR_FORMAT,
                usage: if msaa_enabled {
                    // If MSAA is enabled, we don't read this texture ourselves as it is only used for resolve.
                    wgpu::TextureUsages::RENDER_ATTACHMENT
                } else {
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
                },
            },
        );

        // Like hdr_render_target, but with MSAA resolved.
        // We only need to distinguish this if we're using MSAA.
        let main_target_resolved = if msaa_enabled {
            ctx.gpu_resources.textures.alloc(
                &ctx.device,
                &TextureDesc {
                    label: format!("{:?} - main target resolved", config.name).into(),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: Self::MAIN_TARGET_COLOR_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                },
            )
        } else {
            main_target_msaa.clone()
        };

        let can_sample_main_depth =
            !msaa_enabled || ctx.device_caps().tier.support_sampling_msaa_texture();
        let depth_buffer = ctx.gpu_resources.textures.alloc(
            &ctx.device,
            &TextureDesc {
                label: format!("{:?} - depth buffer", config.name).into(),
                size,
                mip_level_count: 1,
                sample_count: render_cfg.msaa_mode.sample_count(),
                dimension: wgpu::TextureDimension::D2,
                format: Self::MAIN_TARGET_DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | if can_sample_main_depth {
                        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST
                    } else {
                        wgpu::TextureUsages::empty()
                    },
            },
        );
        let projection_from_view = config
            .projection_from_view
            .projection_from_view(config.resolution_in_pixel);

        let tan_half_fov = config.projection_from_view.tan_half_fov();

        let resolution = glam::Vec2::new(
            config.resolution_in_pixel[0] as f32,
            config.resolution_in_pixel[1] as f32,
        );
        let pixel_world_size_from_camera_distance = match config.projection_from_view {
            Projection::Perspective { .. } => {
                // Determine how wide a pixel is in world space at unit distance from the camera.
                //
                // derivation:
                // tan(FOV / 2) = (screen_in_world / 2) / distance
                // screen_in_world = tan(FOV / 2) * distance * 2
                //
                // want: pixels in world per distance, i.e (screen_in_world / resolution / distance)
                // => (resolution / screen_in_world / distance) = tan(FOV / 2) * distance * 2 / resolution / distance =
                //                                              = tan(FOV / 2) * 2.0 / resolution
                tan_half_fov * 2.0 / resolution
            }
            Projection::Orthographic {
                vertical_world_size,
                ..
            } => {
                glam::vec2(
                    vertical_world_size * resolution.x / resolution.y,
                    vertical_world_size,
                ) / resolution
            }
        };

        // Finally, apply a viewport transformation to the projection.
        let ndc_scale_and_translation = config
            .viewport_transformation
            .to_ndc_scale_and_translation();
        let projection_from_view = ndc_scale_and_translation * projection_from_view;

        // Need to take into account that a smaller or bigger portion of the world scale is visible now.
        let pixel_world_size_from_camera_distance =
            pixel_world_size_from_camera_distance * config.viewport_transformation.scale();

        let mut view_from_world = config.view_from_world.to_mat4();
        // For OrthographicCameraMode::TopLeftCorner, we want Z facing forward.
        match config.projection_from_view {
            Projection::Orthographic { camera_mode, .. } => match camera_mode {
                OrthographicCameraMode::TopLeftCornerAndExtendZ => {
                    *view_from_world.col_mut(2) = -view_from_world.col(2);
                }
                OrthographicCameraMode::NearPlaneCenter => {}
            },
            Projection::Perspective { .. } => {}
        }

        // If the viewport transformation stretches the image,
        // a pixel covers a different world size in x and y.
        // Scale world space along the camera's x and y axes until a pixel is square again,
        // so that sizes in UI points come out the same in both directions.
        let (pixel_world_size_from_camera_distance, aspect_corrected_from_world) = {
            let size = pixel_world_size_from_camera_distance;
            // Rounding the viewport to whole pixels changes its size by up to one pixel per axis,
            // which stretches it by up to this much without being visible.
            let rounding_stretch = 1.0 / config.resolution_in_pixel[0].max(1) as f32
                + 1.0 / config.resolution_in_pixel[1].max(1) as f32;
            if (size.x / size.y - 1.0).abs() <= rounding_stretch {
                (size.x, glam::Mat4::IDENTITY)
            } else {
                let square_size = (size.x * size.y).sqrt();
                let scale_in_view = glam::Mat4::from_scale(glam::vec3(
                    square_size / size.x,
                    square_size / size.y,
                    1.0,
                ));
                (
                    square_size,
                    view_from_world.inverse() * scale_in_view * view_from_world,
                )
            }
        };

        let camera_position = config.view_from_world.inverse().translation();
        let camera_forward = -view_from_world.row(2).truncate();
        let projection_from_world = projection_from_view * view_from_world;
        let framebuffer_resolution = glam::vec2(
            config.resolution_in_pixel[0] as _,
            config.resolution_in_pixel[1] as _,
        );

        // Setup frame uniform buffer
        let frame_uniform_buffer_content = FrameUniformBuffer {
            view_from_world: glam::Affine3A::from_mat4(view_from_world).into(),
            projection_from_view: projection_from_view.into(),
            projection_from_world: projection_from_world.into(),
            aspect_corrected_from_world: aspect_corrected_from_world.into(),
            projection_from_aspect_corrected: (projection_from_world
                * aspect_corrected_from_world.inverse())
            .into(),
            camera_position,
            camera_forward,
            pixel_world_size_from_camera_distance,
            pixels_per_point: config.pixels_per_point,
            tan_half_fov,
            device_tier: ctx.device_caps().tier as u32,
            deterministic_rendering: match config.render_mode {
                RenderMode::Beautiful => 0,
                RenderMode::Deterministic => 1,
            },
            framebuffer_resolution,
            focal_length_in_pixels: framebuffer_resolution / (2.0 * tan_half_fov),
            end_padding: Default::default(),
        };
        let frame_uniform_buffer = create_and_fill_uniform_buffer(
            ctx,
            format!("{:?} - frame uniform buffer", config.name).into(),
            frame_uniform_buffer_content,
        );

        let bind_group_0 = ctx.global_bindings.create_bind_group(
            &ctx.gpu_resources,
            &ctx.device,
            frame_uniform_buffer,
        );

        let mut debug_overlays: Vec<QueueableDrawData> = Vec::new();

        let outline_mask_processor = config.outline_config.as_ref().map(|outline_config| {
            OutlineMaskProcessor::new(
                ctx,
                outline_config,
                &config.name,
                config.resolution_in_pixel,
            )
        });
        let picking_processor = if let Some(picking_config) = config.picking_config {
            let picking_processor = PickingLayerProcessor::new(
                ctx,
                &config.name,
                config.resolution_in_pixel.into(),
                picking_config.picking_rect,
                &frame_uniform_buffer_content,
                picking_config.show_debug_view,
                picking_config.readback_identifier,
            );

            if picking_config.show_debug_view {
                debug_overlays.push(
                    DebugOverlayDrawData::new(
                        ctx,
                        &picking_processor.picking_target,
                        config.resolution_in_pixel.into(),
                        picking_config.picking_rect,
                    )?
                    .into(),
                );
            }

            Some(picking_processor)
        } else {
            None
        };

        let active_draw_phases = {
            let mut active_draw_phases = DrawPhase::Opaque
                | DrawPhase::Background
                | DrawPhase::Volume
                | DrawPhase::Transparent
                | DrawPhase::Compositing;
            if config.outline_config.is_some() {
                active_draw_phases |= DrawPhase::OutlineMask | DrawPhase::OutlineMaskNoDepth;
            }
            if picking_processor.is_some() {
                active_draw_phases |= DrawPhase::PickingLayer;
            }
            // TODO(andreas): should not always be active.
            // TODO(andreas): The fact that this is a draw phase is actually a bit dubious.
            //if screenshot_processor.is_some() {
            active_draw_phases |= DrawPhase::CompositingScreenshot;
            //}

            active_draw_phases
        };

        let draw_phase_manager = DrawPhaseManager::new(active_draw_phases);

        let setup = ViewTargetSetup {
            name: config.name,
            view_id,
            camera_position: camera_position.into(),
            bind_group_0,
            main_target_msaa,
            main_target_resolved,
            depth_buffer,
            resolution_in_pixel: config.resolution_in_pixel,
        };

        ctx.active_frame
            .num_view_builders_created
            .fetch_add(1, std::sync::atomic::Ordering::Release);

        let depth_resolve_processor = DepthResolveProcessor::new(ctx, &setup.depth_buffer);

        let mut view_builder = Self {
            setup,
            draw_phase_manager,
            outline_mask_processor,
            screenshot_processor: Default::default(),
            picking_processor,
            depth_resolve_processor,
            initial_depth: None,
        };

        view_builder.queue_draw(
            ctx,
            CompositorDrawData::new(
                ctx,
                &view_builder.setup.main_target_resolved,
                view_builder
                    .outline_mask_processor
                    .as_ref()
                    .map(|p| p.final_voronoi_texture()),
                view_builder
                    .outline_mask_processor
                    .as_ref()
                    .map(|p| p.coverage_texture()),
                config.outline_config.as_ref(),
                config.blend_with_background,
                config.mirror,
            )?,
        )?;

        for debug_overlay in debug_overlays {
            view_builder.queue_draw(ctx, debug_overlay)?;
        }

        Ok(view_builder)
    }

    /// Resolution in pixels as configured on view builder creation.
    pub fn resolution_in_pixel(&self) -> [u32; 2] {
        self.setup.resolution_in_pixel
    }

    /// Initializes the depth buffer with a copy of `depth` when drawing, instead of clearing it.
    ///
    /// This lets primitives drawn by `re_renderer` be occluded by geometry drawn by another
    /// renderer, e.g. when embedding `re_renderer` in a game engine.
    ///
    /// `depth` must have [`wgpu::TextureUsages::COPY_SRC`] usage, the same format
    /// ([`Self::MAIN_TARGET_DEPTH_FORMAT`]), size and sample count as this view's depth buffer,
    /// and use the same reverse-z convention (`0.0` is far).
    /// With MSAA enabled, the device must support copying into a multisampled depth texture.
    pub fn set_initial_depth(&mut self, depth: &wgpu::Texture) -> Result<(), ViewBuilderError> {
        let desc = &self.setup.depth_buffer.creation_desc;
        if !desc.usage.contains(wgpu::TextureUsages::COPY_DST) {
            return Err(ViewBuilderError::InvalidInitialDepth(
                "this device cannot copy into a multisampled depth buffer; disable MSAA".to_owned(),
            ));
        }
        if depth.format() != desc.format
            || depth.size() != desc.size
            || depth.sample_count() != desc.sample_count
            || !depth.usage().contains(wgpu::TextureUsages::COPY_SRC)
        {
            return Err(ViewBuilderError::InvalidInitialDepth(format!(
                "expected format {:?}, size {:?}, sample count {} and COPY_SRC usage, got {:?}, {:?}, {} and {:?}",
                desc.format,
                desc.size,
                desc.sample_count,
                depth.format(),
                depth.size(),
                depth.sample_count(),
                depth.usage(),
            )));
        }
        self.initial_depth = Some(depth.clone());
        Ok(())
    }

    pub fn queue_draw(
        &mut self,
        ctx: &RenderContext,
        draw_data: impl Into<QueueableDrawData>,
    ) -> Result<&mut Self, crate::RendererRegistrationError> {
        let view_info = DrawableCollectionViewInfo {
            view_id: self.setup.view_id,
            camera_world_position: self.setup.camera_position,
        };
        self.draw_phase_manager
            .add_draw_data(ctx, draw_data.into(), &view_info)?;
        Ok(self)
    }

    /// Draws the frame as instructed to a temporary HDR target.
    pub fn draw(
        &mut self,
        ctx: &RenderContext,
        clear_color: Rgba,
    ) -> Result<wgpu::CommandBuffer, PoolError> {
        re_tracing::profile_function!();

        let setup = &self.setup;

        let has_volume_phase = !self
            .draw_phase_manager
            .drawables_for_phase(DrawPhase::Volume)
            .is_empty();
        let reads_mainphase_depth_buffer = has_volume_phase;

        let pipelines = ctx.gpu_resources.render_pipelines.resources();
        let needs_msaa_resolve = ctx.render_config().msaa_mode != MsaaMode::Off;

        // Prepare the drawables for drawing!
        self.draw_phase_manager.sort_drawables(ctx.renderers());

        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(setup.name.clone().get()),
            });

        if let Some(initial_depth) = &self.initial_depth {
            encoder.copy_texture_to_texture(
                initial_depth.as_image_copy(),
                setup.depth_buffer.texture.as_image_copy(),
                setup.depth_buffer.creation_desc.size,
            );
        }

        {
            re_tracing::profile_scope!("main target pass");

            let resolve_target_now = !has_volume_phase && needs_msaa_resolve;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Label::from(format!("{} - main pass", setup.name)).wgpu_label(),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &setup.main_target_msaa.default_view,
                    depth_slice: None,
                    resolve_target: resolve_target_now
                        .then_some(&setup.main_target_resolved.default_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear_color.r() as f64,
                            g: clear_color.g() as f64,
                            b: clear_color.b() as f64,
                            a: clear_color.a() as f64,
                        }),
                        store: if resolve_target_now {
                            // Don't care about the result, if it's going to be resolved to the resolve target.
                            // This can have be much better perf, especially on tiler gpus.
                            wgpu::StoreOp::Discard
                        } else {
                            // Otherwise, we do need the result for the next pass.
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &setup.depth_buffer.default_view,
                    depth_ops: Some(wgpu::Operations {
                        load: if self.initial_depth.is_some() {
                            wgpu::LoadOp::Load
                        } else {
                            Self::DEFAULT_DEPTH_CLEAR
                        },
                        store: if reads_mainphase_depth_buffer {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            pass.set_bind_group(0, &setup.bind_group_0, &[]);

            for phase in [
                DrawPhase::Opaque,
                DrawPhase::Background,
                DrawPhase::Transparent,
            ] {
                self.draw_phase_manager
                    .draw(ctx.renderers(), &pipelines, phase, None, &mut pass);
            }
        }

        // Provide depth buffer reads iff needed.
        let scene_depth_bind_group = if reads_mainphase_depth_buffer {
            let depth_texture = self
                .depth_resolve_processor
                .resolve(&mut encoder, &pipelines)?;
            Some(ctx.gpu_resources.bind_groups.alloc(
                &ctx.device,
                &ctx.gpu_resources,
                &BindGroupDesc {
                    label: format!("{:?} - volume scene depth", setup.name).into(),
                    entries: smallvec![BindGroupEntry::DefaultTextureView(depth_texture.handle)],
                    layout: Self::scene_depth_bind_group_layout(ctx),
                },
            ))
        } else {
            None
        };

        if has_volume_phase {
            re_tracing::profile_scope!("volume pass");

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Label::from(format!("{} - volume pass", setup.name)).wgpu_label(),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &setup.main_target_msaa.default_view,
                    depth_slice: None,
                    resolve_target: needs_msaa_resolve
                        .then_some(&setup.main_target_resolved.default_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: if needs_msaa_resolve {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &setup.bind_group_0, &[]);
            self.draw_phase_manager.draw(
                ctx.renderers(),
                &pipelines,
                DrawPhase::Volume,
                scene_depth_bind_group.as_ref(),
                &mut pass,
            );
        }

        if let Some(picking_processor) = &self.picking_processor {
            {
                let mut pass = picking_processor.begin_render_pass(&setup.name, &mut encoder);
                // The picking processor supplies group 0 with its cropped camera.
                self.draw_phase_manager.draw(
                    ctx.renderers(),
                    &pipelines,
                    DrawPhase::PickingLayer,
                    scene_depth_bind_group.as_ref(),
                    &mut pass,
                );
            }
            match picking_processor.end_render_pass(&mut encoder, &pipelines) {
                Err(PickingLayerError::ResourcePoolError(err)) => {
                    return Err(err);
                }
                Err(PickingLayerError::ReadbackError(err)) => {
                    re_log::warn_once!("Failed to schedule picking data readback: {err}");
                }
                Ok(()) => {}
            }
        }

        if let Some(outline_mask_processor) = &self.outline_mask_processor {
            re_tracing::profile_scope!("outlines");
            {
                re_tracing::profile_scope!("outline mask pass");
                let mut pass = outline_mask_processor.start_mask_render_pass(&mut encoder);
                pass.set_bind_group(0, &setup.bind_group_0, &[]);
                self.draw_phase_manager.draw(
                    ctx.renderers(),
                    &pipelines,
                    DrawPhase::OutlineMask,
                    scene_depth_bind_group.as_ref(),
                    &mut pass,
                );
                self.draw_phase_manager.draw(
                    ctx.renderers(),
                    &pipelines,
                    DrawPhase::OutlineMaskNoDepth,
                    scene_depth_bind_group.as_ref(),
                    &mut pass,
                );
            }
            outline_mask_processor.compute_outlines(&pipelines, &mut encoder)?;
        }

        if let Some(screenshot_processor) = &self.screenshot_processor {
            {
                let mut pass = screenshot_processor.begin_render_pass(&setup.name, &mut encoder);
                pass.set_bind_group(0, &setup.bind_group_0, &[]);
                self.draw_phase_manager.draw(
                    ctx.renderers(),
                    &pipelines,
                    DrawPhase::CompositingScreenshot,
                    None,
                    &mut pass,
                );
            }
            match screenshot_processor.end_render_pass(&mut encoder) {
                Ok(()) => {}
                Err(err) => {
                    re_log::warn_once!("Failed to schedule screenshot data readback: {err}");
                }
            }
        }

        Ok(encoder.finish())
    }

    /// Schedules the taking of a screenshot.
    ///
    /// Needs to be called before [`ViewBuilder::draw`].
    /// Can only be called once per frame per [`ViewBuilder`].
    ///
    /// Data from the screenshot needs to be retrieved via [`crate::ScreenshotProcessor::next_readback_result`].
    /// To do so, you need to pass the exact same `identifier` and type of user data as you've done here:
    /// ```no_run
    /// use re_renderer::{view_builder::ViewBuilder, RenderContext, ScreenshotProcessor};
    /// fn take_screenshot(ctx: &RenderContext, view_builder: &mut ViewBuilder) {
    ///     view_builder.schedule_screenshot(&ctx, 42, "My screenshot".to_owned());
    /// }
    /// fn receive_screenshots(ctx: &RenderContext) {
    ///     while ScreenshotProcessor::next_readback_result::<String>(ctx, 42, |data, extent, user_data| {
    ///             re_log::info!("Received screenshot {}", user_data);
    ///         },
    ///     ).is_some()
    ///     {}
    /// }
    /// ```
    ///
    /// Received data that isn't retrieved for more than a frame will be automatically discarded.
    pub fn schedule_screenshot<T: 'static + Send + Sync>(
        &mut self,
        ctx: &RenderContext,
        identifier: GpuReadbackIdentifier,
        user_data: T,
    ) -> Result<(), ViewBuilderError> {
        if self.screenshot_processor.is_some() {
            return Err(ViewBuilderError::ScreenshotAlreadyScheduled);
        }

        self.screenshot_processor = Some(ScreenshotProcessor::new(
            ctx,
            &self.setup.name,
            self.setup.resolution_in_pixel.into(),
            identifier,
            user_data,
        ));

        Ok(())
    }

    /// Composites the final result of a `ViewBuilder` to a given output `RenderPass`.
    ///
    /// The bound surface(s) on the `RenderPass` are expected to be the same format as specified on `Context` creation.
    /// `screen_position` specifies where on the output pass the view is placed.
    pub fn composite(&self, ctx: &RenderContext, pass: &mut wgpu::RenderPass<'_>) {
        re_tracing::profile_function!();

        pass.set_bind_group(0, &self.setup.bind_group_0, &[]);

        self.draw_phase_manager.draw(
            ctx.renderers(),
            &ctx.gpu_resources.render_pipelines.resources(),
            DrawPhase::Compositing,
            None,
            pass,
        );
    }
}

impl ViewBuilder {
    /// Scene-depth phase bindings for volumes, including their outline and picking passes.
    /// Picking keeps the same layout but does not sample scene depth.
    pub fn scene_depth_bind_group_layout(ctx: &RenderContext) -> GpuBindGroupLayoutHandle {
        ctx.gpu_resources.bind_group_layouts.get_or_create(
            &ctx.device,
            &BindGroupLayoutDesc {
                label: "ViewBuilder::scene_depth_bind_group_layout".into(),
                entries: vec![wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color32, PointCloudBuilder, Size};

    const SIZE: u32 = 64;

    /// Fills a depth texture with `initial_depth`, uses it as initial depth for drawing a red
    /// point in the middle of the view, and returns the resulting color in the middle.
    fn center_color_after_drawing_point(initial_depth: f32) -> [u8; 4] {
        let mut ctx = RenderContext::new_test();
        let texture = |format, sample_count, usage| {
            ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            })
        };
        let depth_texture = texture(
            ViewBuilder::MAIN_TARGET_DEPTH_FORMAT,
            ctx.render_config().msaa_mode.sample_count(),
            wgpu::TextureUsages::COPY_SRC,
        );
        let output_texture = texture(ctx.output_format_color(), 1, wgpu::TextureUsages::COPY_SRC);
        // `SIZE * 4` bytes per row is a multiple of `COPY_BYTES_PER_ROW_ALIGNMENT`.
        let readback_buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (SIZE * SIZE * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        ctx.execute_test_frame(|ctx| {
            let mut encoder = ctx.device.create_command_encoder(&Default::default());
            // Stand-in for another renderer filling the depth buffer.
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_texture.create_view(&Default::default()),
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(initial_depth),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            let mut view_builder = ViewBuilder::new(
                ctx,
                TargetConfiguration {
                    resolution_in_pixel: [SIZE, SIZE],
                    ..Default::default()
                },
                ViewBuilderId::new(0),
            )
            .expect("Failed to create view builder");
            view_builder
                .set_initial_depth(&depth_texture)
                .expect("Failed to set initial depth");
            let mut points = PointCloudBuilder::new(ctx);
            points.batch("point").add_points_slow(
                &[glam::vec3(0.0, 0.0, -5.0)],
                &[Size::new_scene_units(1.0)],
                &[Color32::RED],
                &[],
            );
            view_builder
                .queue_draw(
                    ctx,
                    points.into_draw_data().expect("Failed to build points"),
                )
                .expect("Failed to queue points");
            let draw_commands = view_builder.draw(ctx, Rgba::BLACK).expect("Failed to draw");

            let mut composite_encoder = ctx.device.create_command_encoder(&Default::default());
            {
                let mut pass = composite_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &output_texture.create_view(&Default::default()),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                view_builder.composite(ctx, &mut pass);
            }
            composite_encoder.copy_texture_to_buffer(
                output_texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback_buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(SIZE * 4),
                        rows_per_image: None,
                    },
                },
                output_texture.size(),
            );
            [encoder.finish(), draw_commands, composite_encoder.finish()]
        });

        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |_| {});
        ctx.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("Failed to wait for readback");
        let color: Vec<[u8; 4]> = bytemuck::pod_collect_to_vec(
            &readback_buffer
                .slice(..)
                .get_mapped_range()
                .expect("Failed to map readback buffer"),
        );
        color[(SIZE / 2 * SIZE + SIZE / 2) as usize]
    }

    #[test]
    fn initial_depth_occludes() {
        // Reverse-z: 0.0 is infinitely far away, 1.0 is the near plane.
        let [r, _, _, _] = center_color_after_drawing_point(0.0);
        assert!(r > 100, "point should be visible in front of far depth");
        let [r, _, _, _] = center_color_after_drawing_point(1.0);
        assert_eq!(r, 0, "point should be occluded by near depth");
    }

    /// Renders `add_drawables` into a `SIZE x SIZE` view with `MsaaMode::Off` and returns RGBA8 pixels.
    fn render_no_msaa(
        ctx: &mut RenderContext,
        projection_from_view: Projection,
        add_drawables: impl FnOnce(&RenderContext, &mut ViewBuilder),
    ) -> Vec<[u8; 4]> {
        let output_texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ctx.output_format_color(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let readback_buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (SIZE * SIZE * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        ctx.execute_test_frame(|ctx| {
            let mut view_builder = ViewBuilder::new(
                ctx,
                TargetConfiguration {
                    resolution_in_pixel: [SIZE, SIZE],
                    projection_from_view,
                    ..Default::default()
                },
                ViewBuilderId::new(0),
            )
            .expect("Failed to create view builder");
            add_drawables(ctx, &mut view_builder);
            let draw_commands = view_builder.draw(ctx, Rgba::BLACK).expect("Failed to draw");

            let mut composite_encoder = ctx.device.create_command_encoder(&Default::default());
            {
                let mut pass = composite_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &output_texture.create_view(&Default::default()),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                view_builder.composite(ctx, &mut pass);
            }
            composite_encoder.copy_texture_to_buffer(
                output_texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback_buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(SIZE * 4),
                        rows_per_image: None,
                    },
                },
                output_texture.size(),
            );
            [draw_commands, composite_encoder.finish()]
        });

        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |_| {});
        ctx.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("Failed to wait for readback");
        bytemuck::pod_collect_to_vec(
            &readback_buffer
                .slice(..)
                .get_mapped_range()
                .expect("Failed to map readback buffer"),
        )
    }

    // Regression test for https://github.com/rerun-io/rerun/issues/13046
    #[test]
    fn no_msaa_discards_uncovered_quad_corners() {
        use crate::renderer::{DepthCloud, DepthCloudDrawData, DepthClouds, LineStripFlags};
        use crate::resource_managers::ImageDataDesc;
        use crate::{AlphaChannelUsage, Colormap, LineDrawableBuilder};

        let mut ctx = RenderContext::new_test_with_config(RenderConfig {
            msaa_mode: MsaaMode::Off,
        });
        let perspective = TargetConfiguration::default().projection_from_view;
        let orthographic = Projection::Orthographic {
            camera_mode: OrthographicCameraMode::NearPlaneCenter,
            vertical_world_size: 2.0,
            far_plane_distance: 100.0,
        };
        let pixel = |img: &[[u8; 4]], x: u32, y: u32| img[(y * SIZE + x) as usize];

        // 1. Point cloud (both perspective `sphere_quad_coverage` and orthographic `circle_quad_coverage`):
        // foreground red point drawn before a larger background blue point.
        // Pixel (18, 18) sits inside the foreground quad [16..48, 16..48] but outside its radius.
        for (proj, fg_r, bg_r) in [(perspective, 1.75, 5.0), (orthographic, 0.5, 0.9)] {
            let img = render_no_msaa(&mut ctx, proj, |ctx, view| {
                let mut points = PointCloudBuilder::new(ctx);
                points.batch("points").add_points_slow(
                    &[glam::vec3(0.0, 0.0, -5.0), glam::vec3(0.0, 0.0, -8.0)],
                    &[Size::new_scene_units(fg_r), Size::new_scene_units(bg_r)],
                    &[Color32::RED, Color32::BLUE],
                    &[],
                );
                view.queue_draw(ctx, points.into_draw_data().unwrap())
                    .unwrap();
            });
            assert!(matches!(
                pixel(&img, SIZE / 2, SIZE / 2),
                [201..=255, 0, 0, _]
            ));
            assert!(matches!(pixel(&img, 18, 18), [0, 0, 201..=255, _]));
        }

        // 2. Perspective depth cloud: 1x1 depth sample at z = -5 with radius 1.75 (white) over blue background.
        let depth_img = render_no_msaa(&mut ctx, perspective, |ctx, view| {
            let depth_tex = ctx
                .texture_manager_2d
                .get_or_create(
                    0x13046,
                    ctx,
                    ImageDataDesc {
                        label: "test_depth".into(),
                        data: bytemuck::cast_slice(&[5.0_f32]).into(),
                        format: wgpu::TextureFormat::R32Float.into(),
                        width_height: [1, 1],
                        alpha_channel_usage: AlphaChannelUsage::Opaque,
                    },
                )
                .unwrap();
            let depth_cloud = DepthCloudDrawData::new(
                ctx,
                &DepthClouds {
                    clouds: vec![DepthCloud {
                        world_from_rdf: glam::Affine3A::from_rotation_y(std::f32::consts::PI),
                        depth_camera_intrinsics: glam::Mat3::IDENTITY,
                        world_depth_from_texture_depth: 1.0,
                        point_radius_from_world_depth: 0.35,
                        min_max_depth_in_world: [0.0, 5.0],
                        depth_dimensions: glam::UVec2::ONE,
                        depth_texture: depth_tex,
                        colormap: Colormap::Grayscale,
                        outline_mask_id: Default::default(),
                        picking_object_id: Default::default(),
                    }],
                    radius_boost_in_ui_points_for_outlines: 0.0,
                },
            )
            .unwrap();
            view.queue_draw(ctx, depth_cloud).unwrap();

            let mut bg = PointCloudBuilder::new(ctx);
            bg.batch("bg").add_points_slow(
                &[glam::vec3(0.0, 0.0, -8.0)],
                &[Size::new_scene_units(5.0)],
                &[Color32::BLUE],
                &[],
            );
            view.queue_draw(ctx, bg.into_draw_data().unwrap()).unwrap();
        });
        assert!(matches!(
            pixel(&depth_img, SIZE / 2, SIZE / 2),
            [201..=255, 201..=255, 201..=255, _]
        ));
        assert!(matches!(pixel(&depth_img, 18, 18), [0, 0, 201..=255, _]));

        // 3. Round-capped line strip: segment [-0.1, 0.1] at z = -5 with radius 0.4 over blue background.
        // Pixel (46, 21) lies inside the +X cap quad [x <= 0.5, |y| <= 0.4] but outside the round cap.
        let line_img = render_no_msaa(&mut ctx, orthographic, |ctx, view| {
            let mut lines = LineDrawableBuilder::new(ctx);
            lines
                .batch("line")
                .add_segment(glam::vec3(-0.1, 0.0, -5.0), glam::vec3(0.1, 0.0, -5.0))
                .radius(Size::new_scene_units(0.4))
                .color(Color32::RED)
                .flags(LineStripFlags::STRIP_FLAGS_OUTWARD_EXTENDING_ROUND_CAPS);
            view.queue_draw(ctx, lines.into_draw_data().unwrap())
                .unwrap();

            let mut bg = PointCloudBuilder::new(ctx);
            bg.batch("bg").add_points_slow(
                &[glam::vec3(0.0, 0.0, -8.0)],
                &[Size::new_scene_units(0.9)],
                &[Color32::BLUE],
                &[],
            );
            view.queue_draw(ctx, bg.into_draw_data().unwrap()).unwrap();
        });
        assert!(matches!(
            pixel(&line_img, SIZE / 2, SIZE / 2),
            [201..=255, 0, 0, _]
        ));
        assert!(matches!(pixel(&line_img, 46, 21), [0, 0, 201..=255, _]));
    }
}
