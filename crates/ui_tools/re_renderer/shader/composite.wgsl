#import <./types.wgsl>
#import <./utils/srgb.wgsl>
#import <./global_bindings.wgsl>
#import <./screen_triangle_vertex.wgsl>

struct CompositeUniformBuffer {
    outline_color_layer_a: vec4f,
    outline_color_layer_b: vec4f,

    /// Color of the outline on the inner side of the edge. Zero alpha: each layer uses its own color.
    outline_inner_color: vec4f,

    outline_radius_pixel: f32,
    outline_inner_radius_pixel: f32,
    mirror: vec2u,
    blend_with_background: u32,
};

@group(1) @binding(0)
var<uniform> uniforms: CompositeUniformBuffer;

@group(1) @binding(1)
var color_texture: texture_2d<f32>;

@group(1) @binding(2)
var outline_voronoi_texture: texture_2d<f32>;

@group(1) @binding(3)
var outline_coverage_texture: texture_2d<u32>;

/// Signed distance to the closest outline edge for both outline layers: positive outside the object, negative inside.
///
/// The voronoi texture holds the offset to the closest edge,
/// and the coverage texture how many of the 4 mask samples the object covers.
///
/// The outline parts on either side of the edge split a partly covered pixel by its coverage.
/// Fully covered and uncovered pixels are always at least half a pixel from the edge.
fn outline_signed_distances(texcoord: vec2f) -> vec2f {
    let to_closest = textureSampleLevel(outline_voronoi_texture, nearest_sampler_clamped, texcoord, 0.0);
    let unsigned_distance = vec2f(length(to_closest.xy), length(to_closest.zw));
    let coverage_resolution = textureDimensions(outline_coverage_texture);
    let coverage_coord = min(vec2u(texcoord * vec2f(coverage_resolution)), coverage_resolution - vec2u(1u));
    let covered_samples = textureLoad(outline_coverage_texture, coverage_coord, 0).xy;

    let partial_distance = 0.5 - vec2f(covered_samples) / 4.0;
    let outside_distance = max(unsigned_distance, vec2f(0.5));
    let inside_distance = min(-unsigned_distance, vec2f(-0.5));
    return select(
        select(partial_distance, inside_distance, covered_samples == vec2u(4u)),
        outside_distance,
        covered_samples == vec2u(0u),
    );
}

@fragment
fn main(in: FragmentInput) -> @location(0) vec4f {
    let texcoord = select(in.texcoord, vec2f(1.0) - in.texcoord, uniforms.mirror != vec2u(0u));

    // Note that we can't use a simple textureLoad using @builtin(position) here despite the lack of filtering.
    // The issue is that positions provided by @builtin(position) are not dependent on the set viewport,
    // but are about the location of the texel in the target texture.
    var color = textureSample(color_texture, nearest_sampler_clamped, texcoord);


    // `blend_with_background` is a tristate (see `BlendWithBackground` in `view_builder.rs`):
    //   0 = No: opaque output, ignore alpha entirely.
    //   1 = AlphaToCoverage: source uses the alpha-to-coverage MSAA workaround.
    //   2 = Premultiplied: source is already correctly premultiplied alpha.
    if uniforms.blend_with_background == 0u {
        // To not apply the alpha-to-coverage hack needlessly and account for alpha from alpha to coverage,
        // we have to ignore alpha values if blending is disabled.
        color = vec4f(color.rgb, 1.0);
    } else if uniforms.blend_with_background == 1u {
        // TODO(andreas): We assume that the color from the texture does *not* have pre-multiplied alpha.
        // This is a brittle workaround for the alpha-to-coverage issue described in `ViewBuilder::MAIN_TARGET_ALPHA_TO_COVERAGE_COLOR_STATE`:
        // We need this because otherwise the feathered edges of alpha-to-coverage would be overly bright, as after
        // MSAA-resolve they end up with an unusually low alpha value relative to the color value.
        color = vec4f(color.rgb * color.a, color.a);
    } else {
        // Source is already premultiplied; no workaround needed.
        color = vec4f(color.rgb, color.a);
    }

    color = saturate(color); // TODO(andreas): Do something meaningful with values above 1

    // Apply srgb gamma curve - this is necessary since the final eframe output does *not* have an srgb format.
    // We can't do this with pre-multiplied alpha, because it would shift how additive the color is.
    //
    // Note that egui doing blending in non-linear is a workaround for otherwise poor text rendering, see:
    // * https://github.com/emilk/egui/pull/2071
    // * http://hikogui.org/2022/10/24/the-trouble-with-anti-aliasing.html
    color = srgba_premultiplied_from_linear_premultiplied(color);

    // Outlines are blended in gamma space, the same as egui blends its strokes.
    if uniforms.outline_radius_pixel > 0.0 {
        let signed_distance = outline_signed_distances(texcoord);

        // Each layer has an outer part and an inner part that meet at the edge of the object.
        // Layer a is at .x, layer b at .y.
        let outer = saturate(signed_distance + 0.5)
            * saturate(uniforms.outline_radius_pixel + 0.5 - signed_distance);
        let inner = f32(uniforms.outline_inner_radius_pixel > 0.0)
            * saturate(0.5 - signed_distance)
            * saturate(uniforms.outline_inner_radius_pixel + 0.5 + signed_distance);

        let layer_a = srgba_premultiplied_from_linear_premultiplied(uniforms.outline_color_layer_a);
        let layer_b = srgba_premultiplied_from_linear_premultiplied(uniforms.outline_color_layer_b);
        let inner_color = srgba_premultiplied_from_linear_premultiplied(uniforms.outline_inner_color);
        let color_a = outer.x * layer_a + inner.x * mix(layer_a, inner_color * layer_a.a, inner_color.a);
        let color_b = outer.y * layer_b + inner.y * mix(layer_b, inner_color * layer_b.a, inner_color.a);

        // Layer b covers layer a.
        // Adding them instead would give a wrong color wherever the two layers have different colors.
        let coverage_b = saturate(outer.y + inner.y);
        let outline_color = saturate(color_b + (1.0 - coverage_b) * color_a);
        color = color * (1.0 - outline_color.a) + outline_color;

        // Show only the outline. Useful for debugging.
        //color = outline_color;
    }

    return color;
}
