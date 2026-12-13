use re_viewer_context::{ContainerId, Contents, ViewId};

use crate::ViewBlueprint;

/// Mutation actions to perform on the viewport tree at the end of the frame.
///
/// These are deferred so that we have an immutable viewport during the duration of the frame.
#[derive(Clone, Debug)]
pub enum ViewportCommand {
    /// Set the whole viewport tree.
    SetTree(egui_tiles::Tree<ViewId>),

    /// Independently copy a configured container hierarchy next to its source.
    DuplicateContainer {
        source: ContainerId,
        target: ContainerId,
    },

    /// Add a new view to the provided container (or the root if `None`).
    AddView {
        view: ViewBlueprint,
        parent_container: Option<ContainerId>,
        position_in_parent: Option<usize>,

        /// Whether the heuristics added the view.
        from_heuristics: bool,
    },

    /// Add a new container of the provided kind to the provided container (or the root if `None`).
    AddContainer {
        container_kind: egui_tiles::ContainerKind,
        parent_container: Option<ContainerId>,
    },

    /// Change the kind of a container.
    SetContainerKind {
        /// The container to change.
        container_id: ContainerId,

        /// The new kind, e.g. tabs or grid.
        container_kind: egui_tiles::ContainerKind,
    },

    /// Ensure the tab for the provided view is focused (see [`egui_tiles::Tree::make_active`]).
    FocusTab(ViewId),

    /// Remove a container (recursively) or a view
    RemoveContents(Contents),

    /// Simplify the container with the provided options
    SimplifyContainer {
        /// The container whose children are simplified.
        container_id: ContainerId,

        /// Which simplifications to apply.
        options: egui_tiles::SimplificationOptions,
    },

    /// Make all column and row shares the same for this container
    MakeAllChildrenSameSize(ContainerId),

    /// Move some contents to a different container
    MoveContents {
        contents_to_move: Vec<Contents>,
        target_container: ContainerId,
        target_position_in_container: usize,
    },

    /// Move one or more [`Contents`] to a newly created container
    MoveContentsToNewContainer {
        contents_to_move: Vec<Contents>,
        new_container_kind: egui_tiles::ContainerKind,
        target_container: ContainerId,
        target_position_in_container: usize,
    },
}

impl ViewportCommand {
    /// Whether the heuristics sent this command.
    pub fn is_from_heuristics(&self) -> bool {
        matches!(
            self,
            Self::AddView {
                from_heuristics: true,
                ..
            }
        )
    }
}
