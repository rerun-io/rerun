// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// Empties all the components of an entity.
///
/// The presence of a clear means that a latest-at query of components at a given path(s)
/// will not return any components that were logged at those paths before the clear.
/// Any logged components after the clear are unaffected by the clear.
///
/// This implies that a range query that includes time points that are before the clear,
/// still returns all components at the given path(s).
/// Meaning that in practice clears are ineffective when making use of visible time ranges.
/// Scalar plots are an exception: they track clears and use them to represent holes in the
/// data (i.e. discontinuous lines).
///
/// Recursive clears, which also clear all the entities below the one they are logged to, are
/// deprecated and will be removed in a future release.
/// Log a flat clear on each entity instead.
///
/// \example archetypes/clear_simple title="Flat" image="https://static.rerun.io/clear_simple/fd121c832360f29e7a673cc990f10e491738ed10/1024w.png" alt="3D view with red, green, and blue arrows forming three sides of a square, partway through logging and clearing them"
#[rerun::rerun_type]
#[cpp(no_default_ctor)]
#[docs(view_types = "Spatial2DView, Spatial3DView, TimeSeriesView")]
#[rerun(state = "stable")]
#[rerun(visualizer_none)]
#[rust(derive(PartialEq))]
#[rust(override_crate = "re_types_core")]
pub struct Clear {
    /// Whether to also clear all entities below the one this is logged to.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub is_recursive: rerun::components::ClearIsRecursive,
}
