//! This crate implements the UI for the blueprint tree in the left panel.
//!
//! ## Feature flags
#![doc = document_features::document_features!()]
//!

mod blueprint_tree;

#[cfg(feature = "testing")]
pub mod data;

// relint: allow(non_additive_feature): widens module visibility for tests only
#[cfg(not(feature = "testing"))]
pub(crate) mod data;
mod data_result_node_or_path;

pub use blueprint_tree::BlueprintTree;
