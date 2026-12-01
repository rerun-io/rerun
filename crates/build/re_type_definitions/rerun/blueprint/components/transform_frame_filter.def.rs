// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Which kinds of transform frames to show.
#[rerun::rerun_type]
#[repr(u8)]
#[rerun(scope = "blueprint")]
#[rust(derive(Copy, PartialEq, Eq))]
#[rerun(state = "unstable")]
pub enum TransformFrameFilter {
    /// Only the implicit `tf#` frames derived from entity paths.
    Implicit = 1,

    /// Only explicitly named frames that have transforms.
    #[default]
    Named = 2,

    /// Only named frames that have no transforms.
    Unlinked = 3,

    /// Implicit, named, and unlinked frames.
    All = 4,
}
