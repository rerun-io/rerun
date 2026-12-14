struct FrameUniformBuffer {
    /// Copy this into a local before you read a column from it.
    /// Safari can't compile a column read straight from a uniform `mat4x3f` ("no member named 'xyz' in 'PackedVec3<float>'").
    /// See <https://bugs.webkit.org/show_bug.cgi?id=320443>.
    view_from_world: mat4x3f,
    projection_from_view: mat4x4f,
    projection_from_world: mat4x4f,

    /// Scales world space along the camera's x and y axes, so that a pixel has the same world size in x and y.
    /// Identity unless a pixel covers a different world size in x and y.
    /// Shaders that span geometry with sizes in UI points do so in this space.
    aspect_corrected_from_world: mat4x4f,

    /// `projection_from_world` times the inverse of `aspect_corrected_from_world`.
    projection_from_aspect_corrected: mat4x4f,

    /// Camera position in world space.
    camera_position: vec3f,

    /// For perspective: Multiply this with a camera distance to get a measure of how wide a pixel is in world units.
    /// For orthographic: This is the world size value, independent of distance.
    /// Measured in the space of `aspect_corrected_from_world`.
    pixel_world_size_from_camera_distance: f32,

    /// Camera direction in world space.
    /// Same as -vec3f(view_from_world[0].z, view_from_world[1].z, view_from_world[2].z)
    camera_forward: vec3f,

    /// How many pixels there are per point.
    /// I.e. the UI zoom factor.
    pixels_from_point: f32,

    /// (tan(fov_y / 2) * aspect_ratio, tan(fov_y /2)), i.e. half ratio of screen dimension to screen distance in x & y.
    /// Both values are set to f32max for orthographic projection
    tan_half_fov: vec2f,

    /// re_renderer defined device tier.
    device_tier: u32,

    /// boolean (0/1): set to true for snapshot tests to minimize
    /// GPU/driver-specific stuff like alpha-to-coverage.
    deterministic_rendering: u32,

    /// Screen resolution in pixels.
    framebuffer_resolution: vec2f,

    /// Focal length in pixels: `framebuffer_resolution / (2 * tan_half_fov)`.
    /// Zero for orthographic projection.
    focal_length_in_pixels: vec2f,
};

@group(0) @binding(0)
var<uniform> frame: FrameUniformBuffer;

@group(0) @binding(1)
var nearest_sampler_repeat: sampler;
@group(0) @binding(2)
var nearest_sampler_clamped: sampler;
@group(0) @binding(3)
var trilinear_sampler_repeat: sampler;

// See config.rs#DeviceTier
const DEVICE_TIER_GLES = 0u;
const DEVICE_TIER_WEBGPU = 1u;
