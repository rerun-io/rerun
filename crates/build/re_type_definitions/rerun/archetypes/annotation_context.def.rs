// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// The annotation context provides additional information on how to display entities.
///
/// An annotation context associates class IDs with labels and colors
/// that can be reused across entities.
/// Entities refer to a class with [`rerun::components::ClassId`]s,
/// and to keypoints within that class with [`rerun::components::KeypointId`]s.
/// Log it on an entity or an ancestor of the entities that use it.
/// Each entity uses the nearest annotation context in its entity path hierarchy,
/// including its own path.
/// Annotation contexts are typically logged as static data, but can also change over time.
///
/// Each [`rerun::encodings::ClassDescription`] can also define keypoint labels,
/// colors, and connections.
/// Keypoints are supported for 2D and 3D points.
/// Keypoint properties override the corresponding class properties.
///
/// For fields that support annotation context, the Viewer uses recorded values when available.
/// Otherwise it uses the annotation context when class IDs or keypoint IDs are present.
/// You can explicitly select annotation context as a visualizer component source.
/// When selected explicitly, recorded values for that field are ignored.
/// If the context does not define a value, the Viewer uses the view default or visualizer fallback.
///
/// \py In Python, you can pass a list of tuples,
/// \py [`rerun::encodings::AnnotationInfo`] objects, or
/// \py [`rerun::encodings::ClassDescription`] objects.
/// \py An `AnnotationInfo` holds an ID and an optional label and color.
/// \py A `ClassDescription` also lets you specify keypoint annotations and connections.
/// \py
/// \py ```python
/// \py import rerun as rr
/// \py
/// \py rr.AnnotationContext([(1, "person", [255, 0, 0])])
/// \py rr.AnnotationContext([rr.AnnotationInfo(1, label="person", color=[255, 0, 0])])
/// \py rr.AnnotationContext([
/// \py     rr.ClassDescription(
/// \py         info=(1, "person", [255, 0, 0]),
/// \py         keypoint_annotations=[(0, "left shoulder"), (1, "right shoulder")],
/// \py         keypoint_connections=[(0, 1)],
/// \py     )
/// \py ])
/// \py ```
/// \example tutorials/annotation_context !api title="Classes and keypoints"
/// \example archetypes/annotation_context_rects !api title="Rectangles" image="https://static.rerun.io/annotation_context_rects/9b446c36011ed30fce7dc6ed03d5fd9557460f70/1200w.png" alt="Rerun Viewer with a 2D view of overlapping red and green rectangles, and the selection panel listing class ids, labels, and colors"
/// \example archetypes/annotation_context_segmentation title="Segmentation" image="https://static.rerun.io/annotation_context_segmentation/6c9e88fc9d44a08031cadd444c2e58a985cc1208/1200w.png" alt="2D view of a segmentation image with a red rectangle and a larger green rectangle on a muted red background"
/// \example archetypes/annotation_context_connections !api title="Connections" image="https://static.rerun.io/annotation_context_connections/4a8422bc154699c5334f574ff01b55c5cd1748e3/1200w.png" alt="3D view with four labeled keypoints (zero, one, two, three) joined by red lines defined in the annotation context"
#[rerun::rerun_type]
#[docs(view_types = "Spatial2DView, Spatial3DView")]
#[rerun(state = "unstable")]
#[rerun(visualizer_none)]
#[rust(derive(PartialEq))]
pub struct AnnotationContext {
    /// List of class descriptions, mapping class indices to class names, colors etc.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub context: rerun::components::AnnotationContext,
}
