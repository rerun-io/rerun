// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// What kind of source to use for a visualizer component mapping.
#[rerun::rerun_type]
#[repr(u8)]
#[rerun(scope = "blueprint")]
#[rerun(state = "stable")]
#[rust(arrow_opt)]
pub enum ComponentSourceKind {
    /// Use the component of the entity defined by `source`.
    ///
    /// May or may not make use of a selector string.
    ///
    /// Selecting a source component that is not found on the entity is an error.
    #[default]
    SourceComponent = 1,

    /// Use a timeless override value that is defined in the blueprint.
    ///
    /// The override value is stored on the same entity as the visualizer instruction
    /// and uses the `target` as its component name.
    ///
    /// Selecting this source without an override value for the target component is an error.
    Override = 2,

    /// Default as specified on the view's blueprint.
    ///
    /// If the view doesn't specify a default for the target component name,
    /// a heuristically determined value will be used instead.
    Default = 3,

    /// Resolve the value from class and keypoint IDs using the recording's annotation context.
    ///
    /// If the annotation context does not provide a value, default values are used instead.
    /// (Any overlapping recording values for the target component are ignored.)
    ///
    /// This is only available for visualizers that support annotation context.
    /// Selecting it for an unsupported component is an error.
    AnnotationContext = 4,
}

/// One source of a visualizer component mapping.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rust(derive(Default, PartialEq, Eq))]
#[rust(arrow_opt)]
#[rerun(state = "unstable")]
pub struct ComponentMappingSource {
    /// What kind of source to pick.
    pub kind: rerun::blueprint::encodings::ComponentSourceKind,

    /// The component to read.
    ///
    /// For a source component it defaults to the `target` of the mapping if not specified.
    /// The other kinds don't use it.
    // Uses `String` instead of `Utf8` to allow nulls.
    pub source: Option<String>,

    /// Optional selector string using jq-like syntax to pick a specific field on `source`.
    ///
    /// Example: ".x" picks a field called "x" from the `source` if present.
    ///
    /// Defaults to empty string if not specified.
    /// Only sources of the source component kind use it.
    // Uses `String` instead of `Utf8` to allow nulls.
    pub selector: Option<String>,
    // Motivation for separating `source` and `selector`:
    // Component names may have dots in them, making parsing hard.
    // Example:
    // * component name: "andreas.position"  (where the selector is empty!)
    // * component query: "andreas.position.x" (where "x" is the selector)
    //
    // Counter argument:
    // May cause some UI complexity because we have now to make the distinction there on the fly.
}

/// Associate components of an entity to components of a visualizer.
/// \py
/// \py ⚠ TODO(#12600): The API for component mappings is still evolving, so this may change in the future.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rust(derive(PartialEq, Eq))]
#[rerun(state = "unstable")]
pub struct VisualizerComponentMapping {
    /// Target component name which is being mapped to.
    ///
    /// This represents a "slot" on the visualizer.
    pub target: rerun::encodings::Utf8,

    /// Where the values of the target come from.
    ///
    /// The viewer currently supports exactly one source per mapping.
    pub sources: Vec<rerun::blueprint::encodings::ComponentMappingSource>,
}
