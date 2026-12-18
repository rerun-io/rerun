#import <../types.wgsl>
#import <../screen_triangle_vertex.wgsl>

struct JumpfloodingInitOutput {
    /// Offsets in pixels to the closest edge for both layers, see `compute_edge_offsets`.
    @location(0) edge_offsets: vec4f,

    /// Number of covered mask samples for each layer, see `jumpflooding_init_output`.
    @location(1) covered_samples: vec2u,
}

// Computes the offset in pixels from a pixel to its closest edge, for both layers.
//
// The voronoi texture stores offsets instead of absolute pixel coordinates,
// since 16 bit floats are exact for small values only.
fn compute_edge_offsets(unnormalized_edge_pos_a_and_b: vec4f, num_edges_a_and_b: vec2f) -> vec4f {
    // Normalize edges and get range from [0, 1] to [-0.5, 0.5].
    let edge_pos_a_and_b = unnormalized_edge_pos_a_and_b / num_edges_a_and_b.xxyy - vec4f(0.5);

    // We're outputting pixel offsets instead of texture coordinate offsets.
    // This way we don't need to correct for aspect ratio when comparing distances in the jumpflooding steps.
    // When computing the actual outlines themselves we're also interested in pixel distances, not texcoord distances.

    var offset_a: vec2f;
    if num_edges_a_and_b.x == 0.0 {
        offset_a = vec2f(f32max);
    } else {
        offset_a = edge_pos_a_and_b.xy;
    }
    var offset_b: vec2f;
    if num_edges_a_and_b.y == 0.0 {
        offset_b = vec2f(f32max);
    } else {
        offset_b = edge_pos_a_and_b.zw;
    }

    return vec4f(offset_a, offset_b);
}

// `covered_samples_a_and_b` is for each layer the number of mask samples in the pixel with a nonzero object id, out of 4.
// Without MSAA, it is either 0 or 4.
fn jumpflooding_init_output(unnormalized_edge_pos_a_and_b: vec4f, num_edges_a_and_b: vec2f, covered_samples_a_and_b: vec2u) -> JumpfloodingInitOutput {
    var out: JumpfloodingInitOutput;
    out.edge_offsets = compute_edge_offsets(unnormalized_edge_pos_a_and_b, num_edges_a_and_b);
    out.covered_samples = covered_samples_a_and_b;
    return out;
}
