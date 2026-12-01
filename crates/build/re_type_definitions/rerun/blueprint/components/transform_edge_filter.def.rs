// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Which kinds of transforms to show.
#[rerun::rerun_type]
#[repr(u8)]
#[rerun(scope = "blueprint")]
#[rust(derive(Copy, PartialEq, Eq))]
#[rerun(state = "unstable")]
pub enum TransformEdgeFilter {
    /// Static and temporal transforms.
    #[default]
    All = 1,

    /// Only static transforms.
    Static = 2,

    /// Only temporal transforms.
    Temporal = 3,
}
