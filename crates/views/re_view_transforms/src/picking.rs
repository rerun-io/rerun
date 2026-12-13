//! Maps picked frames and transforms to viewer items, so that other views highlight them and the
//! selection panel shows them.
//!
//! A frame maps to what lives in it, and an edge maps to the entity that logged the transform.
//! The reverse maps entities hovered or selected elsewhere back to their frames and transforms.

use ahash::HashSet;
use re_chunk_store::LatestAtQuery;
use re_log_types::{ComponentPath, EntityPath};
use re_sdk_types::archetypes::CoordinateFrame;
use re_sdk_types::components::TransformFrameId;
use re_sdk_types::{ComponentIdentifier, TransformFrameIdHash};
use re_viewer_context::external::re_entity_db::EntityDb;
use re_viewer_context::{DataResultInteractionAddress, Item, ItemCollection, ViewerContext};

use crate::model::{Edge, EdgeSource, Model, is_implicit_frame};
use crate::paint::PickedTransformItem;

/// Returns the items for a picked frame or transform, which may be empty.
pub fn picked_items(
    recording: &EntityDb,
    query: &LatestAtQuery,
    model: &Model,
    hovered: PickedTransformItem,
) -> ItemCollection {
    let items = match hovered {
        PickedTransformItem::Node(frame) => frame_items(recording, query, model, frame),
        PickedTransformItem::Edge { parent, child } => model
            .edge_indices(parent, child)
            .filter_map(|edge_index| edge_item(model, &model.snapshot.edges[edge_index]))
            .collect(),
        PickedTransformItem::SharedFork(parent) => model
            .edge_indices_by_parent
            .get(&parent)
            .into_iter()
            .flatten()
            .filter_map(|&edge_index| edge_item(model, &model.snapshot.edges[edge_index]))
            .collect(),
    };
    ItemCollection::from_items_and_context(items.into_iter().map(|item| (item, None)))
}

/// An implicit frame is its entity. A named frame maps to the `CoordinateFrame` of every entity
/// that currently lives in it.
fn frame_items(
    recording: &EntityDb,
    query: &LatestAtQuery,
    model: &Model,
    frame: TransformFrameIdHash,
) -> Vec<Item> {
    let Some(node) = model.node(frame) else {
        return Vec::new();
    };
    if is_implicit_frame(node) {
        return node
            .label
            .as_entity_path()
            .map(Item::from)
            .into_iter()
            .collect();
    }

    let component = CoordinateFrame::descriptor_frame().component;
    let storage_engine = recording.storage_engine();
    let store = storage_engine.store();
    recording
        .sorted_entity_paths()
        // Hovering lasts many frames, so skip the latest-at query for entities without the component.
        .filter(|entity_path| store.entity_has_component(entity_path, component))
        .filter(|entity_path| {
            latest_frame_id(recording, query, entity_path, component)
                .is_some_and(|frame_id| TransformFrameIdHash::new(&frame_id) == frame)
        })
        .map(|entity_path| ComponentPath::new(entity_path.clone(), component).into())
        .collect()
}

/// Returns the entity that logged an edge's transform, or the child entity for an implicit edge.
fn edge_item(model: &Model, edge: &Edge) -> Option<Item> {
    match &edge.source {
        EdgeSource::Transform { entity_path, .. } | EdgeSource::Pinhole { entity_path, .. } => {
            Some(entity_path.clone().into())
        }
        EdgeSource::ImplicitHierarchy => model
            .node(edge.child)?
            .label
            .as_entity_path()
            .map(Item::from),
    }
}

/// Returns the frame that the entity's `CoordinateFrame` places it in at `query`, if any.
///
/// Used in both directions: to find the entities in a named frame, and the frame of an entity
/// hovered or selected elsewhere.
fn latest_frame_id(
    recording: &EntityDb,
    query: &LatestAtQuery,
    entity_path: &EntityPath,
    component: ComponentIdentifier,
) -> Option<TransformFrameId> {
    recording
        .latest_at_component::<TransformFrameId>(entity_path, query, component)
        .map(|(_, frame_id)| frame_id)
}

/// A frame or transform that was hovered or selected in this view, and the viewer items it set.
///
/// The viewer only stores `items`. Mapping them back to the graph can match too much: an entity
/// that logs several transforms maps back to all of them. So as long as the viewer's hover or
/// selection is still `items`, we highlight `picked` instead.
pub struct LocalPick {
    pub picked: PickedTransformItem,
    pub items: ItemCollection,
}

/// Returns the frames and transforms to highlight for the viewer's current hover and selection.
///
/// If the hover or selection came from this view, that is `local_hover` or `local_selection`.
/// Otherwise, each hovered or selected entity highlights the frame it lives in and the
/// transforms it logged.
pub fn highlighted_items(
    ctx: &ViewerContext<'_>,
    query: &LatestAtQuery,
    model: &Model,
    local_hover: Option<&LocalPick>,
    local_selection: Option<&LocalPick>,
) -> Vec<PickedTransformItem> {
    let selection_state = ctx.selection_state();
    let mut picked = Vec::new();
    let mut mapped_items = Vec::new();
    // If the hover or selection still comes from this view, highlight what was picked here.
    // Otherwise, map the viewer's items back to the graph.
    for (items, local) in [
        (selection_state.hovered_items(), local_hover),
        (selection_state.selected_items(), local_selection),
    ] {
        match local.filter(|local| &local.items == items) {
            Some(local) => picked.push(local.picked),
            None => mapped_items.extend(items.iter_items()),
        }
    }

    let entity_paths = mapped_items
        .into_iter()
        .filter_map(|item| match item {
            Item::InstancePath(instance_path)
            | Item::DataResult(DataResultInteractionAddress { instance_path, .. }) => {
                Some(&instance_path.entity_path)
            }
            Item::ComponentPath(component_path) => Some(&component_path.entity_path),
            Item::AppId(_)
            | Item::DataSource(_)
            | Item::StoreId(_)
            | Item::TableId(_)
            | Item::Container(_)
            | Item::View(_)
            | Item::RedapEntry { .. }
            | Item::RedapServer(_) => None,
        })
        .collect::<HashSet<_>>();
    if entity_paths.is_empty() {
        return picked;
    }

    let recording = ctx.recording();
    let coordinate_frame = CoordinateFrame::descriptor_frame().component;
    picked.extend(
        entity_paths
            .iter()
            .map(|entity_path| {
                latest_frame_id(recording, query, entity_path, coordinate_frame).map_or_else(
                    || TransformFrameIdHash::from_entity_path(entity_path),
                    |frame_id| TransformFrameIdHash::new(&frame_id),
                )
            })
            .filter(|frame| model.node(*frame).is_some())
            .map(PickedTransformItem::Node),
    );

    picked.extend(
        model
            .snapshot
            .edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| match &edge.source {
                EdgeSource::Transform { entity_path, .. }
                | EdgeSource::Pinhole { entity_path, .. } => entity_paths.contains(entity_path),
                EdgeSource::ImplicitHierarchy => false,
            })
            .map(|(_, edge)| PickedTransformItem::Edge {
                parent: edge.parent,
                child: edge.child,
            }),
    );
    picked
}
