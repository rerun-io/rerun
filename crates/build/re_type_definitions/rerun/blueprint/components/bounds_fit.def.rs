// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// How a view maps its visual bounds onto a view with a different aspect ratio.
#[rerun::rerun_type]
#[repr(u8)]
#[rerun(scope = "blueprint")]
pub enum BoundsFit {
    /// Keep the aspect ratio of the visual bounds.
    ///
    /// The bounds grow along one axis to the aspect ratio of the view,
    /// so things outside of them may also be visible.
    #[default]
    Letterbox = 1,

    /// Stretch the visual bounds over the whole view, scaling each axis on its own.
    Stretch = 2,
}
