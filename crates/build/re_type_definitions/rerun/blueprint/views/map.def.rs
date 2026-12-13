// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A 2D map view to display geospatial primitives.
///
/// \example views/map title="Use a blueprint to create a map view." image="https://static.rerun.io/map_view/a6c5373d3ebf822c44533797789ed69290d6326b/1024w.png" alt="Map view with two purple points plotted over an OpenStreetMap street map"
#[rerun::rerun_type]
#[docs(keywords = "map, geospatial, geographic, latitude, longitude")]
#[rerun(view_identifier = "Map")]
pub struct MapView {
    /// Configures the zoom level of the map view.
    pub zoom: rerun::blueprint::archetypes::MapZoom,

    /// Configuration for the background map of the map view.
    pub background: rerun::blueprint::archetypes::MapBackground,
}
