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

    /// Use the column of the table the view shows, defined by `source`.
    ///
    /// `source` is the physical name of the column, and is required for this kind.
    /// Every record of the table gives one instance of the target, in the order of the table.
    /// For example, combining the columns `x` and `y` into the positions of [`archetypes.Points2D`](https://rerun.com/docs/reference/types/archetypes/points2d)
    /// draws one point per record.
    ///
    /// This is only available for views that show the records of a table.
    /// Selecting it otherwise, or for a column the table doesn't have, is an error.
    Column = 5,
}

/// One source of a visualizer component mapping.
#[rerun::rerun_type]
#[rerun(scope = "blueprint")]
#[rust(derive(Default, PartialEq, Eq))]
#[rust(arrow_opt)]
pub struct ComponentMappingSource {
    /// What kind of source to pick.
    pub kind: rerun::blueprint::encodings::ComponentSourceKind,

    /// The component or column to read, depending on `kind`.
    ///
    /// For a source component it defaults to the `target` of the mapping if not specified.
    /// A column requires it, and the other kinds don't use it.
    // Uses `String` instead of `Utf8` to allow nulls.
    pub source: Option<String>,

    /// Optional selector string using jq-like syntax to pick a specific field on `source`.
    ///
    /// Example: ".x" picks a field called "x" from the `source` if present.
    ///
    /// Defaults to empty string if not specified.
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
pub struct VisualizerComponentMapping {
    /// Target component name which is being mapped to.
    ///
    /// This represents a "slot" on the visualizer.
    pub target: rerun::encodings::Utf8,

    /// Where the values of the target come from.
    ///
    /// With one source, the target reads its values.
    /// Several sources are combined into one value per instance, with one source per element in element order.
    /// Source components and columns can be combined.
    ///
    /// When combining sources:
    ///
    /// - The target datatype must be a fixed size list with as many elements as there are sources.
    /// - Each source instance is cast to the element type of the target datatype.
    /// - The sources must have the same number of instances in each row.
    /// - The source components must have the same rows, with identical row ids or all static data.
    /// - A source component that is null or not logged in a row does not have that row.
    /// - A column is static data, so it can't be combined with a temporal source component.
    /// - If a selector finds nothing in a row, the target row is null.
    /// - If any source instance is null, the target instance is null.
    /// - The elements under a null instance are NaN for float element types and zero for integer element types.
    ///
    /// Breaking these rules is an error.
    ///
    /// For example, this Python mapping builds 2D positions from two scalar components:
    ///
    /// ```python
    /// from rerun.blueprint.encodings import ComponentMappingSource, ComponentSourceKind, VisualizerComponentMapping
    ///
    /// mapping = VisualizerComponentMapping(
    ///     "Points2D:positions",
    ///     sources=[
    ///         ComponentMappingSource(ComponentSourceKind.SourceComponent, source="coordinates:x"),
    ///         ComponentMappingSource(ComponentSourceKind.SourceComponent, source="coordinates:y"),
    ///     ],
    /// )
    /// ```
    pub sources: Vec<rerun::blueprint::encodings::ComponentMappingSource>,
}
