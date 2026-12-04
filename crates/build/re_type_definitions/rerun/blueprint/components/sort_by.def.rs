// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// The column and direction a table's rows are sorted by.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rerun(state = "unstable")]
#[rust(derive(PartialEq, Eq, Hash))]
#[rust(repr = "transparent")]
pub struct SortBy {
    pub sort_by: rerun::blueprint::encodings::SortBy,
}
