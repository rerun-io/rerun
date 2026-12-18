#import <../types.wgsl>
#import <../screen_triangle_vertex.wgsl>

@group(0) @binding(0)
var voronoi_texture: texture_2d<f32>;
@group(0) @binding(1)
var voronoi_sampler: sampler;

struct FrameUniformBuffer {
    step_width: i32,
    // There is actually more padding here. We're only putting this to satisfy lack of
    // wgt::DownlevelFlags::BUFFER_BINDINGS_NOT_16_BYTE_ALIGNED
    padding: vec3i,
};
@group(0) @binding(2)
var<uniform> uniforms: FrameUniformBuffer;


// The voronoi texture holds for each pixel the offset in pixels to its closest edge, see `jumpflooding_init_shared.wgsl`.
@fragment
fn main(in: FragmentInput) -> @location(0) vec4f {
    let resolution = vec2f(textureDimensions(voronoi_texture).xy);
    let pixel_step = vec2f(f32(uniforms.step_width), f32(uniforms.step_width)) / resolution;
    let pixel_coordinates = floor(resolution * in.texcoord);

    var closest_offset_a = vec2f(0.0);
    var closest_distance_sq_a = f32max;
    var closest_offset_b = vec2f(0.0);
    var closest_distance_sq_b = f32max;

    for (var y: i32 = -1; y <= 1; y += 1) {
        for (var x: i32 = -1; x <= 1; x += 1) {
            let neighbor_step = vec2f(f32(x), f32(y));
            let texcoord = in.texcoord + neighbor_step * pixel_step;
            let neighbor_offsets_a_and_b = textureSampleLevel(voronoi_texture, voronoi_sampler, texcoord, 0.0);

            // The sampler clamps to the border, so the sampled pixel is the clamped neighbor.
            let neighbor_coordinates = clamp(
                pixel_coordinates + neighbor_step * f32(uniforms.step_width),
                vec2f(0.0),
                resolution - vec2f(1.0),
            );
            let to_neighbor = neighbor_coordinates - pixel_coordinates;
            let offsets_a_and_b = neighbor_offsets_a_and_b + to_neighbor.xyxy;

            let distance_sq_a = dot(offsets_a_and_b.xy, offsets_a_and_b.xy);
            if closest_distance_sq_a > distance_sq_a {
                closest_distance_sq_a = distance_sq_a;
                closest_offset_a = offsets_a_and_b.xy;
            }

            let distance_sq_b = dot(offsets_a_and_b.zw, offsets_a_and_b.zw);
            if closest_distance_sq_b > distance_sq_b {
                closest_distance_sq_b = distance_sq_b;
                closest_offset_b = offsets_a_and_b.zw;
            }
        }
    }

    return vec4f(closest_offset_a, closest_offset_b);
}
