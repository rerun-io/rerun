// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A monochrome or color image.
///
/// See also [`rerun::archetypes::DepthImage`] and [`rerun::archetypes::SegmentationImage`].
///
/// Rerun also supports compressed images (JPEG, PNG, …), using [`rerun::archetypes::EncodedImage`].
/// For images that refer to video frames see [`rerun::archetypes::VideoFrameReference`].
/// Compressing images or using video data instead can save a lot of bandwidth and memory.
///
/// The raw image data is stored as a single buffer of bytes in a [`rerun::components::Blob`].
/// The meaning of these bytes is determined by the [`rerun::components::ImageFormat`] which specifies the resolution
/// and the pixel format (e.g. RGB, RGBA, …).
///
/// The order of dimensions in the underlying [`rerun::components::Blob`] follows the typical
/// row-major, interleaved-pixel image format.
///
/// \cpp Since the underlying [`rerun::components::Blob`] uses `rerun::Collection` internally,
/// \cpp data can be passed in without a copy from raw pointers or by reference from `std::vector`/`std::array`/c-arrays.
/// \cpp If needed, this "borrow-behavior" can be extended by defining your own `rerun::CollectionAdapter`.
///
/// \example archetypes/image_simple image="https://static.rerun.io/image_simple/5dd7f347e94ebd8fe76cd76609a02d0c25a42bf1/1024w.png" alt="2D view of a red image with a green square, with a hover tooltip showing the pixel position and RGB value"
/// \example archetypes/image_formats title="Logging images with various formats" image="https://static.rerun.io/image_formats/878966ca951339d1b043e5b3d0722ed13b681f73/1024w.png" alt="Four 2D views named image_bgr, image_green_only, image_rgb, and image_yuv422, each showing a color gradient image"
/// \example archetypes/image_advanced !api title="Image from file, PIL & OpenCV" image="https://static.rerun.io/image_advanced/bb45fb4b13ef5981381b5a7fd3b2d33b5687a1ee/1024w.png" alt="Four 2D views named from_file, from_opencv, from_pillow_rgb, and from_pillow_rgba, all showing the same green rounded square in a red frame"
/// \example archetypes/image_row_updates !api title="Update an image over time" image="https://static.rerun.io/image_column_updates/dbb533e02fd83837129754bc4377471f62472fb3/1024w.png" alt="2D view of a solid blue image with a cyan square on its right side, at the last step of the timeline"
/// \example archetypes/image_column_updates !api title="Update an image over time, in a single operation" image="https://static.rerun.io/image_column_updates/bac63f96b569a5cec4d28c3334d0ecee00348957/1024w.png" alt="2D view of a solid blue image with a cyan square on its right side, at the last step of the timeline"
#[rerun::rerun_type]
#[cpp(no_field_ctors)]
#[docs(category = "Image & tensor")]
#[docs(view_types = "Spatial2DView, Spatial3DView: if logged under a projection")]
#[rerun(state = "stable")]
#[rerun(visualizer = "Image")]
#[rust(derive(PartialEq))]
pub struct Image {
    /// The raw image data.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub buffer: rerun::components::ImageBuffer,

    /// The format of the image.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub format: rerun::components::ImageFormat,

    /// Opacity of the image, useful for layering several media.
    ///
    /// Defaults to 1.0 (fully opaque).
    #[rerun(optional)]
    pub opacity: Option<rerun::components::Opacity>,

    /// An optional floating point value that specifies the 2D drawing order.
    ///
    /// Objects with higher values are drawn on top of those with lower values.
    /// Defaults to `-10.0`.
    #[rerun(optional)]
    pub draw_order: Option<rerun::components::DrawOrder>,

    /// Optional filter used when a texel is magnified (displayed larger than a screen pixel).
    #[rerun(optional)]
    pub magnification_filter: Option<rerun::components::MagnificationFilter>,
}
