// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// In which direction a hierarchical graph grows from its roots.
#[rerun::rerun_type]
#[repr(u8)]
#[rerun(scope = "blueprint")]
#[rust(derive(Copy, PartialEq, Eq))]
#[rerun(state = "unstable")]
pub enum GraphLayoutDirection {
    /// Children are placed to the right of their parents.
    Horizontal = 1,

    /// Children are placed below their parents.
    #[default]
    Vertical = 2,
}
