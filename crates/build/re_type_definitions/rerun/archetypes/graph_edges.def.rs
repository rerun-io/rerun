// This is a Rerun type definition for the SDK, not executable code.
// It is parsed by `re_types_builder` to generate the Rust, Python and C++ bindings.

/// A list of edges in a graph.
///
/// By default, edges are undirected.
///
/// \example archetypes/graph_undirected !api title="Simple undirected graph" image="https://static.rerun.io/graph_undirected/9b8dca75ea245a3039d4b543bb681f3c314136a8/768w.png" alt="Graph view with three nodes labeled A, B, and C connected in a triangle by plain undirected edges"
/// \example archetypes/graph_directed title="Simple directed graph" image="https://static.rerun.io/graph_directed/4c8c26fac0d3f62b9e96ba5f690ecdfdbe951c26/768w.png" alt="Graph view with three nodes labeled A, B, and C connected in a cycle by arrows showing edge direction"
#[rerun::rerun_type]
#[docs(category = "Graph")]
#[docs(view_types = "GraphView")]
#[rerun(state = "stable")]
#[rerun(visualizer = "GraphEdges")]
#[rust(derive(PartialEq))]
pub struct GraphEdges {
    /// A list of node tuples.
    #[rerun(no_ui_edit)]
    #[rerun(required)]
    pub edges: Vec<rerun::components::GraphEdge>,

    /// Specifies if the graph is directed or undirected.
    ///
    /// If no [`rerun::components::GraphType`] is provided, the graph is assumed to be undirected.
    #[rerun(recommended)]
    pub graph_type: Option<rerun::components::GraphType>,
}
